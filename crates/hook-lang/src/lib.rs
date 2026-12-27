//! hook-lang — Freehand post_turn hook: 思考漂移兜底。
//!
//! freehand 的静态语言约束由 ~/.freehand/AGENTS.md 的语言纪律条款承担;
//! 本 hook 只做静态层做不到的事: 检测本轮 reasoning 是否漂成英文
//! (去代码块与代码式标识符后 CJK 占比 < 30% 且字母数 >= 60), 漂移且最近一次提醒后未恢复过时,
//! 走 append_note 桥写 `.state/lang_reminder.pending` 由 freehand 下轮作为 developer note 注入;
//! 桥不可用或上次 pending 滞留未消费时, 回退为往 transcript.json 末尾追加一条 user 中文提醒,
//! 保证提醒真实送达。恢复出中文思考后状态复位, 下次再漂会重新提醒。
//!
//! 提醒正文取共享纪律 SSOT 的 near-hint 标记, 与 pi/dsh 的漂移提醒同源。
//! observational hook: 任何异常都不阻断会话。

use at_core::pathutil;
use serde_json::{Map, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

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
const STATE_NAME: &str = "lang_drift.json";
const PENDING_NAME: &str = "lang_reminder.pending";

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
/// 只读取 journal.jsonl 中 offset 之后的新增完整行，返回 (新 offset, (seq, turn, text))。
/// 不扫描历史；未完成行留在游标之后等下次。seq 仍为绝对行号，兼容既有 state.seq。
fn reasoning_rows_since(session_dir: &Path, offset: u64) -> (u64, Vec<(u64, i64, String)>) {
    let path = session_dir.join("log").join("journal.jsonl");
    let Ok(mut f) = std::fs::File::open(&path) else {
        return (offset, Vec::new());
    };
    use std::io::{Read, Seek, SeekFrom};
    let size = f.metadata().map(|m| m.len()).unwrap_or(offset);
    if size <= offset {
        return (offset, Vec::new());
    }
    if f.seek(SeekFrom::Start(offset)).is_err() {
        return (offset, Vec::new());
    }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return (offset, Vec::new());
    }
    let mut rows = Vec::new();
    let mut pos = 0usize;
    let mut next_offset = offset;
    while let Some(rel) = buf[pos..].iter().position(|&b| b == b'\n') {
        let line = String::from_utf8_lossy(&buf[pos..pos + rel])
            .trim()
            .to_string();
        let line_start = offset + pos as u64;
        let seq = line_start; // 单调递增且稳定（字节偏移即唯一序号）
        next_offset = line_start + rel as u64 + 1;
        pos += rel + 1;
        if !line.starts_with('{') {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if v.get("kind").and_then(|k| k.as_str()) != Some("reasoning") {
            continue;
        }
        let Some(text) = v.get("text").and_then(|t| t.as_str()) else {
            continue;
        };
        let turn = v.get("turn").and_then(|t| t.as_i64()).unwrap_or(0);
        rows.push((seq, turn, text.to_string()));
    }
    (next_offset, rows)
}

/// 首次游标起点: 最后一条 reasoning 行的字节偏移; 无 reasoning 时取文件长度。
fn initial_offset(session_dir: &Path) -> u64 {
    let path = session_dir.join("log").join("journal.jsonl");
    let Ok(buf) = std::fs::read(&path) else {
        return 0;
    };
    let mut pos = 0usize;
    let mut last: Option<u64> = None;
    while pos < buf.len() {
        let end = buf[pos..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|i| pos + i + 1)
            .unwrap_or(buf.len());
        let line = String::from_utf8_lossy(&buf[pos..end]);
        let t = line.trim();
        if t.starts_with('{') {
            if let Ok(v) = serde_json::from_str::<Value>(t) {
                if v.get("kind").and_then(|k| k.as_str()) == Some("reasoning") {
                    last = Some(pos as u64);
                }
            }
        }
        pos = end;
    }
    last.unwrap_or(buf.len() as u64)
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

fn reminder_item(items: &[Value], text: &str, role: &str) -> Value {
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
            m.insert("role".to_string(), Value::from(role));
            m.insert("content".to_string(), Value::Array(vec![Value::Object(nb)]));
            return Value::Object(m);
        }
    }
    let mut blk = Map::new();
    blk.insert("type".to_string(), Value::from("input_text"));
    blk.insert("text".to_string(), Value::from(text));
    let mut m = Map::new();
    m.insert("type".to_string(), Value::from("message"));
    m.insert("role".to_string(), Value::from(role));
    m.insert(
        "content".to_string(),
        Value::Array(vec![Value::Object(blk)]),
    );
    Value::Object(m)
}

