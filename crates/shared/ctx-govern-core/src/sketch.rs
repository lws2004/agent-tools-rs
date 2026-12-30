//! 内容形态草图（`shape_sketch`）与文档判定：跨宿主共用的一份实现。

use regex_lite::Regex;
use std::sync::LazyLock;

fn rx(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap_or_else(|e| panic!("invalid regex {pattern:?}: {e}"))
}

static RE_SKETCH_ERR: LazyLock<Regex> =
    LazyLock::new(|| rx(r"(?i)\b(error|exception|traceback|failed|fatal|warning)\b"));
static RE_SKETCH_CODE: LazyLock<Regex> =
    LazyLock::new(|| rx(r"(?m)^\s*(import |from |const |function |class |def )"));
static RE_SKETCH_IMPORT: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^\s*(import |from )"));
static RE_SKETCH_DECL: LazyLock<Regex> =
    LazyLock::new(|| rx(r"(?m)^\s*(export )?(async )?(function|class|def|const|interface|type) "));
static RE_LISTING: LazyLock<Regex> = LazyLock::new(|| {
    rx(
        r"(?m)^(\d+\s|[a-zA-Z0-9_./-]+\s+)?[a-zA-Z0-9_./-]+\.(ts|js|py|md|json|sh|txt|yml|yaml|rs|go)$",
    )
});
static RE_CALL_SITE: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^([^:]+):\d+:"));
static RE_PASS_FAIL: LazyLock<Regex> = LazyLock::new(|| rx(r"(?i)\b(PASS|passed|FAIL|failed)\b"));
static RE_FRONT: LazyLock<Regex> = LazyLock::new(|| rx(r"^---\s*\n[A-Za-z_][\w-]*:"));
static RE_CODE_HEAD: LazyLock<Regex> = LazyLock::new(|| rx(r"^(#!/|import\s|from\s)"));
static RE_DOC_HEADING: LazyLock<Regex> = LazyLock::new(|| rx(r"^#{1,6}\s+\S"));
static RE_LOG_ZERO: LazyLock<Regex> =
    LazyLock::new(|| rx(r"(?i)^\s*(FAIL|ERROR|FATAL|WARN)[:\s]+0\b"));
static RE_LOG_ANY: LazyLock<Regex> = LazyLock::new(|| {
    rx(
        r"(?i)^\s*(?:PASS|FAIL|passed|failed)\b|^\[?(?:ERROR|FATAL|Exception|Traceback)\b|\b(?:error|exception|fatal):\s*\S",
    )
});

/// 结构草图：让模型一眼看清这是什么、多大、有没有报错，从而决定要不要回取原文。
///
/// 分支顺序：JSON → 代码 → 文件清单 → 测试结果 → grep 命中。前面的分支命中即止，
/// 避免同一输出叠出互相矛盾的结构标签。
pub fn shape_sketch(text: &str) -> String {
    let line_count = text.split('\n').count();
    let mut parts: Vec<String> = vec![format!("{line_count} 行")];
    let errs = count_err_lines(text);
    if errs > 0 {
        parts.push(format!("{errs} 行报错/警告"));
    }
    let head = text.trim_start();
    if head.starts_with('{') || head.starts_with('[') {
        if let Some(sk) = json_sketch(head) {
            parts.push(sk);
            return parts.join(" / ");
        }
    }
    if RE_SKETCH_CODE.is_match(text) {
        let imports = RE_SKETCH_IMPORT.find_iter(text).count();
        let decls = RE_SKETCH_DECL.find_iter(text).count();
        parts.push(format!("代码/import {imports} / 声明 {decls}"));
        return parts.join(" / ");
    }
    if RE_LISTING.is_match(text) {
        if let Some(sk) = listing_sketch(text) {
            parts.push(sk);
            return parts.join(" / ");
        }
    }
    if RE_PASS_FAIL.is_match(text) {
        parts.push(pass_fail_sketch(text));
        return parts.join(" / ");
    }
    if RE_CALL_SITE.is_match(text) {
        if let Some(sk) = hit_sketch(text) {
            parts.push(sk);
        }
    }
    parts.join(" / ")
}

