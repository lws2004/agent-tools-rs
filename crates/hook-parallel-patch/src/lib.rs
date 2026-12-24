//! hook-parallel-patch — 一次性本地并发补丁的薄委托入口。
//!
//! 补丁锚点与 ACP 工具 ID 补丁由 ~/.agents/scripts/freehand-parallel/patch.py 单一维护；
//! 本 crate 仅转为可执行入口（保持 on_session_start hook 与 ~/.local/bin/atools 契约）。

use at_core::pathutil;
use std::path::PathBuf;
use std::process::Command;

fn home() -> PathBuf {
    PathBuf::from(pathutil::home())
}

pub fn run(args: &[String]) -> i32 {
    let script = home().join(".agents/scripts/freehand-parallel/patch.py");
    if !script.is_file() {
        eprintln!("parallel-patch: missing {}", script.display());
        return 1;
    }
    let status = Command::new("python3").arg(&script).args(args).status();
    match status {
        Ok(st) => st.code().unwrap_or(1),
        Err(e) => {
            eprintln!("parallel-patch: spawn failed: {}", e);
            1
        }
    }
}
