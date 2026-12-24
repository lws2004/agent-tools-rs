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

## 覆盖范围与已知边界

已由本工作区承接并生效的入口：

- `~/.freehand/config.json` 的 on_session_start / pre_bash / post_bash 全部 hook
- PATH 前置 `~/.local/bin/shims` 下的 `find` / `grep` / `egrep` / `fgrep`
- `~/.local/bin/link-agent-skills.sh`（薄包装转发到 `atools link-agent-skills`）

未纳入本工作区、仍保留原实现的入口：

- `post_turn` hook：`~/.freehand/skills/context-compaction/scripts/post_turn.py --apply`，依赖 1602 行 `govern.py` 的确定性 transcript 压缩算法。
- `rtk-shim.sh`：`~/.bash_profile` 仅在 `FREEHAND_SESSION` 下 source，包裹 `rg` / `cat` / `ls` / 只读 `git` 改写到 rtk 压缩代理。
- `bun-shim` / `native-shim`：由 `~/.agents/skills/bun-shim/scripts/*.sh` 生成并管理的 15 个运行时 shim（13 个 bun、2 个 native），属独立技能的运维工具。

原版 Python/shell 脚本仍保留在 `~/.freehand/hooks` 与 `~/.agents/scripts`，作为 `scripts/diff-*.py` 的等价对拍基线，不再被活跃入口调用。

## 开发

```
./scripts/check.sh        # fmt / clippy / test / release build / 差分对拍
python3 scripts/diff-*.py # 与 Python 原版逐条对拍
```

## 架构决策

见 [docs/adr](docs/adr/README.md)；剩余入口的收益/风险与迁移优先级见 [ADR 0003](docs/adr/0003-remaining-migration-scope.md)。