/// 报错/告警行数：先按关键词预筛，整段没有关键词就跳过逐行正则。
fn count_err_lines(text: &str) -> usize {
    if !has_log_keyword(text) {
        return 0;
    }
    text.split('\n')
        .filter(|l| RE_SKETCH_ERR.is_match(l))
        .count()
}

static LOG_KEYWORDS: LazyLock<aho_corasick::AhoCorasick> = LazyLock::new(|| {
    aho_corasick::AhoCorasick::builder()
        .ascii_case_insensitive(true)
        .build([
            "error",
            "exception",
            "traceback",
            "failed",
            "fatal",
            "warning",
        ])
        .unwrap_or_else(|e| panic!("invalid log keyword patterns: {e}"))
});

fn has_log_keyword(text: &str) -> bool {
    LOG_KEYWORDS.is_match(text)
}

/// JSON 结构：数组给项数，对象给前 8 个键。
fn json_sketch(head: &str) -> Option<String> {
    let parsed: serde_json::Value = serde_json::from_str(head).ok()?;
    match &parsed {
        serde_json::Value::Array(arr) => Some(format!("JSON 数组 {} 项", arr.len())),
        serde_json::Value::Object(map) => {
            let keys: Vec<&str> = map.keys().take(8).map(String::as_str).collect();
            Some(format!("JSON 对象键: {}", keys.join(", ")))
        }
        _ => None,
    }
}

