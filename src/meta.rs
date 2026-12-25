//! Note frontmatter: the flat `key: value` subset Examen writes and lints.

use crate::error::{NoteError, NoteResult};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetaVal {
    Str(String),
    List(Vec<String>),
}

impl MetaVal {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            MetaVal::Str(s) => Some(s),
            MetaVal::List(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub fields: Vec<(String, MetaVal)>,
    pub body: String,
    /// The frontmatter block as read (between the `---` lines), `None` for
    /// a note built in memory. `render` writes its lines back in order:
    /// unknown keys, `#` comments and blank lines verbatim, known keys with
    /// their current values. Every tool keeps keys it does not recognise.
    pub header: Option<String>,
}

impl Note {
    pub fn get(&self, key: &str) -> Option<&MetaVal> {
        self.fields.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(MetaVal::as_str)
    }

    /// The summary readers show: `summary`, or `title` when `summary` is
    /// missing, blank, or a list (FORMAT rule: `title` is a synonym).
    pub fn summary(&self) -> &str {
        self.summary_from_title()
            .unwrap_or_else(|| self.get_str("summary").unwrap_or(""))
    }

    /// `Some(title)` when the summary is taken from `title`.
    pub fn summary_from_title(&self) -> Option<&str> {
        let usable = self
            .get_str("summary")
            .is_some_and(|text| !text.trim().is_empty());
        if usable {
            return None;
        }
        self.get_str("title")
            .map(str::trim)
            .filter(|text| !text.is_empty())
    }

    pub fn set(&mut self, key: &str, value: MetaVal) {
        if let Some((_, slot)) = self.fields.iter_mut().find(|(k, _)| k == key) {
            *slot = value;
        } else {
            self.fields.push((key.to_string(), value));
        }
    }

    /// Return a routing/list frontmatter field (`use_for`, `do_not_use_for`,
    /// `route_to`) normalized as a non-empty list of strings, accepting either
    /// an inline list `[a, b]` or a single non-empty scalar string.
    pub fn list_field(&self, key: &str) -> Option<Vec<String>> {
        match self.get(key) {
            Some(MetaVal::List(items)) => {
                let clean: Vec<String> = items
                    .iter()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                (!clean.is_empty()).then_some(clean)
            }
            Some(MetaVal::Str(text)) => {
                let trimmed = text.trim();
                (!trimmed.is_empty()).then(|| vec![trimmed.to_string()])
            }
            None => None,
        }
    }

    /// Whether the note sets `immutable: true` (anti-self-edit kernel lock).
    pub fn is_immutable(&self) -> bool {
        self.get_str("immutable")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
    }

    /// Validated DomainPack tier (`1..=4`) from frontmatter, if present and valid.
    pub fn tier(&self) -> Option<u8> {
        crate::cleanroom::parse_note_tier(self)
            .ok()
            .flatten()
            .map(crate::cleanroom::Tier::as_u8)
    }
}

pub fn read_note_text(path: &Path) -> NoteResult<String> {
    use std::io::Read;
    // Notes are small. Reading into spare capacity skips the metadata call
    // fs::read makes to size its buffer: one open, usually two reads.
    let mut data = Vec::with_capacity(8192);
    // On Windows a note being replaced (atomic rename by another writer, or a
    // scanner holding it) can refuse an open with os error 5 or 32 for a few
    // milliseconds. Retry for up to two seconds, as log appends do.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        data.clear();
        match fs::File::open(path).and_then(|mut file| file.read_to_end(&mut data)) {
            Ok(_) => break,
            Err(err)
                if cfg!(windows)
                    && matches!(err.raw_os_error(), Some(5) | Some(32))
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
            Err(err) => return Err(NoteError::new(err.to_string())),
        }
    }
    let data = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&data);
    let text = std::str::from_utf8(data).map_err(|_| NoteError::new("not valid utf-8"))?;
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Below this many notes a store is read on the calling thread.
const PARALLEL_MIN: usize = 64;
const PARALLEL_MAX_THREADS: usize = 8;

