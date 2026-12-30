//! 内容形态判定与摘录（等价 govern.py 的 shape_sketch / looks_like_document /
//! excerpt_content / excerpt_with_pointer / sidecar 等纯函数）。

use at_core::pyjson;
use serde_json::{Map, Value};

use ctx_govern_core::notice::FoldMode;

pub const TRIGGER_MARKER: &str = "[freehand-context-compact-trigger]";
pub const SIDECAR_MARKER: &str = ctx_govern_core::notice::FOLD_MARKER;
pub const ARGS_MARKER: &str = "[调用参数已截断：";
pub const ARCHIVE_MARKER: &str = "## 历史摘要（tier-2）";
pub const DOC_EXCERPT_MAX_CHARS: usize = ctx_govern_core::sketch::DOC_EXCERPT_MAX_CHARS;
pub const KEEP_RATIO_OF_THRESHOLD: f64 = 0.075;
pub const KEEP_MIN_TOKENS: i64 = 114;
pub const MIN_FOLD_SAVING_RATIO: f64 = 0.5;
pub const CHARS_PER_TOKEN: f64 = ctx_govern_core::config::CHARS_PER_TOKEN;
pub const DOC_EXEMPT_MAX_TOKENS: i64 = 6857;
pub const IMAGE_PART_PLACEHOLDER_CHARS: usize = 1200;

pub fn chars_to_tokens(chars: i64) -> i64 {
    ctx_govern_core::threshold::chars_to_tokens(chars)
}

pub fn tokens_to_chars(tokens: i64) -> i64 {
    ctx_govern_core::threshold::tokens_to_chars(tokens)
}

pub fn char_len(s: &str) -> i64 {
    if s.is_ascii() {
        s.len() as i64
    } else {
        s.chars().count() as i64
    }
}

pub fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Number(n) => n.to_string(),
        other => pyjson::dumps(other),
    }
}

/// 取条目的 call_id（对齐 Python `item.get('call_id') or item.get('id')`）。
pub fn keep_small_chars(keep_small_tokens: i64) -> i64 {
    tokens_to_chars(keep_small_tokens)
}

pub fn doc_exempt_max_tokens(value: i64) -> i64 {
    value.max(0)
}

pub fn is_doc_exempt_output(text: &str, max_tokens: i64) -> bool {
    ctx_govern_core::excerpt::is_doc_exempt(text, chars_to_tokens(char_len(text)), max_tokens)
}

pub fn log_like_output(text: &str) -> bool {
    ctx_govern_core::sketch::log_like_output(text)
}

pub fn looks_like_document(text: &str) -> bool {
    ctx_govern_core::sketch::looks_like_document(text)
}

pub use ctx_govern_core::sketch::ContentKind;

pub fn content_kind(text: &str) -> ContentKind {
    ctx_govern_core::sketch::content_kind(text)
}

/// 与 content_kind 同逻辑，但复用调用方已算过的文档形态判定（text 超过 24000 字符时传 false）。
pub fn content_kind_with_doc(text: &str, looks_doc: bool) -> ContentKind {
    ctx_govern_core::sketch::content_kind_with_doc(text, looks_doc)
}

/// Python str.splitlines 的等价实现（\n / \r\n / \r），零分配切片版本。
pub fn py_splitlines_refs(text: &str) -> Vec<&str> {
    ctx_govern_core::excerpt::splitlines(text)
}

pub fn py_splitlines(text: &str) -> Vec<String> {
    ctx_govern_core::excerpt::splitlines(text)
        .into_iter()
        .map(|s| s.to_string())
        .collect()
}

/// 按形态裁剪正文，返回 (head, tail)。算法在内核 `excerpt`。
pub fn excerpt_content(text: &str, kind: ContentKind, keep: i64) -> (String, Option<String>) {
    ctx_govern_core::excerpt::excerpt_content(text, kind, keep)
}

pub fn shape_sketch(text: &str) -> String {
    ctx_govern_core::sketch::shape_sketch(text)
}

