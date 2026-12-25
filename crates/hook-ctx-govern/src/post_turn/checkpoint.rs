//! 检查点构造、语义摘要调用与去重比较。

use super::event::{num_as_i64, read_config};
use crate::excerpt::*;
use crate::http;
use serde_json::{json, Map, Value};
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

pub fn extract_anchor(transcript: &Path) -> Anchor {
    let Ok(text) = fs::read_to_string(transcript) else {
        return Anchor::default();
    };
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return Anchor::default();
    };
    let items = data
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let user_text = latest_message_text(&items, "user");
    let assistant_text = plain_text(&Value::String(latest_message_text(&items, "assistant")));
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
        recent: String::new(),
    }
}

pub fn session_model(session_dir: &Path) -> String {
    if let Ok(text) = fs::read_to_string(session_dir.join("config.json")) {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            if let Some(m) = v.get("model").and_then(Value::as_str) {
                if !m.trim().is_empty() {
                    return m.trim().to_string();
                }
            }
        }
    }
    if let Some(cfg) = read_config() {
        if let (Some(conns), Some(active)) = (
            cfg.get("connections").and_then(Value::as_object),
            cfg.get("active_connection").and_then(Value::as_str),
        ) {
            if let Some(m) = conns
                .get(active)
                .and_then(|c| c.get("config"))
                .and_then(|c| c.get("model"))
                .and_then(Value::as_str)
            {
                if !m.trim().is_empty() {
                    return m.trim().to_string();
                }
            }
        }
        if let Some(m) = cfg.get("model").and_then(Value::as_str) {
            if !m.trim().is_empty() {
                return m.trim().to_string();
            }
        }
    }
    String::new()
}

pub fn recent_assistant_from_transcript(transcript: &Path) -> String {
    let Ok(text) = fs::read_to_string(transcript) else {
        return String::new();
    };
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return String::new();
    };
    let items = data
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    recent_assistant_text(&items, 4, 1600)
}