/// `read_note_text` for many notes, results in input order. Opening a file
/// is the cost of `ls` and `check` on a large store (tens of microseconds
/// each on Windows), and opens overlap well, so large stores are read on up
/// to eight threads.
pub fn read_note_texts(paths: &[&Path]) -> Vec<NoteResult<String>> {
    let threads = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
        .min(PARALLEL_MAX_THREADS);
    if paths.len() < PARALLEL_MIN || threads < 2 {
        return paths.iter().map(|path| read_note_text(path)).collect();
    }
    let chunk = paths.len().div_ceil(threads);
    std::thread::scope(|scope| {
        let workers: Vec<_> = paths
            .chunks(chunk)
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .map(|path| read_note_text(path))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| match worker.join() {
                Ok(texts) => texts,
                Err(panic) => std::panic::resume_unwind(panic),
            })
            .collect()
    })
}

pub enum Block {
    Missing,
    Unclosed,
    Closed(String),
}

pub fn split_frontmatter(text: &str) -> Block {
    if !text.starts_with("---\n") {
        return Block::Missing;
    }
    match text[4..].find("\n---\n") {
        Some(rel) => Block::Closed(text[4..4 + rel].to_string()),
        None => Block::Unclosed,
    }
}

pub fn parse(text: &str) -> Note {
    let block = split_frontmatter(text);
    let Block::Closed(block) = block else {
        return Note {
            fields: Vec::new(),
            body: text.to_string(),
            header: None,
        };
    };
    let mut fields = Vec::new();
    for line in block.lines() {
        let Some((key, raw_value)) = header_field(line) else {
            continue;
        };
        let value = raw_value.trim();
        let meta_val = if value.starts_with('[') && value.ends_with(']') {
            let inner = &value[1..value.len() - 1];
            let items = inner
                .split(',')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect();
            MetaVal::List(items)
        } else {
            MetaVal::Str(value.to_string())
        };
        if let Some((_, slot)) = fields.iter_mut().find(|(k, _)| k == key) {
            *slot = meta_val;
        } else {
            fields.push((key.to_string(), meta_val));
        }
    }
    let end = text.find("\n---\n").unwrap_or(0);
    let body = text[end + 5..].trim_start_matches('\n').to_string();
    Note {
        fields,
        body,
        header: Some(block),
    }
}

/// The trimmed key and the raw value of a `key: value` header line; `None`
/// for a blank line, a `#` comment, or a line without `:`.
fn header_field(line: &str) -> Option<(&str, &str)> {
    if line.trim().is_empty() || line.trim_start().starts_with('#') {
        return None;
    }
    let (key, value) = line.split_once(':')?;
    Some((key.trim(), value))
}

/// Why a note file does not load, or `None` when it does. These are the
/// rules a second reader of the store (Mem-Harness) applies, so the two
/// agree on which notes are damaged: a header, `key: value` lines, a kind,
/// a summary (or `title`), a known status, and a consistent `superseded_by`.
/// Unknown keys never stop a note from loading.
pub fn load_problem(text: &str) -> Option<String> {
    let block = match split_frontmatter(text) {
        Block::Missing => {
            return Some("no header (the file does not start with a --- line)".into())
        }
        Block::Unclosed => return Some("header is not closed (no second --- line)".into()),
        Block::Closed(block) => block,
    };
    for (idx, line) in block.lines().enumerate() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if !line.contains(':') {
            return Some(format!("header line {} is not key: value", idx + 2));
        }
    }
    let note = parse(text);
    if note.get_str("kind").is_none_or(|kind| kind.is_empty()) {
        return Some("kind is missing".into());
    }
    if note.summary().trim().is_empty() {
        return Some("summary is missing".into());
    }
    let status = match note.get("status") {
        None => "active",
        Some(MetaVal::Str(text)) => text.as_str(),
        Some(MetaVal::List(_)) => "[list]",
    };
    if !crate::grammar::STATUSES.contains(&status) {
        let safe = crate::mcp_redact::redact_secrets(status);
        return Some(format!(
            "status `{}` is not active, draft or superseded",
            clip(&safe, 20)
        ));
    }
    let target = note.get("superseded_by");
    if status == "superseded" {
        match target {
            Some(MetaVal::Str(next)) if crate::grammar::valid_id(next) => {}
            Some(MetaVal::Str(next)) if !next.is_empty() => {
                let safe = crate::mcp_redact::redact_secrets(next);
                return Some(format!(
                    "superseded_by `{}` is not a note id",
                    clip(&safe, 60)
                ));
            }
            _ => return Some("status is superseded but superseded_by is missing".into()),
        }
    } else {
        let set = match target {
            Some(MetaVal::Str(next)) => !next.is_empty(),
            Some(MetaVal::List(items)) => !items.is_empty(),
            None => false,
        };
        if set {
            return Some(format!("status is {status} but superseded_by is set"));
        }
    }
    None
}