/// transcript 提醒的角色: openai-responses 接受 developer 消息(权重高于 user, 更像内部指令);
/// 其他 provider 保持 user, 避免被接口拒绝导致 transcript 加载失败。
fn transcript_reminder_role(session_dir: &Path) -> &'static str {
    let Ok(raw) = std::fs::read_to_string(session_dir.join("config.json")) else {
        return "user";
    };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else {
        return "user";
    };
    match v.get("provider").and_then(|p| p.as_str()) {
        Some("openai-responses") => "developer",
        _ => "user",
    }
}

/// Freehand 是否装了本地 `append_note` 桥补丁：有桥则写待注入文件，由 Freehand
/// 在下一次请求前以内部 developer note 注入；无桥退回 transcript 编辑注入。
fn note_bridge_installed() -> bool {
    if std::env::var_os("ATOOLS_LANG_NO_BRIDGE").is_some() {
        return false;
    }
    // PyInstaller 打包版(App)设置 _PYI_ARCHIVE_FILE: 它把 freehand 代码编译进二进制,
    // 不加载 _internal 下的 .py, 打了桥补丁也不会消费 pending(探针实测), 视为无桥。
    if std::env::var_os("_PYI_ARCHIVE_FILE").is_some() {
        return false;
    }
    const MARKER: &str = "[local-lang-append-note-v1]";
    let home = PathBuf::from(home());
    // 只认纯 Python 的 uv 安装版: 它运行时真正加载 site-packages 里的 .py。
    // App 打包版(PyInstaller)把代码编译进二进制, 不读 _internal 下的 .py,
    // 改了 .py 也不会消费 pending(实测探针验证), 故不把它算作桥可用。
    let mut candidates = vec![home.join(
        ".local/share/uv/tools/freehand-ai/lib/python3.15/site-packages/freehand/runtime/agent.py",
    )];
    let lib = home.join(".local/share/uv/tools/freehand-ai/lib");
    if let Ok(rd) = std::fs::read_dir(&lib) {
        for ent in rd.flatten() {
            candidates.push(ent.path().join("site-packages/freehand/runtime/agent.py"));
        }
    }
    candidates.iter().any(|p| {
        std::fs::read_to_string(p)
            .map(|t| t.contains(MARKER))
            .unwrap_or(false)
    })
}

/// pending 文件存在且超过宽限期仍未被消费(运行进程没加载桥补丁), 视为滞留。
fn pending_is_stale(path: &Path) -> bool {
    const STALE_SECS: u64 = 30;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    let age = std::time::SystemTime::now()
        .duration_since(modified)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    age > STALE_SECS
}