/// 文件清单/目录树：条目数 + 顶层目录组 + 根文件样例。
fn listing_sketch(text: &str) -> Option<String> {
    let paths: Vec<String> = text
        .split('\n')
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    if paths.is_empty() {
        return None;
    }
    let mut top_dirs: Vec<String> = Vec::new();
    let mut root_files: Vec<String> = Vec::new();
    for p in &paths {
        match p.split_once('/') {
            Some((dir, _)) => {
                if !top_dirs.iter().any(|d| d == dir) {
                    top_dirs.push(dir.to_string());
                }
            }
            None => root_files.push(p.clone()),
        }
    }
    let mut bits = vec![format!("清单 {} 项", paths.len())];
    if !top_dirs.is_empty() {
        bits.push(format!(
            "目录 {} 组: {}",
            top_dirs.len(),
            top_dirs
                .iter()
                .take(6)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !root_files.is_empty() {
        bits.push(format!(
            "根文件 {}: {}",
            root_files.len(),
            root_files
                .iter()
                .take(6)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Some(bits.join(" / "))
}

/// 测试输出：PASS / FAIL 计数。
fn pass_fail_sketch(text: &str) -> String {
    let mut passed = 0usize;
    let mut failed = 0usize;
    for m in RE_PASS_FAIL.find_iter(text) {
        match m.as_str().as_bytes().first().copied() {
            Some(b'P') | Some(b'p') => passed += 1,
            _ => failed += 1,
        }
    }
    format!("测试 PASS {passed} / FAIL {failed}")
}

/// grep -n 风格命中：命中行数 + 文件数与样例。
fn hit_sketch(text: &str) -> Option<String> {
    let mut files: Vec<String> = Vec::new();
    let mut lines = 0usize;
    for line in text.split('\n') {
        if let Some(c) = RE_CALL_SITE.captures(line) {
            lines += 1;
            if let Some(m) = c.get(1) {
                let f = m.as_str().to_string();
                if !files.contains(&f) {
                    files.push(f);
                }
            }
        }
    }
    if lines == 0 {
        return None;
    }
    Some(format!(
        "命中 {lines} 行 / {} 文件: {}",
        files.len(),
        files.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
    ))
}

/// 内容形态：文档 / 代码 / 日志（决定摘录怎么裁）。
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
static CODE_KEYWORDS: LazyLock<aho_corasick::AhoCorasick> = LazyLock::new(|| {
    aho_corasick::AhoCorasick::builder()
        .build(["import", "from", "const", "function", "class", "def"])
        .unwrap_or_else(|e| panic!("invalid code keyword patterns: {e}"))
});

/// 「文档豁免」的体积上限（字符）：超过它就不再把文档当成可豁免的大输出。
/// 形态判定本身不看长度——超长文档仍是文档，只是不再享豁免。
pub const DOC_EXCERPT_MAX_CHARS: usize = 24000;

/// 内容形态判定：文档优先，其次代码，其余按日志。不看长度。
pub fn content_kind(text: &str) -> ContentKind {
    content_kind_with_doc(text, looks_like_document(text))
}

/// 与 `content_kind` 同逻辑，复用调用方已算过的文档形态判定。
pub fn content_kind_with_doc(text: &str, looks_doc: bool) -> ContentKind {
    if looks_doc {
        return ContentKind::Document;
    }
    if CODE_KEYWORDS.is_match(text) && RE_CONTENT_CODE.is_match(text) {
        return ContentKind::Code;
    }
    ContentKind::Log
}

/// 日志形态：有告警行且不是全零汇总。
pub fn log_like_output(text: &str) -> bool {
    let check = |line: &str| -> bool { !RE_LOG_ZERO.is_match(line) && RE_LOG_ANY.is_match(line) };
    text.split('\n').any(check)
}

/// 文档判定：frontmatter 或标题密集的正文，且不带报错/测试特征。
pub fn looks_like_document(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    if log_like_output(text) {
        return false;
    }
    let head: String = text.chars().take(4000).collect();
    let lstripped = text.trim_start();
    if RE_FRONT.is_match(lstripped) {
        return true;
    }
    if let Some(first_nl) = text.find('\n') {
        if first_nl > 0
            && text[..first_nl].chars().count() < 80
            && RE_FRONT.is_match(&text[first_nl + 1..])
        {
            return true;
        }
    }
    let head80: String = lstripped.chars().take(80).collect();
    if RE_CODE_HEAD.is_match(&head80) {
        return false;
    }
    let sample: Vec<&str> = head
        .split('\n')
        .filter(|l| !l.trim().is_empty())
        .take(60)
        .collect();
    if sample.is_empty() {
        return false;
    }
    let headings = sample.iter().filter(|l| RE_DOC_HEADING.is_match(l)).count();
    headings >= 2 && (headings as f64) >= (sample.len() as f64) * 0.15
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_code_and_tests() {
        assert_eq!(
            shape_sketch("{\"a\": 1, \"b\": 2}"),
            "1 行 / JSON 对象键: a, b"
        );
        assert_eq!(shape_sketch("[1, 2, 3]"), "1 行 / JSON 数组 3 项");
        let code = "import os\nimport sys\ndef f():\n    pass\n";
        assert_eq!(shape_sketch(code), "5 行 / 代码/import 2 / 声明 1");
        let sketch = shape_sketch("PASS a\nPASS b\nFAIL c\n");
        assert!(sketch.contains("测试 PASS 2 / FAIL 1"), "sketch={sketch}");
    }

    #[test]
    fn listing_and_hits() {
        let list = shape_sketch("src/a.ts\nsrc/b.ts\nREADME.md\npackage.json");
        assert!(list.contains("清单 4 项"), "sketch={list}");
        assert!(list.contains("目录 1 组: src"), "sketch={list}");
        assert!(
            list.contains("根文件 2: README.md, package.json"),
            "sketch={list}"
        );
        let hits = shape_sketch("src/a.ts:10:hit\nsrc/b.ts:20:hit\nsrc/a.ts:30:hit");
        assert!(hits.contains("命中 3 行 / 2 文件"), "sketch={hits}");
    }

    #[test]
    fn document_detection_and_log_guard() {
        let doc = "---\nname: x\ndescription: y\n---\n# Title\n\npara one\n\n## A\n\n## B\n";
        assert!(looks_like_document(doc));
        assert!(!looks_like_document("FAIL test_x\nbody\n"));
        assert!(!looks_like_document(
            "import os\nfrom pathlib import Path\n# a\n# b\n## no\n"
        ));
    }
}