/// At most `n` characters, with `...` when cut.
pub fn clip(text: &str, n: usize) -> String {
    if text.chars().count() <= n {
        text.to_string()
    } else {
        format!("{}...", text.chars().take(n).collect::<String>())
    }
}

fn is_safe_frontmatter_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 32
        && !key.starts_with("--")
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        && !(key.len() >= 16
            && key
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
        && crate::mcp_redact::redact_secrets(key) == key
}

pub fn frontmatter_issues(text: &str) -> Vec<String> {
    let block = match split_frontmatter(text) {
        Block::Missing => return vec!["missing frontmatter".to_string()],
        Block::Unclosed => return vec!["unclosed frontmatter".to_string()],
        Block::Closed(block) => block,
    };
    let mut issues = Vec::new();
    let mut seen = Vec::new();
    for (idx, line) in block.lines().enumerate() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let Some((key, _)) = line.split_once(':') else {
            issues.push(format!("frontmatter line {} is not key: value", idx + 2));
            continue;
        };
        let key = key.trim();
        if !is_safe_frontmatter_key(key) {
            issues.push(format!("frontmatter line {} is not key: value", idx + 2));
            continue;
        }
        if seen.iter().any(|seen_key: &String| seen_key == key) {
            issues.push(format!("duplicate frontmatter key: {key}"));
        }
        seen.push(key.to_string());
        if !crate::grammar::KNOWN_KEYS.contains(&key) {
            issues.push(format!("unknown frontmatter key: {key}"));
        }
    }
    issues
}

fn field_line(key: &str, value: &MetaVal) -> String {
    match value {
        MetaVal::List(items) => format!("{key}: [{}]", items.join(", ")),
        MetaVal::Str(text) => format!("{key}: {text}"),
    }
}

/// The note file text. A note read from a file keeps its header's lines in
/// their order: a line with a key Relatum does not know (and a comment or a
/// blank line) is written back byte for byte; a known key is written with
/// its current value, once, where it first stood, or dropped when the field
/// was removed. Fields the header did not have follow, in the order set.
pub fn render(note: &Note) -> String {
    let mut lines = vec!["---".to_string()];
    let mut seen: Vec<&str> = Vec::new();
    if let Some(header) = &note.header {
        for line in header.lines() {
            match header_field(line) {
                Some((key, _)) if crate::grammar::KNOWN_KEYS.contains(&key) => {
                    if seen.contains(&key) {
                        continue;
                    }
                    seen.push(key);
                    if let Some(value) = note.get(key) {
                        lines.push(field_line(key, value));
                    }
                }
                Some((key, _)) => {
                    seen.push(key);
                    lines.push(line.to_string());
                }
                None => lines.push(line.to_string()),
            }
        }
    }
    for (key, value) in &note.fields {
        if !seen.contains(&key.as_str()) {
            lines.push(field_line(key, value));
        }
    }
    lines.push("---".to_string());
    let body = note.body.trim_end_matches('\n');
    format!("{}\n\n{body}\n", lines.join("\n"))
}

/// Replace a note so a concurrent reader sees the old bytes or the new bytes,
/// never a truncated file: write a temp file beside it, then rename over it.
pub fn write_note_file(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = temp_beside(path);
    fs::write(&tmp, file_bytes(text))?;
    let result = rename_over(&tmp, path);
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// `write_note_file` for bytes as they were read, to put a note back
/// exactly when a multi-note write is rolled back.
pub fn write_note_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = temp_beside(path);
    fs::write(&tmp, bytes)?;
    let result = rename_over(&tmp, path);
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Create a note only if `path` does not exist, publishing the whole file at
/// once. A hard link from a complete temp file is an atomic exclusive create.
/// Where hard links are unsupported, fall back to create_new and write.
pub fn create_note_file(path: &Path, text: &str) -> std::io::Result<()> {
    let bytes = file_bytes(text);
    let tmp = temp_beside(path);
    fs::write(&tmp, &bytes)?;
    let linked = fs::hard_link(&tmp, path);
    let _ = fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Err(err),
        Err(_) => {
            use std::io::Write;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)?;
            file.write_all(&bytes)
        }
    }
}

