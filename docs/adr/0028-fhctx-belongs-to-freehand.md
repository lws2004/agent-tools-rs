# 0028: fhctx 归 freehand 适配，共享核心不硬编码 freehand 路径

状态: Accepted
日期: 2026-12-28

Supersedes [0027](0027-crates-agent-grouping.md) 的归属清单。

## 背景

0027 把 `fhctx` 放在 `crates/shared/`；核实其实现强绑定 freehand：经 `freehand mcp call` 调用后端、
读写 `~/.freehand/mcp` socket、`~/.freehand/config.json`、`~/.freehand/sessions` 与 `workspaces`、
签名/传输语义对齐 `freehand/mcp.py`。另发现 `at-core::state::StateLock::acquire()` 硬编码
`~/.freehand/state/ctx-route/.state.lock`，共享基础库带上了单 agent 路径。

## 决策

- `fhctx` 移到 `crates/freehand/fhctx`（归属判据：直接读写某 agent 的路径/协议且无多 agent 抽象 → 该 agent 适配目录）。
- `at-core` 删除硬编码 freehand 路径的 `StateLock::acquire()`，只保留通用 `acquire_at(&Path)`；freehand 的两个 hook 各自拼 `~/.freehand/state/ctx-route/.state.lock`。
- `link-agent-skills` 留在 `crates/shared/`：它是从 `~/.agents/skills` 出发的多 agent 投影器，带 `--client` 扩展点（当前仅实现 freehand client）。

## 后果

- 当前归属：`crates/shared/` = `at-core`、`lang-eval`、`shell-compat`、`find-to-bfs`、`grep-to-ugrep`、`runtime-shim`、`link-agent-skills`、`ovm`；`crates/freehand/` = `fhctx` 与 7 个 `hook-*`；`crates/atools/` 为装配入口。
- `shared/*` 不再含 freehand 路径或协议；新增共享能力若需 agent 状态路径，由适配层传参。
