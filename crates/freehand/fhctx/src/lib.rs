//! fhctx — context-mode 前端：把脚本胶水层收敛为纯 Rust，保留单一 MCP 通道契约。
//!
//! 用法见 `USAGE`；全部子命令经 `freehand mcp call <hub> <tool> <args>` 调用后端，
//! 输出超限时截断并把全文保存到 /tmp/fhctx-spill。

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::env;
use std::fs;
use std::io::BufReader;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

mod commands;
pub(crate) mod selftest;
mod stage;
#[cfg(test)]
mod tests;
mod transport;

pub use commands::run;
pub(crate) use stage::{caller_pwd, metadata_mtime, read_stdin_code};
pub(crate) use transport::ctx_info;

pub const USAGE: &str = "用法: fhctx <命令> [参数]

经本地 context-mode 桥（in-process 引擎 + Unix socket 常驻）调用工具，单次约 0.2s。

命令:
  exec CODE [INTENT]       用 ctx_execute 执行代码并提取答案（默认 shell）
                           自动在调用者 cwd 执行，不受 MCP 后端固定 cwd 影响
  exec -l LANG CODE [INTENT]  指定语言（shell/python/javascript/typescript/powershell）
  file PATH [INTENT]       用 ctx_execute 分析大文件（自由摘要）
  cache KEY CODE [INTENT]  ctx_index 缓存：命中直接答，未命中执行后存（按 cwd 隔离）
  uncached CODE [INTENT]   跳过缓存，直接执行（默认 shell；同样自动切到调用者 cwd）
  batch CMD... -- QUERY... 用 ctx_batch 并行收集命令，并按 QUERY 检索匹配片段
                           每条命令自动在调用者 cwd 执行
  index PATH|URL|@content  用 ctx_index 建索引
  search QUERY...          用 ctx_search 检索已有索引和会话记录
  auto PATH|- [--intent CMD] [--session ID] [--error]
                           自动上下文模式：把命令输出（文件或 stdin）交引擎索引+摘录替换
  tools [TOOL]             列出 context-mode 工具或查看单个工具 schema
  selftest                 自检内置输出封装逻辑
  help                     打印本帮助

选项:
  -h, --help               打印本帮助并退出 0

示例:
  fhctx exec \"git log --oneline -20\" \"列出最近提交主题\"
  fhctx exec -l python 'import json
d={\"x\":1}
print(json.dumps(d))' \"把多行代码当一个参数传\"
  # 多行 CODE 首选 stdin（像 ctx_execute 一样自然，无需引号）：
  printf 'import json\\nprint(json.dumps({\"x\":1}))\\n' | fhctx exec -l python \"意图\"
  fhctx exec -l python \"意图\" <<HERE
  ... 多行代码 ...
  HERE
  printf 'echo multi\\n' | fhctx uncached \"意图\"
  printf 'echo multi\\n' | fhctx cache KEY \"意图\"
  # exec/uncached/cache 都支持 stdin 传 CODE；位置参数传多行仍需单引号包成单个参数
  fhctx file ./large.log \"只提取错误堆栈、失败原因和结论\"
  fhctx batch \"npm test\" \"git status --short\" -- \"failed\" \"modified\"
  fhctx index ./docs
  fhctx search \"connection pool timeout\" \"retry policy\"
提示: batch 的 QUERY 是检索词，不是问题；No hits 表示未命中。要自由摘要请用 exec/file。

退出码:
  0  成功或帮助
  1  参数错误
  2  MCP 调用失败
  3  引擎未替换（输出未超阈值），调用方回退截断
";

pub(crate) const DEFAULT_INTENT: &str = "summarize relevant facts and answer the user question";

pub(crate) fn die(msg: &str) -> i32 {
    eprintln!("fhctx: {msg}");
    eprintln!("运行 fhctx --help 查看用法。");
    1
}

pub(crate) fn fallback_hint() {
    eprintln!("fhctx: context-mode 工具本次不可用（桥未启动或 server 未配置）。不要反复重试 ctx_*；改用有界原生命令（fd/ugrep/rg/head/tail）并保持输出小。");
}

pub(crate) fn call_fail(raw: &str) {
    eprintln!("{raw}");
    if raw.contains("outside the project") {
        eprintln!(
            "fhctx: 目标路径在 context-mode 工作区外；把文件先复制到当前工作区再调用 fhctx。"
        );
    }
    let lower = raw.to_lowercase();
    let hints = [
        "did not start",
        "persistent server",
        "no mcp server",
        "unknown tool",
        "connection refused",
        "not provided",
        "mcp server",
    ];
    if hints.iter().any(|h| lower.contains(h)) {
        fallback_hint();
    }
}
