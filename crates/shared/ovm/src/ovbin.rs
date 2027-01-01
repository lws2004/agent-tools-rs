//! 解析 `ov` 原生二进制：跳过 `~/.local/bin/ov` 的 Python 启动器（约 20ms），
//! 直接调用 wheel 自带的 Rust 二进制；失败时回退到 PATH 中的 `ov`。

use std::env;
use std::path::{Path, PathBuf};

pub fn resolve() -> String {
    if let Ok(v) = env::var("OV_BIN") {
        if !v.is_empty() {
            return v;
        }
    }
    let home = env::var("HOME").unwrap_or_default();
    let py = format!(
        "{home}/.local/share/uv/tools/openviking/lib/python3.13/site-packages/openviking/bin/ov"
    );
    if Path::new(&py).is_file() {
        return py;
    }
    // 兼容其它 Python 小版本
    let tools = PathBuf::from(format!("{home}/.local/share/uv/tools/openviking/lib"));
    if let Ok(py_dirs) = std::fs::read_dir(&tools) {
        for d in py_dirs.flatten() {
            let candidate = d.path().join("site-packages/openviking/bin/ov");
            if candidate.is_file() {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }
    if at_core::exec::which("ov").is_some() {
        return "ov".to_string();
    }
    eprintln!("ovm: 缺少运行依赖 ov（OpenViking CLI）：运行 atools doctor 查看修复提示");
    "ov".to_string()
}
