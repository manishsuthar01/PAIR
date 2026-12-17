use serde_json::Value;

use crate::core::contracts::PairError;

/// Strips `//` line comments, `/* ... */` block comments, and trailing commas
/// outside string literals so standard `serde_json` can parse JSONC documents.
pub fn strip_jsonc(input: &str) -> Result<String, PairError> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        match bytes[i] {
            b'"' => {
                let start = i;
                i += 1;
                let mut closed = false;
                while i < len {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        i += 1;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    return Err(PairError::Jsonc("unterminated string literal".into()));
                }
                out.push_str(&input[start..i]);
            }
            b'/' if i + 1 < len && bytes[i + 1] == b'/' => {
                i += 2;
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < len && bytes[i + 1] == b'*' => {
                i += 2;
                let mut closed = false;
                while i + 1 < len {
                    if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        i += 2;
                        closed = true;
                        break;
                    }
                    if bytes[i] == b'\n' {
                        out.push('\n');
                    }
                    i += 1;
                }
                if !closed {
                    return Err(PairError::Jsonc("unterminated block comment".into()));
                }
            }
            _ => {
                let ch = input[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }

    Ok(remove_trailing_commas(&out))
}

fn remove_trailing_commas(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        if bytes[i] == b'"' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str(&input[start..i]);
            continue;
        }

        if bytes[i] == b',' {
            let mut j = i + 1;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < len && (bytes[j] == b'}' || bytes[j] == b']') {
                i += 1;
                continue;
            }
        }

        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

/// Parses a JSONC string and ensures the root is a JSON object.
pub fn parse_jsonc_object(input: &str) -> Result<Value, PairError> {
    let stripped = strip_jsonc(input)?;
    let value: Value = serde_json::from_str(&stripped)
        .map_err(|e| PairError::Jsonc(format!("invalid JSONC syntax: {e}")))?;
    if !value.is_object() {
        return Err(PairError::Jsonc("root JSONC value must be an object".into()));
    }
    Ok(value)
}

#[derive(Debug, Clone)]
struct TopLevelEntry {
    key: String,
    entry_start: usize,
    value_start: usize,
    value_end: usize,
}

struct ObjectScan {
    open_brace: usize,
    close_brace: usize,
    entries: Vec<TopLevelEntry>,
}

fn skip_ws_and_comments(bytes: &[u8], mut i: usize) -> Result<usize, PairError> {
    let len = bytes.len();
    while i < len {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < len {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err(PairError::Jsonc("unterminated block comment".into()));
            }
            continue;
        }
        break;
    }
    Ok(i)
}

fn scan_string_end(bytes: &[u8], start: usize) -> Result<usize, PairError> {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            return Ok(i + 1);
        }
        i += 1;
    }
    Err(PairError::Jsonc("unterminated string literal".into()))
}

