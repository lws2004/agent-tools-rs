//! post_bash 观测台账（原 fh-hook-output-ledger，并入 ctx-route）：记录每条命令的实际输出字节数，供 pre_bash 对同类命令放宽判定。
//!
//! 替代已退役的 output-ledger.py（ADR 0008）：契约：
//!   事件字段: session / cwd / command / exit_code / duration_s
//!   输出文件: `~/.freehand/sessions/<session>/log/outputs/t<turn>_c<k>.txt`（取最新一个）
//!   只记录小输出样本(<= RECORD_MAX)，大输出不参与放宽。
//!   失败命令旁路台账: 只收录测试/构建族且 exit!=0 的命令。

use at_core::re;
use at_core::state::StateLock;
use at_core::timefmt::now_iso;
use fancy_regex::Regex;
use serde_json::{Map, Value};
use sha1::{Digest, Sha1};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant, SystemTime};

const RECORD_MAX: u64 = 20000;
const MAX_ENTRIES: usize = 500;
const MAX_SESSIONS: usize = 50;
const FAILURE_MAX: usize = 200;
const REASON_MAX_LINES: usize = 6;
const REASON_LINE_CHARS: usize = 200;
const REASON_TOTAL_CHARS: usize = 1200;

static FAILURE_FAMILY: LazyLock<Regex> = LazyLock::new(|| {
    re::compile(
        r"^(?:[^\s=]*\/)?(?:pytest|jest|vitest|mocha|ava|tox|nose|cargo|go|npm|pnpm|yarn|bun|make|mvn|gradle|ruff|mypy|flake8|eslint|python3?|node)(?:\s|$)",
    )
});
static ENV_ASSIGN: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"^[A-Za-z_][A-Za-z0-9_]*=\S+\s+"));
static REASON_PAT: LazyLock<Regex> = LazyLock::new(|| {
    re::compile(
        r#"(FAILED|FAIL\b|ERROR|Error:|error:|AssertionError|Traceback|panicked|panic:|Exception|Exception:|Error\b|build failed|test result:|undefined reference|error\[E\d+\]|SYNTAX_ERROR|FATAL|fatal:|✕|×)"#,
    )
});
static FILE_LINE_PAT: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r#"(File "[^"]+",\s*line\s+\d+|[\w./-]+:\d+(:\d+)?)"#));
static SEG_SPLIT: LazyLock<Regex> = LazyLock::new(|| re::compile(r"\s*(?:&&|;)\s*"));
static NO_OUTPUT: LazyLock<Regex> = LazyLock::new(|| re::compile(r"^(?:cd\b|export\b|\w+\s*=)"));
static SHAPE_SQ: LazyLock<Regex> = LazyLock::new(|| re::compile(r"'(?:[^'\\]|\\.)*'"));
static SHAPE_DQ: LazyLock<Regex> = LazyLock::new(|| re::compile(r#""(?:[^"\\]|\\.)*""#));
static SHAPE_NUM: LazyLock<Regex> = LazyLock::new(|| re::compile(r"\b\d+\b"));
static SHAPE_WS: LazyLock<Regex> = LazyLock::new(|| re::compile(r"\s+"));

fn home() -> PathBuf {
    PathBuf::from(at_core::pathutil::home())
}

/// 与 ctx-route 台账共用的状态锁。
fn state_lock_path() -> PathBuf {
    home().join(".freehand/state/ctx-route/.state.lock")
}

fn env_path(key: &str, default: PathBuf) -> PathBuf {
    match std::env::var(key) {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => default,
    }
}

fn ledger_path() -> PathBuf {
    env_path(
        "FH_CTX_LEDGER",
        home().join(".freehand/state/ctx-route/output-ledger.json"),
    )
}

fn state_path() -> PathBuf {
    env_path(
        "FH_CTX_STATE",
        home().join(".freehand/state/ctx-route/session-state.json"),
    )
}

fn failure_log_path() -> PathBuf {
    env_path(
        "FH_FAILURE_LOG",
        home().join(".freehand/state/ctx-route/failures.jsonl"),
    )
}

fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn is_output_file(name: &str) -> bool {
    name.starts_with('t') && name.ends_with(".txt") && {
        let stem = &name[..name.len() - 4];
        stem.contains("_c")
    }
}

fn output_files(out_dir: &Path) -> Vec<(PathBuf, SystemTime)> {
    let mut files: Vec<(PathBuf, SystemTime)> = Vec::new();
    let rd = match std::fs::read_dir(out_dir) {
        Ok(r) => r,
        Err(_) => return files,
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_output_file(&name) {
            continue;
        }
        let p = entry.path();
        if let Ok(m) = std::fs::metadata(&p) {
            if let Ok(t) = m.modified() {
                files.push((p, t));
            }
        }
    }
    files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    files
}

/// 在 session 的 outputs 目录里按首行 `$ <command>` 精确匹配本次命令的输出文件。
fn find_output_for(sid: &str, command: &str) -> Option<PathBuf> {
    if !at_core::pathutil::valid_session_id(sid) {
        return None;
    }
    let out_dir = home()
        .join(".freehand/sessions")
        .join(sid)
        .join("log/outputs");
    if !out_dir.is_dir() {
        return None;
    }
    let want = command.trim();
    for (f, _) in output_files(&out_dir).into_iter().take(40) {
        // 与原版一致只读首行，避免把大输出文件全文读进内存。
        let first = match std::fs::File::open(&f) {
            Ok(file) => {
                use std::io::{BufRead, BufReader};
                let mut line = String::new();
                match BufReader::new(file).read_line(&mut line) {
                    Ok(_) => line.trim_end_matches('\n').to_string(),
                    Err(_) => continue,
                }
            }
            Err(_) => continue,
        };
        if let Some(rest) = first.strip_prefix("$ ") {
            if rest.trim() == want {
                return Some(f);
            }
        }
    }
    None
}

/// 从输出文件抽取有界的失败原因摘要；任何异常都返回空串，不影响写台账。
fn failure_reason(sid: &str, command: &str) -> String {
    let f = match find_output_for(sid, command) {
        Some(f) => f,
        None => return String::new(),
    };
    let raw = match std::fs::read(&f) {
        Ok(c) => String::from_utf8_lossy(&c).into_owned(),
        Err(_) => return String::new(),
    };
    let lines: Vec<&str> = raw.lines().collect();
    let mut picked: Vec<String> = Vec::new();
    for line in lines.iter().skip(1) {
        if re::is_match(&REASON_PAT, line) || re::is_match(&FILE_LINE_PAT, line) {
            picked.push(truncate_chars(line.trim(), REASON_LINE_CHARS));
            if picked.len() >= REASON_MAX_LINES {
                break;
            }
        }
    }
    if picked.is_empty() {
        let start = lines.len().saturating_sub(3);
        for line in &lines[start..] {
            if !line.trim().is_empty() {
                picked.push(truncate_chars(line.trim(), REASON_LINE_CHARS));
            }
        }
        picked.truncate(REASON_MAX_LINES);
    }
    let reason = picked.join(" | ");
    truncate_chars(&reason, REASON_TOTAL_CHARS)
}

fn run_with_timeout(mut cmd: Command, timeout: Duration) -> Option<std::process::Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                return None;
            }
        }
    }
    child.wait_with_output().ok()
}

