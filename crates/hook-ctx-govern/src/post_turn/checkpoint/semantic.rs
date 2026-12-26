//! 会话模型与本地 gateway 语义检查点配置。

use super::super::*;
use serde_json::Value;

pub fn session_model_from(cfg: &crate::post_turn::event::SessionConfig) -> String {
    if !cfg.model.is_empty() {
        return cfg.model.clone();
    }
    if let Some(global) = read_config() {
        if let (Some(conns), Some(active)) = (
            global.get("connections").and_then(Value::as_object),
            global.get("active_connection").and_then(Value::as_str),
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
        if let Some(m) = global.get("model").and_then(Value::as_str) {
            if !m.trim().is_empty() {
                return m.trim().to_string();
            }
        }
    }
    String::new()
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