/// 写待注入提醒（append_note 桥消费后删除）。
fn queue_reminder(session_dir: &Path, hint: &str) -> bool {
    let dir = session_dir.join(".state");
    if std::fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let body = format!("<system-reminder>\n{}\n</system-reminder>\n", hint);
    std::fs::write(dir.join(PENDING_NAME), body).is_ok()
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
    let role = transcript_reminder_role(session_dir);
    let item = reminder_item(&items, &body, role);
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
    let mut item = item;
    if let Some(obj) = item.as_object_mut() {
        obj.insert(
            "lang_drift_silent".to_string(),
            serde_json::Value::Bool(true),
        );
    }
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

/// 逐步漂移检测：post_bash 每次执行时扫描 journal 中所有未处理的 reasoning 行，
/// 逐条喂给共享核心；发现漂移就在本步之前/之后注入提醒，不等 turn 结束。
fn handle_post_turn(sid: &str) {
    let session_dir = sessions_dir().join(sid);
    if !session_dir.is_dir() {
        return;
    }
    let pending_path = session_dir.join(".state").join(PENDING_NAME);
    let st = load_state(&session_dir);
    if st.get("reminded_turn").is_none_or(|v| v.is_null()) {
        // 已复位(或从未提醒)时滞留的 pending 是过期提醒, 清掉避免以后突然注入。
        let _ = std::fs::remove_file(&pending_path);
    }
    let offset = st.get("offset").and_then(|v| v.as_u64()).unwrap_or(0);
    // 首次建立游标: 从最后一条 reasoning 行起算, 让会话开头的第一轮思考也被评估;
    // 没有 reasoning 时从文件末尾起算(不扫无关历史)。
    let offset = if offset == 0 {
        initial_offset(&session_dir)
    } else {
        offset
    };
    let (new_offset, rows) = reasoning_rows_since(&session_dir, offset);
    if rows.is_empty() {
        if new_offset != offset {
            let mut m = st.clone();
            m.insert("offset".to_string(), serde_json::Value::from(new_offset));
            save_state_map(&session_dir, &m);
        }
        return;
    }
    let mut last_seq: Option<u64> = st.get("seq").and_then(|v| v.as_u64());
    let mut consecutive = st
        .get("consecutive_drift")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let mut reminded_turn = st.get("reminded_turn").and_then(|v| v.as_i64());
    let mut reminders = st.get("reminders").and_then(|v| v.as_i64()).unwrap_or(0);
    let mut recover_streak = st
        .get("recover_streak")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let mut base: Option<String> = None;
    for (seq, _turn, text) in rows {
        if last_seq.is_some_and(|ls| seq <= ls) {
            continue;
        }
        let base = base.get_or_insert_with(read_near_hint).clone();
        let core = serde_json::json!({
            "reminded_turn": reminded_turn,
            "consecutive_drift": consecutive,
            "last_seen_turn": last_seq.map_or(serde_json::Value::Null, serde_json::Value::from),
            "reminders": reminders,
            "recover_streak": recover_streak,
        });
        let res = lang_eval::evaluate(&serde_json::json!({
            "turn": seq,
            "reasoning": text,
            "base_hint": base,
            "state": core,
        }));
        last_seq = Some(seq);
        consecutive = res["state"]["consecutive_drift"].as_i64().unwrap_or(0);
        reminders = res["state"]["reminders"].as_i64().unwrap_or(0);
        recover_streak = res["state"]["recover_streak"].as_i64().unwrap_or(0);
        if res["inject"].as_bool() == Some(true) {
            let hint = res["text"].as_str().unwrap_or(&base);
            // 桥可用且没有滞留 pending 时才走静默注入; 否则(运行进程未加载桥补丁 /
            // 上次 pending 一直没人消费)直接写 transcript, 保证提醒真实送达。
            let injected = if note_bridge_installed() && !pending_is_stale(&pending_path) {
                queue_reminder(&session_dir, hint)
            } else {
                let _ = std::fs::remove_file(&pending_path);
                inject_reminder(&session_dir, hint)
            };
            if injected {
                reminded_turn = Some(seq as i64);
                consecutive = res["state"]["consecutive_drift"].as_i64().unwrap_or(0);
                reminders = res["state"]["reminders"].as_i64().unwrap_or(0);
            }
        } else if res["reset"].as_bool() == Some(true) {
            let _ = std::fs::remove_file(&pending_path);
            reminded_turn = None;
            consecutive = 0;
            reminders = 0;
            recover_streak = 0;
        }
    }
    let mut m = st.clone();
    m.insert("offset".to_string(), serde_json::Value::from(new_offset));
    m.insert(
        "seq".to_string(),
        serde_json::Value::from(last_seq.unwrap_or(0)),
    );
    m.insert(
        "reminded_turn".to_string(),
        reminded_turn.map_or(serde_json::Value::Null, serde_json::Value::from),
    );
    m.insert(
        "consecutive_drift".to_string(),
        serde_json::Value::from(consecutive),
    );
    m.insert("reminders".to_string(), serde_json::Value::from(reminders));
    m.insert(
        "recover_streak".to_string(),
        serde_json::Value::from(recover_streak),
    );
    save_state_map(&session_dir, &m);
}

fn save_state_map(session_dir: &Path, m: &Map<String, Value>) {
    let dir = session_dir.join(".state");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let text = format!("{}\n", Value::Object(m.clone()));
    let _ = std::fs::write(state_path(session_dir), text);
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
    if !matches!(
        ev.get("event").and_then(|v| v.as_str()),
        Some("post_turn" | "post_bash")
    ) {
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
    fn incremental_reader_only_returns_new_reasoning_lines() {
        let dir = std::env::temp_dir().join(format!("hook-lang-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let log = dir.join("log");
        std::fs::create_dir_all(&log).unwrap();
        let p = log.join("journal.jsonl");
        let old = "{\"kind\":\"reasoning\",\"turn\":1,\"text\":\"历史英文不扫描\"}\n";
        std::fs::write(&p, old).unwrap();
        let off0 = old.len() as u64;
        let (off1, rows1) = reasoning_rows_since(&dir, off0);
        assert_eq!(off1, off0);
        assert!(rows1.is_empty());
        let new = "{\"kind\":\"tool_call\",\"turn\":2}\n{\"kind\":\"reasoning\",\"turn\":2,\"text\":\"Let me check this implementation carefully.\"}\n";
        std::fs::OpenOptions::new()
            .append(true)
            .open(&p)
            .unwrap()
            .write_all(new.as_bytes())
            .unwrap();
        let (off2, rows2) = reasoning_rows_since(&dir, off1);
        assert_eq!(off2, off0 + new.len() as u64);
        assert_eq!(rows2.len(), 1);
        assert_eq!(rows2[0].1, 2);
        assert!(rows2[0].2.contains("Let me check"));
        let (off3, rows3) = reasoning_rows_since(&dir, off2);
        assert_eq!(off3, off2);
        assert!(rows3.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
