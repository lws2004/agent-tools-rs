//! grep-to-ugrep — 把 shell 命令里的 grep/egrep/fgrep 段等价改写为 ugrep（语法兼容层）。
//! egrep→ugrep -E、fgrep→ugrep -F，其余判定与 grep 同。
//!
//! 替代已退役的原版 grep-to-ugrep（Python 兼容层，见 ADR 0008）：契约：
//!   --command '<shell 命令>'  输出改写后的命令；exit 0=改写, 1=透传
//!   --args <grep 参数...>     输出 ugrep 参数(JSON 数组)；exit 0=改写, 1=透传
//!   --exec <grep 参数...>     直接 exec ugrep（不可改写则 exec 原生）
//!   -h | --help               打印帮助并退出 0

use at_core::{exec, re, shlex};
use fancy_regex::Regex;
use shell_compat::{
    has_meta_option, short_flag_state, split_segments, strip_trailing_redirect,
    unquoted_shell_meta, ShortFlagState, GREP_LONG_WITH_ARG, GREP_SHORT_WITH_ARG,
    GREP_UNSAFE_SHORT, GREP_UNSUPPORTED_HELP_FLAGS, PREFIX,
};
use std::sync::LazyLock;

static GREP_HEAD: LazyLock<Regex> = LazyLock::new(|| {
    re::compile(&format!(
        r"^(\s*){}(?P<cmd>egrep|fgrep|grep)(?=\s|$)",
        PREFIX
    ))
});

const SAFE_LONG_FLAGS: &[&str] = &[
    "--line-number",
    "--ignore-case",
    "--invert-match",
    "--count",
    "--files-with-matches",
    "--files-without-match",
    "--max-count",
    "--word-regexp",
    "--fixed-strings",
    "--extended-regexp",
    "--basic-regexp",
    "--include",
    "--exclude",
    "--exclude-dir",
    "--recursive",
    "--no-filename",
    "--with-filename",
    "--quiet",
    "--only-matching",
    "--after-context",
    "--before-context",
    "--context",
    "--byte-offset",
    "--line-regexp",
    "--regexp",
    "--file",
    "--dereference-recursive",
    "--text",
    "--label",
    "--line-buffered",
    "--null",
    "--null-data",
    "--initial-tab",
    "--group-separator",
    "--no-group-separator",
    "--devices",
    "--directories",
    "--exclude-from",
    "--color",
    "--colour",
    "--silent",
    "--no-messages",
    "--binary",
];

pub const HELP: &str =
    "usage: atools shim grep|egrep|fgrep [-h] (--command CMD | --args ... | --exec ...)

把 grep 段等价改写为 ugrep；egrep/fgrep 分别改写为 ugrep -E / ugrep -F。
无模式旗标时默认 --exec（等价 argv0 grep|egrep|fgrep）。

options:
  -h, --help            show this help message and exit
  --command CMD         要改写的完整 shell 命令
  --args ARG [ARG ...]  已解析的 grep 参数（输出 ugrep 参数的 JSON 数组）
  --exec ARG [ARG ...]  已解析的 grep 参数：直接 exec ugrep（不可改写则 exec 原生）

exit 0=发生改写, 1=透传, 2=参数错误
";

/// tokens 已由 shlex 解析（引号信息丢失）。
pub fn should_rewrite(tokens: &[String], from_args: bool, unquoted_meta: bool) -> bool {
    if tokens.is_empty() || !matches!(tokens[0].as_str(), "grep" | "egrep" | "fgrep") {
        return false;
    }
    if !from_args && unquoted_meta {
        return false;
    }
    if has_meta_option(
        tokens,
        GREP_LONG_WITH_ARG,
        GREP_SHORT_WITH_ARG,
        GREP_UNSAFE_SHORT,
    ) {
        return false;
    }
    if tokens[1..].iter().any(|t| {
        GREP_UNSUPPORTED_HELP_FLAGS.contains(&t.as_str())
            || (t.starts_with('-') && !t.starts_with("--") && t[1..].contains('V'))
    }) {
        return false;
    }
    let mut i = 1usize;
    while i < tokens.len() {
        let tok = &tokens[i];
        if tok == "--" {
            return true;
        }
        if tok.starts_with("--") {
            let (name, has_eq) = match tok.find('=') {
                Some(idx) => (&tok[..idx], true),
                None => (tok.as_str(), false),
            };
            if !SAFE_LONG_FLAGS.contains(&name) {
                return false;
            }
            if !has_eq && GREP_LONG_WITH_ARG.contains(&name) {
                i += 1;
                if i >= tokens.len() {
                    return false;
                }
            }
        } else if tok.starts_with('-') && tok != "-" {
            match short_flag_state(tok, GREP_SHORT_WITH_ARG, GREP_UNSAFE_SHORT) {
                ShortFlagState::Unsafe => return false,
                ShortFlagState::Arg => {
                    i += 1;
                    if i >= tokens.len() {
                        return false;
                    }
                }
                ShortFlagState::Ok => {}
            }
        }
        i += 1;
    }
    true
}

