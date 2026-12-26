//! 检查点文本清理与会话锚点提取。

use crate::excerpt::*;
use serde_json::Value;
use std::fs;
use std::path::Path;
pub fn plain_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(arr) => arr.iter().map(plain_text).collect::<Vec<_>>().join(" "),
        Value::Object(o) => plain_text(o.get("text").unwrap_or(&Value::String(String::new()))),
        Value::Null => String::new(),
        other => py_str(other),
    }
}

pub fn clip(text: &str, limit: usize) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let n = joined.chars().count();
    if n <= limit {
        joined
    } else {
        format!("{}…", joined.chars().take(limit).collect::<String>())
    }
}

pub fn clean_anchor_line(line: &str) -> String {
    let mut line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        return String::new();
    }
    if ["```", "#", "{", "\"", "[harness]", "<system-reminder>"]
        .iter()
        .any(|p| line.starts_with(p))
    {
        return String::new();
    }
    if line.contains("context_compaction_snapshot")
        || line.contains("Use these facts as working memory")
    {
        return String::new();
    }
    for prefix in ["- ", "* ", "> ", "1. ", "2. ", "3. "] {
        if let Some(rest) = line.strip_prefix(prefix) {
            line = rest.trim().to_string();
        }
    }
    if line.is_empty()
        || line.starts_with("当前目标：")
        || line.starts_with("关键决策：")
        || line.starts_with("下一步：")
    {
        return String::new();
    }
    let bare_labels = [
        "结论：",
        "结论:",
        "最终结论：",
        "最终结论:",
        "最终判断：",
        "最终判断:",
        "当前判断：",
        "当前判断:",
        "关键决策：",
        "关键决策:",
        "未解决错误：",
        "未解决错误:",
        "错误：",
        "错误:",
        "根因：",
        "根因:",
        "问题：",
        "问题:",
        "阻塞：",
        "阻塞:",
        "失败原因：",
        "失败原因:",
    ];
    if bare_labels.contains(&line.as_str()) {
        return String::new();
    }
    for label in bare_labels {
        if line.starts_with(label) && line[label.len()..].trim().is_empty() {
            return String::new();
        }
    }
    if (line.ends_with('：') || line.ends_with(':')) && line.chars().count() <= 80 {
        return String::new();
    }
    line
}

pub fn latest_message_text(items: &[Value], wanted_role: &str) -> String {
    for item in items.iter().rev() {
        if item.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        if item.get("role").and_then(Value::as_str) != Some(wanted_role) {
            continue;
        }
        let content = item.get("content").unwrap_or(&Value::Null);
        let text = plain_text(content);
        if [
            "<system-reminder>",
            "[harness]",
            "context_compaction_snapshot",
        ]
        .iter()
        .any(|m| text.contains(m))
        {
            continue;
        }
        return text;
    }
    String::new()
}

pub fn recent_assistant_text(items: &[Value], count: usize, max_chars: usize) -> String {
    let mut chunks: Vec<String> = Vec::new();
    for item in items.iter().rev() {
        if item.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        if item.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let text = plain_text(item.get("content").unwrap_or(&Value::Null))
            .trim()
            .to_string();
        if text.is_empty()
            || [
                "<system-reminder>",
                "[harness]",
                "context_compaction_snapshot",
            ]
            .iter()
            .any(|m| text.contains(m))
        {
            continue;
        }
        chunks.push(text.chars().take(500).collect());
        if chunks.len() >= count {
            break;
        }
    }
    chunks.join("\n---\n").chars().take(max_chars).collect()
}

pub fn pick_anchor_line(text: &str, markers: &[&str], fallback: bool) -> String {
    let lines: Vec<String> = py_splitlines(text)
        .iter()
        .map(|raw| clean_anchor_line(raw))
        .filter(|l| !l.is_empty())
        .collect();
    for line in &lines {
        for marker in markers {
            if !line.contains(marker) {
                continue;
            }
            let rest = line
                .split_once(marker)
                .map(|(_, r)| r)
                .unwrap_or("")
                .trim_matches(|c| " ：:，,。；;".contains(c));
            let marker_ends_colon = marker.ends_with('：') || marker.ends_with(':');
            if marker_ends_colon && rest.chars().count() < 4 {
                continue;
            }
            if !marker_ends_colon && line.chars().count() <= marker.chars().count() + 2 {
                continue;
            }
            if line.ends_with('：') || line.ends_with(':') {
                continue;
            }
            return line.clone();
        }
    }
    if fallback {
        for line in &lines {
            if ["我先", "我继续", "我核对", "刚才"]
                .iter()
                .any(|p| line.starts_with(p))
            {
                continue;
            }
            if line.chars().count() <= 240 {
                return line.clone();
            }
        }
        if let Some(first) = lines.first() {
            return first.clone();
        }
    }
    String::new()
}

#[derive(Clone, Default)]
pub struct Anchor {
    pub user: String,
    pub assistant: String,
    pub error: String,
    pub recent: String,
}

pub fn extract_anchor_from_items(items: &[Value]) -> Anchor {
    let user_text = latest_message_text(items, "user");
    let assistant_text = plain_text(&Value::String(latest_message_text(items, "assistant")));
    let goal = pick_anchor_line(&user_text, &[], true);
    let decision = pick_anchor_line(
        &assistant_text,
        &[
            "结论：",
            "结论:",
            "最终结论",
            "最终判断",
            "最终判断：",
            "已修复",
            "已完成",
            "已改为",
            "验证通过",
            "修复完成",
            "当前判断",
        ],
        true,
    );
    let error = pick_anchor_line(
        &assistant_text,
        &[
            "未解决错误：",
            "错误：",
            "失败：",
            "阻塞：",
            "根因：",
            "问题：",
            "报错",
            "失败原因",
        ],
        false,
    );
    Anchor {
        user: goal,
        assistant: decision,
        error,
        recent: recent_assistant_text(items, 4, 1600),
    }
}

pub fn extract_anchor_with_recent(transcript: &Path) -> Anchor {
    let Ok(text) = fs::read_to_string(transcript) else {
        return Anchor::default();
    };
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return Anchor::default();
    };
    extract_anchor_from_items(
        data.get("items")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]),
    )
}
