//! write：正文 → 落点判定(memory_route.py) → 新建写入 → 回读。

use chrono::Datelike;
use serde_json::Value;
use std::fs;
use std::process::Command;

const ROUTE: &str = "/Users/lanws/.agents/skills/typed-decide/scripts/memory_route.py";
const USAGE: &str = "用法: ovm write --file <正文.md> --title <标题> [--kind events] [--scope user|repo] [--repo <名>] [--candidate '<uri>|<摘要>'] [--dry-run] [--wait]";

struct Opt {
    file: String,
    title: String,
    kind: String,
    scope: String,
    repo: String,
    dry: bool,
    wait: bool,
    candidates: Vec<String>,
}

fn parse_args(args: &[String]) -> Option<Opt> {
    let mut opt = Opt {
        file: String::new(),
        title: String::new(),
        kind: "events".to_string(),
        scope: "user".to_string(),
        repo: String::new(),
        dry: false,
        wait: false,
        candidates: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--file" => {
                i += 1;
                opt.file = args.get(i).cloned().unwrap_or_default();
            }
            "--title" => {
                i += 1;
                opt.title = args.get(i).cloned().unwrap_or_default();
            }
            "--kind" => {
                i += 1;
                opt.kind = args.get(i).cloned().unwrap_or_default();
            }
            "--scope" => {
                i += 1;
                opt.scope = args.get(i).cloned().unwrap_or_default();
            }
            "--repo" => {
                i += 1;
                opt.repo = args.get(i).cloned().unwrap_or_default();
            }
            "--candidate" => {
                i += 1;
                opt.candidates
                    .push(args.get(i).cloned().unwrap_or_default());
            }
            "--dry-run" => opt.dry = true,
            "--wait" | "--sync" => opt.wait = true,
            "-h" | "--help" => {
                println!("{}", USAGE);
                std::process::exit(0);
            }
            _ => {
                eprintln!("未知参数: {}", a);
                return None;
            }
        }
        i += 1;
    }
    Some(opt)
}

pub fn new_uri(kind: &str, title: &str, scope: &str, repo: &str) -> Result<String, String> {
    if title.is_empty() {
        return Err("missing --title".to_string());
    }
    if title.chars().any(char::is_whitespace) {
        return Err(format!("title must not contain whitespace: {:?}", title));
    }
    let now = chrono::Local::now();
    let ymd = format!("{}/{:02}/{:02}", now.year(), now.month(), now.day());
    if scope == "repo" {
        if repo.is_empty() {
            return Err("missing --repo for scope=repo".to_string());
        }
        return Ok(format!(
            "viking://user/default/peers/{}/memories/{}/{}/{}.md",
            repo, kind, ymd, title
        ));
    }
    if scope == "agent" {
        return Ok(format!(
            "viking://agent/memories/{}/{}/{}.md",
            kind, ymd, title
        ));
    }
    Ok(format!(
        "viking://user/default/memories/{}/{}/{}.md",
        kind, ymd, title
    ))
}

// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(clippy::too_many_lines)]
pub fn run(args: &[String]) -> i32 {
    let opt = match parse_args(args) {
        Some(v) => v,
        None => return 2,
    };
    if opt.file.is_empty() || opt.title.is_empty() {
        eprintln!("{}", USAGE);
        return 2;
    }
    let body = match fs::read_to_string(&opt.file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("读取文件失败 {}: {}", opt.file, e);
            return 3;
        }
    };
    let mut route_args = vec!["--new".to_string(), body, "--json".to_string()];
    for c in &opt.candidates {
        route_args.push("--candidate".to_string());
        route_args.push(c.clone());
    }
    let route_out = Command::new("python3")
        .arg(ROUTE)
        .args(&route_args)
        .output();
    let verdict: Value = match route_out {
        Ok(o) if o.status.success() => match serde_json::from_slice(&o.stdout) {
            Ok(v) => v,
            Err(e) => {
                eprintln!(
                    "落点判定解析失败: {}\n{}",
                    e,
                    String::from_utf8_lossy(&o.stdout)
                );
                return 3;
            }
        },
        Ok(o) => {
            eprintln!(
                "落点判定失败:\n{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            return 3;
        }
        Err(e) => {
            eprintln!("落点判定失败: {}", e);
            return 3;
        }
    };
    let action = verdict.get("action").and_then(|v| v.as_str()).unwrap_or("");
    let why = verdict.get("why").and_then(|v| v.as_str()).unwrap_or("");
    println!("[落点判定] action={} | {}", action, why);

    match action {
        "new" => {
            let uri = match new_uri(&opt.kind, &opt.title, &opt.scope, &opt.repo) {
                Ok(u) => u,
                Err(e) => {
                    eprintln!("URI 计算失败: {}", e);
                    return 3;
                }
            };
            println!("[将新建] {}  (通道 viking)", uri);
            if opt.dry {
                return 0;
            }
            let mut write_args = vec![
                uri.clone(),
                "--from-file".to_string(),
                opt.file.clone(),
                "--mode".to_string(),
                "create".to_string(),
            ];
            if opt.wait {
                write_args.push("--wait".to_string());
            }
            let rc = crate::replace::run(&write_args);
            if rc != 0 {
                return rc;
            }
            println!("[回读] {}", uri);
            if let Ok(o) = Command::new(crate::ovbin::resolve())
                .args(["read", &uri])
                .output()
            {
                let text = String::from_utf8_lossy(&o.stdout);
                for line in text.lines().take(6) {
                    println!("{}", line);
                }
            }
            0
        }
        "merge" => {
            let cands = verdict
                .get("candidates")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let pos = verdict
                .get("position")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize;
            let target = cands
                .get(pos)
                .or_else(|| cands.first())
                .and_then(|v| v.as_str())
                .unwrap_or("(判定未给出目标)");
            println!("[应并入] {}", target);
            println!("并入请显式执行: ovm replace <uri> --from-file <正文.md> --mode replace  (要强一致再补 --wait)");
            println!("脚本不自动改写既有条目 —— 覆盖既有结论要先看清楚。");
            0
        }
        _ => {
            eprintln!("[交人工] 落点判定为 curator: {}", why);
            2
        }
    }
}
