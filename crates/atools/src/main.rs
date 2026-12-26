//! atools — 跨 agent 共享 shim 与 hook 的统一入口（单一二进制，argv0/子命令分发）。
//!
//! 用法:
//!   atools shim find-to-bfs|grep-to-ugrep|find-delete-run|find|grep|egrep|fgrep [args...]
//!   atools hook lang|skill-autolink|output-ledger|ctx-route|ctx-govern|rtk-shell|runtime-choice [args...]
//!   atools fhctx <命令> [args...]
//!   atools ctx-govern <summary|compact|cycle|digest|verify> [args...]
//!   atools runtime-shim <bun|native> add|remove|list|check [args...]
//!   atools -h | --help | --version
//!
//! argv0 分发: 以 find/grep/egrep/fgrep/find-delete-run 命名调用时等价对应 shim 子命令。

use at_core::pathutil;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn shim_dispatch(name: &str, rest: &[String]) -> Option<i32> {
    match name {
        "find-to-bfs" => Some(find_to_bfs::run_cli(rest)),
        "grep-to-ugrep" => Some(grep_to_ugrep::run_cli(rest)),
        "find-delete-run" => Some(find_to_bfs::delete_run::run(rest)),
        "find" | "grep" | "egrep" | "fgrep" => {
            let mut args: Vec<String> = vec!["--exec".to_string(), name.to_string()];
            args.extend(rest.iter().cloned());
            if name == "find" {
                Some(find_to_bfs::run_cli(&args))
            } else {
                Some(grep_to_ugrep::run_cli(&args))
            }
        }
        _ => None,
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

/// `atools hook pre-bash`：一次进程完成原 ctx-route + runtime-choice 两段 pre_bash 判定。
///
/// 语义对齐 freehand 的顺序执行：ctx-route 先判，命中即拦（并保留其台账/试探副作用）；
/// 未命中再判 runtime-choice。两端各自的 `--check` / `--help` 参数不接受，误传即报错。
fn hook_pre_bash(rest: &[String]) -> i32 {
    if matches!(rest.first().map(|s| s.as_str()), Some("-h" | "--help")) {
        println!("用法: atools hook pre-bash");
        println!("Freehand pre_bash 合并入口：等价 ctx-route + runtime-choice（先 ctx-route 后 runtime-choice）。");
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
    if let Some(reason) = hook_runtime_choice::verdict(command) {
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

fn print_help() {
    println!(
        "atools {VERSION} — 跨 agent 共享 shim 与 hook 的统一入口

usage: atools <group> <command> [args...]

shim 命令（跨 agent 共享的 PATH 兼容层）:
  find-to-bfs      把 shell 命令里的 find 段等价改写为 bfs
  grep-to-ugrep    把 grep/egrep/fgrep 段等价改写为 ugrep
  find-delete-run  执行 bfs 的 -delete 并对齐 macOS find 退出码
  find|grep|egrep|fgrep  argv0 兼容入口（等价 --exec 模式）

共享工具:
  link-agent-skills  把 ~/.agents/skills 同步为各 agent 技能目录软链

hook 命令（freehand 会话 hook）:
  lang             思考漂移兜底（post_turn）
  skill-autolink   技能软链投影（on_session_start）
  output-ledger    输出字节台账（post_bash）
  ctx-route        上下文洪水命令路由（pre_bash）
  ctx-govern       上下文治理（post_turn；等价 post_turn.py）
  rtk-shell        生成 rtk 改写 shell function（freehand bash 会话）
  runtime-choice   顺手内联 Python 脚本改道判定（pre_bash）
  pre-bash         pre_bash 合并入口（ctx-route + runtime-choice，一次进程）
  post-turn        post_turn 合并入口（lang + ctx-govern，一次进程）

上下文治理工具:
  ctx-govern <summary|compact|cycle|digest|verify>   手动治理入口（等价 govern.py）

运行时 shim 管理:
  runtime-shim <bun|native> add|remove|list|check   管理 bun/native 运行时 shim

上下文取数前端:
  fhctx <命令> [args...]             经 context-mode 桥取数（与 atools 硬链、argv0 直分发）

选项:
  -h, --help       显示本帮助
  --version        显示版本
"
    );
}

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
    if let Some(code) = shim_dispatch(&prog, rest) {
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
            Some(name) => match shim_dispatch(name, &rest[2..]) {
                Some(code) => code,
                None => {
                    eprintln!("atools shim: unknown command {:?}", name);
                    2
                }
            },
        },
        Some("link-agent-skills") => link_agent_skills::run(&rest[1..]),
        Some("runtime-shim") => runtime_shim::run(&rest[1..]),
        Some("ctx-govern") => hook_ctx_govern::run_govern(&rest[1..]),
        Some("fhctx") => fhctx::run(&rest[1..]),
        Some("hook") => match rest.get(1).map(|s| s.as_str()) {
            None | Some("-h") | Some("--help") | Some("help") => {
                print_help();
                0
            }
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
