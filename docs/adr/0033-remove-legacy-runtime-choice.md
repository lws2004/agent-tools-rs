# 0033: 删除遗留 runtime-choice 单入口

状态: Accepted
日期: 2026-12-28

## 背景

`fh-hook-runtime-choice` 是 ADR 0007 迁移的 pre_bash 拦截（顺手内联 Python 改道 bun）。当前
`~/.freehand/config.json` 的 `pre_bash` 只配置 `atools hook pre-bash`，该合并入口只调用 `fh-hook-ctx-route::verdict`；
`scripts/diff-runtime-choice.py` 注释亦写明「活跃 pre-bash 已移除该拦截」。该 crate 只剩独立子命令
`atools hook runtime-choice` 与回归，无活跃调用方（config、`~/.bash_profile`、`~/.agents/scripts` 均无引用）。

## 决策

- 删除 `crates/freehand/fh-hook-runtime-choice`、`atools hook runtime-choice` 子命令与 `scripts/diff-runtime-choice.py`。
- 同时移除 `diff-hooks.py` 帮助契约中的 runtime-choice 用例。

## 后果

- 不再维护无调用方的 hook 适配与回归；`atools hook` 子命令列表同步收缩。
- 该改道纪律不再由 pre_bash hook 强制（如需恢复，按新决策重新引入并接入 `atools hook pre-bash` 合并入口）。
