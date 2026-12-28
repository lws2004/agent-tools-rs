//! ovm — OpenViking 记忆统一入口的 Rust 实现（仍经 ov CLI / REST，不重写服务端协议）。
//!
//! 覆盖热路径 recall / fts / remember / write / replace；check 的环境探测与 read/cli 透传
//! 由外层分发处理。所有输出形态、退出码、重试判据与原脚本逐条对齐。

pub mod fts;
pub mod ovbin;
pub mod recall;
pub mod remember;
pub mod replace;
pub mod write;

pub fn run(args: &[String]) -> i32 {
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("help");
    let rest = &args[1..];
    match cmd {
        "recall" => recall::run(rest),
        "fts" => fts::run(rest),
        "remember" => remember::run(rest),
        "write" => write::run(rest),
        "replace" => replace::run(rest),
        "-h" | "--help" | "help" => {
            print_help();
            0
        }
        _ => {
            eprintln!(
                "未知子命令: {} (可用: recall|fts|remember|write|replace|help)",
                cmd
            );
            2
        }
    }
}

fn print_help() {
    println!("用法: ovm <recall|fts|remember|write|replace|check|read|cli|help> [args...]");
    println!(
        "  recall \"<query>\" [-n 8] [-u viking://…] [-L 0,1,2] [--min-score 0.35] [-a] [--json]"
    );
    println!("  fts \"<query>\" [-n 5] [--json] [--no-events]");
    println!("  remember \"<text>\" | --file <path.md> [--role user|assistant]");
    println!("  write --file <正文.md> --title <标题> [--kind events] [--scope user|repo] [--repo <名>] [--candidate '<uri>|<摘要>'] [--dry-run] [--wait]");
    println!("  replace <uri> --content <text>|--from-file <path> --mode <create|replace|append> [--wait] [--retries N] [--json]");
    println!("  check                                  检查 OpenViking 服务与依赖");
    println!("  read <uri>                             读取 viking:// 文档");
    println!("  cli <args...>                          透传 ov 子命令");
    println!("  -h | --help | help                     显示本帮助并退出 0");
    println!();
    println!("退出码:");
    println!("  0  成功或帮助");
    println!("  2  未知子命令或参数错误");
    println!("  其他  透传底层 ov 命令退出码（read/cli/check）");
}

/// 与 Python `json.dumps(..., indent=1, ensure_ascii=False)` 对齐的 1 空格缩进输出。
pub fn print_json_indent1(value: &serde_json::Value) {
    let pretty = serde_json::to_string_pretty(value).unwrap_or_default();
    for line in pretty.lines() {
        let lead = line.len() - line.trim_start_matches(' ').len();
        print!("{}{}", " ".repeat(lead / 2), &line[lead..]);
        println!();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts_escape_regex_and_token_extraction() {
        assert_eq!(fts::escape_regex("a.b-c/d"), r"a\.b-c/d");
        assert_eq!(fts::escape_regex("x+y(z)"), r"x\+y\(z\)");
        let (toks, mode) = fts::extract_tokens("OpenViking 记忆栈 检索");
        assert_eq!(toks, vec!["OpenViking", "记忆", "忆栈", "检索"]);
        assert_eq!(mode, "mixed");
        let (toks, mode) = fts::extract_tokens("freehand-acp");
        assert_eq!(toks, vec!["freehand-acp"]);
        assert_eq!(mode, "ascii");
    }

    #[test]
    fn replace_retryable_and_ok_detection() {
        let ok = replace::OvResult {
            code: 0,
            stdout: "cmd: ov write\n{\"ok\": true, \"result\": {\"written_bytes\": 12}}".into(),
            stderr: String::new(),
        };
        assert!(replace::is_ok(&ok));
        assert!(!replace::is_retryable(&ok));

        let busy = replace::OvResult {
            code: 1,
            stdout: String::new(),
            stderr: "{\"ok\": false, \"error\": {\"code\": \"CONFLICT\", \"details\": {\"conflict_type\": \"path_busy\", \"retryable\": true}}}".into(),
        };
        assert!(!replace::is_ok(&busy));
        assert!(replace::is_retryable(&busy));
        assert!(!replace::is_cas_conflict(&busy));

        let cas = replace::OvResult {
            code: 1,
            stdout: String::new(),
            stderr:
                "{\"ok\": false, \"details\": {\"conflict_type\": \"timestamp_version_mismatch\"}}"
                    .into(),
        };
        assert!(replace::is_retryable(&cas));
        assert!(replace::is_cas_conflict(&cas));

        let fatal = replace::OvResult {
            code: 1,
            stdout: String::new(),
            stderr: "{\"ok\": false, \"error\": {\"code\": \"INVALID\"}}".into(),
        };
        assert!(!replace::is_retryable(&fatal));
    }

    #[test]
    fn fts_token_extraction() {
        let (toks, mode) = fts::extract_tokens("timestamp_version_mismatch CAS 冲突");
        assert_eq!(mode, "ascii");
        assert!(toks.contains(&"timestamp_version_mismatch".to_string()));
        let (toks, mode) = fts::extract_tokens("OpenViking 记忆栈 检索");
        assert_eq!(mode, "mixed");
        assert_eq!(toks.first().map(|s| s.as_str()), Some("OpenViking"));
        assert!(toks.len() > 1);
    }

    #[test]
    fn write_new_uri_and_title_guard() {
        let u = write::new_uri("events", "ovm_diff_probe", "user", "").unwrap();
        assert!(u.starts_with("viking://user/default/memories/events/"));
        assert!(u.ends_with("/ovm_diff_probe.md"));
        let u = write::new_uri("events", "probe", "repo", "demo").unwrap();
        assert!(u.starts_with("viking://user/default/peers/demo/memories/events/"));
        let u = write::new_uri("events", "probe", "agent", "").unwrap();
        assert!(u.starts_with("viking://agent/memories/events/"));
        assert!(write::new_uri("events", "bad title", "user", "").is_err());
        assert!(write::new_uri("events", "probe", "repo", "").is_err());
    }
}
