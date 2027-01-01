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

fn check_bin(
    name: &str,
    bin: &str,
    required: bool,
    fix: &str,
    rows: &mut Vec<(String, bool, bool, String)>,
) {
    let ok = in_path(bin);
    rows.push((name.into(), required, ok, fix.into()));
}

fn check_file(
    name: &str,
    path: &Path,
    required: bool,
    fix: &str,
    rows: &mut Vec<(String, bool, bool, String)>,
) {
    let ok = path.is_file();
    rows.push((name.into(), required, ok, fix.into()));
}

fn check_dir(
    name: &str,
    path: &Path,
    required: bool,
    fix: &str,
    rows: &mut Vec<(String, bool, bool, String)>,
) {
    let ok = path.is_dir();
    rows.push((name.into(), required, ok, fix.into()));
}

fn check_cmd(
    name: &str,
    cmd: &[&str],
    required: bool,
    fix: &str,
    rows: &mut Vec<(String, bool, bool, String)>,
) {
    let ok = Command::new(cmd[0])
        .args(&cmd[1..])
        .output()
        .is_ok_and(|o| o.status.success());
    rows.push((name.into(), required, ok, fix.into()));
}

fn check_socket(
    name: &str,
    ok: bool,
    required: bool,
    fix: &str,
    rows: &mut Vec<(String, bool, bool, String)>,
) {
    rows.push((name.into(), required, ok, fix.into()));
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

fn collect_checks(rows: &mut Vec<(String, bool, bool, String)>) {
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
        "安装 bfs（如 brew install bfs）",
        rows,
    );
    check_bin(
        "shim: ugrep",
        "ugrep",
        true,
        "安装 ugrep（如 brew install ugrep）",
        rows,
    );
    check_dir(
        "runtime: shim 目录",
        &bun_home,
        true,
        &format!("mkdir -p {} 并确保可写", bun_home.display()),
        rows,
    );
    check_dir(
        "runtime: native shim 目录",
        &native_home,
        true,
        &format!("mkdir -p {} 并确保可写", native_home.display()),
        rows,
    );
    check_cmd(
        "runtime: bun",
        &["bun", "--version"],
        false,
        "使用 bun 入口时需安装 bun 并放入 PATH",
        rows,
    );
    check_bin(
        "ovm: ov",
        &ov_bin,
        false,
        "安装 OpenViking 或设置 OV_BIN",
        rows,
    );
    check_cmd(
        "ovm: 服务",
        &[&ov_bin, "status"],
        false,
        "启动 OpenViking 服务，或运行 ovm check",
        rows,
    );
    check_file(
        "fhctx: 配置",
        &freehand_cfg,
        false,
        "仅 Freehand 环境可用：需配置 ~/.freehand/config.json",
        rows,
    );
    check_file(
        "fhctx: wrapper",
        &home.join(".freehand/skills/context-mode/scripts/wrapper"),
        false,
        "在 Freehand 中启用 context-mode skill",
        rows,
    );
    check_socket(
        "fhctx: 常驻桥",
        fhctx_bridge_ready(),
        false,
        "启动 Freehand context-mode 常驻桥，或用 freehand mcp call 回退",
        rows,
    );
    check_bin(
        "fhctx: freehand CLI",
        "freehand",
        false,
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
    let mut rows: Vec<(String, bool, bool, String)> = Vec::new();
    collect_checks(&mut rows);

    let missing = rows
        .iter()
        .filter(|(_, required, ok, _)| *required && !ok)
        .count();
    if json {
        let items: Vec<_> = rows
            .iter()
            .map(|(name, required, ok, fix)| {
                serde_json::json!({"name": name, "required": required, "ok": ok, "fix": fix})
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

fn print_report(rows: &[(String, bool, bool, String)], missing: usize) {
    println!("atools doctor — 按入口依赖状态");
    let mut group = "";
    for (name, _, ok, fix) in rows {
        let prefix = name.split(':').next().unwrap_or(name);
        if prefix != group {
            group = prefix;
            println!("\n{group}:");
        }
        let status = if *ok { "就绪" } else { "缺失" };
        println!("  {status}  {}", &name[prefix.len() + 2..]);
        if !ok {
            println!("       fix: {fix}");
        }
    }
    println!();
    let optional_missing = rows
        .iter()
        .filter(|(_, required, ok, _)| !required && !ok)
        .count();
    if missing == 0 {
        if optional_missing == 0 {
            println!("结论: 所有入口依赖就绪。");
        } else {
            println!("结论: 共享入口依赖就绪；另有 {optional_missing} 项可选/宿主依赖缺失，仅影响对应入口（上方 fix 为修复提示）。");
        }
    } else {
        println!("结论: 缺失 {missing} 项共享入口必需依赖，按上方 fix 修复后重试。");
    }
}
