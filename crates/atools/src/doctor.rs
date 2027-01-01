//! `atools doctor`：按入口自检运行依赖，给出可直接执行的修复提示。

use sha2::Digest;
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
    socket: &Option<PathBuf>,
    required: bool,
    fix: &str,
    rows: &mut Vec<(String, bool, bool, String)>,
) {
    let ok = socket.as_ref().is_some_and(|s| s.is_file() || s.exists());
    rows.push((name.into(), required, ok, fix.into()));
}

/// 与 fhctx::transport::direct_socket 相同的 socket 路径派生（不依赖 fhctx 私有 API）。
fn fhctx_socket() -> Option<PathBuf> {
    let home = at_core::pathutil::home_dir();
    let cfg = env::var_os("FREEHAND_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".freehand/config.json"));
    let all: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&cfg).ok()?).ok()?;
    for (hub, spec) in all.get("mcp_servers")?.as_object()? {
        if spec.get("persistent") != Some(&serde_json::json!(true)) || spec.get("url").is_some() {
            continue;
        }
        let env_spec = spec.get("env").and_then(serde_json::Value::as_object);
        let mut payload = serde_json::Map::new();
        payload.insert(
            "args".into(),
            spec.get("args").cloned().unwrap_or(serde_json::Value::Null),
        );
        payload.insert(
            "command".into(),
            spec.get("command")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
        );
        payload.insert(
            "cwd".into(),
            spec.get("cwd").cloned().unwrap_or(serde_json::Value::Null),
        );
        let mut expanded = serde_json::Map::new();
        if let Some(env_spec) = env_spec {
            let mut sorted: Vec<_> = env_spec.iter().collect();
            sorted.sort_by(|a, b| a.0.cmp(b.0));
            for (k, v) in sorted {
                expanded.insert(k.clone(), expand_env_value(v));
            }
        }
        payload.insert("env".into(), serde_json::Value::Object(expanded));
        let mut text = String::new();
        append_py_json(&serde_json::Value::Object(payload), &mut text);
        let sig = sha2::Sha256::digest(text.as_bytes());
        let sig: String = sig.iter().take(6).map(|b| format!("{b:02x}")).collect();
        let short: String = hub
            .chars()
            .take(20)
            .map(|c| {
                if c.is_ascii_alphanumeric() || "_.-".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = home
            .join(".freehand/mcp")
            .join(format!("{short}-{sig}.sock"));
        if path.exists() || path.is_file() {
            return Some(path);
        }
    }
    None
}

fn expand_env_value(v: &serde_json::Value) -> serde_json::Value {
    let serde_json::Value::String(s) = v else {
        return v.clone();
    };
    let bytes = s.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(end) = env_ref_end(s, i) {
            out.push_str(&env::var(&s[i + 2..end]).unwrap_or_default());
            i = end + 1;
        } else {
            out.push(s[i..].chars().next().unwrap_or('$'));
            i += 1;
        }
    }
    serde_json::Value::String(out)
}

fn env_ref_end(s: &str, i: usize) -> Option<usize> {
    if s.as_bytes().get(i) != Some(&b'$') || s.as_bytes().get(i + 1) != Some(&b'{') {
        return None;
    }
    let end = i + 2 + s[i + 2..].find('}')?;
    let name = &s[i + 2..end];
    if name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
        Some(end)
    } else {
        None
    }
}

fn append_py_json(v: &serde_json::Value, out: &mut String) {
    match v {
        serde_json::Value::Null => out.push_str("null"),
        serde_json::Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        serde_json::Value::Number(n) => out.push_str(&n.to_string()),
        serde_json::Value::String(s) => out.push_str(&serde_json::to_string(s).unwrap_or_default()),
        serde_json::Value::Array(a) => {
            out.push('[');
            for (i, item) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                append_py_json(item, out);
            }
            out.push(']');
        }
        serde_json::Value::Object(m) => {
            out.push('{');
            for (i, (k, val)) in m.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&serde_json::to_string(k).unwrap_or_default());
                out.push_str(": ");
                append_py_json(val, out);
            }
            out.push('}');
        }
    }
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
        "fhctx: 常驻桥 socket",
        &fhctx_socket(),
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
        println!("atools doctor:");
        for (name, required, ok, fix) in &rows {
            let tag = if *ok {
                "OK"
            } else if *required {
                "MISS"
            } else {
                "SKIP"
            };
            println!("  {tag:4} {name}");
            if !ok {
                println!("       fix: {fix}");
            }
        }
        if missing == 0 {
            println!("必需依赖就绪（SKIP 项仅在对应入口需要）");
        } else {
            println!("缺失 {missing} 项必需依赖");
        }
    }
    if missing == 0 {
        0
    } else {
        1
    }
}
