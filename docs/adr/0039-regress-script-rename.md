# 0039: 行为回归脚本更名 regress-*，不再沿用 diff 命名

状态: Accepted
日期: 2026-12-30

## 背景

ADR 0008 已删除原版实现，把对拍改为自包含行为回归；除 `regress-ovm` 仍实时对比
`tests/baseline/ovm/`（ADR 0014）外，其余 8 个脚本直接断言固定期望值或
`tests/golden/` 快照，不依赖旧实现。脚本名 `scripts/diff-*.py` 仍带「差分对拍」
语义，与现行职责不符，也容易让人误以为可随旧实现一起退役。

## 决策

- `scripts/diff-*.py` 更名为 `scripts/regress-*.py`（9 个：`ctx-govern`、`ctx-route`、
  `ctx-route-state`、`fhctx`、`hooks`、`ovm`、`rtk-shell`、`runtime-shim`、`shim`）。
- `scripts/check.sh` 的扫描循环与失败提示、`AGENTS.md`、`CONTRIBUTING.md`、`README.md`
  同步改用新名；历史 ADR 与 CHANGELOG 旧条目保留当时名称，不回改。
- 脚本职责不变：仍是门禁里唯一的端到端契约层（rc / stdout / stderr / 生成物与权限位 /
  传给 MCP 的参数），`cargo test` 覆盖模块级逻辑。

## 后果

- 名字与职责一致；门禁覆盖与用例数不变。
- 旧脚本名不再存在，历史 ADR 与 CHANGELOG 中出现的旧名属历史记录。
