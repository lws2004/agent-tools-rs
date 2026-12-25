//! fhctx — context-mode 前端：把脚本胶水层收敛为纯 Rust，保留单一 MCP 通道契约。
//!
//! 用法见 `USAGE`；全部子命令经 `freehand mcp call <hub> <tool> <args>` 调用后端，
//! 输出超限时截断并把全文保存到 /tmp/fhctx-spill。

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

pub const USAGE: &str = "用法: fhctx <命令> [参数]

经本地 context-mode 桥（in-process 引擎 + Unix socket 常驻）调用工具，单次约 0.2s。

命令:
  exec CODE [INTENT]       用 ctx_execute 执行代码并提取答案（默认 shell）
                           自动在调用者 cwd 执行，不受 MCP 后端固定 cwd 影响
  exec -l LANG CODE [INTENT]  指定语言（shell/python/javascript/typescript/powershell）
  file PATH [INTENT]       用 ctx_execute 分析大文件（自由摘要）
  cache KEY CODE [INTENT]  ctx_index 缓存：命中直接答，未命中执行后存（按 cwd 隔离）
  uncached CODE [INTENT]   跳过缓存，直接执行（默认 shell；同样自动切到调用者 cwd）
  batch CMD... -- QUERY... 用 ctx_batch 并行收集命令，并按 QUERY 检索匹配片段
                           每条命令自动在调用者 cwd 执行
  index PATH|URL|@content  用 ctx_index 建索引
  search QUERY...          用 ctx_search 检索已有索引和会话记录
  tools [TOOL]             列出 context-mode 工具或查看单个工具 schema
  selftest                 自检内置输出封装逻辑
  help                     打印本帮助

选项:
  -h, --help               打印本帮助并退出 0

示例:
  fhctx exec \"git log --oneline -20\" \"列出最近提交主题\"
  fhctx exec -l python 'import json
d={\"x\":1}
print(json.dumps(d))' \"把多行代码当一个参数传\"
  # 多行 CODE 首选 stdin（像 ctx_execute 一样自然，无需引号）：
  printf 'import json\\nprint(json.dumps({\"x\":1}))\\n' | fhctx exec -l python \"意图\"
  fhctx exec -l python \"意图\" <<HERE
  ... 多行代码 ...
  HERE
  printf 'echo multi\\n' | fhctx uncached \"意图\"
  printf 'echo multi\\n' | fhctx cache KEY \"意图\"
  # exec/uncached/cache 都支持 stdin 传 CODE；位置参数传多行仍需单引号包成单个参数
  fhctx file ./large.log \"只提取错误堆栈、失败原因和结论\"
  fhctx batch \"npm test\" \"git status --short\" -- \"failed\" \"modified\"
  fhctx index ./docs
  fhctx search \"connection pool timeout\" \"retry policy\"
提示: batch 的 QUERY 是检索词，不是问题；No hits 表示未命中。要自由摘要请用 exec/file。

退出码:
  0  成功或帮助
  1  参数错误
  2  MCP 调用失败
";

const DEFAULT_INTENT: &str = "summarize relevant facts and answer the user question";

fn die(msg: &str) -> i32 {
    eprintln!("fhctx: {msg}");
    eprintln!("运行 fhctx --help 查看用法。");
    1
}

fn fallback_hint() {
    eprintln!("fhctx: context-mode 工具本次不可用（桥未启动或 server 未配置）。不要反复重试 ctx_*；改用有界原生命令（fd/ugrep/rg/head/tail）并保持输出小。");
}

fn call_fail(raw: &str) {
    eprintln!("{raw}");
    if raw.contains("outside the project") {
        eprintln!(
            "fhctx: 目标路径在 context-mode 工作区外；把文件先复制到当前工作区再调用 fhctx。"
        );
    }
    let lower = raw.to_lowercase();
    let hints = [
        "did not start",
        "persistent server",
        "no mcp server",
        "unknown tool",
        "connection refused",
        "not provided",
        "mcp server",
    ];
    if hints.iter().any(|h| lower.contains(h)) {
        fallback_hint();
    }
}

fn mcp_call(hub: &str, tool: &str, args: &str) -> Result<String, i32> {
    let out = Command::new("freehand")
        .args(["mcp", "call", hub, tool, args])
        .output()
        .map_err(|e| {
            eprintln!("fhctx: 无法调用 freehand mcp: {e}");
            call_fail("");
            2
        })?;
    let raw = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr);
    let combined = if out.status.success() && raw.trim().is_empty() {
        stderr.into_owned()
    } else {
        raw
    };
    if !out.status.success() {
        call_fail(&combined);
        return Err(2);
    }
    let lower = combined.to_lowercase();
    if [
        "no mcp server",
        "unknown tool",
        "connection refused",
        "not provided",
        "did not start",
        "persistent server",
        "server not start",
    ]
    .iter()
    .any(|h| lower.contains(h))
    {
        fallback_hint();
    }
    Ok(combined)
}

