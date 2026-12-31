//! 跨 agent 共享的语言漂移判定与连续漂移升级策略（纯函数，无宿主耦合）。
//!
//! 输入/输出均为 JSON，供 Freehand hook-lang、dsh-language-zh、pi 等按需提醒共用；
//! 各宿主只负责读取自己的消息/journal、持久化自己的状态、注入自己的提醒消息。
//! 统一阈值(去代码块与代码式标识符后 CJK+拉丁字母 >= 60 且 CJK 占比 < 30%)与升级节奏
//! (首次即最强提醒；已提醒未恢复时连续漂移每 2 步再提醒；连续 3 步非漂移才复位)。
//! 路径/文件名/蛇形/驼峰/全大写缩写/含数字混合等技术标识符不计入英文占比，
//! 避免中文技术讨论里夹带标识符被误判成英文漂移。

use regex::Regex;
use serde_json::{json, Value};
use std::sync::OnceLock;
use unicode_script::{Script, UnicodeScript};

pub const DRIFT_MIN_LETTERS: usize = 60;
/// 已提醒且尚未恢复时(仍处于漂移状态)的敏感阈值: 短英文句也立刻再提醒。
pub const DRIFT_MIN_LETTERS_CONTINUED: usize = 20;
/// 单条短英文思考至少这么多拉丁字母才计入跨步累计（过滤 OK/Now 之类碎片）。
pub const DRIFT_SHORT_MIN_LETTERS: usize = 8;
/// 短英文累计至少跨这么多步才判漂移（单条碎片不累计成漂移）。
pub const DRIFT_SHORT_MIN_STEPS: i64 = 2;
pub const DRIFT_MAX_CJK_RATIO: f64 = 0.30;
/// 中文句占有效句比例达到此值时，视为「中文叙述夹英文引用」，不算漂移。
pub const DRIFT_MAX_ZH_SENT_SHARE: f64 = 0.25;
/// 句子判为英文句所需的最少拉丁字母数（过滤碎片）。
const EN_SENTENCE_MIN_LETTERS: usize = 15;
/// 含这么多汉字的短句即使夹较多英文术语，也算中文叙述句（避免术语多的中文句被算成英文句）。
const ZH_SENTENCE_MIN_CJK: usize = 6;
/// 上述短中文句的最低 CJK 占比：低于此值说明英文占绝对多数，仍按英文句算。
const ZH_SENTENCE_MIN_RATIO: f64 = 0.15;
pub const DRIFT_ESCALATE_EVERY: i64 = 2;
pub const DRIFT_RECOVER_STREAK: i64 = 3;
/// 段内尾部漂移窗口：整段判中文侧时，末尾连续这么多句全是英文句仍判漂移。
const TAIL_WINDOW_SENTS: usize = 3;

