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
| find shim | 45.1ms | 5.5ms | 8.2x |
| grep shim | 43.1ms | 5.1ms | 8.5x |
| hook lang (--check) | 71.1ms | 36.7ms | 1.9x |
| hook parallel-patch | 49.3ms | 4.9ms | 10.0x |
| hook skill-autolink | 42.5ms | 5.3ms | 8.0x |
| hook ctx-route | 61.1ms | 12.9ms | 4.7x |

实际 hook 入口（stdin 模式）耗时约 4.5ms；除 bfs/ugrep/ap 等成熟外部工具外无子进程调用。

## 开发

```
./scripts/check.sh        # fmt / clippy / test / release build / 差分对拍
python3 scripts/diff-*.py # 与 Python 原版逐条对拍
```

## 架构决策

见 [docs/adr](docs/adr/README.md)。
