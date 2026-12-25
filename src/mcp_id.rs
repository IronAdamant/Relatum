//! Bounded, non-recursive RFC 8259 top-level primitive `"id"` extraction for
//! oversized JSON-RPC 2.0 lines (`C2-CB-1`).
//!
//! First principles: when an incoming MCP line exceeds the 4 MiB framing cap,
//! returning `"id": null` causes multiplexing clients (such as `Mem-Harness`)
//! to drop the error and hang waiting for the caller's request `id`. Scanning
//! only the bounded prefix at JSON object depth 1 recovers primitive top-level
//! `"id"` values (`string`, `number`, or `null`) without buffering the full
//! oversized payload, without confusing nested `"params.id"` fields, and
//! without echoing non-primitive objects/arrays/booleans (`C2-CB-7`).

use crate::json::Value;

/// Maximum prefix retained from an oversized line when recovering its `"id"`.
pub const OVERSIZED_PREFIX_BYTES: usize = 64 * 1024;
const MAX_EXTRACTED_STR_ID_BYTES: usize = 4096;
const MAX_EXTRACTED_NUM_ID_BYTES: usize = 128;

/// Extract a valid JSON-RPC 2.0 primitive top-level `"id"` (`String`, `Number`,
/// or `Null`) from the buffered prefix of an oversized JSON-RPC line.
///
/// Returns `None` when the prefix is not a JSON object, has no top-level `"id"`
/// within the buffered prefix, has a non-primitive (`{}`/`[]`/`bool`) or
/// truncated/invalid `"id"`, or exceeds extraction caps.
pub fn extract_top_level_id(prefix: &[u8]) -> Option<Value> {
    let mut s = Scanner { b: prefix, i: 0 };
    s.skip_ws();
    if s.peek() != Some(b'{') {
        return None;
    }
    s.i += 1;
    loop {
        s.skip_ws();
        match s.peek()? {
            b'}' => return None,
            b'"' => {}
            _ => return None,
        }
        let key = s.parse_string(256)?;
        s.skip_ws();
        if s.peek() != Some(b':') {
            return None;
        }
        s.i += 1;
        s.skip_ws();
        if key == "id" {
            return s.parse_primitive_id();
        }
        if !s.skip_value() {
            return None;
        }
        s.skip_ws();
        match s.peek()? {
            b',' => s.i += 1,
            _ => return None,
        }
    }
}

struct Scanner<'a> {
    b: &'a [u8],
    i: usize,
}