pub fn gateway_base() -> String {
    let Some(cfg) = read_config() else {
        return String::new();
    };
    let mut base = cfg
        .get("gateway")
        .and_then(|g| g.get("api_base"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches('/')
        .to_string();
    if base.is_empty() {
        if let (Some(conns), Some(active)) = (
            cfg.get("connections").and_then(Value::as_object),
            cfg.get("active_connection").and_then(Value::as_str),
        ) {
            if let Some(gw) = conns
                .get(active)
                .and_then(|c| c.get("config"))
                .and_then(|c| c.get("gateway"))
                .and_then(|g| g.get("api_base"))
                .and_then(Value::as_str)
            {
                base = gw.trim_end_matches('/').to_string();
            }
        }
    }
    base
}

pub fn parse_json_lenient(text: &str) -> Option<Value> {
    if text.is_empty() {
        return None;
    }
    let start = text.find('{')?;
    let body = &text[start..];
    if let Some(end) = body.rfind('}') {
        if end > 0 {
            if let Ok(v) = serde_json::from_str::<Value>(&body[..=end]) {
                return Some(v);
            }
        }
    }
    let trimmed = body.trim_end_matches(',').trim_end();
    for suffix in ["\"", "\"}", "\"}}", "}", "}}"] {
        if let Ok(v) = serde_json::from_str::<Value>(&format!("{trimmed}{suffix}")) {
            return Some(v);
        }
    }
    None
}

/// 全量档触发时用会话模型写语义检查点；任何失败回退 None。
pub fn summarize_checkpoint(
    anchor: &Anchor,
    model: &str,
    timeout: f64,
) -> Option<Map<String, Value>> {
    if model.is_empty() {
        return None;
    }
    let base = gateway_base();
    if base.is_empty() {
        return None;
    }
    let recent = if !anchor.recent.is_empty() {
        &anchor.recent
    } else {
        &anchor.assistant
    };
    let prompt = format!(
        "你是上下文压缩检查点生成器。只根据给定的用户目标与助手最近输出，输出一个 JSON 对象，\
禁止任何解释、分析、前后缀或代码围栏。\n\
字段规则：\n\
- decision：本轮已确认的结论/改动（<=60字，写结论不写过程）；若助手输出只是过程描述，就据用户目标与已做改动写最小结论。\n\
- unresolved_error：未解决阻塞，没有就写空串 \"\"，不要写“无”。\n\
- next_step：下一步最该做的一件事（<=40字）。\n\
不要编造给定文本里没有的数字、文件名或结论。\n\n\
用户目标: {}\n\
助手最近输出（新→旧）: {}",
        anchor.user.chars().take(400).collect::<String>(),
        recent.chars().take(1600).collect::<String>()
    );
    let mut body = Map::new();
    body.insert("model".to_string(), Value::from(model));
    body.insert(
        "messages".to_string(),
        json!([{"role": "user", "content": prompt}]),
    );
    body.insert("max_tokens".to_string(), Value::from(800));
    body.insert("temperature".to_string(), Value::from(0));
    body.insert("stream".to_string(), Value::from(false));
    body.insert("thinking".to_string(), json!({"type": "disabled"}));
    let url = format!("{base}/chat/completions");
    let mut text = String::new();
    let mut got = false;
    for attempt in 0..2 {
        let payload = serde_json::to_string(&Value::Object(body.clone())).ok()?;
        match http::post_json(&url, &payload, timeout) {
            Ok(resp) if resp.status < 400 => {
                let data: Value = serde_json::from_str(&resp.body).ok()?;
                let content = data
                    .get("choices")
                    .and_then(|c| c.get(0))
                    .and_then(|c| c.get("message"))
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                text = content.trim().to_string();
                got = true;
                break;
            }
            Ok(_) => {
                if attempt == 0 && body.contains_key("thinking") {
                    body.remove("thinking");
                    continue;
                }
                return None;
            }
            Err(_) => return None,
        }
    }
    if !got {
        return None;
    }
    let text = text.trim_matches('`').trim().to_string();
    let text = if text.starts_with("```") {
        let after = if let Some(pos) = text.find('\n') {
            text[pos + 1..].to_string()
        } else {
            text.clone()
        };
        match after.rfind("```") {
            Some(pos) => after[..pos].to_string(),
            None => after,
        }
    } else {
        text
    };
    let obj = parse_json_lenient(&text)?;
    let obj_map = obj.as_object()?;
    let mut out = Map::new();
    for key in ["decision", "unresolved_error", "next_step"] {
        let raw = obj_map
            .get(key)
            .cloned()
            .unwrap_or(Value::String(String::new()));
        let s = if raw.is_null() || (raw.is_string() && raw.as_str() == Some("")) {
            String::new()
        } else {
            py_str(&raw)
        };
        out.insert(key.to_string(), Value::from(clip(&s, 240)));
    }
    let decision_empty = out
        .get("decision")
        .and_then(Value::as_str)
        .unwrap_or("")
        .is_empty();
    let next_empty = out
        .get("next_step")
        .and_then(Value::as_str)
        .unwrap_or("")
        .is_empty();
    if decision_empty && next_empty {
        return None;
    }
    Some(out)
}

pub fn build_checkpoint(
    transcript: &Path,
    event: &Value,
    context_tokens: Option<i64>,
    compact_reason: &str,
    compact_stdout: &str,
    semantic: Option<&Map<String, Value>>,
) -> String {
    let anchor = extract_anchor(transcript);
    let mut stats: Vec<Value> = Vec::new();
    for line in compact_stdout.lines() {
        if line.starts_with("compact: items:")
            || line.starts_with("compact: 移除:")
            || line.starts_with("compact: sidecar 摘录=")
        {
            stats.push(Value::from(clip(line, 180)));
        }
    }
    let sem = |key: &str| -> String {
        semantic
            .and_then(|m| m.get(key))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let goal = {
        let c = clip(&anchor.user, 220);
        if c.is_empty() {
            "延续本轮任务；目标与约束以用户原话和 AGENTS.md 为准。".to_string()
        } else {
            c
        }
    };
    let decision = {
        let s = sem("decision");
        if !s.is_empty() {
            s
        } else {
            clip(&anchor.assistant, 220)
        }
    };
    let unresolved_error = {
        let s = sem("unresolved_error");
        if !s.is_empty() {
            s
        } else {
            let c = clip(&anchor.error, 180);
            if c.is_empty() {
                "无未关闭阻塞。".to_string()
            } else {
                c
            }
        }
    };
    let next_step = {
        let s = sem("next_step");
        if !s.is_empty() {
            s
        } else {
            "按用户最后一条有效指令继续。".to_string()
        }
    };
    let elapsed_s: Value = match event.get("elapsed_s").and_then(num_as_i64) {
        Some(n) => Value::from(n),
        None => Value::Null,
    };
    let payload = json!({
        "checkpoint": {
            "kind": "context_compaction_snapshot",
            "visibility": "model_only",
            "instruction": "Use these facts as working memory after compaction; do not repeat as user-facing text.",
            "goal": goal,
            "decision": decision,
            "unresolved_error": unresolved_error,
            "next_step": next_step,
            "retrieval": "需要回读被压缩的历史时，先查本会话 digests/ 归档，再按 full output 或 tool_sidecars 指针回读；不要把完整日志重新带入上下文。"
        },
        "governance": {
            "reason": if compact_reason.is_empty() { "threshold reached" } else { compact_reason },
            "stats": stats,
            "context_tokens": context_tokens.map(Value::from).unwrap_or(Value::Null),
            "elapsed_s": elapsed_s
        }
    });
    serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string())
}

pub fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn checkpoint_semantic_payload(text: &str) -> Map<String, Value> {
    let mut out = Map::new();
    let Ok(obj) = serde_json::from_str::<Value>(text.trim()) else {
        out.insert("raw".to_string(), Value::from(collapse(text)));
        return out;
    };
    let cp = obj.get("checkpoint").and_then(Value::as_object);
    let Some(cp) = cp else {
        out.insert("raw".to_string(), Value::from(collapse(text)));
        return out;
    };
    for key in [
        "goal",
        "decision",
        "unresolved_error",
        "next_step",
        "retrieval",
    ] {
        let v = cp.get(key).map(py_str).unwrap_or_default();
        out.insert(key.to_string(), Value::from(collapse(&v)));
    }
    out
}

pub fn latest_checkpoint_payload(transcript: &Path) -> Option<Map<String, Value>> {
    let text = fs::read_to_string(transcript).ok()?;
    let data: Value = serde_json::from_str(&text).ok()?;
    let items = data.get("items").and_then(Value::as_array)?;
    for item in items.iter().rev() {
        if item.get("role").and_then(Value::as_str) != Some("developer") {
            continue;
        }
        let raw = plain_text(item.get("content").unwrap_or(&Value::Null));
        if !raw.contains("context_compaction_snapshot") {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(raw.trim()) else {
            continue;
        };
        if obj
            .get("checkpoint")
            .map(|c| c.is_object())
            .unwrap_or(false)
        {
            return Some(checkpoint_semantic_payload(
                &serde_json::to_string(&obj).ok()?,
            ));
        }
    }
    None
}

pub fn maps_equal(a: &Map<String, Value>, b: &Map<String, Value>) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().all(|(k, v)| b.get(k) == Some(v))
}
