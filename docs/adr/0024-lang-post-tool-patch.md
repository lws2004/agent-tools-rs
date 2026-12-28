# 0024: 语言漂移经本地补丁新增 post_tool 事件提前检测

状态: Accepted
日期: 2026-12-28

## 背景

ADR 0023 决定不做流中拦截，并留下路径：若有非阻塞的 post_tool 类事件，可在每步工具后检测并提前注入。
freehand 0.1.6 现有 hook 事件只有 `on_session_start` / `pre_bash` / `post_bash` / `post_turn`：
`post_bash` 只覆盖 bash 工具，`post_turn` 在整轮结束才触发；read/edit/grep 等非 bash 工具步内的英文思考要等整轮结束才检测。

## 决策

经本地补丁 `~/.freehand/patches/lang-post-tool/` 新增非阻塞 `post_tool` 事件，`atools hook lang` 接受该事件：

- 补丁在 `runtime/agent.py` 工具批次结果全部入 transcript 后、下一次模型调用前触发 `post_tool_hook`（批次含非 bash 工具时；纯 bash 批次仍由 `post_bash` 覆盖，重复触发按 journal 游标幂等）。
- 补丁在 `hooks.py` 的 `attach()` 挂 `post_tool_hook`，经 `run_event("post_tool", …, blocking=False)` 调配置的 hook；`~/.freehand/config.json` 的 `hooks.post_tool` 指向 `atools hook lang`。
- `hook lang` 不按白名单枚举事件名：仅排除 `on_session_start`，其余携带合法 `session` 的事件（`post_turn` / `post_bash` / `post_tool` / 宿主自定义步内事件）都走同一幂等增量判定与提醒通道（journal 游标去重；写 `.state/lang_reminder.pending`，由 `lang-append-note` 桥在下一请求前作为 developer note 注入）。通用判定与文案仍在共享核心 `lang-eval`，`hook-lang` 只做 freehand 适配。
- 补丁随 `apply.py --ensure`（on_session_start）自动重打；CLI 与 Freehand.app 两份源码同步，App 版需重启生效。

## 后果

- 非 bash 工具步的思考漂移在下一步请求前即可提醒，无需中断响应或重发请求；每批工具多一次约 10ms 的 `atools` 子进程检测。
- 仍不覆盖"响应生成过程中"的漂移（无流中事件，ADR 0023 维持）。
- 补丁锚点随 freehand 版本升级失配时 `apply.py --ensure` 报错，需按新版源码复核锚点。
