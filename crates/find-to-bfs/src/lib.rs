//! find-to-bfs — 把 shell 命令里的 find 段等价改写为 bfs（语法兼容层）。
//!
//! 替代已退役的原版 find-to-bfs（Python 兼容层，见 ADR 0008）：契约：
//!   --command '<shell 命令>'  输出改写后的命令；exit 0=改写, 1=透传
//!   --args <find 参数...>     输出 bfs 参数(JSON 数组)；exit 0=改写, 1=透传
//!   --exec <find 参数...>     直接 exec bfs（不可改写则 exec 原生）
//!   -h | --help               打印帮助并退出 0

pub mod delete_run;

use at_core::{exec, pathutil, re, shlex};
use fancy_regex::Regex;
use shell_compat::{
    find_has_path, has_unknown_long_option, split_segments, strip_trailing_redirect,
    unquoted_shell_meta, FIND_GNU_ONLY_FLAGS, FIND_LONG_WITH_ARG, FIND_SEMANTIC_DIFF_FLAGS,
    FIND_UNSUPPORTED_HELP_FLAGS, PREFIX,
};
use std::sync::LazyLock;

const DELETE_UNSAFE_ACTIONS: &[&str] = &[
    "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls", "-quit",
];
const SYS_FIND: &str = "/usr/bin/find";

fn head_regex() -> &'static Regex {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| re::compile(&format!(r"^(\s*){}(?P<cmd>find)(?=\s|$)", PREFIX)));
    &RE
}

pub const HELP: &str = "usage: find-to-bfs [-h] (--command CMD | --args ... | --exec ...)

把 shell 命令里的 find 段等价改写为 bfs（语法兼容层）。

options:
  -h, --help            show this help message and exit
  --command CMD         要改写的完整 shell 命令
  --args ARG [ARG ...]  已解析的 find 参数（输出 bfs 参数的 JSON 数组）
  --exec ARG [ARG ...]  已解析的 find 参数：直接 exec bfs（不可改写则 exec 原生）

exit 0=发生改写, 1=透传, 2=参数错误
";

/// `-delete` 要走的包装程序名：优先 `~/.local/bin/find-delete-run`（部署入口），
/// 其次 `~/.local/bin/shims/find-delete-run`（argv0 硬链），再退回 PATH 同名程序。
/// 原 `~/.agents/scripts/find-delete-run` 已随迁移退役，不再解析该路径。
fn delete_run_program() -> String {
    let home = pathutil::home();
    for cand in [
        format!("{}/.local/bin/find-delete-run", home),
        format!("{}/.local/bin/shims/find-delete-run", home),
    ] {
        if std::path::Path::new(&cand).exists() {
            return cand;
        }
    }
    "find-delete-run".to_string()
}

/// -ok/-okdir 的 + 批量形式 bfs 不支持；返回 True 时应透传。
fn ok_batch_plus(tokens: &[String]) -> bool {
    let mut i = 1usize;
    while i < tokens.len() {
        if tokens[i] == "-ok" || tokens[i] == "-okdir" {
            let mut j = i + 1;
            while j < tokens.len() && tokens[j] != ";" && tokens[j] != "+" {
                j += 1;
            }
            if j < tokens.len() && tokens[j] == "+" {
                return true;
            }
            i = j + 1;
            continue;
        }
        i += 1;
    }
    false
}

/// tokens[0] == 'find'；返回是否可安全改写为 bfs。
pub fn should_rewrite(tokens: &[String], from_args: bool, unquoted_meta: bool) -> bool {
    if tokens.is_empty() || tokens[0] != "find" {
        return false;
    }
    if !from_args && unquoted_meta {
        return false;
    }
    if has_unknown_long_option(tokens, FIND_LONG_WITH_ARG, &[]) {
        return false;
    }
    if !find_has_path(tokens) {
        return false;
    }
    if tokens[1..]
        .iter()
        .any(|t| FIND_UNSUPPORTED_HELP_FLAGS.contains(&t.as_str()))
    {
        return false;
    }
    if tokens[1..]
        .iter()
        .any(|t| FIND_SEMANTIC_DIFF_FLAGS.contains(&t.as_str()))
    {
        return false;
    }
    if ok_batch_plus(tokens) {
        return false;
    }
    let has_delete = tokens.iter().any(|t| t == "-delete");
    if has_delete
        && tokens[1..]
            .iter()
            .any(|t| DELETE_UNSAFE_ACTIONS.contains(&t.as_str()))
    {
        return false;
    }
    if has_delete && exec::which("bfs").is_none() {
        return false;
    }
    true
}

pub fn bfs_program(tokens: &[String]) -> String {
    if tokens.iter().any(|t| t == "-delete") {
        delete_run_program()
    } else {
        "bfs".to_string()
    }
}

/// 把 find 参数转换为 bfs 参数（保留 find 的路径/表达式部分原样）。
pub fn bfs_args(find_tokens: &[String]) -> Vec<String> {
    let mut out: Vec<String> = vec![
        bfs_program(find_tokens),
        "-S".to_string(),
        "dfs".to_string(),
        "-regextype".to_string(),
        "findutils-default".to_string(),
    ];
    out.extend(find_tokens[1..].iter().cloned());
    out
}

