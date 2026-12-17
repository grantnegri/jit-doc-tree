//! Minimal zero-dependency JSON parser and string serializer.

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<JsonValue>),
    Obj(BTreeMap<String, JsonValue>),
}

impl JsonValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_arr(&self) -> Option<&[JsonValue]> {
        match self {
            Self::Arr(a) => Some(a.as_slice()),
            _ => None,
        }
    }

    pub fn as_obj(&self) -> Option<&BTreeMap<String, JsonValue>> {
        match self {
            Self::Obj(o) => Some(o),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        self.as_obj()?.get(key)
    }
}

pub fn parse_json(input: &str) -> Result<JsonValue, String> {
    let bytes = input.as_bytes();
    let mut pos = 0usize;
    let val = parse_value(bytes, &mut pos)?;
    skip_ws(bytes, &mut pos);
    if pos < bytes.len() {
        return Err(format!("Trailing bytes in JSON at offset {pos}"));
    }
    Ok(val)
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && bytes[*pos].is_ascii_whitespace() {
        *pos += 1;
    }
}

fn parse_value(bytes: &[u8], pos: &mut usize) -> Result<JsonValue, String> {
    skip_ws(bytes, pos);
    if *pos >= bytes.len() {
        return Err("Unexpected end of JSON".to_string());
    }
    match bytes[*pos] {
        b'n' => {
            if bytes[*pos..].starts_with(b"null") {
                *pos += 4;
                Ok(JsonValue::Null)
            } else {
                Err(format!("Invalid literal at offset {}", *pos))
            }
        }
        b't' => {
            if bytes[*pos..].starts_with(b"true") {
                *pos += 4;
                Ok(JsonValue::Bool(true))
            } else {
                Err(format!("Invalid literal at offset {}", *pos))
            }
        }
        b'f' => {
            if bytes[*pos..].starts_with(b"false") {
                *pos += 5;
                Ok(JsonValue::Bool(false))
            } else {
                Err(format!("Invalid literal at offset {}", *pos))
            }
        }
        b'"' => Ok(JsonValue::Str(parse_string(bytes, pos)?)),
        b'[' => parse_array(bytes, pos),
        b'{' => parse_object(bytes, pos),
        b'-' | b'0'..=b'9' => parse_number(bytes, pos),
        other => Err(format!("Unexpected byte 0x{other:02x} at offset {}", *pos)),
    }
}

fn parse_string(bytes: &[u8], pos: &mut usize) -> Result<String, String> {
    if bytes[*pos] != b'"' {
        return Err("Expected '\"'".to_string());
    }
    *pos += 1;
    let mut out = String::new();
    while *pos < bytes.len() {
        let b = bytes[*pos];
        if b == b'"' {
            *pos += 1;
            return Ok(out);
        }
        if b == b'\\' {
            *pos += 1;
            if *pos >= bytes.len() {
                return Err("Unterminated escape".to_string());
            }
            let esc = bytes[*pos];
            *pos += 1;
            match esc {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'b' => out.push('\u{0008}'),
                b'f' => out.push('\u{000c}'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' => {
                    if *pos + 4 > bytes.len() {
                        return Err("Truncated \\u escape".to_string());
                    }
                    let hex = std::str::from_utf8(&bytes[*pos..*pos + 4])
                        .map_err(|_| "Invalid UTF-8 in \\u escape".to_string())?;
                    let code = u32::from_str_radix(hex, 16)
                        .map_err(|_| "Invalid hex in \\u escape".to_string())?;
                    *pos += 4;
                    if let Some(ch) = char::from_u32(code) {
                        out.push(ch);
                    }
                }
                _ => return Err(format!("Unknown escape \\{}", esc as char)),
            }
            continue;
        }
        // Copy the whole run up to the next quote or backslash. Both are ASCII, so the
        // run ends on a character boundary and each byte is validated once.
        let run = bytes[*pos..]
            .iter()
            .position(|&b| b == b'"' || b == b'\\')
            .map_or(bytes.len(), |n| *pos + n);
        out.push_str(
            std::str::from_utf8(&bytes[*pos..run]).map_err(|_| "Invalid UTF-8".to_string())?,
        );
        *pos = run;
    }
    Err("Unterminated JSON string".to_string())
}

