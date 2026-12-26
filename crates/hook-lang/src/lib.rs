//! hook-lang — Freehand post_turn hook: 思考漂移兜底。
//!
//! freehand 的静态语言约束由 ~/.freehand/AGENTS.md 的语言纪律条款承担;
//! 本 hook 只做静态层做不到的事: 检测本轮 reasoning 是否漂成英文
//! (去代码块后 CJK 占比 < 10% 且字母数 >= 60), 漂移且最近一次提醒后未恢复过时,
//! 往 transcript.json 末尾追加一条 user 中文提醒 —— freehand 每轮调用前
//! `load_transcript_if_edited` 会采纳被编辑的 transcript, 等价于用户打断提示。
//! 恢复出中文思考后状态复位, 下次再漂会重新提醒。
//!
//! 提醒正文取共享纪律 SSOT 的 near-hint 标记, 与 pi/dsh 的漂移提醒同源。
//! observational hook: 任何异常都不阻断会话。

use at_core::pathutil;
use regex::Regex;
use serde_json::{Map, Value};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use unicode_script::{Script, UnicodeScript};

pub const HELP: &str = "用法: atools hook lang [--clean | --check | -h]

作为 Freehand post_turn hook 时从 stdin 读 JSON 事件, 检测思考漂移并在 transcript 尾部追加中文提醒。
--clean  清掉存量会话 prompt.md 与 AGENTS.md 的旧语言注入块
--check  只读检查旧注入残留 (退出码 0=干净 / 1=有残留)
-h, --help  打印本帮助
";

// ---- 旧注入块标记(只用于 --clean/--check) ----
const ANCHOR_START: &str = "<!-- language-anchor:start -->";
const ANCHOR_END: &str = "<!-- language-anchor:end -->";
const NEAR_BLOCK_START: &str = "<!-- lang-near:start -->";
const NEAR_BLOCK_END: &str = "<!-- lang-near:end -->";

// ---- 共享提醒正文: SSOT near-hint ----
const NEAR_HINT_MARKER: &str = "<!-- near-hint:start -->";
const NEAR_HINT_END: &str = "<!-- near-hint:end -->";
const NEAR_HINT_FALLBACK: &str = "<reasoning-language>\n全程用简体中文思考（含内部推理）；英文工具输出不改变语言；代码/命令/路径/专名照原样；发现漂移立即切回。\n</reasoning-language>";

// ---- 漂移判定(与 pi-language-zh / dsh-language-zh 同阈值) ----
const DRIFT_MIN_LETTERS: usize = 60;
const DRIFT_MAX_CJK_RATIO: f64 = 0.10;
/// 提醒后仍连续漂移时，每 N 轮升级重发一次更强提醒（避免一次提醒被长上下文稀释后永久静默）。
const DRIFT_ESCALATE_EVERY: i64 = 2;
const JOURNAL_TAIL_BYTES: u64 = 1024 * 1024;
const STATE_NAME: &str = "lang_drift.json";

fn home() -> String {
    pathutil::home()
}

fn ssot_path() -> PathBuf {
    PathBuf::from(home()).join(".agents/discipline/global-discipline.md")
}

fn sessions_dir() -> PathBuf {
    match std::env::var("FREEHAND_SESSIONS") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => PathBuf::from(home()).join(".freehand/sessions"),
    }
}

fn agents_path() -> PathBuf {
    match std::env::var("FREEHAND_AGENTS") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => PathBuf::from(home()).join(".freehand/AGENTS.md"),
    }
}

/// 从 SSOT 的 near-hint 标记读整块正文(含 <reasoning-language> 标签, 多行换行拼接)。
pub fn read_near_hint() -> String {
    match std::fs::read_to_string(ssot_path()) {
        Ok(text) => near_hint_from(&text),
        Err(_) => NEAR_HINT_FALLBACK.to_string(),
    }
}

fn near_hint_from(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let Some(start) = lines.iter().position(|l| l.trim() == NEAR_HINT_MARKER) else {
        return NEAR_HINT_FALLBACK.to_string();
    };
    let mut body: Vec<&str> = Vec::new();
    for line in &lines[start + 1..] {
        let s = line.trim();
        if s == NEAR_HINT_END {
            break;
        }
        if s.is_empty() || s.starts_with("<!--") {
            continue;
        }
        body.push(s);
    }
    if body.is_empty() {
        NEAR_HINT_FALLBACK.to_string()
    } else {
        body.join("\n")
    }
}