fn scan_value_end(bytes: &[u8], start: usize) -> Result<usize, PairError> {
    let len = bytes.len();
    if start >= len {
        return Err(PairError::Jsonc("unexpected EOF while reading value".into()));
    }
    match bytes[start] {
        b'"' => scan_string_end(bytes, start),
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut i = start;
            while i < len {
                match bytes[i] {
                    b'"' => {
                        i = scan_string_end(bytes, i)?;
                        continue;
                    }
                    b'/' if i + 1 < len && (bytes[i + 1] == b'/' || bytes[i + 1] == b'*') => {
                        i = skip_ws_and_comments(bytes, i)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Ok(i + 1);
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            Err(PairError::Jsonc("unterminated compound value".into()))
        }
        _ => {
            let mut i = start;
            while i < len {
                match bytes[i] {
                    b',' | b'}' | b']' => break,
                    b'/' if i + 1 < len && (bytes[i + 1] == b'/' || bytes[i + 1] == b'*') => break,
                    b if b.is_ascii_whitespace() => break,
                    _ => i += 1,
                }
            }
            Ok(i)
        }
    }
}

fn scan_top_level_object(input: &str) -> Result<ObjectScan, PairError> {
    // Validate first so malformed syntax fails loudly before scanning spans.
    let _ = parse_jsonc_object(input)?;

    let bytes = input.as_bytes();
    let open_brace = skip_ws_and_comments(bytes, 0)?;
    if open_brace >= bytes.len() || bytes[open_brace] != b'{' {
        return Err(PairError::Jsonc("expected '{' at root".into()));
    }

    let mut entries = Vec::new();
    let mut i = skip_ws_and_comments(bytes, open_brace + 1)?;

    while i < bytes.len() {
        if bytes[i] == b'}' {
            return Ok(ObjectScan {
                open_brace,
                close_brace: i,
                entries,
            });
        }
        if bytes[i] != b'"' {
            return Err(PairError::Jsonc("expected string key in object".into()));
        }

        let key_start = i;
        let key_end = scan_string_end(bytes, key_start)?;
        let key: String = serde_json::from_str(&input[key_start..key_end])
            .map_err(|e| PairError::Jsonc(format!("invalid key string: {e}")))?;

        let colon = skip_ws_and_comments(bytes, key_end)?;
        if colon >= bytes.len() || bytes[colon] != b':' {
            return Err(PairError::Jsonc("expected ':' after object key".into()));
        }

        let value_start = skip_ws_and_comments(bytes, colon + 1)?;
        let value_end = scan_value_end(bytes, value_start)?;

        entries.push(TopLevelEntry {
            key,
            entry_start: key_start,
            value_start,
            value_end,
        });

        let after_val = skip_ws_and_comments(bytes, value_end)?;
        if after_val < bytes.len() && bytes[after_val] == b',' {
            i = skip_ws_and_comments(bytes, after_val + 1)?;
        } else {
            i = after_val;
        }
    }

    Err(PairError::Jsonc("unterminated root object".into()))
}

fn detect_newline(input: &str) -> &'static str {
    if input.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn detect_indent(input: &str, scan: &ObjectScan) -> String {
    if let Some(first) = scan.entries.first() {
        let line_start = input[..first.entry_start]
            .rfind('\n')
            .map(|p| p + 1)
            .unwrap_or(0);
        let prefix = &input[line_start..first.entry_start];
        if !prefix.is_empty() && prefix.chars().all(|c| c == ' ' || c == '\t') {
            return prefix.to_string();
        }
    }
    "  ".to_string()
}

/// Sets or removes a top-level string field in a JSONC object without disturbing
/// comments, formatting, line endings, or unrelated keys.
pub fn patch_top_level_string_field(
    input: &str,
    key: &str,
    value: Option<&str>,
) -> Result<String, PairError> {
    let scan = scan_top_level_object(input)?;
    let nl = detect_newline(input);
    let indent = detect_indent(input, &scan);

    if let Some(idx) = scan.entries.iter().position(|e| e.key == key) {
        let entry = &scan.entries[idx];
        match value {
            Some(new_val) => {
                let encoded = serde_json::to_string(new_val)?;
                let mut out = String::with_capacity(input.len() + encoded.len());
                out.push_str(&input[..entry.value_start]);
                out.push_str(&encoded);
                out.push_str(&input[entry.value_end..]);
                let _ = parse_jsonc_object(&out)?;
                return Ok(out);
            }
            None => {
                return remove_entry_preserving_formatting(input, &scan, idx);
            }
        }
    }

    // Key does not exist yet.
    let Some(new_val) = value else {
        return Ok(input.to_string());
    };

    let encoded_key = serde_json::to_string(key)?;
    let encoded_val = serde_json::to_string(new_val)?;

    let mut out = String::with_capacity(input.len() + encoded_key.len() + encoded_val.len() + 16);
    if let Some(last) = scan.entries.last() {
        // Insert right after the last entry (and its comma if already present).
        let after_val = skip_ws_and_comments(input.as_bytes(), last.value_end)?;
        let has_trailing_comma = after_val < input.len() && input.as_bytes()[after_val] == b',';
        if has_trailing_comma {
            out.push_str(&input[..after_val + 1]);
            out.push_str(nl);
            out.push_str(&indent);
            out.push_str(&encoded_key);
            out.push_str(": ");
            out.push_str(&encoded_val);
            out.push(',');
            out.push_str(&input[after_val + 1..]);
        } else {
            out.push_str(&input[..last.value_end]);
            out.push(',');
            out.push_str(nl);
            out.push_str(&indent);
            out.push_str(&encoded_key);
            out.push_str(": ");
            out.push_str(&encoded_val);
            out.push_str(&input[last.value_end..]);
        }
    } else {
        // Empty object `{}` (possibly with comments inside).
        let before_close = &input[..scan.close_brace];
        let needs_leading_nl = !before_close.ends_with('\n');
        out.push_str(before_close);
        if needs_leading_nl {
            out.push_str(nl);
        }
        out.push_str(&indent);
        out.push_str(&encoded_key);
        out.push_str(": ");
        out.push_str(&encoded_val);
        out.push_str(nl);
        out.push_str(&input[scan.close_brace..]);
    }

    let _ = parse_jsonc_object(&out)?;
    Ok(out)
}

fn remove_entry_preserving_formatting(
    input: &str,
    scan: &ObjectScan,
    idx: usize,
) -> Result<String, PairError> {
    let bytes = input.as_bytes();
    let entry = &scan.entries[idx];

    // Extend start back to beginning of its line if only whitespace precedes the key.
    let line_start = input[..entry.entry_start]
        .rfind('\n')
        .map(|p| p + 1)
        .unwrap_or(0);
    let can_remove_leading_ws = input[line_start..entry.entry_start]
        .chars()
        .all(|c| c == ' ' || c == '\t');
    let mut del_start = if can_remove_leading_ws && line_start > scan.open_brace {
        line_start
    } else {
        entry.entry_start
    };

    // Check if there is a comma right after value_end.
    let after_val = skip_ws_and_comments(bytes, entry.value_end)?;
    let has_comma_after = after_val < bytes.len() && bytes[after_val] == b',';

    let mut del_end = if has_comma_after {
        after_val + 1
    } else {
        entry.value_end
    };

    // If removing the last entry that had no trailing comma, also strip the preceding entry's comma.
    if !has_comma_after && idx > 0 {
        let prev = &scan.entries[idx - 1];
        let after_prev = skip_ws_and_comments(bytes, prev.value_end)?;
        if after_prev < bytes.len() && bytes[after_prev] == b',' {
            // Remove the comma after prev AND the entry itself.
            let mut out = String::with_capacity(input.len());
            out.push_str(&input[..after_prev]);
            // Skip from after_prev + 1 up to del_start, then skip del_start..del_end.
            if del_start > after_prev + 1 {
                out.push_str(&input[after_prev + 1..del_start]);
            }
            if del_end < input.len() {
                if bytes[del_end] == b'\r' && del_end + 1 < bytes.len() && bytes[del_end + 1] == b'\n' {
                    del_end += 2;
                } else if bytes[del_end] == b'\n' {
                    del_end += 1;
                }
            }
            out.push_str(&input[del_end..]);
            let _ = parse_jsonc_object(&out)?;
            return Ok(out);
        }
    }

    // Consume trailing spaces/newline on the removed line if it ends the line.
    if del_end < input.len() {
        let mut cursor = del_end;
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
            cursor += 1;
        }
        if cursor < bytes.len() && bytes[cursor] == b'\r' && cursor + 1 < bytes.len() && bytes[cursor + 1] == b'\n' {
            del_end = cursor + 2;
        } else if cursor < bytes.len() && bytes[cursor] == b'\n' {
            del_end = cursor + 1;
        }
    } else if del_start > scan.open_brace + 1 && bytes[del_start - 1] == b'\n' {
        del_start -= 1;
    }

    let mut out = String::with_capacity(input.len());
    out.push_str(&input[..del_start]);
    out.push_str(&input[del_end..]);
    let _ = parse_jsonc_object(&out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_comments_and_crlf_on_update_and_remove() {
        let src = "{\r\n  // User theme\r\n  \"theme\": \"dark\",\r\n  /* Current model */\r\n  \"model\": \"anthropic/claude-sonnet\",\r\n  \"autoupdate\": true\r\n}\r\n";
        let updated = patch_top_level_string_field(src, "model", Some("ollama/qwen2.5-coder:7b"))
            .expect("update should succeed");

        assert!(updated.contains("// User theme"));
        assert!(updated.contains("/* Current model */"));
        assert!(updated.contains("\"model\": \"ollama/qwen2.5-coder:7b\""));
        assert!(updated.contains("\r\n"));

        let parsed = parse_jsonc_object(&updated).unwrap();
        assert_eq!(parsed["model"], "ollama/qwen2.5-coder:7b");
        assert_eq!(parsed["theme"], "dark");
        assert_eq!(parsed["autoupdate"], true);

        let removed = patch_top_level_string_field(&updated, "model", None).unwrap();
        let parsed_removed = parse_jsonc_object(&removed).unwrap();
        assert!(parsed_removed.get("model").is_none());
        assert_eq!(parsed_removed["theme"], "dark");
        assert_eq!(parsed_removed["autoupdate"], true);
        assert!(removed.contains("// User theme"));
    }

    #[test]
    fn inserts_into_empty_and_nonempty_objects() {
        let empty = "{\n  // empty config\n}\n";
        let inserted = patch_top_level_string_field(empty, "model", Some("ollama/llama3.1:8b"))
            .expect("insert into empty object");
        assert!(inserted.contains("// empty config"));
        assert_eq!(parse_jsonc_object(&inserted).unwrap()["model"], "ollama/llama3.1:8b");

        let nonempty = "{\n  \"theme\": \"light\"\n}\n";
        let inserted2 = patch_top_level_string_field(nonempty, "model", Some("ollama/llama3.1:8b"))
            .expect("insert into non-empty object");
        let parsed = parse_jsonc_object(&inserted2).unwrap();
        assert_eq!(parsed["theme"], "light");
        assert_eq!(parsed["model"], "ollama/llama3.1:8b");
    }

    #[test]
    fn rejects_malformed_jsonc() {
        let bad = "{ \"model\": \"unclosed }";
        assert!(parse_jsonc_object(bad).is_err());
        assert!(patch_top_level_string_field(bad, "model", Some("x")).is_err());
    }
}
