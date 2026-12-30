//! post_turn 事件解析、token/窗口提取与门槛换算。

use crate::args::PostTurnArgs;
use crate::excerpt::*;
use at_core::pathutil;
use serde_json::{json, Map, Value};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub fn config_path() -> PathBuf {
    pathutil::home_dir().join(".freehand/config.json")
}

pub fn sessions_root() -> PathBuf {
    match std::env::var("FREEHAND_SESSIONS_DIR") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => pathutil::home_dir().join(".freehand/sessions"),
    }
}

pub fn read_config() -> Option<Value> {
    // 短命 post_turn hook 内可能多次查询网关/模型，单次缓存 ~/.freehand/config.json。
    static CONFIG: OnceLock<Option<Value>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let text = fs::read_to_string(config_path()).ok()?;
            serde_json::from_str(&text).ok()
        })
        .clone()
}

pub fn read_event() -> Value {
    let mut buf = String::new();
    let _ = std::io::stdin().read_to_string(&mut buf);
    if buf.trim().is_empty() {
        return json!({});
    }
    match serde_json::from_str::<Value>(&buf) {
        Ok(v) if v.is_object() => v,
        _ => json!({}),
    }
}

/// 会话级 config.json 的关心字段（window 与 model），单次读取后复用。
#[derive(Clone, Default)]
pub struct SessionConfig {
    pub window: Option<i64>,
    pub model: String,
}

pub fn read_session_config(session_dir: &Path) -> SessionConfig {
    let Ok(text) = fs::read_to_string(session_dir.join("config.json")) else {
        return SessionConfig::default();
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return SessionConfig::default();
    };
    let window = v
        .get("context_window")
        .and_then(num_as_i64)
        .filter(|n| *n > 0);
    let model = v
        .get("model")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    SessionConfig { window, model }
}

pub fn num_as_i64(v: &Value) -> Option<i64> {
    if let Some(n) = v.as_i64() {
        Some(n)
    } else {
        v.as_f64().map(|f| f as i64)
    }
}

pub fn extract_context_tokens(event: &Value) -> Option<i64> {
    let mut values: Vec<i64> = Vec::new();
    for key in ["context_tokens", "contextTokens"] {
        if let Some(n) = event.get(key).and_then(num_as_i64) {
            values.push(n);
        }
    }
    for parent_key in ["meter", "context", "usage", "token_usage"] {
        let Some(parent) = event.get(parent_key).and_then(Value::as_object) else {
            continue;
        };
        for key in [
            "context_tokens",
            "contextTokens",
            "tokens",
            "input",
            "current",
            "used",
        ] {
            if let Some(n) = parent.get(key).and_then(num_as_i64) {
                values.push(n);
            }
        }
    }
    values.into_iter().max()
}

