//! at-core — agent-tools 的共享基础库：正则封装、Python shlex 等价、POSIX 路径、
//! 状态文件锁、时间戳与进程 exec 工具。各能力 crate 都依赖本库。

pub mod exec;
pub mod pathutil;
pub mod pyjson;
pub mod re;
pub mod shlex;
pub mod state;
pub mod timefmt;
pub mod tmpfile;
