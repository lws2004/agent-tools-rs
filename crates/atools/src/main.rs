//! atools — 跨 agent 共享 shim 与 hook 的统一入口（单一二进制，argv0/子命令分发）。
//!
//! 用法:
//!   atools shim <find|grep> [--command CMD | --args ... | --exec ...] [args...]
//!   atools hook pre-bash|post-turn|lang|skill-autolink|output-ledger|ctx-route|ctx-govern|rtk-shell|runtime-choice [args...]
//!   atools hook post-bash [args...]
//!   atools govern <summary|compact|cycle|digest|verify> [args...]
//!   atools runtime <bun|native> add|remove|list|check [args...]
//!   atools lang <evaluate|step|stats>   # 共享语言漂移判定(读 stdin JSON, 输出 JSON)
//!   atools skills link [args...]
//!   atools fhctx <命令> [args...]
//!   atools ovm <recall|fts|remember|write|replace|check|read|cli> [args...]
//!   atools -h | --help | --version
//!
//! argv0 分发: 以 find/grep 命名调用时等价 `atools shim <同名>` 的 --exec 模式。

use at_core::pathutil;
use ovm::ovbin;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `atools shim <find|grep>` 与 argv0 分发共用。
///
/// `from_argv0` 为真时一律走 `--exec`（保持 `find --help` 等透传原生语义）；
/// 显式 `atools shim ...` 时，`--command`/`--args`/`--exec`/`-h`/`--help`
/// 原样交给子实现，其余参数默认按 `--exec` 处理。
fn shim_dispatch(name: &str, rest: &[String], from_argv0: bool) -> Option<i32> {
    let explicit = matches!(
        rest.first().map(|s| s.as_str()),
        Some("--command" | "--args" | "--exec")
    ) || (!from_argv0
        && matches!(rest.first().map(|s| s.as_str()), Some("-h" | "--help")));
    let args: Vec<String> = if explicit {
        rest.to_vec()
    } else {
        let mut v = vec!["--exec".to_string(), name.to_string()];
        v.extend(rest.iter().cloned());
        v
    };
    match name {
        "find" => Some(find_to_bfs::run_cli(&args)),
        "grep" => Some(grep_to_ugrep::run_cli(&args)),
        _ => None,
    }
}

fn dispatch_ovm(rest: &[String]) -> i32 {
    let cmd = rest.first().map(|s| s.as_str()).unwrap_or("help");
    match cmd {
        "check" => {
            let dir = format!(
                "{}/.agents/scripts/openviking-memory/ov-check.sh",
                std::env::var("HOME").unwrap_or_default()
            );
            let status = std::process::Command::new("bash")
                .arg(dir)
                .args(&rest[1..])
                .status();
            status.map(|s| s.code().unwrap_or(1)).unwrap_or(1)
        }
        "read" => {
            let status = std::process::Command::new(ovbin::resolve())
                .args(rest)
                .status();
            status.map(|s| s.code().unwrap_or(1)).unwrap_or(1)
        }
        "cli" | "ov" => {
            let status = std::process::Command::new(ovbin::resolve())
                .args(&rest[1..])
                .status();
            status.map(|s| s.code().unwrap_or(1)).unwrap_or(1)
        }
        "search" | "ls" | "tree" | "rm" | "del" | "delete" | "mv" | "rename" | "cp" | "stat"
        | "glob" | "grep" | "session" | "sessions" | "task" | "observer" | "wait" | "skills"
        | "mcps" | "attr" | "attrs" | "acl" | "get" | "abstract" | "overview" | "mkdir"
        | "set-tags" | "add-resource" | "add-skill" | "status" | "health" | "config"
        | "language" | "lang" | "tui" => {
            let status = std::process::Command::new(ovbin::resolve())
                .args(rest)
                .status();
            status.map(|s| s.code().unwrap_or(1)).unwrap_or(1)
        }
        _ => ovm::run(rest),
    }
}

fn hook_dispatch(name: &str, rest: &[String]) -> Option<i32> {
    match name {
        "lang" => Some(hook_lang::run(rest)),
        "skill-autolink" => Some(hook_skill_autolink::run(rest)),
        "output-ledger" => Some(hook_output_ledger::run(rest)),
        "ctx-route" => Some(hook_ctx_route::run(rest)),
        "rtk-shell" => Some(hook_rtk_shell::run(rest)),
        "ctx-govern" => Some(hook_ctx_govern::run_hook(rest)),
        "runtime-choice" => Some(hook_runtime_choice::run(rest)),
        "pre-bash" => Some(hook_pre_bash(rest)),
        "post-turn" => Some(hook_post_turn(rest)),
        _ => None,
    }
}

