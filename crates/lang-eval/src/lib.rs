//! 跨 agent 共享的语言漂移判定与连续漂移升级策略（纯函数，无宿主耦合）。
//!
//! 输入/输出均为 JSON，供 Freehand hook-lang、dsh-language-zh、pi 等按需提醒共用；
//! 各宿主只负责读取自己的消息/journal、持久化自己的状态、注入自己的提醒消息。
//! 统一阈值(去代码块后 CJK+拉丁字母 >= 60 且 CJK 占比 < 10%)与升级节奏
//! (首次提醒；之后连续漂移每 2 轮升级重发；读到中文 reasoning 复位)。

use regex::Regex;
use serde_json::{json, Value};
use std::sync::OnceLock;
use unicode_script::{Script, UnicodeScript};

pub const DRIFT_MIN_LETTERS: usize = 60;
pub const DRIFT_MAX_CJK_RATIO: f64 = 0.10;
pub const DRIFT_ESCALATE_EVERY: i64 = 2;

pub fn strip_code(text: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?s)```.*?```|`[^`]*`").unwrap_or_else(|e| panic!("invalid regex: {e}"))
    });
    re.replace_all(text, "").into_owned()
}

/// 返回 (cjk, latin, ratio)；ratio = cjk / (cjk + latin)，无字母时 1.0。
pub fn cjk_stats(text: &str) -> (usize, usize, f64) {
    let t = strip_code(text);
    let mut cjk = 0usize;
    let mut latin = 0usize;
    for ch in t.chars() {
        if ch.script() == Script::Han {
            cjk += 1;
        } else if ch.is_ascii_alphabetic() {
            latin += 1;
        }
    }
    let n = cjk + latin;
    (cjk, latin, if n == 0 { 1.0 } else { cjk as f64 / n as f64 })
}

pub fn is_drifted(text: &str) -> bool {
    let (cjk, latin, ratio) = cjk_stats(text);
    cjk + latin >= DRIFT_MIN_LETTERS && ratio < DRIFT_MAX_CJK_RATIO
}

/// 提醒正文：首次用 base，连续漂移升级时叠加中文强制提示。
pub fn reminder_text(turns: i64, base: &str) -> String {
    if turns <= 1 {
        base.to_string()
    } else {
        format!(
            "【连续 {turns} 轮检测到英文思考漂移】请立即停止英文内部推理，全程用简体中文思考并回复；这是自动提醒，无需人工打断。\n{base}"
        )
    }
}

/// 是否应注入提醒：reminded_before 指此前是否已提醒过且尚未恢复。
pub fn should_inject(reminded_before: bool, consecutive_drift: i64) -> bool {
    let after_first = consecutive_drift.saturating_sub(1);
    !reminded_before
        || (after_first >= DRIFT_ESCALATE_EVERY && after_first % DRIFT_ESCALATE_EVERY == 0)
}

/// 统一策略入口。
///
/// state: `{"reminded_turn": int|null, "consecutive_drift": int, "last_seen_turn": int|null, "reminders": int}`
/// input: `{"turn": int, "reasoning": str, "base_hint": str, "state": state}`
/// 输出: `{"inject": bool, "drifted": bool, "text": str, "state": new_state, "reset": bool}`
pub fn evaluate(input: &Value) -> Value {
    let turn = input.get("turn").and_then(|v| v.as_i64()).unwrap_or(0);
    let reasoning = input
        .get("reasoning")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let base = input
        .get("base_hint")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let st = input.get("state").cloned().unwrap_or_else(|| json!({}));
    let last_seen = st.get("last_seen_turn").and_then(|t| t.as_i64());
    if last_seen == Some(turn) {
        return json!({"inject": false, "drifted": false, "text": "", "state": st, "reset": false});
    }
    let mut consec = st
        .get("consecutive_drift")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let reminded_turn = st.get("reminded_turn").and_then(|t| t.as_i64());
    let reminders = st.get("reminders").and_then(|v| v.as_i64()).unwrap_or(0);
    if !is_drifted(reasoning) {
        let had = reminded_turn.is_some() || consec > 0;
        let new_state = if had {
            json!({"reminded_turn": null, "consecutive_drift": 0, "last_seen_turn": turn, "reminders": 0})
        } else {
            json!({"reminded_turn": null, "consecutive_drift": 0, "last_seen_turn": turn, "reminders": 0})
        };
        return json!({"inject": false, "drifted": false, "text": "", "state": new_state, "reset": had});
    }
    consec = if last_seen.is_some_and(|l| turn == l + 1) {
        consec + 1
    } else {
        1
    };
    if should_inject(reminded_turn.is_some(), consec) {
        let text = reminder_text(consec, base);
        let new_state = json!({
            "reminded_turn": turn,
            "consecutive_drift": consec,
            "last_seen_turn": turn,
            "reminders": reminders + 1,
        });
        json!({"inject": true, "drifted": true, "text": text, "state": new_state, "reset": false})
    } else {
        let new_state = json!({
            "reminded_turn": reminded_turn,
            "consecutive_drift": consec,
            "last_seen_turn": turn,
            "reminders": reminders,
        });
        json!({"inject": false, "drifted": true, "text": "", "state": new_state, "reset": false})
    }
}

/// 共享增量状态机：输入一条新模型输出与上次状态，返回是否提醒与新状态。
/// state: {"turn": int, "reminded_turn": int|null, "consecutive_drift": int,
///         "last_seen_turn": int|null, "reminders": int, "last_text": str}
/// input: {"reasoning": str, "base_hint": str, "state": state}
/// 输出: {"inject": bool, "drifted": bool, "text": str, "state": new_state, "reset": bool}
pub fn step(input: &Value) -> Value {
    let st = input.get("state").cloned().unwrap_or_else(|| json!({}));
    let reasoning = input
        .get("reasoning")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let base = input
        .get("base_hint")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let turn = st.get("turn").and_then(|v| v.as_i64()).unwrap_or(0) + 1;
    let ev =
        evaluate(&json!({"turn": turn, "reasoning": reasoning, "base_hint": base, "state": st}));
    let mut out = ev;
    out["state"] = json!({
        "turn": turn,
        "reminded_turn": out["state"].get("reminded_turn").cloned().unwrap_or(Value::Null),
        "consecutive_drift": out["state"].get("consecutive_drift").cloned().unwrap_or(json!(0)),
        "last_seen_turn": turn,
        "reminders": out["state"].get("reminders").cloned().unwrap_or(json!(0)),
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    const DRIFT: &str = "Oops, ed replaced 213,217 and ate the first NEW_BEHAVIOR line; let me restore the file right now.";
    const OK: &str = "我先核对一下状态，再继续修复这个文件的告警。";

    #[test]
    fn escalation_and_reset() {
        let mut st = json!({});
        let mut injected = vec![];
        for turn in 1..=4 {
            let r = evaluate(
                &json!({"turn": turn, "reasoning": DRIFT, "base_hint": "中文", "state": st}),
            );
            assert_eq!(r["drifted"], true);
            if r["inject"] == true {
                injected.push(turn);
            }
            st = r["state"].clone();
        }
        assert_eq!(injected, vec![1, 3]);
        let r = evaluate(&json!({"turn": 5, "reasoning": OK, "base_hint": "中文", "state": st}));
        assert_eq!(r["reset"], true);
        assert_eq!(r["state"]["reminded_turn"], Value::Null);
        st = r["state"].clone();
        let r = evaluate(&json!({"turn": 6, "reasoning": DRIFT, "base_hint": "中文", "state": st}));
        assert_eq!(r["inject"], true);
        assert_eq!(r["state"]["reminders"], 1);
    }

    #[test]
    fn step_is_incremental_and_idempotent() {
        let mut st = json!({});
        let mut injected = vec![];
        for i in 1..=4 {
            let r = step(&json!({"reasoning": DRIFT, "base_hint": "中文", "state": st}));
            assert_eq!(r["state"]["turn"], i);
            if r["inject"] == true {
                injected.push(i);
            }
            st = r["state"].clone();
        }
        assert_eq!(injected, vec![1, 3]);
        let r = step(&json!({"reasoning": OK, "base_hint": "中文", "state": st}));
        assert_eq!(r["reset"], true);
    }

    #[test]
    fn code_is_exempt_from_drift() {
        assert!(!is_drifted(
            "```python\nprint('hello world')\n``` 中文思考照常继续。"
        ));
        assert!(is_drifted(DRIFT));
        assert!(!is_drifted(OK));
    }
}