pub fn strip_code(text: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?s)```.*?```|`[^`]*`").unwrap_or_else(|e| panic!("invalid regex: {e}"))
    });
    re.replace_all(text, "").into_owned()
}

/// 单个 token 是否是代码式技术标识符（不计入英文自然语言占比）。
/// 判定：含路径/文件/蛇形/连接符/符号字符，或含数字，或全大写缩写，或驼峰/帕斯卡命名。
pub fn is_tech_token(tok: &str) -> bool {
    let core = tok.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']']);
    if core.is_empty() {
        return false;
    }
    if core.chars().any(|c| {
        matches!(
            c,
            '_' | '/' | '\\' | '@' | '$' | '#' | '=' | '+' | ':' | '~' | '%' | '.' | '-'
        )
    }) {
        return true;
    }
    if core.chars().any(|c| c.is_ascii_digit()) {
        return true;
    }
    let letters: Vec<char> = core.chars().filter(|c| c.is_ascii_alphabetic()).collect();
    if letters.len() >= 2 && letters.iter().all(|c| c.is_ascii_uppercase()) {
        return true;
    }
    core.chars()
        .collect::<Vec<_>>()
        .windows(2)
        .any(|w| w[0].is_ascii_lowercase() && w[1].is_ascii_uppercase())
}

/// 把代码式技术标识符替换成空白：路径、文件名、snake_case/kebab-case、camelCase、
/// 全大写缩写、带数字的混合 token 等。英文自然语言词原样保留。
pub fn strip_tech_tokens(text: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"[A-Za-z0-9_./\\@$#=+:~%\-]+").unwrap_or_else(|e| panic!("invalid regex: {e}"))
    });
    re.replace_all(text, |caps: &regex::Captures| {
        if is_tech_token(&caps[0]) {
            " ".to_string()
        } else {
            caps[0].to_string()
        }
    })
    .into_owned()
}

/// 对已清理(去代码/去技术标识符)的文本统计 (cjk, latin, ratio)。
fn cjk_stats_of(t: &str) -> (usize, usize, f64) {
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

/// 返回 (cjk, latin, ratio)；ratio = cjk / (cjk + latin)，无字母时 1.0。
/// 代码块、行内代码与技术标识符均不参与统计。
pub fn cjk_stats(text: &str) -> (usize, usize, f64) {
    cjk_stats_of(&strip_tech_tokens(&strip_code(text)))
}

/// 句子是否带中文叙述标记（虚词/中文标点）：区分「中文句子夹英文术语」与「中文词+英文词堆砌」。
fn has_zh_narrative(seg: &str) -> bool {
    const ZH_MARKERS: &str = "的了是在和与及或就都也还把被给让对从到为以于之其这那我你他她它们个些有没不要会能可得着过呢吗吧啊呀哦嗯，。、；：！？（）「」《》";
    seg.chars().any(|c| ZH_MARKERS.contains(c))
}

/// 按句子粒度统计「中文叙述句占比」：中文句(cjk 占比 >= 0.5) / 有效句(中文句+英文句)。
/// 中文叙述夹英文引用/术语时该占比高；整段英文思考时接近 0。
fn is_zh_sentence(seg: &str) -> bool {
    let (cjk, _latin, ratio) = cjk_stats_of(seg);
    ratio >= 0.5
        || (cjk >= ZH_SENTENCE_MIN_CJK && ratio >= ZH_SENTENCE_MIN_RATIO && has_zh_narrative(seg))
}

pub fn zh_sentence_share(t: &str) -> f64 {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"[\n。！？；]+|[.!?]\s+").unwrap_or_else(|e| panic!("invalid regex: {e}"))
    });
    let mut zh = 0usize;
    let mut en = 0usize;
    for seg in re.split(t) {
        let (cjk, latin, _ratio) = cjk_stats_of(seg);
        if cjk + latin == 0 {
            continue;
        }
        if is_zh_sentence(seg) {
            zh += 1;
        } else if latin >= EN_SENTENCE_MIN_LETTERS {
            en += 1;
        }
    }
    let total = zh + en;
    if total == 0 {
        0.0
    } else {
        zh as f64 / total as f64
    }
}

/// 段内尾部漂移：末尾连续 TAIL_WINDOW_SENTS 句全是英文句（无中文句），且英文总字母达到阈值。
/// 整段中文占比高时（前中文后英文）整段判定会漏掉尾部，这里补一刀。
fn tail_is_english(t: &str, min_letters: usize) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"[\n。！？；]+|[.!?]\s+").unwrap_or_else(|e| panic!("invalid regex: {e}"))
    });
    let segs: Vec<&str> = re
        .split(t)
        .filter(|seg| {
            let (cjk, latin, _) = cjk_stats_of(seg);
            cjk + latin > 0
        })
        .collect();
    if segs.is_empty() {
        return false;
    }
    let tail = &segs[segs.len().saturating_sub(TAIL_WINDOW_SENTS)..];
    let mut latin_total = 0usize;
    for seg in tail {
        if is_zh_sentence(seg) {
            return false;
        }
        let (_, latin, _) = cjk_stats_of(seg);
        latin_total += latin;
    }
    latin_total >= min_letters
}

pub fn is_drifted(text: &str) -> bool {
    is_drifted_with_min(text, DRIFT_MIN_LETTERS)
}

/// 带最小字母阈值的漂移判定: 已处于漂移状态时用更低阈值, 短英文句也立刻再提醒。
pub fn is_drifted_with_min(text: &str, min_letters: usize) -> bool {
    let t = strip_tech_tokens(&strip_code(text));
    let (cjk, latin, ratio) = cjk_stats_of(&t);
    if cjk + latin < min_letters {
        return false;
    }
    if ratio < DRIFT_MAX_CJK_RATIO && zh_sentence_share(&t) < DRIFT_MAX_ZH_SENT_SHARE {
        return true;
    }
    // 整段判中文侧: 中文叙述夹英文引用不算漂移; 但末尾连续英文句(段内尾部漂移)仍算。
    tail_is_english(&t, min_letters)
}

/// 提醒正文：首次即用最强提示；连续漂移时在标题里带上步数。
/// 不再重复附 SSOT 的 near-hint（`<reasoning-language>` 段常驻纪律，正文已涵盖同义要点）。
/// kind 为 "output" 时按结果输出漂移措辞，其余按思考漂移。
pub fn reminder_text(turns: i64, kind: &str) -> String {
    let what = if kind == "output" {
        "结果输出漂移"
    } else {
        "思考漂移"
    };
    let body = match (turns <= 1, kind == "output") {
        (true, true) => "上一段回复正文用了英文。从下一个字起改用简体中文重写；不复述、不解释，直接给出答案。",
        (true, false) => "上一段思考用了英文。从下一个字起改用简体中文思考，英文工具输出不改变语言，代码/专名照原样；不复述、不解释，直接继续任务。",
        (false, true) => "已连续多步用英文写回复。从下一个字起必须用简体中文；不复述、不解释，直接给出答案。",
        (false, false) => "已连续多步用英文思考。从下一个字起必须用简体中文思考；不复述、不解释，直接继续任务。",
    };
    let head = if turns <= 1 {
        format!("【{what}】")
    } else {
        format!("【连续 {turns} 步{what}】")
    };
    format!("{head}{body}")
}

/// 是否应注入提醒：reminded_before 指此前是否已提醒过且尚未恢复。
pub fn should_inject(reminded_before: bool, consecutive_drift: i64) -> bool {
    let after_first = consecutive_drift.saturating_sub(1);
    !reminded_before
        || (after_first >= DRIFT_ESCALATE_EVERY && after_first % DRIFT_ESCALATE_EVERY == 0)
}

/// 单步 reasoning 的分类：中文侧（含中文夹英文引用）、空/纯代码与碎片、
/// 达到字母阈值的英文漂移、待跨步累计的短英文。
enum StepKind {
    Chinese,
    Empty,
    Drifted,
    Short(usize),
}

fn classify_reasoning(text: &str, min_letters: usize) -> StepKind {
    let t = strip_tech_tokens(&strip_code(text));
    let (cjk, latin, ratio) = cjk_stats_of(&t);
    let total = cjk + latin;
    if total == 0 {
        return StepKind::Empty;
    }
    let whole_chinese =
        ratio >= DRIFT_MAX_CJK_RATIO || zh_sentence_share(&t) >= DRIFT_MAX_ZH_SENT_SHARE;
    if whole_chinese && !tail_is_english(&t, min_letters) {
        return StepKind::Chinese;
    }
    if total >= min_letters {
        return StepKind::Drifted;
    }
    if latin >= DRIFT_SHORT_MIN_LETTERS {
        return StepKind::Short(latin);
    }
    StepKind::Empty
}

fn make_state(
    reminded_turn: Option<i64>,
    consec: i64,
    turn: i64,
    reminders: i64,
    recover_streak: i64,
    short_en: i64,
    short_steps: i64,
) -> Value {
    json!({
        "reminded_turn": reminded_turn,
        "consecutive_drift": consec,
        "last_seen_turn": turn,
        "reminders": reminders,
        "recover_streak": recover_streak,
        "short_en": short_en,
        "short_en_steps": short_steps,
    })
}

fn no_inject(state: Value, reset: bool) -> Value {
    json!({"inject": false, "drifted": false, "text": "", "state": state, "reset": reset})
}

/// 统一策略入口。
///
/// state: `{"reminded_turn": int|null, "consecutive_drift": int, "last_seen_turn": int|null,
/// "reminders": int, "recover_streak": int, "short_en": int, "short_en_steps": int}`
/// input: `{"turn": int, "reasoning": str, "state": state}`
/// 输出: `{"inject": bool, "drifted": bool, "text": str, "state": new_state, "reset": bool}`
pub fn evaluate(input: &Value) -> Value {
    let turn = input.get("turn").and_then(|v| v.as_i64()).unwrap_or(0);
    let reasoning = input
        .get("reasoning")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let kind = input
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("thinking");
    let st = input.get("state").cloned().unwrap_or_else(|| json!({}));
    let last_seen = st.get("last_seen_turn").and_then(|t| t.as_i64());
    if last_seen == Some(turn) {
        return no_inject(st, false);
    }
    let mut consec = st
        .get("consecutive_drift")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let reminded_turn = st.get("reminded_turn").and_then(|t| t.as_i64());
    let reminders = st.get("reminders").and_then(|v| v.as_i64()).unwrap_or(0);
    let recover_streak = st
        .get("recover_streak")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let mut short_en = st.get("short_en").and_then(|v| v.as_i64()).unwrap_or(0);
    let mut short_steps = st
        .get("short_en_steps")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let min_letters = if reminded_turn.is_some() {
        DRIFT_MIN_LETTERS_CONTINUED
    } else {
        DRIFT_MIN_LETTERS
    };
    let drifted = match classify_reasoning(reasoning, min_letters) {
        StepKind::Empty => {
            return no_inject(
                make_state(
                    reminded_turn,
                    consec,
                    turn,
                    reminders,
                    recover_streak,
                    short_en,
                    short_steps,
                ),
                false,
            );
        }
        StepKind::Chinese => false,
        StepKind::Drifted => true,
        StepKind::Short(latin) => {
            short_en += latin as i64;
            short_steps += 1;
            if short_en >= min_letters as i64 && short_steps >= DRIFT_SHORT_MIN_STEPS {
                true
            } else {
                // 仍在累计短英文：不推进恢复、不复位提醒状态。
                return no_inject(
                    make_state(
                        reminded_turn,
                        consec,
                        turn,
                        reminders,
                        0,
                        short_en,
                        short_steps,
                    ),
                    false,
                );
            }
        }
    };
    if !drifted {
        let streak = recover_streak + 1;
        if streak < DRIFT_RECOVER_STREAK {
            return no_inject(
                make_state(reminded_turn, consec, turn, reminders, streak, 0, 0),
                false,
            );
        }
        let had = reminded_turn.is_some() || consec > 0;
        return no_inject(make_state(None, 0, turn, 0, 0, 0, 0), had);
    }
    // 每步只处理一次（last_seen==turn 已早退），漂移就累计；不要求 turn 连续
    // （hook-lang 的 turn 传的是字节偏移 seq，不是步号）。
    consec += 1;
    if should_inject(reminded_turn.is_some(), consec) {
        let text = reminder_text(consec, kind);
        let new_state = make_state(Some(turn), consec, turn, reminders + 1, 0, 0, 0);
        json!({"inject": true, "drifted": true, "text": text, "state": new_state, "reset": false})
    } else {
        // 冷却期内不注入，但保留短英文累计，避免下一句短英文因被清零而漏检。
        let new_state = make_state(
            reminded_turn,
            consec,
            turn,
            reminders,
            0,
            short_en,
            short_steps,
        );
        json!({"inject": false, "drifted": true, "text": "", "state": new_state, "reset": false})
    }
}

/// 共享增量状态机：输入一条新模型输出与上次状态，返回是否提醒与新状态。
/// state: {"turn": int, "reminded_turn": int|null, "consecutive_drift": int,
///         "last_seen_turn": int|null, "reminders": int, "last_text": str}
/// input: {"reasoning": str, "state": state}
/// 输出: {"inject": bool, "drifted": bool, "text": str, "state": new_state, "reset": bool}
pub fn step(input: &Value) -> Value {
    let st = input.get("state").cloned().unwrap_or_else(|| json!({}));
    let reasoning = input
        .get("reasoning")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let turn = st.get("turn").and_then(|v| v.as_i64()).unwrap_or(0) + 1;
    let ev = evaluate(&json!({
        "turn": turn,
        "reasoning": reasoning,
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
        "short_en": out["state"].get("short_en").cloned().unwrap_or(json!(0)),
        "short_en_steps": out["state"].get("short_en_steps").cloned().unwrap_or(json!(0)),
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    // 真实英文漂移样本（含技术标识符，剔除后仍远超 60 字母阈值）
    const DRIFT: &str = "Oops, ed replaced 213,217 and ate the first NEW_BEHAVIOR line; let me restore the file right now and rerun the checks before anything else gets lost.";
    // 极短的英文夹大量标识符：剔除后自然英文不足 60 字母，按设计不判漂移（边界，非误报）。
    const SHORT_DRIFT_WITH_IDENTIFIERS: &str =
        "Check config.json on_session_start apply.py post_bash next.";
    const OK: &str = "我先核对一下状态，再继续修复这个文件的告警。";

    #[test]
    fn escalation_and_reset() {
        let mut st = json!({});
        let mut injected = vec![];
        let mut texts = vec![];
        for turn in 1..=4 {
            let r = evaluate(&json!({"turn": turn, "reasoning": DRIFT, "state": st}));
            assert_eq!(r["drifted"], true);
            if r["inject"] == true {
                injected.push(turn);
                texts.push(r["text"].as_str().unwrap().to_string());
            }
            st = r["state"].clone();
        }
        assert_eq!(injected, vec![1, 3]);
        assert!(texts[0].starts_with("【思考漂移】"));
        assert!(texts[0].contains("从下一个字起改用简体中文思考"));
        assert!(texts[1].starts_with("【连续 3 步思考漂移】"));
        assert!(texts[1].contains("从下一个字起必须用简体中文"));
        let r = evaluate(&json!({"turn": 5, "reasoning": OK, "state": st}));
        assert_eq!(r["reset"], false, "一次非漂移不算恢复");
        assert_eq!(r["state"]["reminded_turn"], 3);
        st = r["state"].clone();
        let r = evaluate(&json!({"turn": 6, "reasoning": OK, "state": st}));
        assert_eq!(r["reset"], false, "两次非漂移仍不算恢复(门槛 3)");
        st = r["state"].clone();
        let r = evaluate(&json!({"turn": 7, "reasoning": OK, "state": st}));
        assert_eq!(r["reset"], true);
        assert_eq!(r["state"]["reminded_turn"], Value::Null);
        st = r["state"].clone();
        let r = evaluate(&json!({"turn": 8, "reasoning": DRIFT, "state": st}));
        assert_eq!(r["inject"], true);
        assert_eq!(r["state"]["reminders"], 1);
    }

    #[test]
    fn step_is_incremental_and_idempotent() {
        let mut st = json!({});
        let mut injected = vec![];
        for i in 1..=7 {
            let r = step(&json!({"reasoning": DRIFT, "state": st}));
            assert_eq!(r["state"]["turn"], i);
            if r["inject"] == true {
                injected.push(i);
            }
            st = r["state"].clone();
        }
        assert_eq!(injected, vec![1, 3, 5, 7]);
        let r = step(&json!({"reasoning": OK, "state": st}));
        assert_eq!(r["reset"], false);
        let r = step(&json!({"reasoning": OK, "state": r["state"].clone()}));
        assert_eq!(r["reset"], false);
        let r = step(&json!({"reasoning": OK, "state": r["state"].clone()}));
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
    fn tech_identifiers_do_not_count_as_english() {
        // 中文技术讨论夹带路径/标识符/驼峰/缩写, 不应判成漂移
        let zh_tech = "hook-lang 不在 config.json 的 hooks 里! config.json 只有 on_session_start 和 apply.py, \
post_bash、post_turn、pre_bash 这几个钩子需要核对。顺便看 Freehand 的 HTTP 接口和 JSON 结构。";
        assert!(!is_drifted(zh_tech), "中文+标识符不应误报");
        assert!(!is_drifted(
            "先看 /Users/lanws/.freehand/config.json 与 session.py 的 load_transcript_if_edited, \
确认 append_note 与 getJSONResponse 的调用点。"
        ));
        // 纯英文自然语言仍应判漂移
        assert!(is_drifted(DRIFT));
        assert!(is_drifted(
            "Let me check the parser again and verify the fallback path in the caller before changing anything."
        ));
        // 英文自然语言夹少量中文仍是漂移
        let mostly_en = format!(
            "{} {}",
            "the quick brown fox jumps over the lazy dog ".repeat(3),
            "中文"
        );
        assert!(is_drifted(&mostly_en));
    }

    #[test]
    fn chinese_narrative_with_english_quotes_is_not_drifted() {
        // 中文叙述夹英文引用/术语: 中文句占比高, 不应判漂移
        let mixed = "我需要回答用户关于压缩门槛的问题。这轮已经抓到了几篇关键材料：Anthropic 官方博客强调 prompt cache 是前缀匹配，compaction 需要用 cache-safe forking，压缩会破坏从摘要开始的前缀复用。WorkOS 文章给出更具体的编码 agent 门槛：默认 reserve 16K 太紧，推荐 contextWindow 320K 和 reserve 64K。\n\
The official documentation says the prompt cache is prefix matched and compaction breaks reuse of the prefix from the summary onward, so keep the system and tool prefix stable.\n\
Let me verify the cache hit rate numbers before I answer the user about the thresholds.\n\
我需要基于证据给出判断，不要泛泛而谈。";
        assert!(!is_drifted(mixed), "中文叙述夹英文引用不应误报");
        assert!(zh_sentence_share(&strip_tech_tokens(&strip_code(mixed))) >= 0.25);
        // 整段英文思考仍应判漂移
        let english =
            "Let me check the parser again. The current implementation seems wrong because it \
drops trailing tokens, and I need to verify how the caller handles the fallback path in that case. \
Then I will run the tests and confirm the behavior before reporting back to the user.";
        assert!(is_drifted(english));
        assert!(zh_sentence_share(&strip_tech_tokens(&strip_code(english))) < 0.25);
    }

    #[test]
    fn chinese_short_sentence_with_many_english_terms_is_not_drifted() {
        // 实测误报样本(Freehand 会话): 中文短句夹多个未加反引号的英文术语
        let mixed = "继续查 pi 的 magpie provider 协议（responses 还是 chat）以及 custom message 的转换。\n\n在 pi 的 bundle 里搜 \"magpie\" 与 \"custom\" 处理。bundle 很大，用 rg 限定。";
        assert!(!is_drifted(mixed), "中文短句夹英文术语不应误报");
        assert!(zh_sentence_share(&strip_tech_tokens(&strip_code(mixed))) >= 0.25);
        // 整段英文仍判漂移
        let english = "Let me check the provider protocol and the custom message conversion in the bundle first, then search the routing table for the custom handler before I change anything.";
        assert!(is_drifted(english));
    }

    #[test]
    fn tail_english_after_chinese_narrative_is_drifted() {
        // 实测样本(Freehand 会话): 前面中文叙述占多数, 末尾连续英文句整段占比被稀释成 0.3 边缘。
        let tail = "可以给个建议：如果确实想缓解，可以在切换点注入一条近因提醒，因为切换是明确的边界事件，注入一次成本极低。但数据显示第 1 条不高，所以效果可能有限；漂移主要在第 2-10 条。\n\n\
先回答，然后问是否要记入记忆或做实验。\n\n\
另外还要清理 /tmp/lang-ab。\n\n\
Let me write the answer with data.\n\n\
Let me also double-check the numbers: the switch rate is 16.1 percent and the baseline is 12.4 percent, which is worth a brief mention.\n\n\
Also: the drift detection in my analysis used empty-state evaluate, which is a bit different from the production state machine. Minor caveat, worth a brief mention.\n\n\
Let me clean up tmp and answer.";
        assert!(is_drifted(tail), "前中文后英文的段内尾部漂移应判漂移");
        // 末尾仍有中文句(中文叙述夹英文引用)不应误报
        let quoted = format!(
            "{}。\n{}。",
            "我先说明一下结论", "Let me verify the parser again before changing anything at all"
        );
        assert!(!is_drifted(&quoted), "末尾仍有中文句不算尾部漂移");
        // 末尾只是短英文碎片不应误报
        let short_tail =
            "前面是一段很长的中文思考内容，说明为什么这样做以及这样做的依据和取舍。\n\nFine.";
        assert!(!is_drifted(short_tail), "短英文碎片不算尾部漂移");
    }

    #[test]
    fn short_english_accumulates_across_steps() {
        let short_en = "Let me check the hook now.";
        // 单条短英文不判漂移，但累计进状态
        let r = evaluate(&json!({"turn": 1, "reasoning": short_en, "state": {}}));
        assert_eq!(r["drifted"], false);
        assert_eq!(r["inject"], false);
        assert!(r["state"]["short_en"].as_i64().unwrap_or(0) > 0);
        let st = r["state"].clone();
        // 连续两条累计不足 60 仍不触发
        let r = evaluate(&json!({"turn": 2, "reasoning": short_en, "state": st}));
        assert_eq!(r["drifted"], false);
        let st = r["state"].clone();
        // 第三条累计 >= 60 且跨 >= 2 步 -> 触发首次提醒
        let r = evaluate(&json!({"turn": 3, "reasoning": short_en, "state": st}));
        assert_eq!(r["drifted"], true);
        assert_eq!(r["inject"], true);
        assert_eq!(r["state"]["short_en"], 0);
    }

    #[test]
    fn short_english_resets_on_chinese_and_ignores_fragments() {
        let short_en = "Let me check the hook now.";
        let mut st = json!({});
        for turn in 1..=2 {
            let r = evaluate(&json!({"turn": turn, "reasoning": short_en, "state": st}));
            st = r["state"].clone();
        }
        // 中文行清零累计，短英文重新从零累计
        let r = evaluate(&json!({"turn": 3, "reasoning": OK, "state": st}));
        assert_eq!(r["state"]["short_en"], 0);
        st = r["state"].clone();
        let r = evaluate(&json!({"turn": 4, "reasoning": "OK.", "state": st}));
        assert_eq!(r["state"]["short_en"], 0);
        st = r["state"].clone();
        let r = evaluate(&json!({"turn": 5, "reasoning": short_en, "state": st}));
        assert_eq!(r["drifted"], false, "碎片不累计也不触发");
        assert!(r["state"]["short_en"].as_i64().unwrap_or(0) > 0);
    }

    #[test]
    fn continued_drift_catches_short_english_across_steps() {
        let short_en = "Now run tests.";
        let r = evaluate(&json!({"turn": 1, "reasoning": DRIFT, "state": {}}));
        assert_eq!(r["inject"], true);
        let st = r["state"].clone();
        // 已提醒状态下阈值 20：第一条短英文累计但不足两步不触发
        let r = evaluate(&json!({"turn": 2, "reasoning": short_en, "state": st}));
        assert_eq!(r["drifted"], false);
        let st = r["state"].clone();
        // 第二条累计 >= 20 且跨两步 -> 判漂移，2 步冷却后重新提醒
        let r = evaluate(&json!({"turn": 3, "reasoning": short_en, "state": st}));
        assert_eq!(r["drifted"], true);
        assert_eq!(r["inject"], false);
        let st = r["state"].clone();
        let r = evaluate(&json!({"turn": 4, "reasoning": short_en, "state": st}));
        assert_eq!(r["inject"], true);
        assert!(r["text"]
            .as_str()
            .unwrap()
            .starts_with("【连续 3 步思考漂移】"));
    }

    #[test]
    fn short_drift_below_letter_threshold_is_not_drifted() {
        // 记录边界：剔除标识符后自然英文不足 60 字母时不再提醒，避免碎片噪音。
        assert!(!is_drifted(SHORT_DRIFT_WITH_IDENTIFIERS));
    }

    #[test]
    fn continued_drift_uses_sensitive_threshold() {
        let short_en = "Step 2: count its lines now please.";
        // 未提醒状态下: 短英文不判漂移
        let r = evaluate(&json!({"turn": 1, "reasoning": short_en, "state": {}}));
        assert_eq!(r["drifted"], false);
        // 首次提醒后 2 步冷却内：短英文仍判漂移但不重复注入
        let r = evaluate(&json!({"turn": 1, "reasoning": DRIFT, "state": {}}));
        assert_eq!(r["inject"], true);
        let st = r["state"].clone();
        let r = evaluate(&json!({"turn": 2, "reasoning": short_en, "state": st}));
        assert_eq!(r["drifted"], true);
        assert_eq!(r["inject"], false);
        let st = r["state"].clone();
        let r = evaluate(&json!({"turn": 3, "reasoning": short_en, "state": st}));
        assert_eq!(r["inject"], true);
        assert!(r["text"]
            .as_str()
            .unwrap()
            .starts_with("【连续 3 步思考漂移】"));
    }

    #[test]
    fn tech_token_classifier() {
        for t in [
            "config.json",
            "on_session_start",
            "append_note",
            "loadTranscript",
            "HTTP",
            "UTF8",
            "/Users/lanws/x",
            "foo-bar",
            "v0.26.0",
        ] {
            assert!(is_tech_token(t), "{t} 应识别为技术标识符");
        }
        for t in ["hello", "Thinking", "drift", "the"] {
            assert!(!is_tech_token(t), "{t} 不应识别为技术标识符");
        }
    }

    #[test]
    fn output_kind_uses_output_wording() {
        let r = step(&json!({"reasoning": DRIFT, "state": {}, "kind": "output"}));
        let text = r["text"].as_str().unwrap();
        assert!(text.starts_with("【结果输出漂移】"));
        assert!(text.contains("从下一个字起改用简体中文重写"));
        assert!(!text.contains("内部推理"));
        let r = step(&json!({"reasoning": DRIFT, "state": {}}));
        assert!(r["text"].as_str().unwrap().starts_with("【思考漂移】"));
    }
}
