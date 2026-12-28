//! remember：提交消息给 OpenViking 后台抽取（REST sessions/messages/commit）。

use serde_json::Value;
use std::fs;
use std::time::Duration;
use ureq::Agent;

const USAGE: &str = "用法: ovm remember \"<text>\" | ovm remember --file <path.md> | ovm remember --role assistant \"<text>\"";

fn post(base: &str, path: &str, payload: Value) -> Result<Value, String> {
    let agent: Agent = Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .build()
        .into();
    let url = format!("{}{}", base, path);
    let mut resp = agent
        .post(&url)
        .header("Content-Type", "application/json")
        .send(payload.to_string())
        .map_err(|e| e.to_string())?;
    let body = resp
        .body_mut()
        .with_config()
        .limit(1 << 20)
        .read_to_string()
        .map_err(|e| e.to_string())?;
    if body.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&body).map_err(|e| e.to_string())
}

pub fn run(args: &[String]) -> i32 {
    let base = std::env::var("OV_ENDPOINT")
        .unwrap_or_else(|_| "http://127.0.0.1:1933".to_string())
        .trim_end_matches('/')
        .to_string();
    let mut role = "user".to_string();
    let mut text: Option<String> = None;
    let mut file: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "-h" | "--help" => {
                println!("ov-remember.py — `ovm remember`: 提交文本给 OpenViking 后台抽取（等价 MCP openviking__remember）。\n{}", USAGE);
                println!("环境: OV_ENDPOINT 可覆盖默认 http://127.0.0.1:1933");
                println!();
                return 0;
            }
            "--role" => {
                i += 1;
                role = args.get(i).cloned().unwrap_or_default();
            }
            "--file" => {
                i += 1;
                file = args.get(i).cloned();
            }
            _ => {
                text = Some(match text {
                    Some(t) => format!("{}\n{}", t, args[i]),
                    None => args[i].clone(),
                });
            }
        }
        i += 1;
    }
    let text = match file {
        Some(p) => match fs::read_to_string(&p) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("读取文件失败 {}: {}", p, e);
                return 1;
            }
        },
        None => text.unwrap_or_default(),
    };
    if text.trim().is_empty() {
        eprintln!("{}", USAGE);
        return 2;
    }
    let sid = format!("ovm-store-{}", uuid_hex(&text));
    if let Err(e) = post(
        &base,
        "/api/v1/sessions",
        serde_json::json!({ "session_id": sid }),
    ) {
        eprintln!("创建会话失败: {}", e);
        return 1;
    }
    if let Err(e) = post(
        &base,
        &format!("/api/v1/sessions/{}/messages", sid),
        serde_json::json!({ "role": role, "content": text }),
    ) {
        eprintln!("提交消息失败: {}", e);
        return 1;
    }
    let res = match post(
        &base,
        &format!("/api/v1/sessions/{}/commit", sid),
        serde_json::json!({}),
    ) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("提交失败: {}", e);
            return 1;
        }
    };
    let task = res
        .get("task_id")
        .and_then(|v| v.as_str())
        .or_else(|| {
            res.get("result")
                .and_then(|r| r.get("task_id"))
                .and_then(|v| v.as_str())
        })
        .map(|s| s.to_string());
    if let Some(task) = task {
        println!(
            "Submitted 1 message(s) for memory extraction (session {}, task_id={}). 后台抽取自动决定新建/更新记忆。",
            sid, task
        );
        return 0;
    }
    let mut buf = serde_json::to_string(&res).unwrap_or_default();
    if buf.len() > 400 {
        buf.truncate(400);
    }
    eprintln!("未提交成功（无 task_id）: {}", buf);
    1
}

/// 12 位随机十六进制（等价 uuid.uuid4().hex[:12]），用当前时间 + 进程号 + 原子计数混合。
fn uuid_hex(_seed: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static CTR: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let pid = std::process::id() as u64;
    let c = CTR.fetch_add(1, Ordering::Relaxed);
    let mut x = now ^ (pid << 32) ^ c.wrapping_mul(0x9E3779B97F4A7C15);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58476D1CE4E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D049BB133111EB);
    x ^= x >> 31;
    format!("{:012x}", x & 0xFFFF_FFFF_FFFF)
}
