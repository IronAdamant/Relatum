//! Speed and memory gate for the Relatum release binaries. std only.
//!
//! Times each row on generated stores, prints a markdown table of medians
//! next to the figures recorded for this OS in `bench/recorded.txt`, and
//! exits 1 when a row is over its limit (see that file) or when the rows
//! measured and the rows recorded differ. It starts nothing but the two
//! binaries it is given. The memory row is peak resident memory: VmHWM from
//! /proc on Linux, the peak working set on Windows, ru_maxrss from wait4 on
//! macOS.
//!
//! Usage: cargo run --release --locked --example bench -- RELATUM RELATUM_MCP

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

const RUNS_STARTUP: usize = 11;
const RUNS_SMALL: usize = 9;
const RUNS_LARGE: usize = 7;
const RUNS_BIG: usize = 5;
const RUNS_MEMORY: usize = 5;

/// Every row the bench measures, in table order.
const ROWS: [&str; 16] = [
    "cli startup (--help)",
    "mcp startup + ls round trip",
    "init empty",
    "init on large store",
    "ls small",
    "get small",
    "check small",
    "ls large",
    "get large",
    "check large",
    "new small",
    "new large",
    "supersede small",
    "supersede large",
    "check big",
    "memory check big (RSS)",
];

const MEMORY_ROW: &str = "memory check big (RSS)";

const RECORDED: &str = include_str!("recorded.txt");

/// Print to stderr and exit 1.
fn fail(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(1);
}

/// The column of `recorded.txt` for this OS.
fn os_column() -> usize {
    if cfg!(target_os = "linux") {
        1
    } else if cfg!(target_os = "macos") {
        2
    } else if cfg!(windows) {
        3
    } else {
        fail("bench/recorded.txt has figures for linux, macos and windows only")
    }
}

/// `(row, figure)` pairs of `recorded.txt` for one column, in file order.
fn recorded(text: &str, column: usize) -> Result<Vec<(String, f64)>, String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        if cells.len() != 4 {
            return Err(format!("recorded.txt: want 4 cells: {line}"));
        }
        let figure = cells[column]
            .parse::<f64>()
            .map_err(|_| format!("recorded.txt: not a number in: {line}"))?;
        out.push((cells[0].to_string(), figure));
    }
    Ok(out)
}

/// The most a row may measure before the bench fails.
fn limit(row: &str, recorded: f64) -> f64 {
    if row == MEMORY_ROW {
        recorded * 2.0 + 4096.0
    } else {
        recorded * 3.0 + 10.0
    }
}

/// A new empty directory under the system temp dir.
fn mkdtemp(prefix: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_nanos())
        .unwrap_or(0);
    for attempt in 0u32.. {
        let path =
            std::env::temp_dir().join(format!("{prefix}{}-{stamp}-{attempt}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => return path,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => fail(&format!("mkdtemp {}: {err}", path.display())),
        }
    }
    unreachable!()
}

fn write_text(path: &Path, text: &str) {
    fs::write(path, text).unwrap_or_else(|err| fail(&format!("{}: {err}", path.display())));
}

/// A program and its arguments.
#[derive(Clone)]
struct Cmd(Vec<String>);

impl Cmd {
    fn with(&self, args: &[&str]) -> Cmd {
        let mut parts = self.0.clone();
        parts.extend(args.iter().map(|arg| arg.to_string()));
        Cmd(parts)
    }

    fn command(&self, cwd: &Path, env: &[(String, String)]) -> Command {
        let mut cmd = Command::new(&self.0[0]);
        cmd.args(&self.0[1..])
            .current_dir(cwd)
            .env_clear()
            .envs(env.iter().cloned());
        cmd
    }

    fn text(&self) -> String {
        self.0.join(" ")
    }
}

fn note(i: usize) -> String {
    format!(
        "---\nkind: decision\nsummary: bench note {i}\nauthor: bench\nupdated: 2026-10-02\ntags: [bench]\n---\n\nBody of note {i}. A short fact for the checker.\n"
    )
}

