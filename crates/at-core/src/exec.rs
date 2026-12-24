//! 进程 exec 与 PATH 查找工具（等价 os.execv/execvp/shutil.which）。

use std::env;
use std::ffi::CString;
use std::os::raw::c_char;
use std::path::Path;

fn cstrings(args: &[String]) -> Vec<CString> {
    args.iter()
        .map(|s| CString::new(s.as_str()).unwrap_or_else(|_| CString::new("").unwrap()))
        .collect()
}

/// execv：替换当前进程；失败打印错误并以 127 退出（不返回）。
pub fn execv(path: &str, args: &[String]) -> ! {
    let c_path = CString::new(path).unwrap_or_else(|_| CString::new("").unwrap());
    let c_args = cstrings(args);
    let mut ptrs: Vec<*const c_char> = c_args.iter().map(|s| s.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    unsafe {
        libc::execv(c_path.as_ptr(), ptrs.as_ptr());
    }
    let err = std::io::Error::last_os_error();
    eprintln!("execv {}: {}", path, err);
    std::process::exit(127);
}

/// execvp：按 PATH 查找程序并替换当前进程；失败打印错误并以 127 退出（不返回）。
pub fn execvp(program: &str, args: &[String]) -> ! {
    let c_prog = CString::new(program).unwrap_or_else(|_| CString::new("").unwrap());
    let c_args = cstrings(args);
    let mut ptrs: Vec<*const c_char> = c_args.iter().map(|s| s.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    unsafe {
        libc::execvp(c_prog.as_ptr(), ptrs.as_ptr());
    }
    let err = std::io::Error::last_os_error();
    eprintln!("execvp {}: {}", program, err);
    std::process::exit(127);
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
