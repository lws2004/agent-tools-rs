//! 检查点构造、语义摘要调用与去重比较。

use super::super::*;
use super::anchor::*;
use super::semantic::*;
use crate::excerpt::*;
use crate::http;
use serde_json::{json, Map};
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
    let prompt = checkpoint_prompt(anchor);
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
    let content = post_for_content(&url, &mut body, timeout)?;
    let obj = parse_json_lenient(&strip_code_fence(&content))?;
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

/// 检查点生成 prompt（用户目标 + 助手最近输出）。
fn checkpoint_prompt(anchor: &Anchor) -> String {
    let recent = if !anchor.recent.is_empty() {
        &anchor.recent
    } else {
        &anchor.assistant
    };
    format!(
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
    )
}

/// 调 chat/completions（最多 2 次，首次 4xx 时去掉 thinking 重试），返回 content。
fn post_for_content(url: &str, body: &mut Map<String, Value>, timeout: f64) -> Option<String> {
    let mut text = String::new();
    let mut got = false;
    for attempt in 0..2 {
        let payload = serde_json::to_string(&Value::Object(body.clone())).ok()?;
        match http::post_json(url, &payload, timeout) {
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
    Some(text)
}

/// 去掉外层 ``` 围栏（含带语言标记的首行与结尾围栏）。
fn strip_code_fence(text: &str) -> String {
    let text = text.trim_matches('`').trim().to_string();
    if !text.starts_with("```") {
        return text;
    }
    let after = if let Some(pos) = text.find('\n') {
        text[pos + 1..].to_string()
    } else {
        text.clone()
    };
    match after.rfind("```") {
        Some(pos) => after[..pos].to_string(),
        None => after,
    }
}

pub fn build_checkpoint_with_anchor(
    anchor: &Anchor,
    event: &Value,
    context_tokens: Option<i64>,
    compact_reason: &str,
    compact_stdout: &str,
    semantic: Option<&Map<String, Value>>,
) -> String {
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
            "retrieval": "本轮已由 ctx-govern 生成 tool_sidecars 摘录与指针（见 governance.stats）；需要回读被压缩的历史时，先查本会话 digests/ 归档，再按 full output 或 tool_sidecars 指针回读，不要把完整日志重新带入上下文。"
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

pub fn build_checkpoint(
    transcript: &Path,
    event: &Value,
    context_tokens: Option<i64>,
    compact_reason: &str,
    compact_stdout: &str,
    semantic: Option<&Map<String, Value>>,
) -> String {
    let anchor = extract_anchor_with_recent(transcript);
    build_checkpoint_with_anchor(
        &anchor,
        event,
        context_tokens,
        compact_reason,
        compact_stdout,
        semantic,
    )
}
