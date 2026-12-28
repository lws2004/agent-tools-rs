# 0027: crates 按共享核心 / freehand 适配分组目录

状态: Accepted
日期: 2026-12-28

Supersedes [0025](0025-crate-ownership-layering.md)。

## 背景

0025 只在 README 登记归属表，crates 仍平铺在 `crates/` 下；边界靠文档，不够清晰。
要求边界清晰：共享核心与单 agent 适配在目录上直接可见。

## 决策

- `crates/shared/`：跨 agent 共享核心（`at-core`、`lang-eval`、`shell-compat`、`find-to-bfs`、`grep-to-ugrep`、`runtime-shim`、`link-agent-skills`、`fhctx`、`ovm`）。
- `crates/freehand/`：freehand 适配（`hook-lang`、`hook-skill-autolink`、`hook-output-ledger`、`hook-ctx-route`、`hook-rtk-shell`、`hook-ctx-govern`、`hook-runtime-choice`）。
- `crates/atools/`：装配入口，依赖共享核心与各 agent 适配，不归任一侧。
- 依赖方向：`freehand/*` 可依赖 `shared/*`；`shared/*` 不得依赖 `freehand/*`；`atools` 依赖两者。包名不变，仅目录与 workspace path 变更；新增 crate 按归属放入对应目录。

## 后果

- 目录即边界：共享核心与 freehand 适配一目了然，新增能力先按归属落目录。
- 第二个 agent 的适配进仓时新建 `crates/<agent>/`，共享核心保持不动。
- 历史 ADR 中的旧路径作为当时记录保留；当前契约见 README「目录与归属」。
