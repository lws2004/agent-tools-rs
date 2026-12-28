//! 并发 hook 共享状态文件锁（fs2::FileExt::lock_exclusive + 原子替换配合）。

use fs2::FileExt;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

pub struct StateLock {
    _file: File,
}

impl StateLock {
    /// 在指定路径获取独占锁（阻塞直到拿到）；路径由调用方按所属 agent 的状态目录传入。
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
        file.lock_exclusive()?;
        Ok(StateLock { _file: file })
    }
}

impl Drop for StateLock {
    fn drop(&mut self) {
        let _ = self._file.unlock();
    }
}
