//! 进程 exec 与 PATH 查找工具（等价 os.execv/execvp/shutil.which）。
use std::env;
use std::os::unix::process::CommandExt;
use std::path::Path;

/// execv：替换当前进程；`args` 为完整 argv（含 `argv[0]`，由 `path` 提供，故透传其余参数）。
/// 失败打印错误并以 127 退出（不返回）。
pub fn execv(path: &str, args: &[String]) -> ! {
    let err = std::process::Command::new(path)
        .args(args.get(1..).unwrap_or(&[]))
        .exec();
    eprintln!("execv {}: {}", path, err);
    std::process::exit(127);
}

/// execvp：按 PATH 查找程序并替换当前进程；`args` 为完整 argv（含 `argv[0]`）。
/// 失败打印错误并以 127 退出（不返回）。
pub fn execvp(program: &str, args: &[String]) -> ! {
    let p = which(program).unwrap_or_else(|| program.to_string());
    execv(&p, args)
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(p) {
        Ok(m) => m.is_file() && (m.permissions().mode() & 0o111 != 0),
        Err(_) => false,
    }
}

/// 等价于 `shutil.which`（仅可执行文件，不处理 PATHEXT）。
pub fn which(name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    if name.contains('/') {
        let p = Path::new(name);
        if is_executable(p) {
            return Some(name.to_string());
        }
        return None;
    }
    let path = env::var_os("PATH")?;
    for dir in env::split_paths(&path) {
        let cand = dir.join(name);
        if is_executable(&cand) {
            return Some(cand.to_string_lossy().into_owned());
        }
    }
    None
}
