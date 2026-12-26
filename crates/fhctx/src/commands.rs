//! fhctx 子命令分发与实现。

use super::*;
use crate::selftest::selftest;
use crate::stage::{shell_cd_prefix, stage_external_file, with_bridged_cwd, with_cwd};
use crate::transport::{call, mcp_call};
/// 供 `atools` 单一入口调用；argv 不含程序名。
pub fn run(args: &[String]) -> i32 {
    if args.is_empty() {
        eprint!("{USAGE}");
        return 1;
    }
    if args
        .iter()
        .any(|a| a == "-h" || a == "--help" || a == "help")
    {
        print!("{USAGE}");
        return 0;
    }
    let (hub, prefix, _backend) = ctx_info();
    let cwd = caller_pwd();
    let cd = shell_cd_prefix(&cwd);
    let cmd = args[0].as_str();
    let rest = &args[1..];
    let tool = |name: &str| format!("{prefix}{name}");

    match cmd {
        "exec" => {
            let mut lang = "shell";
            let mut idx = 0;
            if rest.first().map(|s| s.as_str()) == Some("-l")
                || rest.first().map(|s| s.as_str()) == Some("--lang")
            {
                if rest.len() < 2 {
                    return die("exec -l 需要语言参数");
                }
                lang = rest[1].as_str();
                idx = 2;
            }
            let tail = &rest[idx..];
            let stdin_code = read_stdin_code();
            let has_stdin = !stdin_code.is_empty();
            if !has_stdin && tail.is_empty() {
                return die("exec 需要 CODE 参数（位置参数或 stdin）");
            }
            let code_text = if has_stdin {
                stdin_code.clone()
            } else {
                tail[0].clone()
            };
            let code = if lang == "shell" {
                json!(with_cwd(&cd, &code_text))
            } else {
                eprintln!(
                    "fhctx: 非 shell 语言不自动切换 cwd；请在代码里自行 chdir/process.chdir。"
                );
                json!(code_text)
            };
            let intent = if has_stdin {
                tail.first()
                    .cloned()
                    .unwrap_or_else(|| DEFAULT_INTENT.into())
            } else {
                tail.get(1)
                    .cloned()
                    .unwrap_or_else(|| DEFAULT_INTENT.into())
            };
            let payload = json!({"language": lang, "code": code, "intent": intent}).to_string();
            call(
                &hub,
                &tool("ctx_execute"),
                &with_bridged_cwd(&payload, &cwd),
            )
        }
        "file" => {
            if rest.is_empty() {
                return die("file 需要 PATH 参数");
            }
            let path = stage_external_file(&rest[0]);
            let intent = rest
                .get(1)
                .cloned()
                .unwrap_or_else(|| "extract relevant facts from the file".into());
            let payload = json!({
                "language": "shell",
                "code": "cat \"$CTX_FILE\"",
                "file": path,
                "intent": intent,
            })
            .to_string();
            call(
                &hub,
                &tool("ctx_execute"),
                &with_bridged_cwd(&payload, &cwd),
            )
        }
        "batch" => {
            let mut cmds: Vec<String> = Vec::new();
            let mut queries: Vec<String> = Vec::new();
            let mut in_queries = false;
            for arg in rest {
                if arg == "--" {
                    in_queries = true;
                    continue;
                }
                if in_queries {
                    queries.push(arg.clone());
                } else {
                    cmds.push(with_cwd(&cd, arg));
                }
            }
            if cmds.is_empty() {
                return die("batch 至少需要一个 CMD");
            }
            if queries.is_empty() {
                return die("batch 至少需要一个 QUERY（用 -- 分隔）");
            }
            let payload = json!({"commands": cmds, "queries": queries}).to_string();
            call(&hub, &tool("ctx_batch"), &with_bridged_cwd(&payload, &cwd))
        }
        "cache" => {
            let stdin_code = read_stdin_code();
            let has_stdin = !stdin_code.is_empty();
            let (key, code_text, _intent) = if has_stdin {
                if rest.is_empty() {
                    return die("cache 需要 KEY 参数（stdin 提供 CODE）");
                }
                (
                    format!("{cwd}|{}", rest[0]),
                    stdin_code,
                    rest.get(1)
                        .cloned()
                        .unwrap_or_else(|| "cached execution result".into()),
                )
            } else {
                if rest.len() < 2 {
                    return die("cache 需要 KEY 和 CODE 参数");
                }
                (
                    format!("{cwd}|{}", rest[0]),
                    rest[1].clone(),
                    rest.get(2)
                        .cloned()
                        .unwrap_or_else(|| "cached execution result".into()),
                )
            };
            let source = format!("fhctx-cache:{key}");
            let mut hasher = Sha256::new();
            hasher.update(code_text.as_bytes());
            let code_hash: String = hasher
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
                .chars()
                .take(12)
                .collect();
            let hint = mcp_call(
                &hub,
                &tool("ctx_search"),
                &json!({
                    "queries": [key],
                    "source": source,
                    "scope": "session",
                    "_cwd": cwd,
                })
                .to_string(),
            )
            .unwrap_or_default();
            let marker = format!("Source \"{source}\" in order, bytes");
            if hint.contains(&marker) {
                if let Some(line) = hint.lines().skip_while(|l| !l.starts_with(&marker)).nth(1) {
                    if let Some((cached, hash)) = line.rsplit_once("|hash:") {
                        if hash.trim() == code_hash {
                            println!("{cached}");
                            return 0;
                        }
                    }
                }
            }
            let code = with_cwd(&cd, &code_text);
            let raw = mcp_call(
                &hub,
                &tool("ctx_execute"),
                &json!({
                    "language": "shell",
                    "code": code,
                    "summary": false,
                    "_cwd": cwd,
                })
                .to_string(),
            );
            let raw = match raw {
                Ok(v) => v,
                Err(code) => return code,
            };
            let answer = raw
                .lines()
                .skip_while(|l| {
                    l.starts_with("exit ") && l[5..].chars().all(|c| c.is_ascii_digit())
                })
                .collect::<Vec<_>>()
                .join("\n");
            let answer = answer.trim_end_matches('\n');
            let _ = mcp_call(
                &hub,
                &tool("ctx_index"),
                &json!({
                    "content": format!("{answer}|hash:{code_hash}"),
                    "source": source,
                    "_cwd": cwd,
                })
                .to_string(),
            );
            println!("{answer}");
            0
        }
        "uncached" => {
            let stdin_code = read_stdin_code();
            let has_stdin = !stdin_code.is_empty();
            if !has_stdin && rest.is_empty() {
                return die("uncached 需要 CODE 参数（位置参数或 stdin）");
            }
            let code = if has_stdin {
                with_cwd(&cd, &stdin_code)
            } else {
                with_cwd(&cd, &rest[0])
            };
            let intent = if has_stdin {
                rest.first()
                    .cloned()
                    .unwrap_or_else(|| DEFAULT_INTENT.into())
            } else {
                rest.get(1)
                    .cloned()
                    .unwrap_or_else(|| DEFAULT_INTENT.into())
            };
            let payload = json!({"language": "shell", "code": code, "intent": intent}).to_string();
            call(
                &hub,
                &tool("ctx_execute"),
                &with_bridged_cwd(&payload, &cwd),
            )
        }
        "index" => {
            if rest.is_empty() {
                return die("index 需要 PATH、URL 或 @content 参数");
            }
            let (key, value) = if let Some(s) = rest[0].strip_prefix('@') {
                ("content", s.to_string())
            } else if rest[0].starts_with("http://") || rest[0].starts_with("https://") {
                ("url", rest[0].clone())
            } else {
                ("path", rest[0].clone())
            };
            let payload = json!({key: value}).to_string();
            call(&hub, &tool("ctx_index"), &with_bridged_cwd(&payload, &cwd))
        }
        "search" => {
            if rest.is_empty() {
                return die("search 至少需要一个 QUERY");
            }
            let payload = json!({"queries": rest}).to_string();
            call(&hub, &tool("ctx_search"), &with_bridged_cwd(&payload, &cwd))
        }
        "tools" => {
            let out = Command::new("freehand")
                .args(["mcp", "tools", &hub])
                .output();
            match out {
                Ok(o) => {
                    print!("{}", String::from_utf8_lossy(&o.stdout));
                    0
                }
                Err(e) => die(&format!("无法调用 freehand mcp tools: {e}")),
            }
        }
        "selftest" => selftest(),
        other => die(&format!("未知命令: {other}")),
    }
}