fn ap_check_id(cwd: &str) -> String {
    if cwd.is_empty() {
        return String::new();
    }
    let ap = match at_core::exec::which("ap") {
        Some(p) => p,
        None => return String::new(),
    };
    let mut cmd = Command::new(ap);
    cmd.arg("check").arg("last").arg("--json").current_dir(cwd);
    let out = match run_with_timeout(cmd, Duration::from_secs(2)) {
        Some(o) => o,
        None => return String::new(),
    };
    let v: Value = match serde_json::from_slice(&out.stdout) {
        Ok(v) => v,
        Err(_) => return String::new(),
    };
    match v.get("id") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(true)) => "True".to_string(),
        _ => String::new(),
    }
}

fn ap_sieve_id(cwd: &str) -> String {
    if cwd.is_empty() {
        return String::new();
    }
    let dir = Path::new(cwd).join(".sieve");
    for (meta, _) in sieve_metas_sorted(&dir) {
        let Some(d) = read_json_capped(&meta) else {
            continue;
        };
        if let Some(id) = json_truthy_id(&d) {
            return id;
        }
    }
    String::new()
}

/// 收集 `.sieve/*.meta.json` 并按 mtime 倒序。
fn sieve_metas_sorted(dir: &Path) -> Vec<(PathBuf, SystemTime)> {
    let mut metas: Vec<(PathBuf, SystemTime)> = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return metas;
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".meta.json") {
            continue;
        }
        let p = entry.path();
        let Ok(m) = std::fs::metadata(&p) else {
            continue;
        };
        let Ok(t) = m.modified() else {
            continue;
        };
        metas.push((p, t));
    }
    metas.sort_by_key(|(_, t)| std::cmp::Reverse(*t));
    metas
}

/// 读取 meta.json：防御性 64KiB 上限，解析失败返回 None。
fn read_json_capped(path: &Path) -> Option<Value> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(64 * 1024).read_to_string(&mut text))
        .ok()?;
    serde_json::from_str(&text).ok()
}

/// 取 `id` 字段，truthy 时转成字符串返回（Null/假布尔/0/空串视为无）。
fn json_truthy_id(d: &Value) -> Option<String> {
    let sid = d.get("id")?;
    let truthy = match sid {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        _ => true,
    };
    if !truthy {
        return None;
    }
    Some(match sid {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => sid.to_string(),
    })
}