/// 去掉围栏代码块与行内代码, 避免代码/路径/标识符把中文占比拉低。
/// 用 regex 1.x 一次替换; 编译后缓存在 OnceLock(编译期常量正则, 失败即 panic)。
fn strip_code(text: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?s)```.*?```|`[^`]*`").unwrap_or_else(|e| panic!("invalid regex: {e}"))
    });
    re.replace_all(text, "").into_owned()
}

fn is_drifted(text: &str) -> bool {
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
    n >= DRIFT_MIN_LETTERS && (cjk as f64) / (n as f64) < DRIFT_MAX_CJK_RATIO
}

fn read_tail(path: &Path, max: u64) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let size = f.metadata().ok()?.len();
    if size > max {
        f.seek(SeekFrom::Start(size - max)).ok()?;
    }
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// 读 journal.jsonl 尾部, 返回 (最后 turn, 该 turn 的 reasoning 拼接文本)。
fn last_turn_reasoning(session_dir: &Path) -> Option<(i64, String)> {
    let raw = read_tail(
        &session_dir.join("log").join("journal.jsonl"),
        JOURNAL_TAIL_BYTES,
    )?;
    let mut rows: Vec<(i64, String)> = Vec::new();
    for line in raw.lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v.get("kind").and_then(|k| k.as_str()) != Some("reasoning") {
            continue;
        }
        let Some(text) = v.get("text").and_then(|t| t.as_str()) else {
            continue;
        };
        let turn = v.get("turn").and_then(|t| t.as_i64()).unwrap_or(0);
        rows.push((turn, text.to_string()));
    }
    if rows.is_empty() {
        return None;
    }
    let turn = rows.iter().map(|(t, _)| *t).max().unwrap_or(0);
    let text = rows
        .iter()
        .filter(|(t, _)| *t == turn)
        .map(|(_, s)| s.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    Some((turn, text))
}

fn state_path(session_dir: &Path) -> PathBuf {
    session_dir.join(".state").join(STATE_NAME)
}

fn load_state(session_dir: &Path) -> Map<String, Value> {
    let Ok(raw) = std::fs::read_to_string(state_path(session_dir)) else {
        return Map::new();
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

fn save_state(
    session_dir: &Path,
    reminded_turn: Option<i64>,
    consecutive_drift: i64,
    last_seen_turn: Option<i64>,
    reminders: i64,
) {
    let dir = session_dir.join(".state");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let mut m = Map::new();
    m.insert(
        "reminded_turn".to_string(),
        reminded_turn.map_or(Value::Null, Value::from),
    );
    m.insert(
        "consecutive_drift".to_string(),
        Value::from(consecutive_drift),
    );
    m.insert(
        "last_seen_turn".to_string(),
        last_seen_turn.map_or(Value::Null, Value::from),
    );
    m.insert("reminders".to_string(), Value::from(reminders));
    let text = format!("{}\n", Value::Object(m));
    let _ = std::fs::write(state_path(session_dir), text);
}

fn should_inject(reminded_before: bool, consecutive_drift: i64) -> bool {
    // 首次漂移立即提醒；之后至少隔 DRIFT_ESCALATE_EVERY 轮再升级重发。
    let after_first = consecutive_drift.saturating_sub(1);
    !reminded_before
        || (after_first >= DRIFT_ESCALATE_EVERY && after_first % DRIFT_ESCALATE_EVERY == 0)
}

fn escalation_hint(turns: i64, base: &str) -> String {
    format!(
        "【连续 {turns} 轮检测到英文思考漂移】请立即停止英文内部推理，全程用简体中文思考并回复；这是自动提醒，无需人工打断。\n{base}"
    )
}

/// 按 transcript 里已有 user 消息的块形状构造提醒 item(兼容各 provider 格式)。
fn reminder_item(items: &[Value], text: &str) -> Value {
    for it in items.iter().rev() {
        if it.get("role").and_then(|r| r.as_str()) != Some("user") {
            continue;
        }
        let Some(content) = it.get("content").and_then(|c| c.as_array()) else {
            continue;
        };
        for block in content {
            let Some(obj) = block.as_object() else {
                continue;
            };
            if !obj.contains_key("text") {
                continue;
            }
            let mut nb = obj.clone();
            nb.insert("text".to_string(), Value::from(text));
            let mut m = Map::new();
            m.insert(
                "type".to_string(),
                it.get("type")
                    .cloned()
                    .unwrap_or_else(|| Value::from("message")),
            );
            m.insert("role".to_string(), Value::from("user"));
            m.insert("content".to_string(), Value::Array(vec![Value::Object(nb)]));
            return Value::Object(m);
        }
    }
    let mut blk = Map::new();
    blk.insert("type".to_string(), Value::from("input_text"));
    blk.insert("text".to_string(), Value::from(text));
    let mut m = Map::new();
    m.insert("type".to_string(), Value::from("message"));
    m.insert("role".to_string(), Value::from("user"));
    m.insert(
        "content".to_string(),
        Value::Array(vec![Value::Object(blk)]),
    );
    Value::Object(m)
}

/// 往 transcript.json 末尾追加中文提醒(末尾已是同文提醒时不重复)。返回是否注入。
fn inject_reminder(session_dir: &Path, hint: &str) -> bool {
    let p = session_dir.join("transcript.json");
    let Ok(raw) = std::fs::read_to_string(&p) else {
        return false;
    };
    let Ok(mut data) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    let mut items: Vec<Value> = match &data {
        Value::Object(m) => match m.get("items").and_then(|v| v.as_array()) {
            Some(a) => a.clone(),
            None => return false,
        },
        Value::Array(a) => a.clone(),
        _ => return false,
    };
    let body = format!("<system-reminder>\n{}\n</system-reminder>", hint);
    if let Some(last) = items.last() {
        if let Some(content) = last.get("content").and_then(|c| c.as_array()) {
            if content
                .iter()
                .any(|b| b.get("text").and_then(|t| t.as_str()) == Some(body.as_str()))
            {
                return false;
            }
        }
    }
    let item = reminder_item(&items, &body);
    items.push(item);
    match &mut data {
        Value::Object(m) => {
            m.insert("items".to_string(), Value::Array(items));
        }
        Value::Array(a) => {
            *a = items;
        }
        _ => return false,
    }
    let text = format!("{}\n", data);
    std::fs::write(&p, text).is_ok()
}

/// post_turn 主逻辑: 首次漂移即提醒，连续漂移每 DRIFT_ESCALATE_EVERY 轮升级重发，读到中文 reasoning 复位。
fn handle_post_turn(sid: &str) {
    let session_dir = sessions_dir().join(sid);
    if !session_dir.is_dir() {
        return;
    }
    let Some((turn, text)) = last_turn_reasoning(&session_dir) else {
        return;
    };
    let st = load_state(&session_dir);
    let last_seen = st.get("last_seen_turn").and_then(|t| t.as_i64());
    if last_seen == Some(turn) {
        return; // 同一 turn 幂等
    }
    if !is_drifted(&text) {
        if st.contains_key("reminded_turn")
            || st
                .get("consecutive_drift")
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                > 0
        {
            save_state(&session_dir, None, 0, Some(turn), 0);
        }
        return;
    }
    let prev_consec = st
        .get("consecutive_drift")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let consec = if last_seen.is_some_and(|l| turn == l + 1) {
        prev_consec + 1
    } else {
        1
    };
    let reminded_turn = st.get("reminded_turn").and_then(|t| t.as_i64());
    let reminders = st.get("reminders").and_then(|v| v.as_i64()).unwrap_or(0);
    if should_inject(reminded_turn.is_some(), consec) {
        let base = read_near_hint();
        let hint = if reminded_turn.is_none() {
            base
        } else {
            escalation_hint(consec, &base)
        };
        if inject_reminder(&session_dir, &hint) {
            save_state(&session_dir, Some(turn), consec, Some(turn), reminders + 1);
            return;
        }
    }
    save_state(&session_dir, reminded_turn, consec, Some(turn), reminders);
}

/// 删掉所有 start...end 块与孤立标记行, 返回去尾空行的文本。
fn strip_block(text: &str, start_mark: &str, end_mark: &str) -> String {
    let mut out = String::new();
    let mut i = 0usize;
    loop {
        match text[i..].find(start_mark) {
            None => {
                out.push_str(&text[i..]);
                break;
            }
            Some(rel) => {
                let s = i + rel;
                out.push_str(&text[i..s]);
                match text[s + start_mark.len()..].find(end_mark) {
                    None => {
                        // 只有 start: 跳到该行行尾
                        i = match text[s..].find('\n') {
                            Some(nl) => s + nl + 1,
                            None => text.len(),
                        };
                    }
                    Some(rel_e) => {
                        let e = s + start_mark.len() + rel_e;
                        i = e + end_mark.len();
                    }
                }
            }
        }
    }
    let kept: Vec<&str> = out.lines().filter(|ln| ln.trim() != end_mark).collect();
    kept.join("\n").trim_end_matches('\n').to_string()
}

/// 清理存量会话 prompt.md 与 AGENTS.md 的旧语言注入块。
/// 返回 (prompt改数, agents改数, prompt残留, agents残留)。
fn clean_all(check_only: bool) -> (usize, usize, usize, usize) {
    let mut prompt_changed = 0usize;
    let mut prompt_left = 0usize;
    let sessions = sessions_dir();
    if sessions.is_dir() {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&sessions) {
            for entry in rd.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    dirs.push(path);
                }
            }
        }
        dirs.sort();
        for d in dirs {
            let p = d.join("prompt.md");
            let Ok(text) = std::fs::read_to_string(&p) else {
                continue;
            };
            if !text.contains(ANCHOR_START) && !text.contains(NEAR_BLOCK_START) {
                continue;
            }
            if check_only {
                prompt_left += 1;
                continue;
            }
            let base = strip_block(
                &strip_block(&text, ANCHOR_START, ANCHOR_END),
                NEAR_BLOCK_START,
                NEAR_BLOCK_END,
            );
            let out = if base.is_empty() {
                String::new()
            } else {
                format!("{}\n", base)
            };
            if std::fs::write(&p, out).is_ok() {
                prompt_changed += 1;
            }
        }
    }
    let mut agents_changed = 0usize;
    let mut agents_left = 0usize;
    let agents = agents_path();
    if let Ok(text) = std::fs::read_to_string(&agents) {
        if text.contains(NEAR_BLOCK_START) || text.contains(ANCHOR_START) {
            if check_only {
                agents_left += 1;
            } else {
                let base = strip_block(&text, NEAR_BLOCK_START, NEAR_BLOCK_END);
                let out = if base.is_empty() {
                    String::new()
                } else {
                    format!("{}\n", base)
                };
                if std::fs::write(&agents, out).is_ok() {
                    agents_changed += 1;
                }
            }
        }
    }
    (prompt_changed, agents_changed, prompt_left, agents_left)
}

fn valid_sid(sid: &str) -> bool {
    !sid.is_empty()
        && sid != "."
        && sid != ".."
        && sid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

pub fn run(args: &[String]) -> i32 {
    let mut out = std::io::stdout();
    let mut err = std::io::stderr();
    run_with(args, &mut out, &mut err)
}

pub fn run_with(args: &[String], out: &mut dyn Write, _err: &mut dyn Write) -> i32 {
    let first = args.first().map(|s| s.as_str());
    if matches!(first, Some("-h" | "--help")) {
        let _ = write!(out, "{}", HELP);
        return 0;
    }
    match first {
        Some("--clean") => {
            let (pc, ac, _, _) = clean_all(false);
            let _ = writeln!(
                out,
                "已清理旧语言注入: prompt.md {} 个 | AGENTS.md {} 个",
                pc, ac
            );
            return 0;
        }
        Some("--check") => {
            let (_, _, pl, al) = clean_all(true);
            let _ = writeln!(
                out,
                "残留旧语言注入: prompt.md {} 个 | AGENTS.md {} 个",
                pl, al
            );
            return if pl + al > 0 { 1 } else { 0 };
        }
        _ => {}
    }
    // hook 模式: 只处理 post_turn
    let mut raw = String::new();
    if std::io::stdin().read_to_string(&mut raw).is_err() {
        return 0;
    }
    let Ok(ev) = serde_json::from_str::<Value>(&raw) else {
        return 0;
    };
    handle_event(&ev);
    0
}

/// hook 判定：给定已解析事件执行 post_turn 漂移兜底（合并入口与 `run()` 共用）。
pub fn handle_event(ev: &Value) {
    if ev.get("event").and_then(|v| v.as_str()) != Some("post_turn") {
        return;
    }
    let Some(sid) = ev.get("session").and_then(|v| v.as_str()) else {
        return;
    };
    if !valid_sid(sid) {
        return;
    }
    handle_post_turn(sid);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_inject_escalates_only_on_schedule() {
        // 首次漂移必提醒；提醒后连续漂移每 DRIFT_ESCALATE_EVERY 轮升级一次。
        assert!(should_inject(false, 1));
        assert!(!should_inject(true, 1));
        assert!(!should_inject(true, DRIFT_ESCALATE_EVERY));
        assert!(should_inject(true, DRIFT_ESCALATE_EVERY + 1));
        assert!(!should_inject(true, DRIFT_ESCALATE_EVERY + 2));
        assert!(should_inject(true, DRIFT_ESCALATE_EVERY * 2 + 1));
    }

    #[test]
    fn escalation_hint_is_zh_and_includes_base() {
        let base = "<reasoning-language>\n全程用简体中文思考\n</reasoning-language>";
        let hint = escalation_hint(2, base);
        assert!(hint.contains("连续 2 轮"));
        assert!(hint.contains("简体中文"));
        assert!(hint.contains(base));
    }

    #[test]
    fn drift_detection_ignores_code_and_counts_han() {
        assert!(is_drifted(
            "Oops, ed replaced 213,217 and ate the first NEW_BEHAVIOR line; let me restore the file right now."
        ));
        assert!(!is_drifted("我先核对一下状态，再继续修复这个文件的告警。"));
        assert!(!is_drifted(
            "```python\nprint('hello world')\n``` 中文思考照常继续。"
        ));
    }
}
