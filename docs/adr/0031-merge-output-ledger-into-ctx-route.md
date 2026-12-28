# 0031: output-ledger 并入 ctx-route，按决策闭环聚焦 crate

状态: Accepted
日期: 2026-12-28

## 背景

`fh-hook-output-ledger`（post_bash 记录命令输出字节数与失败台账）与 `fh-hook-ctx-route`（pre_bash 路由判定）共享
`~/.freehand/state/ctx-route/` 状态文件与锁；台账数据只被 ctx-route 的 `ledger_verdict` / `shape_probe_allow` 读取，
ctx-govern 不读台账，依赖（at-core、fancy-regex、serde_json、sha1）也是 ctx-route 已有子集。

## 决策

- 把 `fh-hook-output-ledger` 并入 `fh-hook-ctx-route` 的 `observe` 模块：写入（post_bash 记录）与读取（pre_bash 判定）同属一个决策闭环。
- `atools hook post-bash` 合并入口与 `atools hook output-ledger` 子命令保留，内部改调 `fh_hook_ctx_route::observe::run`。
- 判据：只服务单一 hook 决策链路的记录/台账逻辑并入该决策 crate；被多个 crate 共用才独立成 crate。

## 后果

- freehand 适配 crate 减为 8 个：`fhctx`、`fh-link-agent-skills`、`fh-hook-lang`、`fh-hook-skill-autolink`、`fh-hook-ctx-route`、`fh-hook-rtk-shell`、`fh-hook-ctx-govern`、`fh-hook-runtime-choice`。
- 行为不变（diff-hooks 回归全过）；台账实现与读取同文件模块，状态格式与锁路径不变。
