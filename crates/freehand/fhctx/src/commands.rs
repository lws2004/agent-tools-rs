//! fhctx 子命令分发与实现。

use super::*;
use crate::selftest::selftest;
use crate::stage::{shell_cd_prefix, stage_external_file, with_bridged_cwd, with_cwd};
use crate::transport::{call, mcp_call};

/// 一次调用共享的上下文：hub / 工具名前缀 / 调用者 cwd 及其 shell 前缀。
struct Ctx {
    hub: String,
    prefix: String,
    cwd: String,
    cd: String,
}

impl Ctx {
    fn tool(&self, name: &str) -> String {
        format!("{}{}", self.prefix, name)
    }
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
    let cx = Ctx {
        hub,
        prefix,
        cwd,
        cd,
    };
    let rest = &args[1..];
    match args[0].as_str() {
        "exec" => cmd_exec(&cx, rest),
        "file" => cmd_file(&cx, rest),
        "batch" => cmd_batch(&cx, rest),
        "cache" => cmd_cache(&cx, rest),
        "uncached" => cmd_uncached(&cx, rest),
        "index" => cmd_index(&cx, rest),
        "search" => cmd_search(&cx, rest),
        "auto" => cmd_auto(&cx, rest),
        "tools" => cmd_tools(&cx),
        "selftest" => selftest(),
        other => die(&format!("未知命令: {other}")),
    }
}

fn cmd_exec(cx: &Ctx, rest: &[String]) -> i32 {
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
        json!(with_cwd(&cx.cd, &code_text))
    } else {
        eprintln!("fhctx: 非 shell 语言不自动切换 cwd；请在代码里自行 chdir/process.chdir。");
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
        &cx.hub,
        &cx.tool("ctx_execute"),
        &with_bridged_cwd(&payload, &cx.cwd),
    )
}

fn cmd_file(cx: &Ctx, rest: &[String]) -> i32 {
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
        &cx.hub,
        &cx.tool("ctx_execute"),
        &with_bridged_cwd(&payload, &cx.cwd),
    )
}

fn cmd_batch(cx: &Ctx, rest: &[String]) -> i32 {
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
            cmds.push(with_cwd(&cx.cd, arg));
        }
    }
    if cmds.is_empty() {
        return die("batch 至少需要一个 CMD");
    }
    if queries.is_empty() {
        return die("batch 至少需要一个 QUERY（用 -- 分隔）");
    }
    let payload = json!({"commands": cmds, "queries": queries}).to_string();
    call(
        &cx.hub,
        &cx.tool("ctx_batch"),
        &with_bridged_cwd(&payload, &cx.cwd),
    )
}

fn cmd_cache(cx: &Ctx, rest: &[String]) -> i32 {
    let stdin_code = read_stdin_code();
    let has_stdin = !stdin_code.is_empty();
    let (key, code_text) = if has_stdin {
        if rest.is_empty() {
            return die("cache 需要 KEY 参数（stdin 提供 CODE）");
        }
        (format!("{}|{}", cx.cwd, rest[0]), stdin_code)
    } else {
        if rest.len() < 2 {
            return die("cache 需要 KEY 和 CODE 参数");
        }
        (format!("{}|{}", cx.cwd, rest[0]), rest[1].clone())
    };
    let source = format!("fhctx-cache:{key}");
    let code_hash = short_hash(&code_text);
    let hint = mcp_call(
        &cx.hub,
        &cx.tool("ctx_search"),
        &json!({
            "queries": [key],
            "source": source,
            "scope": "session",
            "_cwd": cx.cwd,
        })
        .to_string(),
    )
    .unwrap_or_default();
    let marker = format!("Source \"{source}\" in order, bytes");
    if let Some(cached) = cached_from_hint(&hint, &marker, &code_hash) {
        println!("{cached}");
        return 0;
    }
    let code = with_cwd(&cx.cd, &code_text);
    let raw = mcp_call(
        &cx.hub,
        &cx.tool("ctx_execute"),
        &json!({
            "language": "shell",
            "code": code,
            "summary": false,
            "_cwd": cx.cwd,
        })
        .to_string(),
    );
    let raw = match raw {
        Ok(v) => v,
        Err(code) => return code,
    };
    let answer = raw
        .lines()
        .skip_while(|l| l.starts_with("exit ") && l[5..].chars().all(|c| c.is_ascii_digit()))
        .collect::<Vec<_>>()
        .join("\n");
    let answer = answer.trim_end_matches('\n');
    let _ = mcp_call(
        &cx.hub,
        &cx.tool("ctx_index"),
        &json!({
            "content": format!("{answer}|hash:{code_hash}"),
            "source": source,
            "_cwd": cx.cwd,
        })
        .to_string(),
    );
    println!("{answer}");
    0
}

/// 代码文本前 12 位 sha256 十六进制摘要。
fn short_hash(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        .chars()
        .take(12)
        .collect()
}

