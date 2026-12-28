# 0032: skill-autolink 并入 link-agent-skills

状态: Accepted
日期: 2026-12-28

## 背景

`fh-hook-skill-autolink`（126 行）只做一件事：on_session_start 时按签名快速路径调用
`fh-link-agent-skills::run_with(--client freehand)` 自动投影 `~/.agents/skills`。它与 `fh-link-agent-skills`
是同一功能（技能投影）的手动入口与自动入口，按 ADR 0031 判据（只服务单一决策链路并入该 crate）应合并。

## 决策

- `fh-hook-skill-autolink` 并入 `fh-link-agent-skills` 的 `autolink` 模块；`atools hook skill-autolink`
  子命令不变，内部调 `fh_link_agent_skills::autolink::run`。
- `fh-link-agent-skills` 增加 `sha2` 依赖（签名快速路径）。

## 后果

- freehand 适配 crate 减为 6 个：`fhctx`、`fh-link-agent-skills`（含自动投影）、`fh-hook-lang`、
  `fh-hook-ctx-route`、`fh-hook-rtk-shell`、`fh-hook-ctx-govern`。
- 技能投影的手动入口（`atools skills link`）与自动入口（on_session_start）同 crate，行为不变。