fn max_bytes() -> usize {
    env::var("FH_CTX_MAX_BYTES")
        .or_else(|_| env::var("FHCTX_MAX_BYTES"))
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(40000)
}

fn spill_filter(text: &str, cap: usize, tool: &str) -> String {
    let raw_len = text.len();
    if raw_len <= cap {
        let mut out = text.to_string();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        return out;
    }
    let mut head_end = 6000.min(text.len());
    while !text.is_char_boundary(head_end) {
        head_end += 1;
    }
    let head = &text[..head_end];
    let tail = if raw_len > 8000 {
        let mut start = text.len() - 2000;
        while !text.is_char_boundary(start) {
            start += 1;
        }
        &text[start..]
    } else {
        ""
    };
    let omitted = raw_len.saturating_sub(head.len() + tail.len());
    let dir = PathBuf::from("/tmp/fhctx-spill");
    let _ = fs::create_dir_all(&dir);
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let spill = dir.join(format!("{tool}-{ms}.txt"));
    let _ = fs::write(&spill, text);
    let mut lines = vec![
        format!(
            "[fhctx] Output was {raw_len} bytes (limit {cap}); {omitted} bytes omitted from the middle."
        ),
        format!("Full output saved to {}.", spill.display()),
        "Use `fhctx file {spill} \"extract only the relevant facts\"`; if repeated queries are needed, copy it into the worktree and run `fhctx index PATH`.".to_string(),
        String::new(),
        "--- head ---".to_string(),
        head.to_string(),
    ];
    if !tail.is_empty() {
        lines.push(String::new());
        lines.push("--- tail ---".to_string());
        lines.push(tail.to_string());
    }
    lines.join("\n") + "\n"
}

fn call(hub: &str, tool: &str, args: &str) -> i32 {
    let raw = match mcp_call(hub, tool, args) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let output = spill_filter(&raw, max_bytes(), tool);
    if tool == "ctx_batch" && output.lines().any(|l| l.trim() == "No hits.") {
        println!("{output}");
        eprintln!("fhctx: No hits 表示查询词未命中；若要自由摘要请改用 fhctx exec 或 fhctx file。");
    } else {
        print!("{output}");
    }
    let _ = io::stdout().flush();
    0
}

fn caller_pwd() -> String {
    env::var("FHCTX_CALLER_PWD").unwrap_or_else(|_| {
        env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| env::var("HOME").unwrap_or_default())
    })
}

/// 等价 bash `printf 'cd %q && ' "$pwd"`：用单引号转义，保留可移植性。
fn shell_cd_prefix(pwd: &str) -> String {
    format!("cd {} && ", at_core::shlex::quote(pwd))
}

fn with_cwd(prefix: &str, code: &str) -> String {
    format!("{prefix}{code}")
}

fn read_stdin_code() -> String {
    let mut buf = Vec::new();
    if io::stdin().read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let s = String::from_utf8_lossy(&buf).into_owned();
    s.trim_end_matches('\n').to_string()
}

fn with_bridged_cwd(args: &str, cwd: &str) -> String {
    let mut v: Value = match serde_json::from_str(args) {
        Ok(v) => v,
        Err(_) => return args.to_string(),
    };
    if let Some(obj) = v.as_object_mut() {
        obj.insert("_cwd".to_string(), json!(cwd));
    }
    serde_json::to_string(&v).unwrap_or_else(|_| args.to_string())
}

