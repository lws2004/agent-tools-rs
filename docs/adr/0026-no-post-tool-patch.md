# 0026: Freehand 只有 bash 工具，不引入 post_tool 补丁

状态: Accepted
日期: 2026-12-28

Supersedes [0024](0024-lang-post-tool-patch.md)。

## 背景

0024 基于「freehand 还有 read/edit/grep 等非 bash 工具」的假设，给 freehand 打了 `lang-post-tool` 本地补丁。
核实 freehand 0.1.6 源码：`runtime/agent.py` 的 `tool_specs` 只定义 `bash` 一个工具（`_exec_tool` 对其他工具名返回 `unknown tool`），
ACP 只透传工具事件、不新增工具；模型没有非 bash 工具可调。`any(name != "bash")` 的 `post_tool` 触发条件永不成立，补丁无触发面。

## 决策

- 撤销 `~/.freehand/patches/lang-post-tool/`、`~/.freehand/config.json` 的 `hooks.post_tool` 条目与 freehand 源码中的补丁段。
- 步内检测边界维持现状：`post_bash`（每次 bash 执行后）与 `post_turn`（整轮结束），已覆盖 freehand 唯一工具。
- 保留 0024 中 `hook lang` 的通用事件过滤：不白名单枚举事件名，仅排除 `on_session_start`；任何携带合法 `session` 的步内事件都触发幂等增量检测（为未来新增工具或其它宿主留出零改动接入）。

## 后果

- 不再为不存在的工具维护本地补丁；freehand 源码恢复上游形态（仅保留 lang-append-note / lang-silent / parallel-bash / truncation-hint）。
- `atools hook lang` 仍可用任意步内事件名提前触发；若 freehand 未来新增工具，宿主触发事件即可，无需改 hook-lang。