/// Temp name in the note's directory. It does not end in `.md`, so a store
/// walk never lists it, even if a crash leaves it behind.
fn temp_beside(path: &Path) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.subsec_nanos())
        .unwrap_or(0);
    path.with_file_name(format!(
        ".{name}.{}-{}-{nanos}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Replace `to` with `from`. On Windows a program that opened the note
/// without delete sharing (an editor, a scanner) still blocks the replace for
/// a moment, so retry in 1 ms steps for up to about two seconds.
fn rename_over(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match replace_file(from, to) {
            Err(err)
                if cfg!(windows)
                    && (err.kind() == std::io::ErrorKind::PermissionDenied
                        || matches!(err.raw_os_error(), Some(5 | 32 | 33)))
                    && tries < 2000 =>
            {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            other => return other,
        }
    }
}

#[cfg(not(windows))]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::rename(from, to)
}

/// Before Rust 1.84, std renames on Windows with MoveFileExW, which cannot
/// replace a file while any reader has it open, so a busy note starves the
/// writer. POSIX-semantics rename (Windows 10 1607 and later) replaces it
/// even then; readers that opened it keep the old bytes. Where the
/// filesystem or OS lacks it, fall back to `fs::rename`.
#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    match posix_rename(from, to) {
        Err(err) if matches!(err.raw_os_error(), Some(1 | 50 | 87)) => fs::rename(from, to),
        other => other,
    }
}

#[cfg(windows)]
fn posix_rename(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;

    const DELETE: u32 = 0x0001_0000;
    const SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;
    const FILE_RENAME_INFO_EX: i32 = 22;
    const REPLACE_IF_EXISTS: u32 = 0x1;
    const POSIX_SEMANTICS: u32 = 0x2;

    /// FILE_RENAME_INFO with the Flags member of its leading union.
    #[repr(C)]
    struct RenameInfo {
        flags: u32,
        root_directory: *mut c_void,
        file_name_length: u32,
        file_name: [u16; 1],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn SetFileInformationByHandle(
            file: *mut c_void,
            class: i32,
            info: *const c_void,
            size: u32,
        ) -> i32;
    }

    let file = fs::OpenOptions::new()
        .access_mode(DELETE)
        .share_mode(SHARE_ALL)
        .open(from)?;
    let target: Vec<u16> = std::path::absolute(to)?.as_os_str().encode_wide().collect();
    let name_bytes = target.len() * 2;
    let size = std::mem::size_of::<RenameInfo>() + name_bytes;
    // u64 words keep the buffer aligned for the struct's pointer field.
    let mut buffer = vec![0u64; size.div_ceil(8)];
    let info = buffer.as_mut_ptr().cast::<RenameInfo>();
    let ok = unsafe {
        // SAFETY: the buffer is zeroed, aligned, and large enough for the
        // header plus the name and its terminating zero (file_name[1] plus
        // name_bytes). The handle stays open for the call.
        (*info).flags = REPLACE_IF_EXISTS | POSIX_SEMANTICS;
        (*info).root_directory = std::ptr::null_mut();
        (*info).file_name_length = name_bytes as u32;
        let name = std::ptr::addr_of_mut!((*info).file_name).cast::<u16>();
        std::ptr::copy_nonoverlapping(target.as_ptr(), name, target.len());
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FILE_RENAME_INFO_EX,
            info.cast::<c_void>(),
            size as u32,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

pub fn file_bytes(text: &str) -> Vec<u8> {
    #[cfg(windows)]
    {
        text.replace('\n', "\r\n").into_bytes()
    }
    #[cfg(not(windows))]
    {
        text.as_bytes().to_vec()
    }
}