pub fn excerpt_with_pointer(text: &str, head_chars: i64, pointer: &str) -> String {
    let kind = content_kind(text);
    excerpt_with_pointer_kind(text, head_chars, pointer, kind)
}

/// 与 excerpt_with_pointer 同逻辑，复用调用方已算好的内容形态。
///
/// 裁剪与通知文案都在内核 `fold_notice_and_body`：宿主只给「怎么取回」的写法
/// （这里是侧车文件路径），裁剪形态与省够不够由内核定。
pub fn excerpt_with_pointer_kind(
    text: &str,
    head_chars: i64,
    pointer: &str,
    kind: ContentKind,
) -> String {
    let head_chars = head_chars.max(0);
    let retrieve = format!("读 {pointer} 取回原文");
    if head_chars <= 0 {
        return ctx_govern_core::notice::FoldNotice {
            tokens: chars_to_tokens(char_len(text)),
            chars: char_len(text),
            mode: Some(match kind {
                ContentKind::Document => FoldMode::Skeleton,
                ContentKind::Code => FoldMode::Head,
                ContentKind::Log => FoldMode::HeadTail,
            }),
            retrieve,
            duplicate: false,
            sketch: None,
        }
        .render(text);
    }
    let outcome = ctx_govern_core::excerpt::fold_notice_and_body(
        text,
        chars_to_tokens(char_len(text)),
        kind,
        head_chars,
        retrieve,
        MIN_FOLD_SAVING_RATIO,
    );
    if outcome.worth_folding {
        outcome.text
    } else {
        text.to_string()
    }
}

pub fn item_context_chars(item: &Value) -> i64 {
    let Some(obj) = item.as_object() else {
        return 0;
    };
    if obj.get("type").and_then(Value::as_str) == Some("message") {
        if let Some(Value::Array(parts)) = obj.get("content") {
            if let Some(clone) = content_with_image_placeholders(obj, parts) {
                return pyjson::char_len(&Value::Object(clone));
            }
        }
    }
    pyjson::char_len(item)
}

/// 把图片 part 替换为占位符后的 item 副本；无图片时返回 None。
fn content_with_image_placeholders(
    obj: &Map<String, Value>,
    parts: &[Value],
) -> Option<Map<String, Value>> {
    let mut changed = false;
    let mut new_parts: Vec<Value> = Vec::with_capacity(parts.len());
    for part in parts {
        let is_img = part
            .as_object()
            .and_then(|po| po.get("type"))
            .and_then(Value::as_str)
            .map(ctx_govern_core::content::is_image_part_type)
            .unwrap_or(false);
        if !is_img {
            new_parts.push(part.clone());
            continue;
        }
        let mut m = Map::new();
        if let Some(t) = part.as_object().and_then(|po| po.get("type")) {
            m.insert("type".to_string(), t.clone());
        }
        m.insert(
            "image".to_string(),
            Value::String("x".repeat(IMAGE_PART_PLACEHOLDER_CHARS)),
        );
        new_parts.push(Value::Object(m));
        changed = true;
    }
    if !changed {
        return None;
    }
    let mut clone = obj.clone();
    clone.insert("content".to_string(), Value::Array(new_parts));
    Some(clone)
}

/// 写入 sidecar 文件，返回相对指针 `tool_sidecars/<filename>`。
pub fn write_tool_sidecar(
    transcript_path: &std::path::Path,
    index: usize,
    call_id: &str,
    text: &str,
) -> String {
    let sidecar_dir = transcript_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("tool_sidecars");
    let _ = std::fs::create_dir_all(&sidecar_dir);
    let id = if call_id.is_empty() {
        index.to_string()
    } else {
        call_id.to_string()
    };
    let safe_id: String = id
        .chars()
        .map(|ch| {
            if ch.is_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .take(80)
        .collect();
    let stem = transcript_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("transcript");
    let filename = format!("{stem}.{index:05}.{safe_id}.txt");
    let target = sidecar_dir.join(&filename);
    let _ = std::fs::write(&target, text);
    format!("tool_sidecars/{filename}")
}
