# 0042: 退役技能软链投影（fh-link-agent-skills / atools fh skills link）

状态: Accepted
日期: 2026-12-30

## 背景

`fh-link-agent-skills`（含 `autolink` 模块）把 `~/.agents/skills` 投影成各 agent 用户级技能目录的软链；ADR 0032 曾将 `on_session_start` 的 `skill-autolink` 并入该 crate。
freehand 最新版已可自动扫描 `~/.agents`，不再需要把技能软链投影到各 agent 用户级技能目录；本机 `~/.freehand/config.json` 的 `on_session_start` 也已不再调用 `skill-autolink`，`~/.freehand/skills` 软链数为 0。

## 决策

- 删除 `crates/freehand/fh-link-agent-skills`，并从 `atools` 入口移除 `fh skills link`、`fh hook skill-autolink` 与对应帮助文本。
- 删除 `scripts/regress-hooks.py` 中 `test_link_skills` / `test_skill_autolink` 及帮助契约中的对应条目，清理 `tests/golden/hooks-other.json` 中的 `link` / `autolink` 快照。
- 新增本篇，Supersedes ADR 0029、0032 中关于技能软链投影仍有效的结论；ADR 0012、0030、0036 作为历史决策不原地改结论。

## 影响

- 活跃 hook 链路与回归均不依赖该 crate；`scripts/check.sh` 全绿。
- `~/.agents/skills` 仍是技能唯一实体；freehand 最新版直接自动扫描 `~/.agents`。
