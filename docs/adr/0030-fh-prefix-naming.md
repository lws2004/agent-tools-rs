# 0030: freehand 适配 crate 统一 fh- 前缀

状态: Accepted
日期: 2026-12-28

## 背景

freehand 适配 crate 归入 `crates/freehand/` 后，包名本身仍看不出归属（`hook-lang`、`link-agent-skills` 等）；
要求在名称上直接声明 freehand 绑定。

## 决策

- `crates/freehand/` 下 crate 包名统一 `fh-` 前缀：`fh-hook-lang`、`fh-hook-skill-autolink`、
  `fh-hook-output-ledger`、`fh-hook-ctx-route`、`fh-hook-rtk-shell`、`fh-hook-ctx-govern`、
  `fh-hook-runtime-choice`、`fh-link-agent-skills`；`fhctx` 已符合前缀，不变。
- 目录名与包名同步（`crates/freehand/<name>` 的包名为 `fh-<name>`，`fhctx` 除外）；Rust 引用为 `fh_<snake>`。
- `crates/shared/` 包名不带 agent 前缀；`crates/atools/` 为装配入口，保持原名。
- `atools` 子命令名（`atools hook lang` 等）与二进制名（`atools`、`fhctx`、`ovm`）不变。

## 后果

- 依赖列表一眼可辨 freehand 绑定；`shared/*` 的依赖里出现 `fh-*` 即违规。
- 新增 freehand 适配 crate 按 `fh-` 前缀命名并放入 `crates/freehand/`。
