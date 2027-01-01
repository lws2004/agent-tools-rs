//! `atools doctor`：按入口自检运行依赖，给出可直接执行的修复提示。

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

const HELP: &str = "用法: atools doctor [--json]

按入口检查 atools 的运行依赖，输出可读诊断（默认）或 JSON（--json）。

退出码:
  0  所有必需依赖就绪
  1  存在缺失的必需依赖
  2  参数错误
";

fn env_path(key: &str, default: &str) -> PathBuf {
    env::var_os(key)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

fn in_path(bin: &str) -> bool {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path).any(|dir| dir.join(bin).is_file())
}

struct Check {
    name: String,
    required: bool,
    ok: bool,
    impact: &'static str,
    fix: &'static str,
}

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_owned().into_boxed_str())
}

fn push(
    name: &str,
    ok: bool,
    required: bool,
    impact: &'static str,
    fix: &str,
    rows: &mut Vec<Check>,
) {
    rows.push(Check {
        name: name.into(),
        required,
        ok,
        impact,
        fix: leak(fix),
    });
}

fn check_bin(
    name: &str,
    bin: &str,
    required: bool,
    impact: &'static str,
    fix: &str,
    rows: &mut Vec<Check>,
) {
    push(name, in_path(bin), required, impact, fix, rows);
}

fn check_file(
    name: &str,
    path: &Path,
    required: bool,
    impact: &'static str,
    fix: &str,
    rows: &mut Vec<Check>,
) {
    push(name, path.is_file(), required, impact, fix, rows);
}

fn check_dir(
    name: &str,
    path: &Path,
    required: bool,
    impact: &'static str,
    fix: &str,
    rows: &mut Vec<Check>,
) {
    push(name, path.is_dir(), required, impact, fix, rows);
}

fn check_cmd(
    name: &str,
    cmd: &[&str],
    required: bool,
    impact: &'static str,
    fix: &str,
    rows: &mut Vec<Check>,
) {
    let ok = Command::new(cmd[0])
        .args(&cmd[1..])
        .output()
        .is_ok_and(|o| o.status.success());
    push(name, ok, required, impact, fix, rows);
}

