# agent-tools-rs

跨 agent 共享的 Rust shim 与 hook 统一工作区，单一二进制入口 `atools`。

## 用法

```
atools shim find-to-bfs|grep-to-ugrep|find-delete-run|find|grep|egrep|fgrep [args...]
atools link-agent-skills [args...]
atools hook lang|skill-autolink|output-ledger|ctx-route|ctx-govern|rtk-shell [args...]
atools ctx-govern summary|compact|cycle|digest|verify [args...]
atools runtime-shim <bun|native> add|remove|list|check [args...]
atools -h | --version
```

以 `find` / `grep` / `egrep` / `fgrep` / `find-delete-run` 命名调用（argv0）等价于对应 shim 子命令。

## 能力等价与性能

与 Python/shell 原版逐条差分对拍（185 条 shim 用例、154 条 ctx-route 用例、29 条 ctx-govern 用例、29 条 runtime-shim 用例、17 条 rtk-shell 用例、36 条 fhctx 用例、12 条 runtime-choice 用例、全部 hook 场景），关键契约一致，原版缺陷与新增护栏单列验证（如 `--check` 只读、二进制文件直读拦截、JS 内联脚本无界输出拦截）；
release 版中位耗时（macOS arm64，本机实测）：

| 命令 | 原版 | Rust | 加速 |
| --- | --- | --- | --- |
| find shim | 45.6ms | 5.6ms | 8.1x |
| grep shim | 44.5ms | 5.4ms | 8.2x |
| hook lang (--check) | 70.7ms | 16.4ms | 4.3x |
| hook skill-autolink | 43.5ms | 5.3ms | 8.2x |
| hook ctx-route | 62.4ms | 12.8ms | 4.9x |
| hook ctx-govern（464KB 会话 dry-run） | 159.9ms | 11.8ms | 13.6x |
| runtime-shim bun list | 7520ms | 6.0ms | 1250x |
| runtime-shim bun check | 15.0ms | 4.0ms | 3.8x |
| hook rtk-shell（生成） | — | 3.9ms | 会话启动一次 |
| fhctx exec（含 MCP 往返） | 237ms | 79.9ms | 3.0x |

（`runtime-shim list` 原版对 `~/.local/bin` 内每个文件起多次 grep 子进程；Rust 版单次目录遍历 + 只读文件头 3 行，无子进程。）

实际 hook 入口（stdin 模式）耗时约 3.8ms，接近进程启动下限；除 bfs/ugrep/ap 等成熟外部工具外无子进程调用。
release 二进制 4.3M（LTO thin + strip + panic=abort）；全仓零 unsafe、零 libc 直接依赖、生产代码零 `unwrap()`。

## 覆盖范围与已知边界

已由本工作区承接并生效的入口：

- `~/.local/bin/fhctx`（与 `atools` 硬链、argv0 直分发，替代原 404 行 bash 脚本；见 ADR 0006）
- `~/.freehand/config.json` 的 `pre_bash` hook：`atools hook runtime-choice`（替代 `runtime-choice.py`；见 ADR 0007）

- `~/.freehand/config.json` 的 on_session_start / pre_bash / post_bash / post_turn 全部 hook
- PATH 前置 `~/.local/bin/shims` 下的 `find` / `grep` / `egrep` / `fgrep`
- `~/.local/bin/atools` 与 `~/.local/bin/link-agent-skills.sh`（薄包装转发到 `atools link-agent-skills`）
- `~/.agents/skills/bun-shim/scripts/{bun-shim,native-shim}.sh`（薄包装转发到 `atools runtime-shim bun|native`）
- `~/.bash_profile` 的 `rtk-shim` 加载点（`FREEHAND_SESSION` 下 `eval "$(atools hook rtk-shell)"`）
- `~/.freehand/config.json` 的 `post_turn` hook：`atools hook ctx-govern --apply`（等价 post_turn.py + govern.py）
- 手动上下文治理：`atools ctx-govern summary|compact|cycle|digest|verify`（等价 govern.py）

未纳入本工作区、仍保留原实现的入口：

- 一次性本地并发补丁：`~/.agents/scripts/freehand-parallel/patch.py` 维护 freehand-ai 的并发与 ACP 工具 ID 锚点，由 `on_session_start` 直接调用，不纳入本工作区。

原版 Python/shell 脚本仍保留在 `~/.freehand/hooks`、`~/.agents/scripts` 与 `tests/baseline/`（含 `post_turn.py` / `govern.py`），作为 `scripts/diff-*.py` 的等价对拍基线，不再被活跃入口调用。

## 开发

```
./scripts/check.sh        # fmt / clippy / test / release build / 差分对拍
python3 scripts/diff-*.py # 与 Python 原版逐条对拍
```

## 架构决策

见 [docs/adr](docs/adr/README.md)；剩余入口的收益/风险与迁移优先级见 [ADR 0003](docs/adr/0003-remaining-migration-scope.md)，fhctx 迁移见 [ADR 0006](docs/adr/0006-fhctx-rust.md)。