fn runner_family(command: &str) -> bool {
    let first_line = command.split('\n').next().unwrap_or("").trim();
    let mut first = first_line.to_string();
    loop {
        let stripped = re::replace_first(&ENV_ASSIGN, &first, "");
        if stripped == first {
            break;
        }
        first = stripped;
    }
    re::is_match(&FAILURE_FAMILY, &first)
}

fn update_session_state(sid: &str, size: u64) {
    let path = state_path();
    let mut state: Map<String, Value> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let mut entry = state
        .get(sid)
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let prev_bytes = entry
        .get("output_bytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let prev_cmds = entry.get("commands").and_then(|v| v.as_u64()).unwrap_or(0);
    entry.insert("output_bytes".to_string(), Value::from(prev_bytes + size));
    entry.insert("commands".to_string(), Value::from(prev_cmds + 1));
    entry.insert("ts".to_string(), Value::from(now_iso()));
    state.insert(sid.to_string(), Value::Object(entry));
    if state.len() > MAX_SESSIONS {
        let mut items: Vec<(String, Value)> = state.into_iter().collect();
        items.sort_by(|a, b| {
            let ta = a.1.get("ts").and_then(|v| v.as_str()).unwrap_or("");
            let tb = b.1.get("ts").and_then(|v| v.as_str()).unwrap_or("");
            tb.cmp(ta)
        });
        items.truncate(MAX_SESSIONS);
        state = items.into_iter().collect();
    }
    if let Ok(text) = serde_json::to_string(&Value::Object(state)) {
        let _ = at_core::tmpfile::atomic_write(&path, text.as_bytes());
    }
}

/// 把命令里的字面量/数字归一, 用于跨相似命令泛化。
fn shape(command: &str) -> String {
    let mut s = re::replace_all(&SHAPE_SQ, command, "<s>");
    s = re::replace_all(&SHAPE_DQ, &s, "<s>");
    s = re::replace_all(&SHAPE_NUM, &s, "<n>");
    s = re::replace_all(&SHAPE_WS, &s, " ");
    truncate_chars(s.trim(), 400)
}

fn str_field(event: &Value, key: &str) -> String {
    event
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn record_failure(event: &Value) {
    let code: i64 = match event.get("exit_code") {
        Some(Value::Number(n)) => n
            .as_i64()
            .unwrap_or_else(|| n.as_f64().map(|f| f as i64).unwrap_or(0)),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        Some(Value::Bool(true)) => 1,
        _ => 0,
    };
    if code == 0 {
        return;
    }
    let command = str_field(event, "command").trim().to_string();
    if !runner_family(&command) {
        return;
    }
    let sid = str_field(event, "session");
    if !at_core::pathutil::valid_session_id(&sid) {
        return;
    }
    let cwd = str_field(event, "cwd");
    let mut row = Map::new();
    row.insert("ts".to_string(), Value::from(now_iso()));
    row.insert("session".to_string(), Value::from(sid.clone()));
    row.insert("cwd".to_string(), Value::from(cwd.clone()));
    row.insert("exit_code".to_string(), Value::from(code));
    row.insert(
        "command".to_string(),
        Value::from(truncate_chars(&command, 2000)),
    );
    row.insert(
        "reason".to_string(),
        Value::from(failure_reason(&sid, &command)),
    );
    row.insert("ap_check_id".to_string(), Value::from(ap_check_id(&cwd)));
    row.insert("ap_sieve_id".to_string(), Value::from(ap_sieve_id(&cwd)));
    let path = failure_log_path();
    let _lock = match StateLock::acquire_at(&state_lock_path()) {
        Ok(l) => l,
        Err(_) => return,
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let line = match serde_json::to_string(&Value::Object(row)) {
        Ok(l) => l,
        Err(_) => return,
    };
    use std::io::Write;
    if let Ok(mut fh) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        if fh.write_all(format!("{}\n", line).as_bytes()).is_err() {
            return;
        }
    } else {
        return;
    }
    if let Ok(text) = std::fs::read_to_string(&path) {
        let lines: Vec<&str> = text.lines().collect();
        if lines.len() > FAILURE_MAX {
            let keep = &lines[lines.len() - FAILURE_MAX..];
            let tmp = path.with_file_name(format!(
                "{}.tmp",
                path.file_name().unwrap_or_default().to_string_lossy()
            ));
            let content = format!("{}\n", keep.join("\n"));
            if std::fs::write(&tmp, content).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            } else {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
}

fn output_size(event: &Value) -> Option<u64> {
    let sid = str_field(event, "session");
    if !at_core::pathutil::valid_session_id(&sid) {
        return None;
    }
    let out = home()
        .join(".freehand/sessions")
        .join(&sid)
        .join("log/outputs");
    if !out.is_dir() {
        return None;
    }
    let files = output_files(&out);
    let (first, _) = files.first()?;
    std::fs::metadata(first).ok().map(|m| m.len())
}

fn update(ledger: &mut Map<String, Value>, key: &str, size: u64) {
    let mut entry = ledger
        .get(key)
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_else(|| {
            let mut m = Map::new();
            m.insert("max".to_string(), Value::from(0u64));
            m.insert("n".to_string(), Value::from(0u64));
            m.insert("min".to_string(), Value::from(size));
            m.insert("bad".to_string(), Value::from(false));
            m
        });
    let max = entry.get("max").and_then(|v| v.as_u64()).unwrap_or(0);
    let min = entry.get("min").and_then(|v| v.as_u64()).unwrap_or(size);
    let n = entry.get("n").and_then(|v| v.as_u64()).unwrap_or(0);
    let bad = entry.get("bad").and_then(|v| v.as_bool()).unwrap_or(false);
    entry.insert("max".to_string(), Value::from(max.max(size)));
    entry.insert("min".to_string(), Value::from(min.min(size)));
    entry.insert("n".to_string(), Value::from(n + 1));
    entry.insert("bad".to_string(), Value::from(bad || size > RECORD_MAX));
    entry.insert("ts".to_string(), Value::from(now_iso()));
    ledger.insert(key.to_string(), Value::Object(entry));
}

fn sha1_hex(s: &str) -> String {
    let mut h = Sha1::new();
    h.update(s.as_bytes());
    h.finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
}

pub const HELP: &str = "用法: atools hook output-ledger

记录 post_bash 命令的输出字节与失败摘要；从 stdin 读 JSON 事件。

退出码:
  0  成功（异常亦不阻断会话）
";

/// 校验单入口参数：Some(退出码) 表示已处理（帮助/错误），None 继续处理事件。
fn check_args(args: &[String]) -> Option<i32> {
    match args.first().map(|s| s.as_str()) {
        None => None,
        Some("-h") | Some("--help") | Some("help") => {
            print!("{HELP}");
            Some(0)
        }
        Some(other) => {
            eprintln!("atools hook output-ledger: unknown argument {other:?} (try --help)");
            Some(2)
        }
    }
}

/// 单入口：从 stdin 读事件后记录。
pub fn run(args: &[String]) -> i32 {
    if let Some(rc) = check_args(args) {
        return rc;
    }
    let mut raw = String::new();
    if std::io::Read::read_to_string(&mut std::io::stdin(), &mut raw).is_err() {
        return 0;
    }
    let event: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return 0,
    };
    handle_event(&event);
    0
}

/// 合并入口复用：对已解析的事件记录（不读 stdin，避免与 lang 争抢同一 stdin）。
pub fn run_event(args: &[String], event: &Value) -> i32 {
    if let Some(rc) = check_args(args) {
        return rc;
    }
    handle_event(event);
    0
}

fn handle_event(event: &Value) {
    if !event.is_object() {
        return;
    }
    let command = str_field(event, "command");
    if command.trim().is_empty() {
        return;
    }
    record_failure(event);
    let size = match output_size(event) {
        Some(s) => s,
        None => return,
    };
    let _lock = match StateLock::acquire_at(&state_lock_path()) {
        Ok(l) => l,
        Err(_) => return,
    };
    let path = ledger_path();
    let mut ledger: Map<String, Value> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let segs: Vec<String> = re::split(&SEG_SPLIT, &command)
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let mut seen: Vec<String> = Vec::new();
    for seg in segs {
        if seen.contains(&seg) {
            continue;
        }
        seen.push(seg.clone());
        if re::is_match(&NO_OUTPUT, &seg) {
            continue;
        }
        update(&mut ledger, &format!("exact:{}", sha1_hex(&seg)), size);
        update(
            &mut ledger,
            &format!("shape:{}", sha1_hex(&shape(&seg))),
            size,
        );
    }
    let sid = str_field(event, "session");
    if !sid.is_empty() {
        update_session_state(&sid, size);
    }
    if ledger.len() > MAX_ENTRIES {
        let mut items: Vec<(String, Value)> = ledger.into_iter().collect();
        items.sort_by(|a, b| {
            let ta = a.1.get("ts").and_then(|v| v.as_str()).unwrap_or("");
            let tb = b.1.get("ts").and_then(|v| v.as_str()).unwrap_or("");
            tb.cmp(ta)
        });
        items.truncate(MAX_ENTRIES);
        ledger = items.into_iter().collect();
    }
    if let Ok(text) = serde_json::to_string(&Value::Object(ledger)) {
        let _ = at_core::tmpfile::atomic_write(&path, text.as_bytes());
    }
}
