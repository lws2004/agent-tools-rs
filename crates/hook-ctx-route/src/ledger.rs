//! 运行时台账 / 策略配置 / 会话状态 / 试探（等价 route.py 的台账与状态函数群）。

use at_core::re;
use at_core::state::StateLock;
use at_core::timefmt::now_iso;
use fancy_regex::Regex;
use serde_json::{Map, Value};
use sha1::{Digest, Sha1};
use std::path::PathBuf;
use std::sync::LazyLock;

pub const LEDGER_EXACT_MAX: u64 = 20000;
pub const LEDGER_SHAPE_MAX: u64 = 2000;
pub const LEDGER_SHAPE_MIN_N: u64 = 2;

static SHAPE_SQ: LazyLock<Regex> = LazyLock::new(|| re::compile(r"'(?:[^'\\]|\\.)*'"));
static SHAPE_DQ: LazyLock<Regex> = LazyLock::new(|| re::compile(r#""(?:[^"\\]|\\.)*""#));
static SHAPE_NUM: LazyLock<Regex> = LazyLock::new(|| re::compile(r"\b\d+\b"));
static SHAPE_WS: LazyLock<Regex> = LazyLock::new(|| re::compile(r"\s+"));

fn home() -> PathBuf {
    PathBuf::from(at_core::pathutil::home())
}

fn env_path(key: &str, default: PathBuf) -> PathBuf {
    match std::env::var(key) {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => default,
    }
}

pub fn ledger_path() -> PathBuf {
    env_path(
        "FH_CTX_LEDGER",
        home().join(".freehand/state/ctx-route/output-ledger.json"),
    )
}

pub fn state_path() -> PathBuf {
    env_path(
        "FH_CTX_STATE",
        home().join(".freehand/state/ctx-route/session-state.json"),
    )
}

pub fn cfg_path() -> PathBuf {
    home().join(".freehand/hooks/ctx-route.json")
}

fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

pub fn shape(command: &str) -> String {
    let mut s = re::replace_all(&SHAPE_SQ, command, "<s>");
    s = re::replace_all(&SHAPE_DQ, &s, "<s>");
    s = re::replace_all(&SHAPE_NUM, &s, "<n>");
    s = re::replace_all(&SHAPE_WS, &s, " ");
    truncate_chars(s.trim(), 400)
}

fn sha1_hex(s: &str) -> String {
    let mut h = Sha1::new();
    h.update(s.as_bytes());
    format!("{:x}", h.finalize())
}

/// True=此前实测输出小可放行, False=实测过大须拦, None=没有样本。
pub fn ledger_verdict(command: &str) -> Option<bool> {
    let text = std::fs::read_to_string(ledger_path()).ok()?;
    let data: Value = serde_json::from_str(&text).ok()?;
    let obj = data.as_object()?;
    let exact_key = format!("exact:{}", sha1_hex(command));
    if let Some(exact) = obj.get(&exact_key) {
        let bad = exact.get("bad").and_then(|v| v.as_bool()).unwrap_or(false);
        if bad {
            return Some(false);
        }
        let max = exact
            .get("max")
            .and_then(|v| v.as_u64())
            .unwrap_or(1u64 << 30);
        return Some(max <= LEDGER_EXACT_MAX);
    }
    let shape_key = format!("shape:{}", sha1_hex(&shape(command)));
    if let Some(similar) = obj.get(&shape_key) {
        let n = similar.get("n").and_then(|v| v.as_u64()).unwrap_or(0);
        if n >= LEDGER_SHAPE_MIN_N {
            let bad = similar
                .get("bad")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if bad {
                return Some(false);
            }
            let max = similar
                .get("max")
                .and_then(|v| v.as_u64())
                .unwrap_or(1u64 << 30);
            return Some(max <= LEDGER_SHAPE_MAX);
        }
    }
    None
}

pub fn load_route_config() -> Map<String, Value> {
    std::fs::read_to_string(cfg_path())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn env_flag_off(v: &str) -> bool {
    let s = v.trim().to_lowercase();
    s.is_empty() || matches!(s.as_str(), "0" | "false" | "off" | "no")
}

/// 首跑试探总闸; 真正允许几次由 max_probation 决定。
pub fn probation_enabled() -> bool {
    if let Ok(env) = std::env::var("FH_CTX_PROBATION") {
        return !env_flag_off(&env);
    }
    load_route_config()
        .get("probation")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn env_int(key: &str) -> Option<i64> {
    std::env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
}

fn cfg_int(cfg: &Map<String, Value>, key: &str, default: i64) -> i64 {
    match cfg.get(key) {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(default),
        Some(Value::Bool(b)) => {
            if *b {
                1
            } else {
                0
            }
        }
        _ => default,
    }
}

pub fn max_probation() -> i64 {
    if let Some(v) = env_int("FH_CTX_MAX_PROBATION") {
        return v;
    }
    cfg_int(&load_route_config(), "max_probation", 0)
}

pub fn output_budget() -> i64 {
    if let Some(v) = env_int("FH_CTX_OUTPUT_BUDGET") {
        return v;
    }
    cfg_int(&load_route_config(), "output_budget", 40000)
}

pub fn command_probation() -> i64 {
    if let Some(v) = env_int("FH_CTX_COMMAND_PROBATION") {
        return v;
    }
    cfg_int(&load_route_config(), "command_probation", 0)
}

pub fn load_state() -> Map<String, Value> {
    std::fs::read_to_string(state_path())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

pub fn save_state(state: &Map<String, Value>) {
    let _lock = match StateLock::acquire() {
        Ok(l) => l,
        Err(_) => return,
    };
    let path = state_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("tmp");
    if let Ok(text) = serde_json::to_string(&Value::Object(state.clone())) {
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

pub fn session_entry(session: Option<&str>) -> Map<String, Value> {
    let sid = match session {
        Some(s) if !s.is_empty() => s,
        _ => return Map::new(),
    };
    load_state()
        .get(sid)
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// 普通命令族按形状试探：同一 shape 首次放行一次，之后由台账裁决。
pub fn shape_probe_allow(command: &str, session: Option<&str>, limit: i64) -> bool {
    if limit <= 0 {
        return false;
    }
    let sid = match session {
        Some(s) if !s.is_empty() => s,
        _ => return true,
    };
    let shape_key = shape(command);
    let mut state = load_state();
    let mut entry = state
        .get(sid)
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let mut probed = entry
        .get("shape_probed")
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    if probed.contains_key(&shape_key) {
        return false;
    }
    probed.insert(shape_key, Value::from(now_iso()));
    entry.insert("shape_probed".to_string(), Value::Object(probed));
    entry.insert("ts".to_string(), Value::from(now_iso()));
    state.insert(sid.to_string(), Value::Object(entry));
    save_state(&state);
    true
}

/// 脚本类风险是否放行。
pub fn script_allows(command: &str, session: Option<&str>) -> bool {
    let ent = session_entry(session);
    let over_budget = !ent.is_empty()
        && ent
            .get("output_bytes")
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            >= output_budget();
    let verdict = ledger_verdict(command);
    if let Some(v) = verdict {
        if !v {
            return false;
        }
        return !over_budget;
    }
    if !probation_enabled() {
        return false;
    }
    if over_budget {
        return false;
    }
    let sid = match session {
        Some(s) if !s.is_empty() => s,
        _ => return true,
    };
    let mut state = load_state();
    let mut entry = state
        .get(sid)
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let used = entry
        .get("probation_used")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if used >= max_probation() {
        return false;
    }
    entry.insert("probation_used".to_string(), Value::from(used + 1));
    entry.insert("ts".to_string(), Value::from(now_iso()));
    state.insert(sid.to_string(), Value::Object(entry));
    save_state(&state);
    true
}
