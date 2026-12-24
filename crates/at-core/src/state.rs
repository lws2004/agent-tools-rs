//! 并发 hook 共享状态文件锁（fcntl.flock 独占 + 原子替换配合）。

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

pub struct StateLock {
    _file: File,
}

impl StateLock {
    /// 获取独占锁（阻塞直到拿到）。与 Python state_lock() 同语义：
    /// 锁文件固定在 ~/.freehand/state/ctx-route/.state.lock。
    pub fn acquire() -> io::Result<StateLock> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        let lock_path = home.join(".freehand/state/ctx-route/.state.lock");
        Self::acquire_at(&lock_path)
    }

    pub fn acquire_at(lock_path: &Path) -> io::Result<StateLock> {
        if let Some(parent) = lock_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lock_path)?;
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(StateLock { _file: file })
    }
}

impl Drop for StateLock {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self._file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}
