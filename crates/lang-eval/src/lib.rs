//! 跨 agent 共享的语言漂移判定与连续漂移升级策略（纯函数，无宿主耦合）。
//!
//! 输入/输出均为 JSON，供 Freehand hook-lang、dsh-language-zh、pi 等按需提醒共用；
//! 各宿主只负责读取自己的消息/journal、持久化自己的状态、注入自己的提醒消息。
//! 统一阈值(去代码块后 CJK+拉丁字母 >= 60 且 CJK 占比 < 30%)与升级节奏
//! (首次即最强提醒；之后每步漂移立刻再提醒；连续 2 步非漂移才复位)。

use regex::Regex;
use serde_json::{json, Value};
use std::sync::OnceLock;
use unicode_script::{Script, UnicodeScript};

pub const DRIFT_MIN_LETTERS: usize = 60;
pub const DRIFT_MAX_CJK_RATIO: f64 = 0.30;
pub const DRIFT_ESCALATE_EVERY: i64 = 1;
pub const DRIFT_RECOVER_STREAK: i64 = 2;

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

/// 提醒正文：首次即用最强提示；连续漂移时在标题里带上步数。
/// 不再重复附 SSOT 的 near-hint（`<reasoning-language>` 段常驻纪律，正文已涵盖同义要点）。
/// kind 为 "output" 时按结果输出漂移措辞，其余按思考漂移。
pub fn reminder_text(turns: i64, _base: &str, kind: &str) -> String {
    let what = if kind == "output" {
        "结果输出漂移"
    } else {
        "思考漂移"
    };
    let tail = if kind == "output" {
        "回复正文用了英文，请立即改用简体中文回复。"
    } else {
        "内部推理用了英文，请立即改用简体中文思考。"
    };
    if turns <= 1 {
        format!("【{what}】{tail}")
    } else {
        format!("【连续 {turns} 步{what}】{tail}")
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
    let kind = input
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("thinking");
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
        let recover_streak = st
            .get("recover_streak")
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            + 1;
        if recover_streak < DRIFT_RECOVER_STREAK {
            let new_state = json!({
                "reminded_turn": reminded_turn,
                "consecutive_drift": consec,
                "last_seen_turn": turn,
                "reminders": reminders,
                "recover_streak": recover_streak,
            });
            return json!({"inject": false, "drifted": false, "text": "", "state": new_state, "reset": false});
        }
        let had = reminded_turn.is_some() || consec > 0;
        let new_state = json!({"reminded_turn": null, "consecutive_drift": 0, "last_seen_turn": turn, "reminders": 0, "recover_streak": 0});
        return json!({"inject": false, "drifted": false, "text": "", "state": new_state, "reset": had});
    }
    // 每步只处理一次（last_seen==turn 已早退），漂移就累计；不要求 turn 连续
    // （hook-lang 的 turn 传的是字节偏移 seq，不是步号）。
    consec += 1;
    if should_inject(reminded_turn.is_some(), consec) {
        let text = reminder_text(consec, base, kind);
        let new_state = json!({
            "reminded_turn": turn,
            "consecutive_drift": consec,
            "last_seen_turn": turn,
            "reminders": reminders + 1,
            "recover_streak": 0,
        });
        json!({"inject": true, "drifted": true, "text": text, "state": new_state, "reset": false})
    } else {
        let new_state = json!({
            "reminded_turn": reminded_turn,
            "consecutive_drift": consec,
            "last_seen_turn": turn,
            "reminders": reminders,
            "recover_streak": 0,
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
    let ev = evaluate(&json!({
        "turn": turn,
        "reasoning": reasoning,
        "base_hint": base,
        "state": st,
        "kind": input.get("kind").cloned().unwrap_or(Value::Null),
    }));
    let mut out = ev;
    out["state"] = json!({
        "turn": turn,
        "reminded_turn": out["state"].get("reminded_turn").cloned().unwrap_or(Value::Null),
        "consecutive_drift": out["state"].get("consecutive_drift").cloned().unwrap_or(json!(0)),
        "last_seen_turn": turn,
        "reminders": out["state"].get("reminders").cloned().unwrap_or(json!(0)),
        "recover_streak": out["state"].get("recover_streak").cloned().unwrap_or(json!(0)),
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
        let mut texts = vec![];
        for turn in 1..=4 {
            let r = evaluate(
                &json!({"turn": turn, "reasoning": DRIFT, "base_hint": "中文", "state": st}),
            );
            assert_eq!(r["drifted"], true);
            if r["inject"] == true {
                injected.push(turn);
                texts.push(r["text"].as_str().unwrap().to_string());
            }
            st = r["state"].clone();
        }
        assert_eq!(injected, vec![1, 2, 3, 4]);
        assert!(texts[0].starts_with("【思考漂移】内部推理用了英文，请立即改用简体中文思考。"));
        assert!(
            texts[1].starts_with("【连续 2 步思考漂移】内部推理用了英文，请立即改用简体中文思考。")
        );
        let r = evaluate(&json!({"turn": 5, "reasoning": OK, "base_hint": "中文", "state": st}));
        assert_eq!(r["reset"], false, "一次非漂移不算恢复");
        assert_eq!(r["state"]["reminded_turn"], 4);
        st = r["state"].clone();
        let r = evaluate(&json!({"turn": 6, "reasoning": OK, "base_hint": "中文", "state": st}));
        assert_eq!(r["reset"], true);
        assert_eq!(r["state"]["reminded_turn"], Value::Null);
        st = r["state"].clone();
        let r = evaluate(&json!({"turn": 7, "reasoning": DRIFT, "base_hint": "中文", "state": st}));
        assert_eq!(r["inject"], true);
        assert_eq!(r["state"]["reminders"], 1);
    }

    #[test]
    fn step_is_incremental_and_idempotent() {
        let mut st = json!({});
        let mut injected = vec![];
        for i in 1..=7 {
            let r = step(&json!({"reasoning": DRIFT, "base_hint": "中文", "state": st}));
            assert_eq!(r["state"]["turn"], i);
            if r["inject"] == true {
                injected.push(i);
            }
            st = r["state"].clone();
        }
        assert_eq!(injected, vec![1, 2, 3, 4, 5, 6, 7]);
        let r = step(&json!({"reasoning": OK, "base_hint": "中文", "state": st}));
        assert_eq!(r["reset"], false);
        let r = step(&json!({"reasoning": OK, "base_hint": "中文", "state": r["state"].clone()}));
        assert_eq!(r["reset"], true);
    }

    #[test]
    fn code_is_exempt_from_drift() {
        assert!(!is_drifted(
            "```python\nprint('hello world')\n``` 中文思考照常继续。"
        ));
        assert!(is_drifted(DRIFT));
        assert!(!is_drifted(OK));
        let mixed = format!("{} {}", "中文".repeat(10), "alpha ".repeat(20));
        assert!(is_drifted(&mixed), "CJK 占比 10%-30% 的混写也算漂移");
    }

    #[test]
    fn output_kind_uses_output_wording() {
        let r =
            step(&json!({"reasoning": DRIFT, "base_hint": "中文", "state": {}, "kind": "output"}));
        let text = r["text"].as_str().unwrap();
        assert!(text.starts_with("【结果输出漂移】回复正文用了英文，请立即改用简体中文回复。"));
        assert!(!text.contains("内部推理"));
        let r = step(&json!({"reasoning": DRIFT, "base_hint": "中文", "state": {}}));
        assert!(r["text"].as_str().unwrap().starts_with("【思考漂移】"));
    }
}