impl Scanner<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\r' | b'\n') {
            self.i += 1;
        }
    }

    fn parse_primitive_id(&mut self) -> Option<Value> {
        let val = match self.peek()? {
            b'"' => Value::String(self.parse_string(MAX_EXTRACTED_STR_ID_BYTES)?),
            b'-' | b'0'..=b'9' => Value::Number(self.parse_number()?),
            b'n' => {
                if self.b[self.i..].starts_with(b"null") {
                    self.i += 4;
                    Value::Null
                } else {
                    return None;
                }
            }
            // Non-primitive (`{`, `[`, `true`, `false`) or malformed.
            _ => return None,
        };
        // Require a valid JSON token boundary after the value so truncated
        // numbers or trailing junk at prefix EOF are never returned.
        match self.peek() {
            Some(b' ' | b'\t' | b'\r' | b'\n' | b',' | b'}') => Some(val),
            _ => None,
        }
    }

    fn parse_string(&mut self, max_out_bytes: usize) -> Option<String> {
        if self.peek() != Some(b'"') {
            return None;
        }
        self.i += 1;
        let mut raw = Vec::new();
        while self.i < self.b.len() {
            let byte = self.b[self.i];
            self.i += 1;
            match byte {
                b'"' => return String::from_utf8(raw).ok(),
                0x00..=0x1f => return None,
                b'\\' => {
                    let esc = self.peek()?;
                    self.i += 1;
                    match esc {
                        b'"' | b'\\' | b'/' => raw.push(esc),
                        b'b' => raw.push(0x08),
                        b'f' => raw.push(0x0c),
                        b'n' => raw.push(b'\n'),
                        b'r' => raw.push(b'\r'),
                        b't' => raw.push(b'\t'),
                        b'u' => {
                            let code = self.parse_hex4()?;
                            let ch = if (0xD800..=0xDBFF).contains(&code) {
                                if self.b.get(self.i..self.i + 2) != Some(b"\\u") {
                                    return None;
                                }
                                self.i += 2;
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return None;
                                }
                                let cp = 0x10000
                                    + ((u32::from(code) - 0xD800) << 10)
                                    + (u32::from(low) - 0xDC00);
                                char::from_u32(cp)?
                            } else if (0xDC00..=0xDFFF).contains(&code) {
                                return None;
                            } else {
                                char::from_u32(u32::from(code))?
                            };
                            let mut buf = [0u8; 4];
                            raw.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => return None,
                    }
                }
                other => raw.push(other),
            }
            if raw.len() > max_out_bytes {
                return None;
            }
        }
        None
    }

    fn parse_hex4(&mut self) -> Option<u16> {
        let slice = self.b.get(self.i..self.i + 4)?;
        let mut val = 0u16;
        for &byte in slice {
            let digit = match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => return None,
            };
            val = (val << 4) | u16::from(digit);
        }
        self.i += 4;
        Some(val)
    }

    fn parse_number(&mut self) -> Option<String> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        match self.peek()? {
            b'0' => self.i += 1,
            b'1'..=b'9' => {
                while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                    self.i += 1;
                }
            }
            _ => return None,
        }
        if self.peek() == Some(b'.') {
            self.i += 1;
            let frac_start = self.i;
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.i += 1;
            }
            if self.i == frac_start {
                return None;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            let exp_start = self.i;
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.i += 1;
            }
            if self.i == exp_start {
                return None;
            }
        }
        if self.i - start > MAX_EXTRACTED_NUM_ID_BYTES {
            return None;
        }
        std::str::from_utf8(&self.b[start..self.i])
            .ok()
            .map(str::to_string)
    }

    /// Iteratively skip one JSON value (string, number, literal, object, or array).
    fn skip_value(&mut self) -> bool {
        match self.peek() {
            Some(b'"') => self.skip_string(),
            Some(b'{' | b'[') => {
                let mut depth = 0usize;
                while self.i < self.b.len() {
                    match self.b[self.i] {
                        b'"' => {
                            if !self.skip_string() {
                                return false;
                            }
                        }
                        b'{' | b'[' => {
                            depth += 1;
                            self.i += 1;
                        }
                        b'}' | b']' => {
                            depth = depth.saturating_sub(1);
                            self.i += 1;
                            if depth == 0 {
                                return true;
                            }
                        }
                        _ => self.i += 1,
                    }
                }
                false
            }
            Some(b'-' | b'0'..=b'9') => {
                while self.peek().is_some_and(|b| {
                    b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E')
                }) {
                    self.i += 1;
                }
                true
            }
            Some(b't') if self.b[self.i..].starts_with(b"true") => {
                self.i += 4;
                true
            }
            Some(b'f') if self.b[self.i..].starts_with(b"false") => {
                self.i += 5;
                true
            }
            Some(b'n') if self.b[self.i..].starts_with(b"null") => {
                self.i += 4;
                true
            }
            _ => false,
        }
    }

    fn skip_string(&mut self) -> bool {
        if self.peek() != Some(b'"') {
            return false;
        }
        self.i += 1;
        while self.i < self.b.len() {
            let byte = self.b[self.i];
            self.i += 1;
            match byte {
                b'"' => return true,
                b'\\' => {
                    if self.i >= self.b.len() {
                        return false;
                    }
                    self.i += 1;
                }
                _ => {}
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_primitive_top_level_ids_and_ignores_nested_or_non_primitive() {
        assert_eq!(
            extract_top_level_id(br#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":"AAA"#),
            Some(Value::Number("2".into()))
        );
        assert_eq!(
            extract_top_level_id(br#"{"jsonrpc":"2.0","id":"req-42","params":"AAA"#),
            Some(Value::String("req-42".into()))
        );
        assert_eq!(
            extract_top_level_id(br#"{"jsonrpc":"2.0","method":"tools/call","params":{"id":999},"id":"top","big":"AAA"#),
            Some(Value::String("top".into()))
        );
        assert_eq!(
            extract_top_level_id(
                br#"{"jsonrpc":"2.0","method":"tools/call","params":{"id":999,"big":"AAA"#
            ),
            None
        );
        assert_eq!(
            extract_top_level_id(br#"{"jsonrpc":"2.0","id":{"obj":1},"params":"AAA"#),
            None
        );
        assert_eq!(
            extract_top_level_id(br#"{"jsonrpc":"2.0","id":[1,2],"params":"AAA"#),
            None
        );
        assert_eq!(
            extract_top_level_id(br#"{"jsonrpc":"2.0","id":true,"params":"AAA"#),
            None
        );
        assert_eq!(extract_top_level_id(br#"{"jsonrpc":"2.0","id":123"#), None);
    }
}
