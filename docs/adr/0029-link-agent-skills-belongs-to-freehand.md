# 0029: link-agent-skills 归 freehand 适配，shared 判据严格执行

状态: Accepted
日期: 2026-12-28

Supersedes [0028](0028-fhctx-belongs-to-freehand.md) 的归属清单。

## 背景

0028 把 `link-agent-skills` 留在 `crates/shared/`，理由是有 `--client` 扩展点。复核源码：
`resolve_paths` 硬编码 `FREEHAND_HOME`/`~/.freehand/skills`，`--client` 仅接受 `freehand`、其他值直接报错退出，
默认排除表也是 freehand 专属（`lark-*`）。`--client` 只是占位校验，不是真正的多 agent 抽象，
与 README「shared 不含任何 agent 路径或协议」矛盾。

## 决策

- `link-agent-skills` 移到 `crates/freehand/link-agent-skills`。
- 严格执行 shared 判据：源码含某 agent 的路径/环境变量/协议即归该 agent 适配目录；多 agent 抽象以实际分支实现为准，不以参数名为准。
- 顺带修正两处非归属问题：`at-core::pathutil::valid_session_id` 注释去掉 Freehand 字样（实现是通用路径分量校验）；`ovm write` 的记忆路由脚本路径由硬编码用户绝对路径改为 `home()` 拼接。

## 后果

- 当前归属：`crates/shared/` = `at-core`、`lang-eval`、`shell-compat`、`find-to-bfs`、`grep-to-ugrep`、`runtime-shim`、`ovm`；`crates/freehand/` = `fhctx`、`link-agent-skills` 与 7 个 `hook-*`；`crates/atools/` 装配入口。
- `link-agent-skills` 与 `hook-skill-autolink` 同在 freehand 适配目录，符合调用关系（freehand on_session_start 触发）。