/// context-mode 常驻桥：优先匹配 ~/.freehand/mcp/context-mode-*.sock，
/// 否则看 wrapper info 能否返回 hubServer（按需启动的桥无 socket 文件）。
fn fhctx_bridge_ready() -> bool {
    let home = at_core::pathutil::home_dir();
    if let Ok(entries) = std::fs::read_dir(home.join(".freehand/mcp")) {
        if entries.flatten().any(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with("context-mode-") && name.ends_with(".sock") && e.path().exists()
        }) {
            return true;
        }
    }
    let wrapper = home.join(".freehand/skills/context-mode/scripts/wrapper");
    Command::new(wrapper)
        .arg("info")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn collect_checks(rows: &mut Vec<Check>) {
    let home = at_core::pathutil::home_dir();
    let bun_home = env_path("BUN_SHIM_DIR", &home.join(".local/bin").to_string_lossy());
    let native_home = env_path(
        "NATIVE_SHIM_DIR",
        &home.join(".local/bin").to_string_lossy(),
    );
    let freehand_cfg = env::var_os("FREEHAND_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".freehand/config.json"));
    let ov_bin = ovm::ovbin::resolve();

    check_bin(
        "shim: bfs",
        "bfs",
        true,
        "find shim 与 argv0 find：可改写命令缺依赖时退出 127；不可改写语法仍透传原生 find",
        "安装 bfs（如 brew install bfs）",
        rows,
    );
    check_bin(
        "shim: ugrep",
        "ugrep",
        true,
        "grep/egrep/fgrep shim 与 argv0 入口：可改写命令缺依赖时退出 127；不可改写语法仍透传原生 grep",
        "安装 ugrep（如 brew install ugrep）",
        rows,
    );
    check_dir(
        "runtime: shim 目录",
        &bun_home,
        true,
        "`atools runtime bun add`：无法写入 PATH 前置 shim，bun 入口脚本无法零改源码运行",
        leak(&format!("mkdir -p {} 并确保可写", bun_home.display())),
        rows,
    );
    check_dir(
        "runtime: native shim 目录",
        &native_home,
        true,
        "`atools runtime native add`：无法写入 PATH 前置原生二进制 shim",
        leak(&format!("mkdir -p {} 并确保可写", native_home.display())),
        rows,
    );
    check_cmd(
        "runtime: bun",
        &["bun", "--version"],
        false,
        "仅 `atools runtime bun` 管理的 bun 入口；native shim 与其他入口不受影响",
        "使用 bun 入口时需安装 bun 并放入 PATH",
        rows,
    );
    check_bin(
        "ovm: ov",
        &ov_bin,
        false,
        "`ovm` / `atools ovm` 热路径（recall / fts / remember / write / replace）；read / cli / check 仍透传 PATH 中的 ov",
        "安装 OpenViking 或设置 OV_BIN",
        rows,
    );
    check_cmd(
        "ovm: 服务",
        &[&ov_bin, "status"],
        false,
        "OpenViking 记忆读写与检索；本地 recall / fts 等热路径会报错",
        "启动 OpenViking 服务，或运行 ovm check",
        rows,
    );
    check_file(
        "fhctx: 配置",
        &freehand_cfg,
        false,
        "仅 Freehand 的 `fhctx` / `atools fh ctx` 与 hook；其他 agent 入口不受影响",
        "仅 Freehand 环境可用：需配置 ~/.freehand/config.json",
        rows,
    );
    check_file(
        "fhctx: wrapper",
        &home.join(".freehand/skills/context-mode/scripts/wrapper"),
        false,
        "fhctx 的常驻桥探测与 context-mode 工具调用；配置存在但 wrapper 缺失时会自动降级",
        "在 Freehand 中启用 context-mode skill",
        rows,
    );
    push(
        "fhctx: 常驻桥",
        fhctx_bridge_ready(),
        false,
        "fhctx 的 MCP 直连与 freehand CLI 回退；桥未就绪时 fhctx 退出 2 并提示改用有界原生命令",
        "启动 Freehand context-mode 常驻桥，或用 freehand mcp call 回退",
        rows,
    );
    check_bin(
        "fhctx: freehand CLI",
        "freehand",
        false,
        "仅 fhctx 在常驻桥未就绪时的 MCP CLI 回退路径；桥就绪时不需要",
        "桥未就绪时回退需要 freehand CLI 在 PATH 中",
        rows,
    );
}

pub fn run(args: &[String]) -> i32 {
    let json = match args {
        [] => false,
        [only] if only == "--json" => true,
        [only] if only == "-h" || only == "--help" => {
            print!("{HELP}");
            return 0;
        }
        _ => {
            eprint!("{HELP}");
            return 2;
        }
    };
    let mut rows: Vec<Check> = Vec::new();
    collect_checks(&mut rows);

    let missing = rows.iter().filter(|c| c.required && !c.ok).count();
    if json {
        let items: Vec<_> = rows
            .iter()
            .map(|c| {
                serde_json::json!({
                    "name": c.name,
                    "required": c.required,
                    "ok": c.ok,
                    "impact": c.impact,
                    "fix": c.fix,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::json!({"ok": missing == 0, "missing": missing, "checks": items})
        );
    } else {
        print_report(&rows, missing);
    }
    if missing == 0 {
        0
    } else {
        1
    }
}

fn print_report(rows: &[Check], missing: usize) {
    println!("atools doctor — 按入口依赖状态");
    let mut group = "";
    for c in rows {
        let prefix = c.name.split(':').next().unwrap_or(&c.name);
        if prefix != group {
            group = prefix;
            println!("\n{group}:");
        }
        let status = if c.ok { "就绪  " } else { "缺失  " };
        println!("  {status}{}", &c.name[prefix.len() + 2..]);
        if !c.ok {
            println!("       影响: {}", c.impact);
            println!("       fix: {}", c.fix);
        }
    }
    println!();
    let optional_missing = rows.iter().filter(|c| !c.required && !c.ok).count();
    if missing == 0 {
        if optional_missing == 0 {
            println!("结论: 所有入口依赖就绪。");
        } else {
            println!("结论: 共享入口依赖就绪；另有 {optional_missing} 项可选/宿主依赖缺失，仅影响上方「影响」所列入口。");
        }
    } else {
        println!("结论: 缺失 {missing} 项共享入口必需依赖，按上方 fix 修复后重试。");
    }
}
