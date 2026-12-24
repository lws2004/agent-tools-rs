//! hook-parallel-patch — 本地并发 tool call 补丁：检测 / 重打 freehand-ai 的并行 bash 执行支持。
//!
//! 与 ~/.agents/scripts/freehand-parallel/patch.py（含 verify.py）行为等价：
//!   --check    输出单行 JSON 检查结果（0=已就位, 1=未就位或失配）
//!   --ensure   检测并在需要时重打（供 on_session_start hook 调用）
//!   --dry-run  仅打印将执行的动作，不改文件
//!   --verify   端到端验证同轮 bash 真并发

mod subs;

use at_core::pathutil;
use at_core::pyjson;
use at_core::timefmt::now_iso;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const APP_BUNDLE: &str = "/Applications/Freehand.app";
const EXPECTED_VERSION: &str = "0.1.6";

fn home() -> PathBuf {
    PathBuf::from(pathutil::home())
}

fn cli_base() -> PathBuf {
    home().join(".local/share/uv/tools/freehand-ai/lib/python3.15/site-packages/freehand")
}

fn app_base() -> PathBuf {
    PathBuf::from("/Applications/Freehand.app/Contents/Resources/freehand/_internal/freehand")
}

fn config_path() -> PathBuf {
    home().join(".freehand/config.json")
}

fn log_path() -> PathBuf {
    home().join(".freehand/logs/freehand-parallel-patch.log")
}

pub const HELP: &str =
    "用法: atools hook parallel-patch (--check | --ensure | --dry-run | --verify) [--no-app]

本地并发 tool call patch：检测 / 重打 freehand-ai 的并行 bash 执行支持。

options:
  -h, --help   show this help message and exit
  --check      检查 patch 状态，输出单行 JSON
  --ensure     检测并在需要时重打（hook 入口）
  --dry-run    仅打印将执行的动作
  --verify     端到端验证同轮 bash 真并发
  --no-app     仅处理 CLI，跳过 /Applications/Freehand.app 内嵌副本
";

fn log(msg: &str) {
    let p = log_path();
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&p)
    {
        let _ = f.write_all(format!("{} {}\n", now_iso(), msg).as_bytes());
    }
}

fn atomic_write(path: &Path, text: &str) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!("{}.parallel-patch.tmp", name));
    if std::fs::write(&tmp, text).is_err() {
        return;
    }
    if let Ok(meta) = std::fs::metadata(path) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(
            &tmp,
            std::fs::Permissions::from_mode(meta.permissions().mode()),
        );
    }
    let _ = std::fs::rename(&tmp, path);
}

fn first_line_90(s: &str) -> String {
    let line = s.trim().lines().next().unwrap_or("");
    line.chars().take(90).collect()
}

fn apply_subs(src: &str, kind: &str) -> Result<String, String> {
    let subs: &[(&str, &str)] = if kind == "session" {
        subs::SESSION_SUBS
    } else {
        subs::AGENT_SUBS
    };
    let mut out = src.to_string();
    for (old, new) in subs {
        let cnt = out.matches(old).count();
        if cnt != 1 {
            return Err(format!("anchor count={}: {}", cnt, first_line_90(old)));
        }
        out = out.replace(old, new);
    }
    Ok(out)
}

fn upgrade_v1_to_v2(src: &str, kind: &str) -> Result<String, String> {
    if kind == "session" {
        return Ok(src.replace(subs::OLD_MARK, subs::MARK));
    }
    let mut out = src.to_string();
    for (old, new) in subs::V1_AGENT_SUBS {
        let cnt = out.matches(old).count();
        if cnt != 1 {
            return Err(format!("v1 anchor count={}: {}", cnt, first_line_90(old)));
        }
        out = out.replace(old, new);
    }
    Ok(out.replace(subs::OLD_MARK, subs::MARK))
}

