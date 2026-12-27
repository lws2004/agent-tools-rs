//! 内容形态判定与摘录（等价 govern.py 的 shape_sketch / looks_like_document /
//! excerpt_content / excerpt_with_pointer / sidecar 等纯函数）。

use aho_corasick::AhoCorasick;
use at_core::pyjson;
use regex::Regex;
use serde_json::{Map, Value};
use std::sync::LazyLock;

/// 编译静态正则（模式为编译期常量，失败即 panic，与 Python 模块加载时一致）。
fn rx(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap_or_else(|e| panic!("invalid regex {pattern:?}: {e}"))
}

pub const TRIGGER_MARKER: &str = "[freehand-context-compact-trigger]";
pub const SIDECAR_MARKER: &str = "[完整工具输出已保存：";
pub const ARGS_MARKER: &str = "[调用参数已截断：";
pub const ARCHIVE_MARKER: &str = "## 历史摘要（tier-2）";
pub const DOC_EXCERPT_MAX_CHARS: usize = 24000;
pub const KEEP_RATIO_OF_THRESHOLD: f64 = 0.075;
pub const KEEP_MIN_TOKENS: i64 = 114;
pub const MIN_FOLD_SAVING_RATIO: f64 = 0.5;
pub const CHARS_PER_TOKEN: f64 = 3.5;
pub const DOC_EXEMPT_MAX_TOKENS: i64 = 6857;
pub const IMAGE_PART_PLACEHOLDER_CHARS: usize = 1200;

pub fn chars_to_tokens(chars: i64) -> i64 {
    let v = (chars as f64 / CHARS_PER_TOKEN) as i64;
    if v < 0 {
        0
    } else {
        v
    }
}

pub fn tokens_to_chars(tokens: i64) -> i64 {
    ((tokens as f64) * CHARS_PER_TOKEN).round_ties_even() as i64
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
    max_tokens > 0 && chars_to_tokens(char_len(text)) <= max_tokens && looks_like_document(text)
}

static RE_LOG_ZERO: LazyLock<Regex> =
    LazyLock::new(|| rx(r"(?i)^\s*(FAIL|ERROR|FATAL|WARN)[:\s]+0\b"));
static RE_LOG_ANY: LazyLock<Regex> = LazyLock::new(|| {
    rx(
        r"(?i)^\s*(?:PASS|FAIL|passed|failed)\b|^\[?(?:ERROR|FATAL|Exception|Traceback)\b|\b(?:error|exception|fatal):\s*\S",
    )
});
static RE_FRONT: LazyLock<Regex> = LazyLock::new(|| rx(r"^---\s*\n[A-Za-z_][\w-]*:"));
static RE_CODE_HEAD: LazyLock<Regex> = LazyLock::new(|| rx(r"^(#!/|import\s|from\s)"));

static LOG_KEYWORDS: LazyLock<AhoCorasick> = LazyLock::new(|| {
    AhoCorasick::builder()
        .ascii_case_insensitive(true)
        .build([
            "pass",
            "fail",
            "error",
            "fatal",
            "warn",
            "exception",
            "traceback",
        ])
        .unwrap_or_else(|e| panic!("invalid log keyword patterns: {e}"))
});

fn has_log_keyword(text: &str) -> bool {
    LOG_KEYWORDS.is_match(text)
}

/// Python `re.IGNORECASE` 下少数非 ASCII 字符会折叠成 ASCII 关键词字母，保守回退全量扫描。
static RE_CASEFOLD_RISKY: LazyLock<Regex> =
    LazyLock::new(|| rx("[\u{0130}\u{0131}\u{017f}\u{212a}]"));

fn has_casefold_risky(text: &str) -> bool {
    RE_CASEFOLD_RISKY.is_match(text)
}

fn line_has_log_keyword(line: &str) -> bool {
    LOG_KEYWORDS.is_match(line) || (!line.is_ascii() && has_casefold_risky(line))
}