fn make_store(root: &Path, count: usize) {
    let shared = root.join("_shared");
    fs::create_dir_all(&shared).unwrap_or_else(|err| fail(&err.to_string()));
    write_text(&shared.join("report-format.md"), &note(0));
    for i in 0..count {
        let bucket = root.join(format!("b{}", i / 100));
        if !bucket.is_dir() {
            fs::create_dir(&bucket).unwrap_or_else(|err| fail(&err.to_string()));
        }
        write_text(&bucket.join(format!("n{i}.md")), &note(i + 1));
    }
}

/// The middle value, or the mean of the two middle values.
fn median(samples: &[f64]) -> f64 {
    if samples.is_empty() {
        fail("no median for empty data");
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    }
}

fn ms_since(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

/// Run to completion with output discarded. Returns the exit code.
fn run_quiet(cmd: &Cmd, cwd: &Path, env: &[(String, String)]) -> i32 {
    cmd.command(cwd, env)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap_or_else(|err| fail(&format!("{}: {err}", cmd.text())))
        .code()
        .unwrap_or(1)
}

/// Median of `runs` timed calls, the first (warmup) dropped.
fn time_call(cmd: &Cmd, cwd: &Path, env: &[(String, String)], runs: usize) -> f64 {
    let mut samples = Vec::new();
    for i in 0..runs {
        let start = Instant::now();
        let code = run_quiet(cmd, cwd, env);
        let elapsed = ms_since(start);
        if code != 0 && code != 1 {
            fail(&format!("{} exited {code}", cmd.text()));
        }
        if i > 0 {
            samples.push(elapsed);
        }
    }
    median(&samples)
}

/// One process start, initialize, and one `relatum_ls` call.
fn mcp_round(cmd: &Cmd, cwd: &Path, env: &[(String, String)]) -> f64 {
    let start = Instant::now();
    let mut child = cmd
        .command(cwd, env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|err| fail(&format!("{}: {err}", cmd.text())));
    let mut stdin = child.stdin.take().expect("stdin");
    let mut reader = BufReader::new(child.stdout.take().expect("stdout"));
    let mut send = |line: &str, expect: bool| {
        stdin
            .write_all(line.as_bytes())
            .unwrap_or_else(|err| fail(&err.to_string()));
        stdin
            .write_all(b"\n")
            .unwrap_or_else(|err| fail(&err.to_string()));
        stdin.flush().unwrap_or_else(|err| fail(&err.to_string()));
        if expect {
            let mut reply = String::new();
            let _ = reader.read_line(&mut reply);
        }
    };
    send(
        r#"{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "b", "version": "0"}}}"#,
        true,
    );
    send(
        r#"{"jsonrpc": "2.0", "method": "notifications/initialized"}"#,
        false,
    );
    send(
        r#"{"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "relatum_ls", "arguments": {"scope": "b0"}}}"#,
        true,
    );
    let _ = child.kill();
    let _ = child.wait();
    ms_since(start)
}

/// Peak resident set of one run, in kilobytes.
fn rss_kb(cmd: &Cmd, cwd: &Path, env: &[(String, String)]) -> u64 {
    let child = cmd
        .command(cwd, env)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|err| fail(&format!("{}: {err}", cmd.text())));
    let peak = peak_kb(child);
    if peak == 0 {
        fail(&format!("no RSS sample for {}", cmd.text()));
    }
    peak
}

#[cfg(target_os = "linux")]
fn peak_kb(mut child: std::process::Child) -> u64 {
    let status = format!("/proc/{}/status", child.id());
    let mut peak = 0u64;
    loop {
        let Ok(text) = fs::read_to_string(&status) else {
            break;
        };
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("VmHWM:") {
                if let Some(kb) = rest.split_whitespace().next().and_then(|v| v.parse().ok()) {
                    peak = peak.max(kb);
                }
            }
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
    }
    let _ = child.wait();
    peak
}