fn parse_number(bytes: &[u8], pos: &mut usize) -> Result<JsonValue, String> {
    let start = *pos;
    if bytes[*pos] == b'-' {
        *pos += 1;
    }
    while *pos < bytes.len()
        && (bytes[*pos].is_ascii_digit() || matches!(bytes[*pos], b'.' | b'e' | b'E' | b'+' | b'-'))
    {
        *pos += 1;
    }
    let slice =
        std::str::from_utf8(&bytes[start..*pos]).map_err(|_| "Invalid number".to_string())?;
    Ok(JsonValue::Num(slice.to_string()))
}

fn parse_array(bytes: &[u8], pos: &mut usize) -> Result<JsonValue, String> {
    *pos += 1;
    let mut items = Vec::new();
    skip_ws(bytes, pos);
    if *pos < bytes.len() && bytes[*pos] == b']' {
        *pos += 1;
        return Ok(JsonValue::Arr(items));
    }
    loop {
        items.push(parse_value(bytes, pos)?);
        skip_ws(bytes, pos);
        if *pos >= bytes.len() {
            return Err("Unterminated JSON array".to_string());
        }
        if bytes[*pos] == b']' {
            *pos += 1;
            return Ok(JsonValue::Arr(items));
        }
        if bytes[*pos] != b',' {
            return Err(format!("Expected ',' or ']' at offset {}", *pos));
        }
        *pos += 1;
    }
}

fn parse_object(bytes: &[u8], pos: &mut usize) -> Result<JsonValue, String> {
    *pos += 1;
    let mut map = BTreeMap::new();
    skip_ws(bytes, pos);
    if *pos < bytes.len() && bytes[*pos] == b'}' {
        *pos += 1;
        return Ok(JsonValue::Obj(map));
    }
    loop {
        skip_ws(bytes, pos);
        let key = parse_string(bytes, pos)?;
        skip_ws(bytes, pos);
        if *pos >= bytes.len() || bytes[*pos] != b':' {
            return Err(format!("Expected ':' at offset {}", *pos));
        }
        *pos += 1;
        let val = parse_value(bytes, pos)?;
        map.insert(key, val);
        skip_ws(bytes, pos);
        if *pos >= bytes.len() {
            return Err("Unterminated JSON object".to_string());
        }
        if bytes[*pos] == b'}' {
            *pos += 1;
            return Ok(JsonValue::Obj(map));
        }
        if bytes[*pos] != b',' {
            return Err(format!("Expected ',' or '}}' at offset {}", *pos));
        }
        *pos += 1;
    }
}

pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(input: &str) -> Result<String, String> {
        match parse_json(input)? {
            JsonValue::Str(s) => Ok(s),
            other => Err(format!("not a string: {other:?}")),
        }
    }

    #[test]
    fn strings_keep_multibyte_text_and_escapes() {
        assert_eq!(string(r#""héllo — 世界 🎾""#).unwrap(), "héllo — 世界 🎾");
        assert_eq!(
            string(r#""a\"b\\c\/d\n\t\u00e9é\u0041""#).unwrap(),
            "a\"b\\c/d\n\t\u{e9}\u{e9}A"
        );
        assert_eq!(string("\"raw\nnewline\"").unwrap(), "raw\nnewline");
        assert_eq!(string(r#""""#).unwrap(), "");
    }

    #[test]
    fn string_errors_name_the_same_defect() {
        assert_eq!(string(r#""世界"#).unwrap_err(), "Unterminated JSON string");
        assert_eq!(string(r#""a\"#).unwrap_err(), "Unterminated escape");
        assert_eq!(string(r#""\q""#).unwrap_err(), "Unknown escape \\q");
        assert_eq!(
            string(r#""\u12zz""#).unwrap_err(),
            "Invalid hex in \\u escape"
        );
        assert_eq!(string(r#""\u12"#).unwrap_err(), "Truncated \\u escape");
    }

    #[test]
    fn long_strings_parse_in_linear_time() {
        let body = "é".repeat(2_000_000);
        assert_eq!(string(&format!("\"{body}\"")).unwrap(), body);
    }
}