fn mode_for(name: &str) -> &'static str {
    match name {
        "egrep" => "-E",
        "fgrep" => "-F",
        _ => "-G",
    }
}

pub fn ugrep_args(tokens: &[String]) -> Vec<String> {
    let mut out: Vec<String> = vec!["ugrep".to_string(), mode_for(&tokens[0]).to_string()];
    out.extend(tokens[1..].iter().cloned());
    out
}

/// 替换命令段/管道段开头的 grep/egrep/fgrep（含简单命令前缀）；绝对路径透传。
pub fn rewrite_command(command: &str) -> String {
    let mut out = String::new();
    let mut changed = false;
    for (part, sep) in split_segments(command) {
        let core = strip_trailing_redirect(&part);
        let caps = match re::captures(&GREP_HEAD, &core) {
            Some(c) => c,
            None => {
                out.push_str(&part);
                out.push_str(&sep);
                continue;
            }
        };
        let cmd_start = caps.get(2).map(|m| m.start()).unwrap_or(0);
        let cmd_end = caps.get(0).map(|m| m.end()).unwrap_or(0);
        let cmd_name = caps
            .get(2)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let tokens = match shlex::split(&core[cmd_start..]) {
            Ok(t) => t,
            Err(_) => {
                out.push_str(&part);
                out.push_str(&sep);
                continue;
            }
        };
        if tokens.is_empty()
            || tokens[0] != cmd_name
            || !should_rewrite(&tokens, false, unquoted_shell_meta(&core))
        {
            out.push_str(&part);
            out.push_str(&sep);
            continue;
        }
        let rest = &part[cmd_end..];
        out.push_str(&part[..cmd_start]);
        out.push_str(&format!("ugrep {}{}", mode_for(&cmd_name), rest));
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
    eprintln!("grep: error: {}", msg);
    eprintln!("{}", HELP);
    2
}

enum Mode {
    Command(String),
    Args(Vec<String>),
    Exec(Vec<String>),
}

/// CLI 入口（`atools shim grep|egrep|fgrep` / argv0=grep|egrep|fgrep）。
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
        Mode::Exec(tokens) => {
            // argv0 egrep/fgrep 直接透传原生（兼容层不改写这两个名字）。
            let argv0_egrep_fgrep = tokens
                .first()
                .map(|t| matches!(t.as_str(), "egrep" | "fgrep"))
                .unwrap_or(false);
            let name = if tokens
                .first()
                .map(|t| matches!(t.as_str(), "grep" | "egrep" | "fgrep"))
                .unwrap_or(false)
            {
                tokens[0].clone()
            } else {
                "grep".to_string()
            };
            if argv0_egrep_fgrep || tokens.is_empty() || !should_rewrite(&tokens, true, false) {
                let native = format!("/usr/bin/{}", name);
                let mut argv: Vec<String> = vec![native.clone()];
                argv.extend(tokens[1..].iter().cloned());
                exec::execv(&native, &argv);
            }
            if exec::which("ugrep").is_none() {
                eprintln!("grep shim: 缺少运行依赖 ugrep（运行 atools doctor 查看修复提示）");
                return 127;
            }
            let argv = ugrep_args(&tokens);
            exec::execvp(&argv[0], &argv);
        }
        Mode::Args(tokens) => {
            if !should_rewrite(&tokens, true, false) {
                return 1;
            }
            if let Ok(json) = serde_json::to_string(&ugrep_args(&tokens)) {
                println!("{}", json);
            }
            0
        }
    }
}
