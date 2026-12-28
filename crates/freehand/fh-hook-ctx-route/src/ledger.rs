//! 运行时台账 / 策略配置 / 会话状态 / 试探（原版 route.py 已退役，见 ADR 0008）。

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

/// ctx-route 台账状态锁（与 output-ledger 共用）。
fn state_lock_path() -> PathBuf {
    home().join(".freehand/state/ctx-route/.state.lock")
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
    // 策略源已收归 context-mode/route.json（fhctx wrapper 与 fhctx 共享同一份）；
    // 旧路径 ~/.freehand/hooks/ctx-route.json 作为兼容回退保留读取。
    let primary = home().join(".freehand/context-mode/route.json");
    if primary.exists() {
        return primary;
    }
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
    h.finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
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

fn cfg_int(cfg: &Map<String, Value>, key: &str, default: i64) -> i64 {
    match cfg.get(key) {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(default),
        Some(Value::Bool(b)) => i64::from(*b),
        _ => default,
    }
}

/// 单次读取策略配置；环境变量优先于配置文件。
pub fn policy() -> (bool, i64, i64, i64) {
    let cfg = load_route_config();
    let probation = match std::env::var("FH_CTX_PROBATION") {
        Ok(v) => !env_flag_off(&v),
        Err(_) => cfg
            .get("probation")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    };
    let int_opt = |key: &str, cfg_key: &str, default: i64| {
        std::env::var(key)
            .ok()
            .and_then(|v| v.trim().parse::<i64>().ok())
            .unwrap_or_else(|| cfg_int(&cfg, cfg_key, default))
    };
    (
        probation,
        int_opt("FH_CTX_MAX_PROBATION", "max_probation", 0),
        int_opt("FH_CTX_OUTPUT_BUDGET", "output_budget", 40000),
        int_opt("FH_CTX_COMMAND_PROBATION", "command_probation", 0),
    )
}

pub fn load_state() -> Map<String, Value> {
    std::fs::read_to_string(state_path())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn with_state_lock<T>(f: impl FnOnce() -> T) -> T {
    // 锁不可用时仍执行判定，仅退化为无锁（与原版 observational 语义一致）。
    let _lock = StateLock::acquire_at(&state_lock_path()).ok();
    f()
}

fn save_state_unlocked(state: &Map<String, Value>) {
    if let Ok(text) = serde_json::to_string(&Value::Object(state.clone())) {
        let _ = at_core::tmpfile::atomic_write(&state_path(), text.as_bytes());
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
    with_state_lock(|| {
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
        save_state_unlocked(&state);
        true
    })
}

/// 脚本类风险是否放行。
pub fn script_allows(command: &str, session: Option<&str>) -> bool {
    let (probation, max_prob, output_budget, _) = policy();
    let ent = session_entry(session);
    let over_budget = !ent.is_empty()
        && ent
            .get("output_bytes")
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            >= output_budget;
    let verdict = ledger_verdict(command);
    if let Some(v) = verdict {
        if !v {
            return false;
        }
        return !over_budget;
    }
    if !probation {
        return false;
    }
    if over_budget {
        return false;
    }
    let sid = match session {
        Some(s) if !s.is_empty() => s,
        _ => return true,
    };
    with_state_lock(|| {
        let mut state = load_state();
        let mut entry = state
            .get(sid)
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        let used = entry
            .get("probation_used")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if used >= max_prob {
            return false;
        }
        entry.insert("probation_used".to_string(), Value::from(used + 1));
        entry.insert("ts".to_string(), Value::from(now_iso()));
        state.insert(sid.to_string(), Value::Object(entry));
        save_state_unlocked(&state);
        true
    })
}
