# 0044: freehand 大输出自动 context-mode，退役 pre_bash 拦截

状态: Accepted
日期: 2026-12-31

## 背景

freehand 原先靠 `pre_bash` 的 ctx-route 拦截高噪声命令（exit 2 把改写建议当拒绝理由返回模型），
输出超限时再给截断提示（`fhctx file` / sed 分块）。两条路都要求模型再发一轮请求改走 context-mode，
每次都是一次摩擦往返。pi 的 context-mode 插件在 `tool_result` 钩子上自动处理：把大输出索引进
本地引擎，按命令意图替换为相关摘录 + `ctx_search` 句柄，模型一次就拿到结果。

## 决策

- freehand 输出治理补丁（`~/.freehand/patches/truncation-hint/`）在 `tool_bash` 输出超过自动阈值
  （默认 16384 字符，`FH_CTX_AUTO_MAX` 可调）且未用 `allow-big-output` 一次性放行时，调用
  `fhctx auto` 自动走 context-mode；引擎不可用/未替换时回退 `truncate_middle` 的截断提示。
  自动阈值与截断 `limit` 解耦：`tool_output_ceiling_chars` 在上下文充裕时把 `limit` 抬高到
  150000，但超自动阈值的输出仍走 context-mode（同 pi 的 16KB 触发口径）。
- `fhctx auto PATH|- [--intent CMD] [--session ID] [--error]`：读命令输出（文件剥 `$ cmd` 首行，
  `-` 读 stdin），经本地桥调内部工具 `ctx_auto_replace`；stdout 为替换文本（摘录 + 句柄行），
  引擎未替换 exit 3，MCP 失败 exit 2。
- 常驻桥（`~/.freehand/context-mode/bridge.mjs`）保存引擎注册的 `tool_result` 钩子，新增
  `ctx_auto_replace` 内部入口（不进 `tools/list`，模型不可见）；实例按 cwd+sessionId 隔离，
  请求串行处理。替换逻辑与 pi 的 context-mode 自动替换同源（索引、意图摘录、句柄）。
- `~/.freehand/config.json` 移除 `pre_bash`：ctx-route 拦截退役，命令照常执行。
  `atools fh hook ctx-route` 与 `route.json` 保留作手动诊断，`post_bash` 继续写失败命令台账。
- 一次性放行（`touch <session>/allow-big-output && rerun`）仍有效并跳过自动替换。

## 与 ctx-govern 的交互

- 不冲突：自动替换在 `tool_bash` 返回前完成（写 transcript 之前），post_turn govern 看到的已是几百字符的摘录
  （≈100+ tokens），低于 `keepSmallTokens`（228 tokens），不计入未治理体量、不折叠；govern 的 CCR 折叠阈值
  （有效窗口封顶 200K → base 20000 → threshold 14000 tokens）远高于摘录。
- 对齐 pi：freehand govern 新增 `--ccr-exempt-tools`（默认 `snap_retrieve,read,ctx_execute,ctx_search`，取内核
  `ccrExemptTools`），豁免工具的输出不计未治理、不折叠，`ctx_search` 全量回读的大结果不再被 post_turn govern
  折成 sidecar 句柄（避免「回读 → 被折 → 再回读」）。豁免判定是共性逻辑，统一在内核
  `ctx-govern-core::classify::is_exempt_tool`（受保护 ∪ CCR 豁免，含 MCP 前缀），freehand/pi/dsh 三宿主都调
  这一处（wasm `govern_is_exempt_tool` / 共享 JS `coreIsExemptTool`）。未替换的 bash 大输出（`allow-big-output`
  放行或 `FH_CTX_AUTO_MAX` 调大）仍按原逻辑被 govern 折叠。

## 后果

- 高噪声命令不再被拦截，也不需要额外一轮请求；大输出在工具结果里就以摘录 + 句柄出现。
- 替换依赖常驻桥与 context-mode 引擎；桥不可用时自动退回原有截断提示，不阻塞命令。
- 桥代码改动要重启常驻 daemon（闲置 300s 自动退出，或 socket 发 `{"op":"stop"}`）。
