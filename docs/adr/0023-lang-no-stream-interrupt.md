# 0023: 语言漂移不做流中拦截，维持下一请求前注入

状态: Accepted
日期: 2026-12-28

## 背景

讨论在模型流式思考过程中检测到英文漂移就中断当前响应，是否比当前「响应完成后检测、下一次请求前注入提醒」更高效。

## 调研（freehand 运行时，2026-12-28）

- freehand 只有 `on_session_start` / `pre_bash` / `post_bash` / `post_turn` 四个 hook 事件；`post_turn` 在整轮结束触发，
  `post_bash` 在每次 bash 后触发，无流中事件。
- 运行时内部有流中能力：`Agent._on_stream` 收到 `response.reasoning_summary_text.delta`，入口 `_check_cancel()` 在取消标志置位时抛
  `Cancelled`；`Agent.cancel()` 置标志并 abort 当前网络 socket，可立即中断响应。
- reasoning 在响应完成时写入 journal；`append_note` 桥在下一请求前注入待发提醒。

## 决策

不实现流中拦截，维持「下一请求前注入」：

- 流中拦截需要给 freehand 运行时打补丁，在 `_on_stream` 接入检测并触发 `cancel()` + 自动重发；打断会丢弃当前响应
  （已付的输入 prefill 与已生成输出全部作废），重发同一请求再付一次完整输入；单条 reasoning 中位约 800–960 字符，
  重发成本高于让剩余思考完成。
- 判定需要累计证据；流中早期 delta 碎片短，误打断正常响应风险高；已进入工具调用/正文阶段时打断还会丢失计划，
  并可能与用户 Esc 中断共用 `_cancel` 标志混淆，重发仍漂移时需额外重试上限。
- 下一请求前注入已被 ADR 0021 实测验证恢复有效（38/38）；瓶颈在漏检（见 ADR 0022）与触发点覆盖，不在提醒时机。

## 后果

- 不修改 freehand 运行时；现有 hook 与 append_note 注入链保持不变。
- 若未来 freehand 提供非阻塞的 post_tool 类事件，可在每步工具后检测并提前注入，无需中断响应或重发请求，届时另评。