pub fn log_like_output(text: &str) -> bool {
    if text.is_ascii() {
        if !has_log_keyword(text) {
            return false;
        }
    } else if !has_log_keyword(text) && !has_casefold_risky(text) {
        return false;
    }
    let check = |line: &str| -> bool {
        if !line_has_log_keyword(line) {
            return false;
        }
        if RE_LOG_ZERO.is_match(line) {
            return false;
        }
        RE_LOG_ANY.is_match(line)
    };
    if text.contains('\r') {
        py_splitlines_refs(text).into_iter().any(check)
    } else {
        text.lines().any(check)
    }
}

fn slice_chars(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

pub fn looks_like_document(text: &str) -> bool {
    let head = slice_chars(text, 4000);
    if log_like_output(text) {
        return false;
    }
    let lstripped = text.trim_start();
    if RE_FRONT.is_match(lstripped) {
        return true;
    }
    if let Some(first_nl) = text.find('\n') {
        if first_nl > 0 && char_len(&text[..first_nl]) < 80 {
            let rest = &text[first_nl + 1..];
            if RE_FRONT.is_match(rest) {
                return true;
            }
        }
    }
    let head80 = slice_chars(lstripped, 80);
    if RE_CODE_HEAD.is_match(head80) {
        return false;
    }
    let sample_lines: Vec<&str> = py_splitlines_refs(head)
        .into_iter()
        .filter(|l| !l.trim().is_empty())
        .take(60)
        .collect();
    if sample_lines.is_empty() {
        return false;
    }
    let headings = sample_lines
        .iter()
        .filter(|l| RE_DOC_HEADING.is_match(l))
        .count();
    headings >= 2 && (headings as f64) >= (sample_lines.len() as f64) * 0.15
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ContentKind {
    Document,
    Code,
    Log,
}

static RE_CONTENT_CODE: LazyLock<Regex> = LazyLock::new(|| {
    rx(
        r"(?m)^\s*(?:import\s+\w|from\s+\w+\s+import\s|#include\s*<|def\s+\w+\s*\(|function\s+\w+\s*\(|class\s+\w+\b|const\s+\w+\s*=|#\[derive\()",
    )
});
pub fn content_kind(text: &str) -> ContentKind {
    let looks_doc = char_len(text) <= DOC_EXCERPT_MAX_CHARS as i64 && looks_like_document(text);
    content_kind_with_doc(text, looks_doc)
}

/// 与 content_kind 同逻辑，但复用调用方已算过的文档形态判定（text 超过 24000 字符时传 false）。
pub fn content_kind_with_doc(text: &str, looks_doc: bool) -> ContentKind {
    if char_len(text) <= DOC_EXCERPT_MAX_CHARS as i64 && looks_doc {
        return ContentKind::Document;
    }
    if CODE_KEYWORDS.is_match(text) && RE_CONTENT_CODE.is_match(text) {
        return ContentKind::Code;
    }
    ContentKind::Log
}

/// Python str.splitlines 的等价实现（\n / \r\n / \r），零分配切片版本。
pub fn py_splitlines_refs(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                out.push(&text[start..i]);
                i += 1;
                start = i;
            }
            b'\r' => {
                out.push(&text[start..i]);
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    i += 2;
                } else {
                    i += 1;
                }
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < bytes.len() {
        out.push(&text[start..]);
    }
    out
}

pub fn py_splitlines(text: &str) -> Vec<String> {
    py_splitlines_refs(text)
        .into_iter()
        .map(|s| s.to_string())
        .collect()
}

static RE_DOC_HEADING: LazyLock<Regex> = LazyLock::new(|| rx(r"^#{1,6}\s+\S"));
static RE_CODE_LINE: LazyLock<Regex> = LazyLock::new(|| {
    rx(r"^\s*(?:import\s|from\s|def\s|class\s|function\s|const\s|#\[|#include\s)")
});

fn take_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn take_chars_end(s: &str, n: usize) -> String {
    let total = s.chars().count();
    s.chars().skip(total.saturating_sub(n)).collect()
}

/// 返回 (head, tail)。
pub fn excerpt_content(text: &str, kind: ContentKind, keep: i64) -> (String, Option<String>) {
    let keep = keep.max(0) as usize;
    let lines = py_splitlines_refs(text);
    match kind {
        ContentKind::Document => {
            let mut head_lines: Vec<&str> = Vec::new();
            let mut in_front = false;
            let mut seen_titles: Vec<&str> = Vec::new();
            let mut first_para: Vec<&str> = Vec::new();
            for (i, line) in lines.iter().enumerate() {
                let line = *line;
                let stripped = line.trim();
                if i == 0 && stripped == "---" {
                    in_front = true;
                    head_lines.push(stripped);
                    continue;
                }
                if in_front {
                    head_lines.push(line);
                    if stripped == "---" {
                        in_front = false;
                    }
                    if head_lines.len() >= 12 {
                        break;
                    }
                    continue;
                }
                if RE_DOC_HEADING.is_match(stripped) {
                    if !seen_titles.contains(&stripped) {
                        seen_titles.push(stripped);
                        head_lines.push(line);
                    }
                } else if seen_titles.is_empty() && !stripped.is_empty() {
                    first_para.push(line);
                }
            }
            if !first_para.is_empty() {
                let mut merged: Vec<&str> = head_lines.iter().take(8).cloned().collect();
                merged.extend(first_para.iter().take(2).cloned());
                merged.extend(head_lines.iter().skip(8).cloned());
                head_lines = merged;
            }
            let joined: Vec<&str> = head_lines.into_iter().take(16).collect();
            (take_chars(&joined.join("\n"), keep), None)
        }
        ContentKind::Code => {
            let quarter = (lines.len() / 4).max(3);
            let mut head_lines: Vec<&str> = lines
                .iter()
                .take(quarter)
                .filter(|l| RE_CODE_LINE.is_match(l))
                .cloned()
                .collect();
            if head_lines.is_empty() {
                head_lines = lines.iter().take(quarter).cloned().collect();
            }
            (take_chars(&head_lines.join("\n"), keep), None)
        }
        ContentKind::Log => {
            let head_keep = (keep / 2).max(1);
            let tail_keep = (keep as i64 - head_keep as i64).max(1) as usize;
            let window = 8usize;
            let head_str = lines
                .iter()
                .take(window)
                .cloned()
                .collect::<Vec<&str>>()
                .join("\n");
            let head = take_chars(&head_str, head_keep);
            let start = lines.len().saturating_sub(window);
            let tail_str = lines[start..].join("\n");
            let tail = take_chars_end(&tail_str, tail_keep);
            (head, Some(tail))
        }
    }
}

static RE_SKETCH_ERR: LazyLock<Regex> =
    LazyLock::new(|| rx(r"(?i)\b(error|exception|traceback|failed|fatal|warning)\b"));
static RE_SKETCH_CODE: LazyLock<Regex> =
    LazyLock::new(|| rx(r"(?m)^\s*(import |from |const |function |class |def )"));
static RE_SKETCH_IMPORT: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^\s*(import |from )"));
static RE_SKETCH_DECL: LazyLock<Regex> =
    LazyLock::new(|| rx(r"(?m)^\s*(export )?(async )?(function|class|def|const|interface|type) "));

static CODE_KEYWORDS: LazyLock<AhoCorasick> = LazyLock::new(|| {
    AhoCorasick::builder()
        .build(["import", "from", "const", "function", "class", "def"])
        .unwrap_or_else(|e| panic!("invalid code keyword patterns: {e}"))
});

static PASS_FAIL_KEYWORDS: LazyLock<AhoCorasick> = LazyLock::new(|| {
    AhoCorasick::builder()
        .ascii_case_insensitive(true)
        .build(["pass", "fail"])
        .unwrap_or_else(|e| panic!("invalid pass/fail patterns: {e}"))
});

static RE_SKETCH_PASS_FAIL: LazyLock<Regex> =
    LazyLock::new(|| rx(r"(?i)\b(PASS|passed|FAIL|failed)\b"));

pub fn shape_sketch(text: &str) -> String {
    let errs_possible = has_log_keyword(text) || (!text.is_ascii() && has_casefold_risky(text));
    let mut line_count = 0usize;
    let mut errs = 0usize;
    for line in text.split('\n') {
        line_count += 1;
        if errs_possible && RE_SKETCH_ERR.is_match(line) {
            errs += 1;
        }
    }
    let mut parts: Vec<String> = vec![format!("{line_count} 行")];
    if errs > 0 {
        parts.push(format!("{errs} 行报错/警告"));
    }
    let head = text.trim_start();
    if head.starts_with('{') || head.starts_with('[') {
        if let Ok(parsed) = serde_json::from_str::<Value>(head) {
            match &parsed {
                Value::Array(arr) => parts.push(format!("JSON 数组 {} 项", arr.len())),
                Value::Object(map) => {
                    let keys: Vec<&str> = map.keys().take(8).map(|s| s.as_str()).collect();
                    parts.push(format!("JSON 对象键: {}", keys.join(", ")));
                }
                _ => {}
            }
        }
    } else if CODE_KEYWORDS.is_match(text) && RE_SKETCH_CODE.is_match(text) {
        let imports = RE_SKETCH_IMPORT.find_iter(text).count();
        let decls = RE_SKETCH_DECL.find_iter(text).count();
        parts.push(format!("代码/import {imports} / 声明 {decls}"));
    } else if PASS_FAIL_KEYWORDS.is_match(text) || (!text.is_ascii() && has_casefold_risky(text)) {
        let mut passed = 0usize;
        let mut failed = 0usize;
        for m in RE_SKETCH_PASS_FAIL.find_iter(text) {
            match m.as_str().as_bytes().first().copied() {
                Some(b'P') | Some(b'p') => passed += 1,
                _ => failed += 1,
            }
        }
        if passed > 0 || failed > 0 {
            parts.push(format!("测试 PASS {passed} / FAIL {failed}"));
        }
    }
    parts.join(" / ")
}

pub fn excerpt_with_pointer(text: &str, head_chars: i64, pointer: &str) -> String {
    let kind = content_kind(text);
    excerpt_with_pointer_kind(text, head_chars, pointer, kind)
}

/// 与 excerpt_with_pointer 同逻辑，复用调用方已算好的内容形态。
pub fn excerpt_with_pointer_kind(
    text: &str,
    head_chars: i64,
    pointer: &str,
    kind: ContentKind,
) -> String {
    let head_chars = head_chars.max(0);
    let sketch = shape_sketch(text);
    let marker = format!(
        "\n[完整工具输出已保存：{pointer}；{sketch}；{} chars。如需原文请按指针回读，不要重跑命令、不要假设内容仍在主上下文。]\n",
        char_len(text)
    );
    if head_chars <= 0 {
        return marker.trim_start_matches('\n').to_string();
    }
    let (head, tail) = excerpt_content(text, kind, head_chars);
    let out = match tail {
        Some(t) => format!("{head}\n...[中间省略]...\n{t}{marker}"),
        None => format!("{head}\n...[已截断]...{marker}"),
    };
    let tlen = char_len(text) as f64;
    let olen = char_len(&out) as f64;
    if olen >= tlen || tlen - olen < tlen * MIN_FOLD_SAVING_RATIO {
        return text.to_string();
    }
    out
}

const IMAGE_PART_TYPES: [&str; 4] = ["input_image", "image", "image_url", "output_image"];

// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(clippy::excessive_nesting)]
pub fn item_context_chars(item: &Value) -> i64 {
    let Some(obj) = item.as_object() else {
        return 0;
    };
    if obj.get("type").and_then(Value::as_str) == Some("message") {
        if let Some(Value::Array(parts)) = obj.get("content") {
            let mut changed = false;
            let mut new_parts: Vec<Value> = Vec::with_capacity(parts.len());
            for part in parts {
                let is_img = part
                    .as_object()
                    .and_then(|po| po.get("type"))
                    .and_then(Value::as_str)
                    .map(|t| IMAGE_PART_TYPES.contains(&t))
                    .unwrap_or(false);
                if is_img {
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
                } else {
                    new_parts.push(part.clone());
                }
            }
            if changed {
                let mut clone = obj.clone();
                clone.insert("content".to_string(), Value::Array(new_parts));
                return pyjson::char_len(&Value::Object(clone));
            }
        }
    }
    pyjson::char_len(item)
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
