//! replace：带退避重试的 ov write 包装，含 CAS 版本冲突检测。

use serde_json::Value;
use std::process::Command;
use std::thread;
use std::time::Duration;

const USAGE: &str = "用法: ovm replace <uri> --content <text>|--from-file <path> --mode <create|replace|append> [--wait] [--retries N] [--json]";

struct Opt {
    uri: String,
    content: String,
    from_file: String,
    mode: String,
    wait: bool,
    json: bool,
    cas: bool,
    retries: u32,
    base_delay: u64,
}

fn parse_args(args: &[String]) -> Option<Opt> {
    let mut opt = Opt {
        uri: String::new(),
        content: String::new(),
        from_file: String::new(),
        mode: "create".to_string(),
        wait: false,
        json: false,
        cas: true,
        retries: 6,
        base_delay: 200,
    };
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--content" => {
                i += 1;
                opt.content = args.get(i).cloned().unwrap_or_default();
            }
            "--from-file" => {
                i += 1;
                opt.from_file = args.get(i).cloned().unwrap_or_default();
            }
            "--mode" => {
                i += 1;
                opt.mode = args.get(i).cloned().unwrap_or_default();
            }
            "--wait" => opt.wait = true,
            "--json" => opt.json = true,
            "--retries" => {
                i += 1;
                opt.retries = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(6);
            }
            "--base-delay" => {
                i += 1;
                opt.base_delay = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(200);
            }
            "--no-cas" => opt.cas = false,
            "-h" | "--help" => {
                println!("{}", USAGE);
                std::process::exit(0);
            }
            _ if a.starts_with('-') => {
                eprintln!("未知参数: {}", a);
                return None;
            }
            _ => positional.push(args[i].clone()),
        }
        i += 1;
    }
    opt.uri = positional.first().cloned().unwrap_or_default();
    Some(opt)
}

pub struct OvResult {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

fn run_ov(args: &[String]) -> OvResult {
    match Command::new(crate::ovbin::resolve()).args(args).output() {
        Ok(o) => OvResult {
            code: o.status.code().unwrap_or(1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        },
        Err(e) => OvResult {
            code: 1,
            stdout: String::new(),
            stderr: e.to_string(),
        },
    }
}

fn combined(r: &OvResult) -> String {
    format!("{}\n{}", r.stdout, r.stderr)
}

pub fn is_ok(r: &OvResult) -> bool {
    let s = combined(r);
    for line in s.lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            if v.get("ok").and_then(|x| x.as_bool()) == Some(true) {
                return true;
            }
        }
    }
    false
}

pub fn is_retryable(r: &OvResult) -> bool {
    let s = combined(r);
    s.contains("\"conflict_type\":\"timestamp_version_mismatch\"")
        || s.contains("\"conflict_type\": \"timestamp_version_mismatch\"")
        || s.contains("\"conflict_type\":\"path_busy\"")
        || s.contains("\"conflict_type\": \"path_busy\"")
        || s.contains("\"retryable\":true")
        || s.contains("\"retryable\": true")
        || s.contains("resource is busy")
}

pub fn is_cas_conflict(r: &OvResult) -> bool {
    let s = combined(r);
    s.contains("\"conflict_type\":\"timestamp_version_mismatch\"")
        || s.contains("\"conflict_type\": \"timestamp_version_mismatch\"")
}

fn read_version(uri: &str) -> Option<String> {
    let args = vec![
        "read".to_string(),
        uri.to_string(),
        "--with-meta".to_string(),
        "-o".to_string(),
        "json".to_string(),
    ];
    let r = run_ov(&args);
    if r.code != 0 {
        return None;
    }
    let j: Value = serde_json::from_str(r.stdout.trim()).ok()?;
    let v = j.get("result")?.get("meta")?.get("timestamp_version")?;
    match v {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(clippy::too_many_lines)]
pub fn run(args: &[String]) -> i32 {
    let opt = match parse_args(args) {
        Some(v) => v,
        None => return 2,
    };
    if opt.uri.is_empty() || (opt.content.is_empty() && opt.from_file.is_empty()) {
        eprintln!("{}", USAGE);
        return 2;
    }
    if !opt.content.is_empty() && !opt.from_file.is_empty() {
        eprintln!("--content 与 --from-file 只能二选一");
        return 2;
    }
    let use_cas = opt.cas && opt.mode == "replace";
    let mut delay = opt.base_delay;
    for attempt in 1..=opt.retries {
        let mut expected_version: Option<String> = None;
        if use_cas {
            expected_version = read_version(&opt.uri);
            if expected_version.is_none() {
                eprintln!("[CAS 预读失败] {} (回退为无 CAS 写入)", opt.uri);
            }
        }
        let mut ov_args = vec![
            "write".to_string(),
            opt.uri.clone(),
            "-o".to_string(),
            "json".to_string(),
        ];
        if !opt.from_file.is_empty() {
            ov_args.push("--from-file".to_string());
            ov_args.push(opt.from_file.clone());
        } else {
            ov_args.push("--content".to_string());
            ov_args.push(opt.content.clone());
        }
        ov_args.push("--mode".to_string());
        ov_args.push(opt.mode.clone());
        if opt.wait {
            ov_args.push("--wait".to_string());
        }
        if let Some(v) = expected_version {
            ov_args.push("--expected-timestamp-version".to_string());
            ov_args.push(v);
        }
        let res = run_ov(&ov_args);
        let text = combined(&res);
        if is_ok(&res) {
            if opt.json {
                if !res.stdout.is_empty() {
                    print!("{}", res.stdout);
                } else {
                    print!("{}", res.stderr);
                }
            } else {
                println!("[写入成功] {} (第 {} 次尝试)", opt.uri, attempt);
                let body = (res.stdout.clone() + "\n" + &res.stderr).trim().to_string();
                match serde_json::from_str::<Value>(&body) {
                    Ok(j) => {
                        let r = j.get("result").unwrap_or(&Value::Null);
                        println!(
                            "  written_bytes={} vector_status={} overview_status={}",
                            r.get("written_bytes")
                                .map(|v| v.to_string())
                                .unwrap_or_default(),
                            r.get("vector_status")
                                .map(|v| v.to_string())
                                .unwrap_or_default(),
                            r.get("overview_status")
                                .map(|v| v.to_string())
                                .unwrap_or_default(),
                        );
                    }
                    Err(_) => print!("{}", res.stdout),
                }
            }
            return 0;
        }
        if !is_retryable(&res) {
            eprintln!("[写入失败·不可重试] {}", opt.uri);
            eprintln!("{}", &text[..text.len().min(1200)]);
            return 1;
        }
        let is_cas = is_cas_conflict(&res);
        if attempt == opt.retries {
            eprintln!(
                "[写入失败·重试耗尽] {} 共 {} 次全部 {}",
                opt.uri,
                opt.retries,
                if is_cas {
                    "CAS 版本冲突/锁冲突"
                } else {
                    "path_busy"
                }
            );
            eprintln!("{}", &text[..text.len().min(800)]);
            return 1;
        }
        let wait_ms = delay.min(3200);
        let label = if is_cas {
            "CAS timestamp_version_mismatch"
        } else {
            "path_busy"
        };
        eprintln!(
            "[冲突] 第 {}/{} 次命中 {}, {}ms 后重试 ({})",
            attempt, opt.retries, label, wait_ms, opt.uri
        );
        thread::sleep(Duration::from_millis(wait_ms));
        delay = delay.saturating_mul(2);
    }
    1
}