/// 纯 Rust 词法语法校验（无 python3 子进程）：检查括号/方括号/花括号配对与
/// 字符串闭合，对齐 Python 原版对补丁后源码的基本语法护栏。
fn py_compile_ok(src: &str, _path: &Path) -> Result<(), String> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<(u8, usize)> = Vec::new();
    let mut line = 1usize;
    while i < bytes.len() {
        let c = bytes[i];
        match c {
            b'\n' => {
                line += 1;
                i += 1;
            }
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'\'' | b'"' => {
                let q = c;
                let triple = i + 2 < bytes.len() && bytes[i + 1] == q && bytes[i + 2] == q;
                i += if triple { 3 } else { 1 };
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'\n' {
                        line += 1;
                    }
                    if triple {
                        if i + 2 < bytes.len()
                            && bytes[i] == q
                            && bytes[i + 1] == q
                            && bytes[i + 2] == q
                        {
                            i += 3;
                            closed = true;
                            break;
                        }
                    } else if bytes[i] == q {
                        i += 1;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    return Err(format!("EOL while scanning string literal (line {line})"));
                }
            }
            b'(' | b'[' | b'{' => {
                stack.push((c, line));
                i += 1;
            }
            b')' | b']' | b'}' => {
                let want = match c {
                    b')' => b'(',
                    b']' => b'[',
                    _ => b'{',
                };
                match stack.pop() {
                    Some((open, _)) if open == want => {}
                    _ => return Err(format!("unmatched closing bracket at line {line}")),
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    if let Some((_, open_line)) = stack.last() {
        return Err(format!("unclosed bracket at line {open_line}"));
    }
    Ok(())
}

fn sha256_12(s: &str) -> String {
    let d = Sha256::digest(s.as_bytes());
    let hex = format!("{:x}", d);
    hex.chars().take(12).collect()
}

fn ensure_config(write: bool, dry_run: bool) -> bool {
    let path = config_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(_) => return false,
    };
    let mut data: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => return false,
    };
    if data.get("parallel_bash_calls").and_then(|v| v.as_bool()) == Some(true) {
        return false;
    }
    if !write || dry_run {
        return true;
    }
    if let Some(obj) = data.as_object_mut() {
        obj.insert("parallel_bash_calls".to_string(), Value::Bool(true));
    } else {
        return false;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!("{}.parallel-patch.tmp", name));
    let out = format!("{}\n", pyjson::dumps_indent1(&data));
    if std::fs::write(&tmp, out).is_err() {
        return false;
    }
    if let Ok(meta) = std::fs::metadata(&path) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(
            &tmp,
            std::fs::Permissions::from_mode(meta.permissions().mode()),
        );
    }
    let _ = std::fs::rename(&tmp, &path);
    true
}

fn check_target(path: &Path, apply: bool, kind: &str) -> Map<String, Value> {
    let mut info = Map::new();
    info.insert(
        "path".to_string(),
        Value::from(path.to_string_lossy().into_owned()),
    );
    info.insert("kind".to_string(), Value::from(kind));
    info.insert("exists".to_string(), Value::from(path.is_file()));
    info.insert("patched".to_string(), Value::from(false));
    info.insert("action".to_string(), Value::from("none"));
    info.insert("error".to_string(), Value::from(""));
    if !path.is_file() {
        info.insert("error".to_string(), Value::from("missing target"));
        return info;
    }
    let src = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            info.insert("error".to_string(), Value::from(e.to_string()));
            return info;
        }
    };
    let markers: &[&str] = if kind == "session" {
        subs::SESSION_MARKERS
    } else {
        subs::PATCH_MARKERS
    };
    if src.contains(subs::MARK) {
        let missing: Vec<&str> = markers
            .iter()
            .copied()
            .filter(|m| !src.contains(m))
            .collect();
        if !missing.is_empty() {
            info.insert(
                "error".to_string(),
                Value::from(format!("partial patch: missing {}", missing.join(", "))),
            );
        } else {
            info.insert("patched".to_string(), Value::from(true));
        }
        return info;
    }
    if src.contains(subs::OLD_MARK) {
        let upgraded = match upgrade_v1_to_v2(&src, kind) {
            Ok(u) => u,
            Err(e) => {
                info.insert("error".to_string(), Value::from(e));
                return info;
            }
        };
        if let Err(e) = py_compile_ok(&upgraded, path) {
            info.insert("error".to_string(), Value::from(e));
            return info;
        }
        info.insert(
            "action".to_string(),
            Value::from(if apply { "upgraded" } else { "needs_upgrade" }),
        );
        if apply {
            atomic_write(path, &upgraded);
            info.insert("sha256".to_string(), Value::from(sha256_12(&upgraded)));
        }
        return info;
    }
    let patched = match apply_subs(&src, kind) {
        Ok(p) => p,
        Err(e) => {
            info.insert("error".to_string(), Value::from(e));
            return info;
        }
    };
    if let Err(e) = py_compile_ok(&patched, path) {
        info.insert("error".to_string(), Value::from(e));
        return info;
    }
    info.insert(
        "action".to_string(),
        Value::from(if apply { "patched" } else { "needs_patch" }),
    );
    if apply {
        atomic_write(path, &patched);
        info.insert("sha256".to_string(), Value::from(sha256_12(&patched)));
    }
    info
}