#[cfg(windows)]
fn peak_kb(mut child: std::process::Child) -> u64 {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;

    /// PROCESS_MEMORY_COUNTERS.
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn K32GetProcessMemoryInfo(process: *mut c_void, counters: *mut Counters, cb: u32) -> i32;
    }

    // The handle stays open until `child` drops, so the exited process
    // can still be queried.
    if child.wait().is_err() {
        return 0;
    }
    let mut counters = Counters {
        cb: std::mem::size_of::<Counters>() as u32,
        ..Counters::default()
    };
    // SAFETY: a live process handle and a correctly sized, writable struct.
    let ok = unsafe { K32GetProcessMemoryInfo(child.as_raw_handle(), &mut counters, counters.cb) };
    if ok == 0 {
        return 0;
    }
    (counters.peak_working_set_size / 1024) as u64
}

#[cfg(target_os = "macos")]
fn peak_kb(child: std::process::Child) -> u64 {
    /// struct rusage: two timevals (16 bytes each), then 14 longs.
    #[repr(C)]
    struct Rusage {
        utime: [i64; 2],
        stime: [i64; 2],
        maxrss: i64,
        rest: [i64; 13],
    }

    extern "C" {
        fn wait4(pid: i32, status: *mut i32, options: i32, rusage: *mut Rusage) -> i32;
    }

    let mut usage = Rusage {
        utime: [0; 2],
        stime: [0; 2],
        maxrss: 0,
        rest: [0; 13],
    };
    let mut status = 0;
    loop {
        // SAFETY: valid out-pointers; the pid is our unreaped child.
        let pid = unsafe { wait4(child.id() as i32, &mut status, 0, &mut usage) };
        if pid >= 0 {
            break;
        }
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return 0;
        }
    }
    // ru_maxrss is in bytes on macOS. The child is reaped; dropping it
    // without wait is fine.
    (usage.maxrss.max(0) as u64) / 1024
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn peak_kb(mut child: std::process::Child) -> u64 {
    let _ = child.wait();
    0
}

fn copytree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap_or_else(|err| fail(&err.to_string()));
    for entry in fs::read_dir(from).unwrap_or_else(|err| fail(&err.to_string())) {
        let entry = entry.unwrap_or_else(|err| fail(&err.to_string()));
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copytree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap_or_else(|err| fail(&err.to_string()));
        }
    }
}

fn absolute(arg: &str) -> PathBuf {
    let path = PathBuf::from(arg);
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    fs::canonicalize(&path)
        .map(|found| {
            let text = found.display().to_string();
            PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text))
        })
        .unwrap_or(path)
}

struct Bench {
    rust: Cmd,
    env: Vec<(String, String)>,
    work: PathBuf,
    rows: Vec<(String, f64)>,
}

impl Bench {
    fn push(&mut self, name: &str, value: f64) {
        let unit = if name == MEMORY_ROW { "KB" } else { "ms" };
        println!("{name}: {value:.1} {unit}");
        self.rows.push((name.to_string(), value));
    }

    fn add(&mut self, name: &str, args: &[&str], cwd: &Path, runs: usize) {
        let value = time_call(&self.rust.with(args), cwd, &self.env, runs);
        self.push(name, value);
    }

    /// init is measured in a new directory each run.
    fn fresh(&mut self, label: &str, args: &[&str], runs: usize, scale: usize) {
        let mut samples = Vec::new();
        for i in 0..runs {
            let dir = self.work.join(format!("{label}-{i}"));
            fs::create_dir(&dir).unwrap_or_else(|err| fail(&err.to_string()));
            if scale > 0 {
                make_store(&dir.join(".swarmnotes"), scale);
            }
            let cmd = self.rust.with(args);
            let start = Instant::now();
            let code = run_quiet(&cmd, &dir, &self.env);
            if code != 0 {
                fail(&format!("{} returned exit status {code}", cmd.text()));
            }
            if i > 0 {
                samples.push(ms_since(start));
            }
        }
        self.push(label, median(&samples));
    }

