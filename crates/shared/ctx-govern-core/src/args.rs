//! 调用参数压缩：把超长 arguments 里的长字符串叶子截成「头部 + 标记」，保持 JSON 合法。
//!
//! 两侧同一套规则：只截字符串叶子、按深度递归、压后不变短就不折；差别只是
//! 回取写法（freehand 给侧车路径、dsh 给 `snap_retrieve("handle")`）。

use crate::excerpt::char_len;
use serde_json::Value;

/// 参数已被截断的标记（宿主据它判「已折叠」，避免重复折叠）。
pub const ARGS_MARKER: &str = "[调用参数已截断：";
/// 递归深度上限，避免深层结构上无谓遍历。
const MAX_DEPTH: usize = 8;
/// 参数压缩时每个长字符串叶子保留的头部字符数（两侧默认都是 300）。
pub const DEFAULT_HEAD_CHARS: i64 = 300;
/// 参数压缩的最小体量门槛（字符）：不超过它不压（dsh 默认 800）。
pub const DEFAULT_KEEP_SMALL_CHARS: i64 = 800;

/// 文本里是否已有参数截断标记。
pub fn has_args_marker(raw: &str) -> bool {
    raw.contains(ARGS_MARKER)
}

fn head_of(s: &str, head_chars: usize) -> String {
    s.chars().take(head_chars).collect()
}

fn shrink_value(value: &Value, head_chars: usize, retrieve: &str, depth: usize) -> Value {
    if depth > MAX_DEPTH {
        return value.clone();
    }
    match value {
        Value::String(s) => {
            if char_len(s) <= head_chars as i64 {
                return value.clone();
            }
            Value::String(format!(
                "{head}…{ARGS_MARKER}原 {n} chars，完整参数见 {retrieve}]",
                head = head_of(s, head_chars),
                n = char_len(s)
            ))
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| shrink_value(v, head_chars, retrieve, depth + 1))
                .collect(),
        ),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                out.insert(k.clone(), shrink_value(v, head_chars, retrieve, depth + 1));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// 压缩调用参数。`retrieve` 是宿主侧回取写法（已格式化好的整句）。
///
/// 返回 `None` 表示不值得压缩：未超过小输出门槛、已含标记、非 JSON 对象（由宿主决定是否
/// 整段截头），或压后没变短。
pub fn shrink_arguments(
    raw: &str,
    head_chars: i64,
    keep_small_chars: i64,
    retrieve: &str,
) -> Option<String> {
    let head_chars = head_chars.max(0) as usize;
    if keep_small_chars > 0 && char_len(raw) <= keep_small_chars {
        return None;
    }
    if has_args_marker(raw) {
        return None;
    }
    let Ok(parsed) = serde_json::from_str::<Value>(raw) else {
        return None;
    };
    // 顶层只处理对象/数组：标量 JSON（字符串、数字）没有可截的叶子，交回宿主决定是否整段截头。
    if !matches!(parsed, Value::Object(_) | Value::Array(_)) {
        return None;
    }
    let shrunk = shrink_value(&parsed, head_chars, retrieve, 0);
    let new_raw = serde_json::to_string(&shrunk).ok()?;
    if char_len(&new_raw) >= char_len(raw) {
        return None;
    }
    Some(new_raw)
}

/// 非 JSON 参数（或解析失败）时的整段截头：`头 + 标记`。
pub fn truncate_arguments_head(raw: &str, head_chars: i64, retrieve: &str) -> Option<String> {
    let head_chars = head_chars.max(0) as usize;
    if has_args_marker(raw) {
        return None;
    }
    let head = head_of(raw, head_chars);
    let text = format!(
        "{head}…{ARGS_MARKER}原 {} chars，完整参数见 {retrieve}]",
        char_len(raw)
    );
    if char_len(&text) >= char_len(raw) {
        return None;
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_string_leaf_is_shrunk_with_marker() {
        let raw = serde_json::json!({ "content": "x".repeat(2000) }).to_string();
        let out = shrink_arguments(&raw, 300, 800, "snap_retrieve(\"abc\")").unwrap();
        assert!(out.contains(ARGS_MARKER), "{out}");
        assert!(out.contains("原 2000 chars"), "{out}");
        assert!(out.contains("snap_retrieve"), "{out}");
        assert!(out.len() < raw.len());
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert!(parsed.get("content").is_some());
    }

    #[test]
    fn nested_leaves_are_shrunk_too() {
        let raw = serde_json::json!({ "a": { "b": ["y".repeat(1200)] } }).to_string();
        let out = shrink_arguments(&raw, 300, 800, "ptr").unwrap();
        assert!(out.contains(ARGS_MARKER), "{out}");
    }

    #[test]
    fn short_arguments_are_left_alone() {
        let raw = serde_json::json!({ "a": "short" }).to_string();
        assert!(shrink_arguments(&raw, 300, 800, "ptr").is_none());
    }

    #[test]
    fn already_marked_is_idempotent() {
        let raw = serde_json::json!({ "a": format!("x{}tail", ARGS_MARKER) }).to_string();
        assert!(shrink_arguments(&raw, 300, 10, "ptr").is_none());
    }

    #[test]
    fn non_json_falls_back_to_head_truncation() {
        let raw = "plain-text-arguments ".repeat(200);
        assert!(shrink_arguments(&raw, 300, 800, "ptr").is_none());
        let out = truncate_arguments_head(&raw, 300, "ptr").unwrap();
        assert!(out.contains(ARGS_MARKER), "{out}");
        assert!(out.len() < raw.len());
    }
}
