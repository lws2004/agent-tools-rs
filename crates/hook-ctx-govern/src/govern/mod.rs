//! 上下文治理核心入口与模块编排。

pub mod compact;
pub mod digest;
pub mod stats;
pub mod store;
pub mod summary;
pub mod write;

pub use digest::{do_digest, do_verify};
pub use stats::{governable_args_stats, governable_output_stats, should_compact};
pub use store::*;
pub use summary::do_summary;
pub use write::do_compact;

use crate::args::{Cmd, GovArgs};

pub const BACKUP_KEEP: usize = 10;

/// 收集输出（stdout/stderr）以便 in-process 捕获。
#[derive(Default)]
pub struct Io {
    pub out: String,
    pub err: String,
}

impl Io {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn o(&mut self, line: &str) {
        self.out.push_str(line);
        self.out.push('\n');
    }
    pub fn e(&mut self, line: &str) {
        self.err.push_str(line);
        self.err.push('\n');
    }
}

/// 退出码 + stderr 消息的硬错误（等价 Python raise SystemExit(4)）。
pub struct ExitErr {
    pub code: i32,
    pub stderr: Vec<String>,
}

impl ExitErr {
    pub fn new(code: i32, msg: &str) -> Self {
        ExitErr {
            code,
            stderr: vec![msg.to_string()],
        }
    }
}

/// govern 主入口：返回退出码并输出到 io。
pub fn run_govern(args: &GovArgs, io: &mut Io) -> i32 {
    let path = resolve_path(args);
    match args.cmd {
        Cmd::Summary => {
            let body = match read_body(args) {
                Ok(b) => b,
                Err(e) => {
                    for m in e.stderr {
                        io.e(&m);
                    }
                    return e.code;
                }
            };
            do_summary(&path, args, &body, io)
        }
        Cmd::Compact => do_compact(&path, args, true, io),
        Cmd::Digest => do_digest(&path, args, io),
        Cmd::Verify => do_verify(
            &path,
            if args.section_title.is_empty() {
                None
            } else {
                Some(args.section_title.as_str())
            },
            io,
        ),
        Cmd::Cycle => {
            let body = match read_body(args) {
                Ok(b) => b,
                Err(e) => {
                    for m in e.stderr {
                        io.e(&m);
                    }
                    return e.code;
                }
            };
            let rc = do_summary(&path, args, &body, io);
            if rc != 0 {
                return rc;
            }
            let compact_rc = do_compact(&path, args, false, io);
            if compact_rc != 0 {
                return compact_rc;
            }
            if args.apply {
                return do_verify(&path, Some(args.section_title.as_str()), io);
            }
            io.o("cycle dry-run：未写回；verify 在 --apply 后执行");
            0
        }
    }
}