// ---- verify（等价 verify.py）----

fn check_line(ok: bool, label: &str, detail: &str) {
    let tag = if ok { "PASS" } else { "FAIL" };
    if detail.is_empty() {
        println!("[{}] {}", tag, label);
    } else {
        println!("[{}] {} — {}", tag, label, detail);
    }
}

fn cmd_for(td: &str, tag: &str, dur: u32, lib: &str) -> String {
    format!(
        "source {}; echo $(now_ms) > {}/{}0; sleep {}; echo $(now_ms) > {}/{}1; echo {}_OK",
        lib,
        td,
        tag,
        dur,
        td,
        tag,
        tag.to_uppercase()
    )
}

fn read_ms(p: &Path) -> Option<f64> {
    std::fs::read_to_string(p)
        .ok()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .map(|v| v / 1000.0)
}

fn run_verify() -> i32 {
    let mut ok = true;
    let cfg = std::fs::read_to_string(config_path())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .unwrap_or(Value::Null);
    let cfg_ok = cfg.get("parallel_bash_calls").and_then(|v| v.as_bool()) == Some(true);
    check_line(cfg_ok, "并行开关已打开", "parallel_bash_calls=true");
    ok &= cfg_ok;

    let st: Value = serde_json::from_str(&run_check_json(false)).unwrap_or(Value::Null);
    let targets = st.get("targets").and_then(|v| v.as_array());
    let targets_n = targets.map(|a| a.len()).unwrap_or(0);
    let all_patched = targets
        .map(|a| {
            a.iter()
                .all(|t| t.get("patched").and_then(|v| v.as_bool()) == Some(true))
        })
        .unwrap_or(false);
    let patch_ok = st.get("ok").and_then(|v| v.as_bool()) == Some(true) && all_patched;
    check_line(
        patch_ok,
        "4 处 patch 均生效",
        &format!("targets={}", targets_n),
    );
    ok &= patch_ok;

    let td = std::env::temp_dir().join(format!("fh-parallel-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&td);
    let td_str = td.to_string_lossy().into_owned();
    let lib = home().join(".agents/scripts/freehand-parallel/timestamp.sh");
    let sleep_s = 3u32;
    let task = format!(
        "请在同一轮里并发执行以下两条独立的 bash 命令（不要合并成一条，也不要分两轮），执行完只报告两条命令的输出：\n1) {}\n2) {}",
        cmd_for(&td_str, "a", sleep_s, &lib.to_string_lossy()),
        cmd_for(&td_str, "b", sleep_s, &lib.to_string_lossy())
    );
    let events_path = td.join("events.jsonl");
    let events_file = match std::fs::File::create(&events_path) {
        Ok(f) => f,
        Err(_) => {
            check_line(false, "新会话执行完成", "cannot create events file");
            return 1;
        }
    };
    let mut child = match Command::new("freehand")
        .args(["-p", "-", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::from(events_file))
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            check_line(false, "新会话执行完成", &format!("spawn failed: {}", e));
            let _ = std::fs::remove_dir_all(&td);
            return 1;
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(task.as_bytes());
    }
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if start.elapsed() >= Duration::from_secs(180) {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => break None,
        }
    };
    let code = status.and_then(|s| s.code()).unwrap_or(-1);
    check_line(code == 0, "新会话执行完成", &format!("exit={}", code));
    ok &= code == 0;

    let a0 = read_ms(&td.join("a0"));
    let a1 = read_ms(&td.join("a1"));
    let b0 = read_ms(&td.join("b0"));
    let b1 = read_ms(&td.join("b1"));
    let pair_ok = a0.is_some() && a1.is_some() && b0.is_some() && b1.is_some();
    check_line(pair_ok, "两条命令均运行并落盘时间戳", "");
    ok &= pair_ok;
    if let (Some(a0), Some(a1), Some(b0), Some(b1)) = (a0, a1, b0, b1) {
        let overlap = a1.min(b1) - a0.max(b0);
        let elapsed = a1.max(b1) - a0.min(b0);
        let overlap_ok = overlap >= sleep_s as f64 * 0.8;
        let detail = format!(
            "overlap={:.2}s, wall={:.2}s, a={:.2}s, b={:.2}s (串行应 ~{}s)",
            overlap,
            elapsed,
            a1 - a0,
            b1 - b0,
            sleep_s * 2
        );
        check_line(overlap_ok, "同轮真并发（时间区间重叠）", &detail);
        ok &= overlap_ok;
        let events_text = std::fs::read_to_string(&events_path).unwrap_or_default();
        let starts = events_text.matches("\"type\": \"tool_start\"").count();
        let starts_ok = starts >= 2;
        check_line(
            starts_ok,
            "事件流含 >=2 次同轮 tool_start",
            &format!("starts={}", starts),
        );
        ok &= starts_ok;
        println!("最终: {}", if ok { "PASS" } else { "FAIL" });
        let _ = std::fs::remove_dir_all(&td);
        return if ok { 0 } else { 1 };
    }
    println!("最终: {}", if ok { "PASS" } else { "FAIL" });
    let _ = std::fs::remove_dir_all(&td);
    if ok {
        0
    } else {
        1
    }
}

/// --check 的 JSON 输出（供 --verify 进程内复用，避免 fork 自身）。
fn run_check_json(no_app: bool) -> String {
    let mut bases: Vec<PathBuf> = vec![cli_base()];
    if !no_app {
        bases.push(app_base());
    }
    let mut targets: Vec<(PathBuf, &str)> = Vec::new();
    for base in &bases {
        targets.push((base.join("runtime/agent.py"), "agent"));
    }
    for base in &bases {
        targets.push((base.join("session.py"), "session"));
    }
    let results: Vec<Map<String, Value>> = targets
        .iter()
        .map(|(t, kind)| check_target(t, false, kind))
        .collect();
    let cfg_changed = ensure_config(false, false);
    let ok = results.iter().all(|r| {
        r.get("patched").and_then(|v| v.as_bool()) == Some(true)
            || matches!(
                r.get("action").and_then(|v| v.as_str()),
                Some("patched") | Some("upgraded")
            )
    });
    let mut root = Map::new();
    root.insert("ok".into(), Value::from(ok));
    root.insert("mode".into(), Value::from("check"));
    root.insert("config_changed".into(), Value::from(cfg_changed));
    root.insert(
        "targets".into(),
        Value::Array(results.into_iter().map(Value::Object).collect()),
    );
    Value::Object(root).to_string()
}

fn usage_error(msg: &str) -> i32 {
    eprintln!("parallel-patch: error: {}", msg);
    eprintln!("{}", HELP);
    2
}

pub fn run(args: &[String]) -> i32 {
    let mut mode: Option<&str> = None;
    let mut no_app = false;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                print!("{}", HELP);
                return 0;
            }
            "--check" | "--ensure" | "--dry-run" | "--verify" => {
                if mode.is_some() {
                    return usage_error(
                        "only one of --check --ensure --dry-run --verify is allowed",
                    );
                }
                mode = Some(match args[i].as_str() {
                    "--check" => "check",
                    "--ensure" => "ensure",
                    "--dry-run" => "dry-run",
                    _ => "verify",
                });
                i += 1;
            }
            "--app" => {
                i += 1;
            }
            "--no-app" => {
                no_app = true;
                i += 1;
            }
            other => {
                return usage_error(&format!("unrecognized arguments: {}", other));
            }
        }
    }
    let mode = match mode {
        Some(m) => m,
        None => {
            return usage_error(
                "one of the arguments --check --ensure --dry-run --verify is required",
            )
        }
    };
    if mode == "verify" {
        return run_verify();
    }
    let _ = EXPECTED_VERSION;
    let mut bases: Vec<PathBuf> = vec![cli_base()];
    if !no_app {
        bases.push(app_base());
    }
    let mut targets: Vec<(PathBuf, &str)> = Vec::new();
    for base in &bases {
        targets.push((base.join("runtime/agent.py"), "agent"));
    }
    for base in &bases {
        targets.push((base.join("session.py"), "session"));
    }
    let apply = mode == "ensure";
    let dry_run = mode == "dry-run";
    let results: Vec<Map<String, Value>> = targets
        .iter()
        .map(|(t, kind)| check_target(t, apply, kind))
        .collect();
    let cfg_changed = ensure_config(apply, dry_run);
    let mut ok = results.iter().all(|r| {
        r.get("patched").and_then(|v| v.as_bool()) == Some(true)
            || matches!(
                r.get("action").and_then(|v| v.as_str()),
                Some("patched") | Some("upgraded")
            )
    });
    let app_base_str = app_base().to_string_lossy().into_owned();
    let app_patched = results.iter().any(|r| {
        r.get("path")
            .and_then(|v| v.as_str())
            .map(|p| p.starts_with(&app_base_str))
            .unwrap_or(false)
            && matches!(
                r.get("action").and_then(|v| v.as_str()),
                Some("patched") | Some("upgraded")
            )
    });
    let mut results = results;
    if !no_app && app_patched && ok && apply {
        let st = Command::new("codesign")
            .args(["--force", "--sign", "-", APP_BUNDLE])
            .output();
        match st {
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                ok = false;
                let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
                if let Some(last) = results.last_mut() {
                    last.insert(
                        "error".to_string(),
                        Value::from(format!("codesign failed: {}", msg)),
                    );
                }
            }
            Err(e) => {
                ok = false;
                if let Some(last) = results.last_mut() {
                    last.insert(
                        "error".to_string(),
                        Value::from(format!("codesign failed: {}", e)),
                    );
                }
            }
        }
    }
    if mode == "check" || mode == "dry-run" {
        let mut out = Map::new();
        out.insert("ok".to_string(), Value::from(ok));
        out.insert("mode".to_string(), Value::from(mode));
        out.insert("config_changed".to_string(), Value::from(cfg_changed));
        out.insert(
            "targets".to_string(),
            Value::Array(results.into_iter().map(Value::Object).collect()),
        );
        println!("{}", pyjson::dumps(&Value::Object(out)));
        return if mode == "check" && !ok { 1 } else { 0 };
    }
    for r in &results {
        let action = r.get("action").and_then(|v| v.as_str()).unwrap_or("");
        let path = r.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let error = r.get("error").and_then(|v| v.as_str()).unwrap_or("");
        if matches!(action, "patched" | "upgraded") {
            let sha = r.get("sha256").and_then(|v| v.as_str()).unwrap_or("");
            log(&format!("{} {} sha256={}", action, path, sha));
        } else if !error.is_empty() {
            log(&format!("FAILED {}: {}", path, error));
            eprintln!("freehand-parallel-patch: {}: {}", path, error);
        }
    }
    if ok {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::py_compile_ok;
    use std::path::Path;

    #[test]
    fn lexical_check_accepts_patched_python() {
        let src = "def f():\n    return ('a', [1, 2], {\"k\": 'v'})  # comment\n";
        assert!(py_compile_ok(src, Path::new("x.py")).is_ok());
    }

    #[test]
    fn lexical_check_rejects_unbalanced_and_unclosed() {
        assert!(py_compile_ok("def f(:\n", Path::new("x.py")).is_err());
        assert!(py_compile_ok("s = 'abc\n", Path::new("x.py")).is_err());
    }
}
