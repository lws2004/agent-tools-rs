//! transcript 条目文本/体量工具（Python 语义对齐的纯函数）。

use crate::excerpt::{char_len, py_str};
use at_core::pyjson;
use serde_json::{Map, Value};
use std::borrow::Cow;

/// `item.get('content')` 的文本视图：
/// str → 原样；list → 拼接 dict part 的 text；dict → str(content.get('text',''))；其他 → ''。
pub fn content_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(arr) => {
            let mut out = String::new();
            for p in arr {
                if let Some(po) = p.as_object() {
                    if let Some(t) = po.get("text") {
                        out.push_str(&py_str(t));
                    }
                }
            }
            out
        }
        Value::Object(m) => m.get("text").map(py_str).unwrap_or_default(),
        _ => String::new(),
    }
}

pub fn item_text(item: &Value) -> String {
    let Some(obj) = item.as_object() else {
        return String::new();
    };
    match obj.get("content") {
        Some(content) => content_text(content),
        None => String::new(),
    }
}

/// 等价 output_payload；str 形态零拷贝借用。
pub fn output_payload_ref(item: &Value) -> Cow<'_, str> {
    let Some(obj) = item.as_object() else {
        return Cow::Borrowed("");
    };
    for key in ["output", "content"] {
        if let Some(v) = obj.get(key) {
            match v {
                Value::String(s) => return Cow::Borrowed(s.as_str()),
                Value::Array(_) | Value::Object(_) => return Cow::Owned(content_text(v)),
                _ => continue,
            }
        }
    }
    Cow::Borrowed("")
}

pub fn output_payload(item: &Value) -> String {
    output_payload_ref(item).into_owned()
}

pub fn set_output_payload(item: &mut Value, text: &str) {
    let Some(obj) = item.as_object_mut() else {
        return;
    };
    let output_is_str = matches!(obj.get("output"), Some(Value::String(_)));
    if output_is_str {
        obj.insert("output".to_string(), Value::String(text.to_string()));
    } else if matches!(obj.get("content"), Some(Value::String(_))) {
        obj.insert("content".to_string(), Value::String(text.to_string()));
    } else {
        obj.insert("output".to_string(), Value::String(text.to_string()));
    }
}

pub fn tool_output_chars(items: &[Value]) -> i64 {
    let mut total = 0i64;
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        if obj.get("type").and_then(Value::as_str) != Some("function_call_output") {
            continue;
        }
        let content = obj.get("output").or_else(|| obj.get("content"));
        match content {
            Some(Value::String(s)) => total += char_len(s),
            Some(v @ Value::Array(_)) | Some(v @ Value::Object(_)) => {
                let mut m = Map::new();
                m.insert("content".to_string(), v.clone());
                total += char_len(&item_text(&Value::Object(m)));
            }
            Some(other) => total += char_len(&py_str(other)),
            None => {}
        }
    }
    total
}

pub fn call_arguments(item: &Value) -> String {
    let Some(obj) = item.as_object() else {
        return String::new();
    };
    match obj.get("arguments") {
        Some(Value::String(s)) => s.clone(),
        Some(v @ Value::Array(_)) | Some(v @ Value::Object(_)) => pyjson::dumps(v),
        _ => String::new(),
    }
}

pub fn tool_name(item: &Value) -> String {
    let Some(obj) = item.as_object() else {
        return String::new();
    };
    for key in ["name", "tool", "tool_name"] {
        if let Some(Value::String(s)) = obj.get(key) {
            return s.clone();
        }
    }
    String::new()
}

pub fn is_user_item(item: &Value) -> bool {
    if !item.is_object() {
        return false;
    }
    if item.get("type").and_then(Value::as_str) == Some("message")
        && item.get("role").and_then(Value::as_str) == Some("user")
    {
        return true;
    }
    if item.get("role").and_then(Value::as_str) == Some("user") {
        if let Some(c) = item.get("content") {
            return c.is_array() || c.is_string() || c.is_object();
        }
    }
    false
}

pub fn is_assistant_conclusion(item: &Value) -> bool {
    if !item.is_object() {
        return false;
    }
    let role = item.get("role").and_then(Value::as_str);
    if !matches!(role, None | Some("assistant")) {
        return false;
    }
    let typ = item.get("type").and_then(Value::as_str);
    if matches!(
        typ,
        Some("function_call") | Some("function_call_output") | Some("reasoning")
    ) {
        return false;
    }
    if typ == Some("message") {
        return true;
    }
    match item.get("content") {
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        _ => false,
    }
}

pub fn strip_context_block(text: &str) -> (String, bool) {
    if !text.contains("<context>") {
        return (text.to_string(), false);
    }
    let Some(start) = text.find("<context>") else {
        return (text.to_string(), false);
    };
    let Some(rel_end) = text[start..].find("</context>") else {
        return (text.to_string(), false);
    };
    let end = start + rel_end;
    let mut replacement = String::new();
    replacement.push_str(&text[..start]);
    replacement.push_str(&text[end + "</context>".len()..]);
    (replacement.trim().to_string(), true)
}

// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(clippy::excessive_nesting)]
pub fn trim_user_context(item: &mut Value) -> bool {
    let mut changed = false;
    let text_types = ["text", "input_text", "output_text"];
    if let Some(obj) = item.as_object_mut() {
        match obj.get("content") {
            Some(Value::Array(arr)) => {
                let mut new_content: Vec<Value> = Vec::new();
                for mut part in arr.clone() {
                    if let Some(po) = part.as_object_mut() {
                        let ptype = po
                            .get("type")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        if text_types.contains(&ptype.as_str()) {
                            let orig = po
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            let (text, did) = strip_context_block(&orig);
                            if did {
                                changed = true;
                                if text.is_empty() {
                                    continue;
                                }
                                po.insert("text".to_string(), Value::String(text));
                            }
                        }
                    }
                    new_content.push(part);
                }
                if changed {
                    obj.insert("content".to_string(), Value::Array(new_content));
                }
            }
            Some(Value::String(s)) => {
                let (text, did) = strip_context_block(s);
                if did {
                    changed = true;
                    obj.insert("content".to_string(), Value::String(text));
                }
            }
            _ => {}
        }
        for key in ["text", "summary"] {
            if let Some(Value::String(s)) = obj.get(key) {
                let (text, did) = strip_context_block(s);
                if did {
                    changed = true;
                    obj.insert(key.to_string(), Value::String(text));
                }
            }
        }
    }
    changed
}

/// `item.get('call_id') or item.get('id')` 导出。
pub fn call_id(item: &Value) -> Option<String> {
    item_call_id(item)
}

/// 取条目的 call_id（对齐 Python `item.get('call_id') or item.get('id')`）。
pub fn item_call_id(item: &Value) -> Option<String> {
    let obj = item.as_object()?;
    for key in ["call_id", "id"] {
        match obj.get(key) {
            Some(Value::String(s)) if !s.is_empty() => return Some(s.clone()),
            Some(Value::Number(n)) => return Some(n.to_string()),
            _ => {}
        }
    }
    None
}