/// GNU 扩展旗标（去重保序），用于 stderr 提示。
fn gnu_only_flags(tokens: &[String]) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for tok in &tokens[1..] {
        if FIND_GNU_ONLY_FLAGS.contains(&tok.as_str()) && !seen.contains(tok) {
            seen.push(tok.clone());
        }
    }
    seen
}

fn gnu_hint(tokens: &[String]) {
    let gnu_only = gnu_only_flags(tokens);
    if !gnu_only.is_empty() {
        eprintln!(
            "find shim: {} 是 bfs 的 GNU 扩展（原生 BSD find 不支持；跨机器脚本别依赖）",
            gnu_only.join("/")
        );
    }
}

/// 改写每个命令段里的 find（含简单命令前缀）；无改写则原样返回。
pub fn rewrite_command(command: &str) -> String {
    let segments = split_segments(command);
    let mut changed = false;
    let mut out = String::new();
    for (part, sep) in segments {
        let core = strip_trailing_redirect(&part);
        let caps = re::captures(head_regex(), &core);
        let caps = match caps {
            Some(c) => c,
            None => {
                out.push_str(&part);
                out.push_str(&sep);
                continue;
            }
        };
        let cmd_start = caps.get(2).map(|m| m.start()).unwrap_or(0);
        let cmd_end = caps.get(0).map(|m| m.end()).unwrap_or(0);
        let tokens = match shlex::split(&core[cmd_start..]) {
            Ok(t) => t,
            Err(_) => {
                out.push_str(&part);
                out.push_str(&sep);
                continue;
            }
        };
        if tokens.is_empty()
            || tokens[0] != "find"
            || !should_rewrite(&tokens, false, unquoted_shell_meta(&core))
        {
            out.push_str(&part);
            out.push_str(&sep);
            continue;
        }
        let rest = &part[cmd_end..];
        let program = shlex::quote(&bfs_program(&tokens));
        out.push_str(&part[..cmd_start]);
        out.push_str(&format!(
            "{} -S dfs -regextype findutils-default{}",
            program, rest
        ));
        out.push_str(&sep);
        changed = true;
    }
    if changed {
        out
    } else {
        command.to_string()
    }
}

fn usage_error(msg: &str) -> i32 {
    eprintln!("find-to-bfs: error: {}", msg);
    eprintln!("{}", HELP);
    2
}

enum Mode {
    Command(String),
    Args(Vec<String>),
    Exec(Vec<String>),
}

/// CLI 入口（`atools shim find-to-bfs` / argv0=find）。
pub fn run_cli(args: &[String]) -> i32 {
    if args
        .first()
        .map(|a| a == "-h" || a == "--help")
        .unwrap_or(false)
    {
        print!("{}", HELP);
        return 0;
    }
    let mut i = 0usize;
    let mut mode: Option<Mode> = None;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                print!("{}", HELP);
                return 0;
            }
            "--command" => {
                if mode.is_some() {
                    return usage_error("argument --command: not allowed with other mode");
                }
                if i + 1 >= args.len() {
                    return usage_error("argument --command: expected one argument");
                }
                mode = Some(Mode::Command(args[i + 1].clone()));
                i += 2;
                if i < args.len() {
                    return usage_error(&format!("unrecognized arguments: {}", args[i]));
                }
            }
            "--args" => {
                if mode.is_some() {
                    return usage_error("argument --args: not allowed with other mode");
                }
                mode = Some(Mode::Args(args[i + 1..].to_vec()));
                break;
            }
            "--exec" => {
                if mode.is_some() {
                    return usage_error("argument --exec: not allowed with other mode");
                }
                mode = Some(Mode::Exec(args[i + 1..].to_vec()));
                break;
            }
            other => {
                return usage_error(&format!("unrecognized arguments: {}", other));
            }
        }
    }
    let mode = match mode {
        Some(m) => m,
        None => return usage_error("one of the arguments --command --args --exec is required"),
    };
    match mode {
        Mode::Command(cmd) => {
            let rewritten = rewrite_command(&cmd);
            if rewritten == cmd {
                return 1;
            }
            println!("{}", rewritten);
            0
        }
        Mode::Exec(mut raw) => {
            if raw.first().map(|s| s == "find").unwrap_or(false) {
                raw.remove(0);
            }
            let mut toks: Vec<String> = vec!["find".to_string()];
            toks.extend(raw.iter().cloned());
            if !should_rewrite(&toks, true, false) || exec::which("bfs").is_none() {
                let mut argv: Vec<String> = vec![SYS_FIND.to_string()];
                argv.extend(raw.iter().cloned());
                exec::execv(SYS_FIND, &argv);
            }
            gnu_hint(&toks);
            let argv = bfs_args(&toks);
            exec::execvp(&argv[0], &argv);
        }
        Mode::Args(mut raw) => {
            if raw.first().map(|s| s == "find").unwrap_or(false) {
                raw.remove(0);
            }
            let mut toks: Vec<String> = vec!["find".to_string()];
            toks.extend(raw);
            if !should_rewrite(&toks, true, false) {
                return 1;
            }
            gnu_hint(&toks);
            if let Ok(json) = serde_json::to_string(&bfs_args(&toks)) {
                println!("{}", json);
            }
            0
        }
    }
}