    /// `new` or `supersede` on a copy of `folder`, a different note each run.
    fn mutating(&mut self, label: &str, kind: &str, folder: &Path, runs: usize) {
        let copy = self.work.join(label.replace(' ', "-"));
        copytree(folder, &copy);
        let mut samples = Vec::new();
        for i in 0..runs {
            let extra = format!("extra/e{i}");
            let old = format!("b0/n{i}");
            let args: Vec<&str> = if kind == "new" {
                vec![
                    "new",
                    &extra,
                    "--kind",
                    "finding",
                    "--summary",
                    "s",
                    "--body",
                    "b",
                    "--author",
                    "bench",
                ]
            } else {
                vec!["supersede", &old, "live"]
            };
            let cmd = self.rust.with(&args);
            let start = Instant::now();
            let out = cmd
                .command(&copy, &self.env)
                .stdin(Stdio::null())
                .output()
                .unwrap_or_else(|err| fail(&format!("{}: {err}", cmd.text())));
            let elapsed = ms_since(start);
            let code = out.status.code().unwrap_or(1);
            if code != 0 {
                fail(&format!(
                    "{label} {} -> {code} {}",
                    cmd.text(),
                    String::from_utf8_lossy(&out.stderr)
                ));
            }
            if i > 0 {
                samples.push(elapsed);
            }
        }
        self.push(label, median(&samples));
    }
}

/// Rounds the bench may run. A row over its limit is measured again in the
/// next round and keeps its best median, so one noisy moment on a shared
/// runner does not fail the gate; a real slowdown fails every round.
const ROUNDS: usize = 3;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        fail("usage: bench RELATUM RELATUM_MCP");
    }
    let rust = absolute(&args[0]);
    let rust_mcp = absolute(&args[1]);
    let figures = recorded(RECORDED, os_column()).unwrap_or_else(|err| fail(&err));
    let listed: Vec<&str> = figures.iter().map(|(name, _)| name.as_str()).collect();
    if listed != ROWS {
        fail(&format!(
            "bench/recorded.txt rows differ.\nrecorded.txt: {listed:?}\nmeasured: {ROWS:?}"
        ));
    }
    let mut best: Vec<f64> = vec![f64::INFINITY; ROWS.len()];
    let mut over = Vec::new();
    for round in 1..=ROUNDS {
        println!("round {round}");
        let rows = measure(&rust, &rust_mcp);
        let measured: Vec<&str> = rows.iter().map(|(name, _)| name.as_str()).collect();
        if measured != ROWS {
            fail(&format!("measured rows differ: {measured:?}"));
        }
        for (slot, (_, value)) in best.iter_mut().zip(&rows) {
            *slot = slot.min(*value);
        }
        over = ROWS
            .iter()
            .zip(&best)
            .zip(&figures)
            .filter(|((name, value), (_, figure))| **value > limit(name, *figure))
            .map(|((name, _), _)| name.to_string())
            .collect();
        if over.is_empty() {
            break;
        }
        println!("over the limit after round {round}: {}", over.join(", "));
    }

    println!(
        "\n| Row | recorded 1.5.0 | Relatum {} | limit |",
        env!("CARGO_PKG_VERSION")
    );
    println!("|---|---:|---:|---:|");
    for ((name, value), (_, figure)) in ROWS.iter().zip(&best).zip(&figures) {
        let most = limit(name, *figure);
        if *name == MEMORY_ROW {
            println!("| {name} | {figure:.0} KB | {value:.0} KB | {most:.0} KB |");
        } else {
            println!("| {name} | {figure:.1} ms | {value:.1} ms | {most:.1} ms |");
        }
    }
    if !over.is_empty() {
        println!("OVER THE LIMIT: {}", over.join(", "));
        std::process::exit(1);
    }
}