/// 从 ctx_search 提示里取出同 hash 的缓存内容；无匹配返回 None。
fn cached_from_hint(hint: &str, marker: &str, code_hash: &str) -> Option<String> {
    let line = hint.lines().skip_while(|l| !l.starts_with(marker)).nth(1)?;
    let (cached, hash) = line.rsplit_once("|hash:")?;
    (hash.trim() == code_hash).then(|| cached.to_string())
}

fn cmd_uncached(cx: &Ctx, rest: &[String]) -> i32 {
    let stdin_code = read_stdin_code();
    let has_stdin = !stdin_code.is_empty();
    if !has_stdin && rest.is_empty() {
        return die("uncached 需要 CODE 参数（位置参数或 stdin）");
    }
    let code = if has_stdin {
        with_cwd(&cx.cd, &stdin_code)
    } else {
        with_cwd(&cx.cd, &rest[0])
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
        &cx.hub,
        &cx.tool("ctx_execute"),
        &with_bridged_cwd(&payload, &cx.cwd),
    )
}

fn cmd_index(cx: &Ctx, rest: &[String]) -> i32 {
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
    call(
        &cx.hub,
        &cx.tool("ctx_index"),
        &with_bridged_cwd(&payload, &cx.cwd),
    )
}

fn cmd_search(cx: &Ctx, rest: &[String]) -> i32 {
    if rest.is_empty() {
        return die("search 至少需要一个 QUERY");
    }
    let payload = json!({"queries": rest}).to_string();
    call(
        &cx.hub,
        &cx.tool("ctx_search"),
        &with_bridged_cwd(&payload, &cx.cwd),
    )
}

/// `auto` 的选项：PATH 或 `-`（stdin），其余可选。
struct AutoArgs {
    path: String,
    intent: String,
    session: String,
    error: bool,
}

fn parse_auto_args(rest: &[String]) -> Result<AutoArgs, String> {
    let mut path: Option<String> = None;
    let mut intent = String::new();
    let mut session = String::new();
    let mut error = false;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--intent" => {
                i += 1;
                intent = rest.get(i).cloned().unwrap_or_default();
            }
            "--session" => {
                i += 1;
                session = rest.get(i).cloned().unwrap_or_default();
            }
            "--error" => error = true,
            other if other.starts_with("--") => return Err(format!("auto 未知选项: {other}")),
            other => {
                if path.replace(other.to_string()).is_some() {
                    return Err("auto 只接受一个 PATH".into());
                }
            }
        }
        i += 1;
    }
    let Some(path) = path else {
        return Err("auto 需要 PATH 参数（或 - 从 stdin 读）".into());
    };
    Ok(AutoArgs {
        path,
        intent,
        session,
        error,
    })
}

/// 剥掉 freehand 输出文件首行的 `$ cmd` 头（与截断提示的行号口径一致）。
pub(crate) fn strip_cmd_header(raw: &str) -> &str {
    match raw.split_once('\n') {
        Some((first, rest)) if first.starts_with("$ ") => rest,
        _ => raw,
    }
}

/// `fhctx auto`：把命令输出（文件或 stdin）交给 context-mode 引擎做自动索引+摘录替换。
///
/// 替换文本写 stdout；引擎未替换（输出未超阈值）时 exit 3，调用方回退自己的截断。
fn cmd_auto(cx: &Ctx, rest: &[String]) -> i32 {
    let a = match parse_auto_args(rest) {
        Ok(a) => a,
        Err(msg) => return die(&msg),
    };
    let raw = if a.path == "-" {
        read_stdin_code()
    } else {
        match fs::read_to_string(&a.path) {
            Ok(t) => strip_cmd_header(&t).to_string(),
            Err(e) => return die(&format!("auto 无法读取 {}: {e}", a.path)),
        }
    };
    let intent: String = match a.intent.trim() {
        "" => DEFAULT_INTENT.to_string(),
        s => s.chars().take(4000).collect(),
    };
    let payload = json!({
        "sessionId": a.session,
        "toolName": "bash",
        "toolCallId": "",
        "input": {"command": intent, "description": ""},
        "content": raw,
        "isError": a.error,
    })
    .to_string();
    let out = match mcp_call(
        &cx.hub,
        "ctx_auto_replace",
        &with_bridged_cwd(&payload, &cx.cwd),
    ) {
        Ok(v) => v,
        Err(code) => return code,
    };
    if out.trim().is_empty() {
        return 3;
    }
    println!("{out}");
    0
}

fn cmd_tools(cx: &Ctx) -> i32 {
    let out = Command::new("freehand")
        .args(["mcp", "tools", cx.hub.as_str()])
        .output();
    match out {
        Ok(o) => {
            print!("{}", String::from_utf8_lossy(&o.stdout));
            0
        }
        Err(e) => die(&format!("无法调用 freehand mcp tools: {e}")),
    }
}