fn ctx_info() -> (String, String, String) {
    let home = at_core::pathutil::home_dir();
    let cache = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".cache"))
        .join("fhctx/context-mode-info.json");
    let src1 = home.join(".config/magpie/library.json");
    let src2 = env::var_os("FREEHAND_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".freehand/config.json"));
    let stale = !cache.is_file()
        || metadata_mtime(&src1) > metadata_mtime(&cache)
        || metadata_mtime(&src2) > metadata_mtime(&cache);
    if stale {
        let wrapper = home.join(".freehand/skills/context-mode/scripts/wrapper");
        if let Ok(out) = Command::new(wrapper).arg("info").output() {
            if out.status.success() {
                let _ = fs::create_dir_all(cache.parent().unwrap_or_else(|| Path::new(".")));
                let _ = fs::write(&cache, &out.stdout);
            } else {
                let _ = fs::remove_file(&cache);
            }
        } else {
            let _ = fs::remove_file(&cache);
        }
    }
    let text = fs::read_to_string(&cache).unwrap_or_default();
    let val: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let get = |k: &str| val.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let hub = get("hubServer");
    let prefix = get("toolPrefix");
    let backend = get("backend");
    (
        if hub.is_empty() {
            "context-mode".into()
        } else {
            hub
        },
        prefix,
        if backend.is_empty() {
            "context-mode".into()
        } else {
            backend
        },
    )
}

fn metadata_mtime(p: &Path) -> u64 {
    fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn stage_external_file(path: &str) -> String {
    if !path.starts_with('/') || path.starts_with("/Users/lanws/") {
        return path.to_string();
    }
    let src = PathBuf::from(path);
    if !src.is_file() {
        return path.to_string();
    }
    let session = env::var("FREEHAND_SESSION").unwrap_or_default();
    let workspace = env::var("FHCTX_STAGE_DIR").unwrap_or_else(|_| {
        let s = Path::new(&session);
        if !session.is_empty()
            && s.parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                == Some("sessions")
        {
            at_core::pathutil::home_dir()
                .join(".freehand/workspaces")
                .join(s.file_name().unwrap_or_default())
                .to_string_lossy()
                .into_owned()
        } else {
            session
        }
    });
    let workspace = if workspace.is_empty() {
        env::var("PWD")
            .ok()
            .or_else(|| {
                env::current_dir()
                    .ok()
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| {
                at_core::pathutil::home_dir()
                    .join(".freehand/sessions")
                    .to_string_lossy()
                    .into_owned()
            })
    } else {
        workspace
    };
    let root = PathBuf::from(workspace).join(".fhctx-external");
    if let Ok(entries) = fs::read_dir(&root) {
        let cutoff = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64() - 24.0 * 60.0 * 60.0)
            .unwrap_or(0.0);
        for e in entries.flatten() {
            if let Ok(meta) = e.metadata() {
                if meta.is_file() {
                    if let Ok(t) = meta.modified() {
                        let secs = t
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_secs_f64())
                            .unwrap_or(0.0);
                        if secs < cutoff {
                            let _ = fs::remove_file(e.path());
                        }
                    }
                }
            }
        }
    }
    if fs::create_dir_all(&root).is_err() {
        return path.to_string();
    }
    let abs = src.canonicalize().unwrap_or(src.clone());
    let mut hasher = Sha256::new();
    hasher.update(abs.to_string_lossy().as_bytes());
    let digest: String = format!("{:x}", hasher.finalize())
        .chars()
        .take(16)
        .collect();
    let name = src.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let target = root.join(format!("{digest}-{name}"));
    if fs::copy(&src, &target).is_err() {
        return path.to_string();
    }
    target.to_string_lossy().into_owned()
}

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
            let code_hash: String = format!("{:x}", hasher.finalize())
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

fn selftest() -> i32 {
    let prefix = shell_cd_prefix("/tmp/x y");
    if !prefix.starts_with("cd ") || !prefix.ends_with(" && ") {
        return die("selftest: cwd prefix malformed");
    }
    if with_cwd(&prefix, "echo hi") != format!("{prefix}echo hi") {
        return die("selftest: with_cwd failed");
    }
    let small = spill_filter("hello\n", 1000, "ctx_execute");
    if small != "hello\n" {
        return die("selftest: small output passthrough failed");
    }
    let big: String = (1..=200).map(|i| format!("{i}\n")).collect();
    let large = spill_filter(&big, 20, "ctx_execute");
    if !(large.contains("[fhctx] Output was")
        && large.contains("Full output saved to")
        && large.contains("--- head ---"))
    {
        return die("selftest: large output spill failed");
    }
    if large.contains("indexed for `fhctx search`") {
        return die("selftest: stale auto-index hint");
    }
    println!("fhctx selftest passed");
    0
}