/// One round: every row once, on fresh stores. Returns `(row, median)`.
fn measure(rust: &Path, rust_mcp: &Path) -> Vec<(String, f64)> {
    let work = mkdtemp("relatum-bench-");
    let mut env: Vec<(String, String)> = std::env::vars().collect();
    env.retain(|(key, _)| key != "TZ" && key != "SWARMNOTES_DIR");
    env.push(("TZ".into(), "UTC".into()));
    let mut bench = Bench {
        rust: Cmd(vec![rust.display().to_string()]),
        env: env.clone(),
        work: work.clone(),
        rows: Vec::new(),
    };

    let help_dir = work.join("empty");
    fs::create_dir(&help_dir).unwrap_or_else(|err| fail(&err.to_string()));
    bench.add("cli startup (--help)", &["--help"], &help_dir, RUNS_STARTUP);

    let small = work.join("small");
    let large = work.join("large");
    let big = work.join("big");
    make_store(&small.join(".swarmnotes"), 30);
    make_store(&large.join(".swarmnotes"), 2000);
    make_store(&big.join(".swarmnotes"), 8000);
    // A live target for supersede, not part of the counted chain.
    for base in [&small, &large] {
        write_text(&base.join(".swarmnotes").join("live.md"), &note(99999));
        write_text(&base.join(".swarmnotes").join("old.md"), &note(99998));
    }

    let mut mcp_env = env.clone();
    mcp_env.push((
        "SWARMNOTES_DIR".into(),
        small.join(".swarmnotes").display().to_string(),
    ));
    let mcp = Cmd(vec![rust_mcp.display().to_string()]);
    let mut samples = Vec::new();
    for i in 0..RUNS_SMALL {
        let elapsed = mcp_round(&mcp, &small, &mcp_env);
        if i > 0 {
            samples.push(elapsed);
        }
    }
    bench.push("mcp startup + ls round trip", median(&samples));

    bench.fresh("init empty", &["init"], RUNS_SMALL, 0);
    bench.fresh("init on large store", &["init"], RUNS_SMALL, 2000);

    for (label, folder, runs) in [("small", &small, RUNS_SMALL), ("large", &large, RUNS_LARGE)] {
        bench.add(&format!("ls {label}"), &["ls"], folder, runs);
        bench.add(&format!("get {label}"), &["get", "b0/n0"], folder, runs);
        bench.add(&format!("check {label}"), &["check"], folder, runs);
    }

    bench.mutating("new small", "new", &small, RUNS_SMALL);
    bench.mutating("new large", "new", &large, RUNS_LARGE);
    bench.mutating("supersede small", "sup", &small, RUNS_SMALL);
    bench.mutating("supersede large", "sup", &large, RUNS_LARGE);
    bench.add("check big", &["check"], &big, RUNS_BIG);

    let check = bench.rust.with(&["check"]);
    let rss: Vec<f64> = (0..RUNS_MEMORY)
        .map(|_| rss_kb(&check, &big, &env) as f64)
        .collect();
    bench.push(MEMORY_ROW, median(&rss));
    let _ = fs::remove_dir_all(&work);
    bench.rows
}
#[cfg(test)]
mod tests {
    use super::*;

    /// A child that lives a moment and touches a few megabytes.
    fn busy_child() -> Command {
        if cfg!(windows) {
            let mut cmd = Command::new("cmd");
            cmd.args(["/C", "ping -n 2 127.0.0.1 >NUL"]);
            cmd
        } else {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", "sleep 0.3"]);
            cmd
        }
    }

    #[test]
    fn peak_memory_of_a_child_is_measured_on_this_os() {
        let child = busy_child()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let kb = peak_kb(child);
        // Any real process maps at least a few hundred KB and far less than 1 GB.
        assert!((200..1_000_000).contains(&kb), "peak {kb} KB");
    }

    #[test]
    fn recorded_figures_cover_every_row_on_every_os() {
        for column in 1..=3 {
            let figures = recorded(RECORDED, column).unwrap();
            let names: Vec<&str> = figures.iter().map(|(name, _)| name.as_str()).collect();
            assert_eq!(names, ROWS, "column {column}");
            assert!(figures.iter().all(|(_, figure)| *figure > 0.0));
        }
    }

    #[test]
    fn limits_are_loose_but_finite() {
        assert_eq!(limit("check big", 50.0), 160.0);
        assert_eq!(limit(MEMORY_ROW, 7000.0), 18096.0);
        assert!(recorded("a | 1 | x | 3", 2).is_err());
        assert!(recorded("a | 1 | 2", 1).is_err());
    }
}
