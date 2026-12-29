//! hook-ctx-govern — Freehand post_turn 上下文治理 hook 与手动治理工具。
//!
//! 入口（atools 分发）:
//!   atools fh hook ctx-govern [args...]     post_turn hook（等价 post_turn.py）
//!   atools fh govern <子命令> [args...] 手动治理（等价 govern.py）
//!
//! 源码分层:
//!   args        参数解析与帮助文本
//!   text        transcript 条目文本/体量工具（Python 语义对齐）
//!   excerpt     内容形态判定、结构草图与 sidecar 摘录
//!   govern/*    治理核心（store / summary / stats / compact / digest）
//!   post_turn   post_turn hook 流程
//!   http        本地 gateway 的最小 HTTP/1.1 客户端（语义检查点）

pub mod args;
pub mod excerpt;
pub mod govern;
pub mod http;
pub mod post_turn;
pub mod text;

#[cfg(test)]
mod tests;

use args::{GOV_HELP, GOV_USAGE, POST_TURN_HELP};

/// `atools fh govern <子命令> ...` 入口（替代 govern.py）。
pub fn run_govern(argv: &[String]) -> i32 {
    if matches!(
        argv.first().map(|s| s.as_str()),
        Some("-h") | Some("--help")
    ) {
        print!("{GOV_HELP}");
        return 0;
    }
    match args::parse_gov(argv) {
        Ok((_args, true)) => {
            let cmd = if argv.is_empty() {
                args::Cmd::Compact
            } else {
                match argv[0].as_str() {
                    "summary" => args::Cmd::Summary,
                    "compact" => args::Cmd::Compact,
                    "cycle" => args::Cmd::Cycle,
                    "digest" => args::Cmd::Digest,
                    "verify" => args::Cmd::Verify,
                    _ => args::Cmd::Compact,
                }
            };
            print!("{}", args::gov_sub_help(cmd));
            0
        }
        Ok((args, false)) => {
            let mut io = govern::Io::new();
            let code = govern::run_govern(&args, &mut io);
            print!("{}", io.out);
            eprint!("{}", io.err);
            code
        }
        Err(msg) => {
            eprintln!("{msg}");
            eprintln!("{GOV_USAGE}");
            2
        }
    }
}

/// `atools fh hook ctx-govern ...` 入口（替代 post_turn.py --apply）。
pub fn run_hook(argv: &[String]) -> i32 {
    match args::parse_post_turn(argv) {
        Ok((_args, true)) => {
            print!("{POST_TURN_HELP}");
            0
        }
        Ok((args, false)) => post_turn::run(&args),
        Err(msg) => {
            eprintln!("{msg}");
            eprintln!("{POST_TURN_HELP}");
            2
        }
    }
}

/// 顶层 `atools fh govern` 与 `atools fh hook ctx-govern` 共用帮助。
pub fn help_text() -> &'static str {
    GOV_HELP
}