/// `atools hook pre-bash`：一次进程完成 ctx-route 判定（已移除顺手内联 Python 改道）。
/// `--check` / `--help` 参数不接受，误传即报错。
fn hook_pre_bash(rest: &[String]) -> i32 {
    if matches!(rest.first().map(|s| s.as_str()), Some("-h" | "--help")) {
        println!("用法: atools hook pre-bash");
        println!("Freehand pre_bash 合并入口：等价 ctx-route。");
        println!("从 stdin 读 JSON 事件；exit 0 放行，exit 2 拦截（stderr 为模型可见理由）。");
        return 0;
    }
    if !rest.is_empty() {
        eprintln!(
            "pre-bash: error: unrecognized arguments: {}",
            rest.join(" ")
        );
        return 2;
    }
    let mut raw = String::new();
    if std::io::Read::read_to_string(&mut std::io::stdin(), &mut raw).is_err() {
        return 0;
    }
    let ev: serde_json::Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return 0,
    };
    let command = ev.get("command").and_then(|v| v.as_str()).unwrap_or("");
    if command.trim().is_empty() {
        return 0;
    }
    let session = ev
        .get("session")
        .and_then(|v| v.as_str())
        .filter(|s| at_core::pathutil::valid_session_id(s));
    if let Some(reason) = hook_ctx_route::verdict(command, session) {
        eprintln!("{reason}");
        return 2;
    }
    0
}

/// `atools hook post-turn`：一次进程完成原 lang + ctx-govern 两段 post_turn 处理。
fn hook_post_turn(rest: &[String]) -> i32 {
    if matches!(rest.first().map(|s| s.as_str()), Some("-h" | "--help")) {
        println!("用法: atools hook post-turn [--apply]");
        println!("Freehand post_turn 合并入口：等价 lang + ctx-govern（先 lang 后 ctx-govern）。");
        println!("从 stdin 读 JSON 事件；观察式，始终 exit 0。");
        return 0;
    }
    let args = match hook_ctx_govern::args::parse_post_turn(rest) {
        Ok((_, true)) => {
            print!("{}", hook_ctx_govern::help_text());
            return 0;
        }
        Ok((args, false)) => args,
        Err(msg) => {
            eprintln!("{msg}");
            return 2;
        }
    };
    let mut raw = String::new();
    if std::io::Read::read_to_string(&mut std::io::stdin(), &mut raw).is_err() {
        return 0;
    }
    let ev: serde_json::Value = match serde_json::from_str::<serde_json::Value>(&raw) {
        Ok(v) if v.is_object() => v,
        _ => serde_json::json!({}),
    };
    hook_lang::handle_event(&ev);
    let _ = hook_ctx_govern::post_turn::run_event(args, &ev);
    0
}

/// `atools hook post-bash`：合并入口（lang 漂移提前提醒 + output-ledger）。观察式，始终 exit 0。
fn hook_post_bash(rest: &[String]) -> i32 {
    let mut raw = String::new();
    if std::io::Read::read_to_string(&mut std::io::stdin(), &mut raw).is_ok() {
        if let Ok(ev) = serde_json::from_str::<serde_json::Value>(&raw) {
            hook_lang::handle_event(&ev);
        }
    }
    hook_output_ledger::run(rest)
}

fn print_help() {
    println!(
        "atools {VERSION} — 跨 agent 共享 shim 与 hook 的统一入口

usage: atools <group> <command> [args...]

shim  PATH 兼容层（find/grep 家族等价改写为 bfs/ugrep）:
  shim find [--command CMD | --args ... | --exec ...] [find 参数...]
  shim grep [--command CMD | --args ... | --exec ...] [grep 参数...]
  无模式旗标默认 --exec（等价 argv0 find/grep；egrep/fgrep 交回系统原生命令）

hook  freehand 会话 hook（配置入口在前，单段为底层/诊断）:
  hook pre-bash             pre_bash 入口（ctx-route，一次进程）
  hook post-turn [--apply]  post_turn 合并入口（lang + ctx-govern，一次进程）
  hook post-bash            post_bash 合并入口（lang + output-ledger，一次进程）
  hook lang|skill-autolink|output-ledger|ctx-route|runtime-choice|rtk-shell|ctx-govern
                            单段底层入口（诊断与回归用）

govern 上下文治理（手动）:
  govern <summary|compact|cycle|digest|verify> [参数]

runtime 运行时 shim 管理:
  runtime <bun|native> add|remove|list|check [args...]

lang 共享语言漂移判定（读 stdin JSON）:
  lang <evaluate|step|stats>  < input.json

skills 技能软链投影:
  skills link [args...]     把 ~/.agents/skills 同步为各 agent 技能目录软链

fhctx 上下文取数前端:
  fhctx <命令> [args...]    经 context-mode 桥取数（与 atools 硬链、argv0 直分发）

ovm OpenViking 记忆统一入口:
  ovm <recall|fts|remember|write|replace|check|read|cli> [args...]
                            （与 atools 硬链、argv0 直分发）

选项:
  -h, --help       显示本帮助
  -V, --version    显示版本

退出码:
  0  成功或显示帮助
  1  运行失败（子命令自身错误）
  2  参数错误或未知子命令
"
    );
}

// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(clippy::too_many_lines)]
fn main() {
    let argv: Vec<String> = std::env::args().collect();
    let prog = argv
        .first()
        .map(|s| pathutil::basename(s))
        .unwrap_or_else(|| "atools".to_string());
    let rest = &argv[1..];

    // argv0 分发：以 shim 名命名调用时直接走对应能力。
    if prog == "fhctx" {
        std::process::exit(fhctx::run(rest));
    }
    if prog == "ovm" {
        std::process::exit(dispatch_ovm(rest));
    }
    if let Some(code) = shim_dispatch(&prog, rest, true) {
        std::process::exit(code);
    }

    let code = match rest.first().map(|s| s.as_str()) {
        None | Some("-h") | Some("--help") | Some("help") => {
            print_help();
            0
        }
        Some("--version") | Some("-V") => {
            println!("atools {}", VERSION);
            0
        }
        Some("shim") => match rest.get(1).map(|s| s.as_str()) {
            None | Some("-h") | Some("--help") | Some("help") => {
                print_help();
                0
            }
            Some(name) => match shim_dispatch(name, &rest[2..], false) {
                Some(code) => code,
                None => {
                    eprintln!("atools shim: unknown command {:?}", name);
                    2
                }
            },
        },
        Some("skills") => match rest.get(1).map(|s| s.as_str()) {
            Some("link") => link_agent_skills::run(&rest[2..]),
            None | Some("-h") | Some("--help") | Some("help") => {
                print!("{}", link_agent_skills::USAGE);
                0
            }
            Some(other) => {
                eprintln!("atools skills: unknown command {:?}", other);
                2
            }
        },
        Some("runtime") => runtime_shim::run(&rest[1..]),
        Some("lang") => match rest.get(1).map(|x| x.as_str()) {
            Some(sub @ ("evaluate" | "step" | "stats")) => {
                use std::io::Read;
                let mut raw = String::new();
                if std::io::stdin().read_to_string(&mut raw).is_err() {
                    eprintln!("atools lang {sub}: 读取 stdin 失败");
                    2
                } else {
                    match serde_json::from_str::<serde_json::Value>(&raw) {
                        Ok(v) => {
                            let out = match sub {
                                "step" => lang_eval::step(&v),
                                "stats" => {
                                    let (cjk, latin, ratio) = lang_eval::cjk_stats(
                                        v.get("text").and_then(|t| t.as_str()).unwrap_or(""),
                                    );
                                    serde_json::json!({"cjk": cjk, "latin": latin, "ratio": ratio})
                                }
                                _ => lang_eval::evaluate(&v),
                            };
                            println!("{out}");
                            0
                        }
                        Err(e) => {
                            eprintln!("atools lang evaluate: JSON 解析失败: {e}");
                            2
                        }
                    }
                }
            }
            _ => {
                println!("用法: atools lang <evaluate|step|stats> < input.json");
                println!("跨 agent 共享的语言漂移判定与连续漂移升级策略(纯函数)。");
                println!("从 stdin 读 JSON，向 stdout 输出 JSON。");
                println!();
                println!("退出码:");
                println!("  0  成功");
                println!("  2  stdin 读取失败或 JSON 解析失败");
                0
            }
        },
        Some("govern") => hook_ctx_govern::run_govern(&rest[1..]),
        Some("fhctx") => fhctx::run(&rest[1..]),
        Some("ovm") => dispatch_ovm(&rest[1..]),
        Some("hook") => match rest.get(1).map(|s| s.as_str()) {
            None | Some("-h") | Some("--help") | Some("help") => {
                print_help();
                0
            }
            Some("post-bash") => hook_post_bash(&rest[2..]),
            Some(name) => match hook_dispatch(name, &rest[2..]) {
                Some(code) => code,
                None => {
                    eprintln!("atools hook: unknown command {:?}", name);
                    2
                }
            },
        },
        Some(other) => {
            eprintln!("atools: unknown command {:?} (try --help)", other);
            2
        }
    };
    std::process::exit(code);
}