/// 取最后一条有效 model_call 的 input_tokens（+ output_tokens）；从尾部逆序扫描，
/// 只解析含 model_call 的行，避免逐行解析整段 journal。
pub fn journal_tokens(lines: &str) -> Option<i64> {
    for line in lines.lines().rev() {
        if !line.contains("model_call") {
            continue;
        }
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if row.get("kind").and_then(Value::as_str) != Some("model_call") {
            continue;
        }
        if let Some(value) = row.get("input_tokens").and_then(Value::as_i64) {
            if value > 0 {
                let output = row
                    .get("output_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                return Some(if output > 0 { value + output } else { value });
            }
        }
    }
    None
}

pub fn extract_journal_tokens(session_dir: &Path, tail_bytes: u64) -> Option<i64> {
    let journal = session_dir.join("log").join("journal.jsonl");
    let mut file = fs::File::open(&journal).ok()?;
    let size = file.metadata().ok()?.len();
    let start = size.saturating_sub(tail_bytes);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut chunk = Vec::new();
    file.read_to_end(&mut chunk).ok()?;
    let mut tokens = journal_tokens(&String::from_utf8_lossy(&chunk));
    if tokens.is_none() && start > 0 {
        let full = fs::read(&journal).ok()?;
        tokens = journal_tokens(&String::from_utf8_lossy(&full));
    }
    tokens
}

pub fn window_from_obj(obj: &Map<String, Value>, keys: &[&str]) -> Option<i64> {
    let mut values: Vec<i64> = Vec::new();
    for key in keys {
        if let Some(n) = obj.get(*key).and_then(num_as_i64) {
            values.push(n);
        }
    }
    if values.is_empty() {
        None
    } else {
        values.into_iter().max()
    }
}

pub fn extract_context_window_with(event: &Value, stored_window: Option<i64>) -> Option<i64> {
    if let Some(n) = stored_window {
        return Some(n);
    }
    let top_keys = [
        "context_window",
        "context_window_tokens",
        "window",
        "limit",
        "max",
        "total",
    ];
    let mut values: Vec<i64> = Vec::new();
    if let Some(obj) = event.as_object() {
        if let Some(v) = window_from_obj(obj, &top_keys) {
            values.push(v);
        }
        for parent_key in ["meter", "context", "usage", "token_usage"] {
            if let Some(parent) = obj.get(parent_key).and_then(Value::as_object) {
                if let Some(v) = window_from_obj(parent, &top_keys) {
                    values.push(v);
                }
            }
        }
    }
    if !values.is_empty() {
        return values.into_iter().max();
    }
    let cfg = read_config()?;
    let mut candidates: Vec<Option<i64>> = vec![cfg.get("context_window").and_then(num_as_i64)];
    if let Some(conns) = cfg.get("connections").and_then(Value::as_object) {
        if let Some(active) = cfg.get("active_connection").and_then(Value::as_str) {
            if let Some(conn) = conns.get(active).and_then(Value::as_object) {
                if let Some(inner) = conn.get("config").and_then(Value::as_object) {
                    candidates.push(inner.get("context_window").and_then(num_as_i64));
                }
            }
        }
    }
    candidates.into_iter().flatten().find(|&c| c > 0)
}

pub fn reference_window(args: &PostTurnArgs) -> i64 {
    if args.reference_window > 0 {
        args.reference_window
    } else {
        200000
    }
}

/// 共享内核用的配置视图：只填与阈值推导相关的字段（referenceWindow 由参数覆盖）。
fn core_config(args: &PostTurnArgs) -> ctx_govern_core::GovernConfig {
    ctx_govern_core::GovernConfig {
        reference_window: reference_window(args),
        ..Default::default()
    }
}

pub fn resolve_scaled_thresholds_with(
    args: &mut PostTurnArgs,
    event: &Value,
    stored_window: Option<i64>,
) {
    let window = extract_context_window_with(event, stored_window).unwrap_or(0);
    let base = if window > 0 { window } else { 200000 };
    let cfg = core_config(args);
    if args.max_tool_outputs.is_none() {
        args.max_tool_outputs = Some(ctx_govern_core::threshold::count_threshold(&cfg, base));
    }
    if args.min_tool_output_tokens.is_none() {
        args.min_tool_output_tokens = Some(ctx_govern_core::threshold::unmanaged_tokens_threshold(
            &cfg, base,
        ));
    }
    if args.growth_tokens.is_none() {
        args.growth_tokens = Some(ctx_govern_core::threshold::growth_threshold(&cfg, base));
    }
    if args.sidecar_min_tokens.is_none() {
        let c = chars_to_tokens(std::cmp::max(2000, (base as f64 * 0.002) as i64));
        args.sidecar_min_tokens = Some(c);
    }
    if args.keep_small_tokens.is_none() {
        let c = chars_to_tokens(std::cmp::max(800, (base as f64 * 0.0008) as i64));
        args.keep_small_tokens = Some(c);
    }
}

pub fn resolve_min_tokens_with(
    args: &PostTurnArgs,
    event: &Value,
    stored_window: Option<i64>,
) -> i64 {
    if let Some(v) = args.min_context_tokens {
        return v;
    }
    let window = extract_context_window_with(event, stored_window).unwrap_or(0);
    ctx_govern_core::threshold::ratio_floor(window, args.reference_window, args.min_context_ratio)
}

pub fn extract_compact_reason(stdout: &str) -> String {
    weight_line(stdout, "compact: 原因: ")
}
pub fn extract_compact_tier(stdout: &str) -> String {
    weight_line(stdout, "compact: 档位: ")
}
pub fn weight_line(stdout: &str, prefix: &str) -> String {
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix(prefix) {
            return rest.trim().to_string();
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_thresholds_and_window_caps() {
        let dir = std::env::temp_dir().join(format!("ctx-govern-event-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut a = PostTurnArgs::default();
        resolve_scaled_thresholds_with(&mut a, &json!({"context_window": 1000000}), None);
        assert_eq!(
            (
                a.max_tool_outputs,
                a.min_tool_output_tokens,
                a.growth_tokens
            ),
            (Some(20), Some(20000), Some(100000))
        );
        assert_eq!(a.keep_small_tokens, Some(228));

        assert_eq!(
            resolve_min_tokens_with(&a, &json!({"context_window": 1000000}), None),
            30000
        );
        assert_eq!(
            resolve_min_tokens_with(&a, &json!({"context_window": 200000}), None),
            30000
        );
        assert_eq!(
            resolve_min_tokens_with(&a, &json!({"context_window": 128000}), None),
            19200
        );
        assert_eq!(
            resolve_min_tokens_with(&a, &json!({"context_window": 300000}), None),
            30000
        );
        let _ = fs::remove_dir_all(dir);
    }
}
