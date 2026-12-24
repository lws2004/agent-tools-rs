# agent-tools-rs

跨 agent 共享的 Rust shim 与 hook 统一工作区，单一二进制入口 `atools`。

## 用法

```
atools shim find-to-bfs|grep-to-ugrep|find-delete-run|find|grep|egrep|fgrep [args...]
atools link-agent-skills [args...]
atools hook lang|skill-autolink|output-ledger|ctx-route|parallel-patch [args...]
atools -h | --version
```

以 `find` / `grep` / `egrep` / `fgrep` / `find-delete-run` 命名调用（argv0）等价于对应 shim 子命令。

## 能力等价与性能

与 Python 原版逐条差分对拍（185 条 shim 用例、154 条 ctx-route 用例、全部 hook 场景）均一致；
release 版中位耗时（macOS arm64，本机实测）：

| 命令 | Python | Rust | 加速 |
| --- | --- | --- | --- |
| find shim | 45.6ms | 5.6ms | 8.1x |
| grep shim | 44.5ms | 5.4ms | 8.2x |
| hook lang (--check) | 70.7ms | 16.4ms | 4.3x |
| hook parallel-patch | 50.0ms | 5.0ms | 9.9x |
| hook skill-autolink | 43.5ms | 5.3ms | 8.2x |
| hook ctx-route | 62.4ms | 12.8ms | 4.9x |

实际 hook 入口（stdin 模式）耗时约 3.8ms，接近进程启动下限；除 bfs/ugrep/ap 等成熟外部工具外无子进程调用。
/release 二进制 4.4M（LTO thin + strip + panic=abort）；全仓零 unsafe、零 libc 直接依赖、生产代码零 `unwrap()`。

## 已知边界

`post_turn` hook 仍由 `~/.freehand/skills/context-compaction/scripts/post_turn.py` 执行：它调用 1602 行的 `govern.py` 做确定性 transcript 压缩，保持了与现有上下文治理算法逐字等价；本工作区负责其余全部 shim 与 on_session_start / pre_bash / post_bash hook。

## 开发

```
./scripts/check.sh        # fmt / clippy / test / release build / 差分对拍
python3 scripts/diff-*.py # 与 Python 原版逐条对拍
```

## 架构决策

见 [docs/adr](docs/adr/README.md)。
