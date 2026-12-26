# 0012: 入口命令规整——顶层只留分组，合并重复子命令名

## 背景

`atools` 顶层混用分组（`shim`/`hook`）与裸命令（`link-agent-skills`/`runtime-shim`），
同一能力存在两个名字：`shim find` 与 `shim find-to-bfs`、`shim grep` 与
`shim grep-to-ugrep`；`ctx-govern` 同时是顶层命令与 `hook` 子命令；`runtime-shim`
的 shim 与 PATH 兼容层 `shim` 重名但语义不同。

## 决策

顶层只保留分组，组内名字唯一：

- `atools shim <find|grep|egrep|fgrep> [--command|--args|--exec]`：删除
  `find-to-bfs` / `grep-to-ugrep` 显式名；无模式旗标默认 `--exec`（等价 argv0）。
  `-delete` 改写目标改为 `<atools> shim find --exec ...`。
- `atools govern ...`：原顶层 `ctx-govern`（`hook ctx-govern` 仍为 post_turn 单段底层入口）。
- `atools runtime ...`：原 `runtime-shim`。
- `atools skills link ...`：原 `link-agent-skills`。
- `hook` 组帮助把实际配置入口 `pre-bash` / `post-turn` 置前，单段入口标注底层/诊断。

## 影响与同步

- 破坏性 CLI 变更，版本升至 0.11.0。
- 同步更新 `scripts/diff-*.py`、README 与调用方：`~/.local/bin/link-agent-skills.sh`、
  `~/.agents/skills/bun-shim/scripts/{bun-shim,native-shim}.sh`、
  `~/.agents/scripts/{verify-find-bfs,verify-grep-ugrep}`、
  `~/workspace/deepseek-harness-plugins/dsh-rtk-proxy/{lib/rewrite.js,test/rewrite.test.js,SKILL.md}`。
- 旧名不保留别名（单一入口），历史引用仅留 ADR。
