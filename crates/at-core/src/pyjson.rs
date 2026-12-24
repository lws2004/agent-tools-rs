//! Python `json.dumps(..., ensure_ascii=False)` 风格的序列化（默认分隔符与 indent 行为）。
//!
//! 用于与原 Python 实现逐字对拍输出（dict 保持插入顺序，非 ASCII 不转义）。

use serde_json::Value;

fn escape_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn scalar(v: &Value) -> String {
    match v {
        Value::Null => "null".to_string(),
        Value::Bool(b) => {
            if *b {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else {
                n.to_string()
            }
        }
        Value::String(s) => escape_str(s),
        _ => String::new(),
    }
}

/// 等价 `json.dumps(v, ensure_ascii=False)`（默认分隔符 `, ` 与 `: `）。
pub fn dumps(v: &Value) -> String {
    match v {
        Value::Array(arr) => {
            let parts: Vec<String> = arr.iter().map(dumps).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, val)| format!("{}: {}", escape_str(k), dumps(val)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        other => scalar(other),
    }
}

/// 等价 `json.dumps(v, ensure_ascii=False, indent=1)`。
pub fn dumps_indent1(v: &Value) -> String {
    pretty(v, 0)
}

fn pretty(v: &Value, level: usize) -> String {
    match v {
        Value::Array(arr) => {
            if arr.is_empty() {
                return "[]".to_string();
            }
            let pad = " ".repeat(level + 1);
            let close_pad = " ".repeat(level);
            let parts: Vec<String> = arr
                .iter()
                .map(|item| format!("{}{}", pad, pretty(item, level + 1)))
                .collect();
            format!("[\n{}\n{}]", parts.join(",\n"), close_pad)
        }
        Value::Object(map) => {
            if map.is_empty() {
                return "{}".to_string();
            }
            let pad = " ".repeat(level + 1);
            let close_pad = " ".repeat(level);
            let parts: Vec<String> = map
                .iter()
                .map(|(k, val)| format!("{}{}: {}", pad, escape_str(k), pretty(val, level + 1)))
                .collect();
            format!("{{\n{}\n{}}}", parts.join(",\n"), close_pad)
        }
        other => scalar(other),
    }
}
