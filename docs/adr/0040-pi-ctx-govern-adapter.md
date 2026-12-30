# 0040: pi 接入共享上下文治理内核，第三宿主薄适配

状态: Accepted
日期: 2026-12-30

## 背景

pi（`@earendil-works/pi-coding-agent`）自带 compaction（阈值 `contextTokens > contextWindow - reserveTokens`，默认 16384 保留；触发即 LLM 摘要整段历史）与 `context-mode` 工具输出索引，但没有无 LLM 的本地折叠层与共享触发纪律。freehand（`fh-hook-ctx-govern`）与 dsh（`dsh-compact-governor`）已共用 [ADR 0038](0038-ctx-govern-shared-core.md) 的 `ctx-govern-core` 内核；pi 侧此前未接入。

## 决策

- pi 作为第三个宿主接入同一内核：扩展包 `pi-ctx-govern`（独立仓库 `~/workspace/pi-extensions`，与 `pi-language-zh` 统一管理），内嵌 `ctx-govern-core` wasm（与 dsh 同一路径，`scripts/build-ctx-govern-wasm.sh` 一次构建同步 dsh 与 pi 两个目标，`--check` 校验两者）。
- 两个钩子：
  - `context`：每轮请求前对大工具输出做 CCR 无损折叠（`ccrThresholds` 门槛、`classify` 判定次序、`foldBody`/`foldNotice` 摘录形态全部来自内核），原文落盘 `~/.pi/cache/ctx-govern-ccr/`，摘录留 `snap_retrieve("<handle>")`，回取由同名工具提供。
  - `session_before_compact`：用三条件 + 重武装门控 pi 原生阈值压缩（不满足则取消；手动 `/compact` 与溢出恢复始终放行）。
- 保护口径与其它宿主一致：最近 5 条工具结果不计未治理且不折叠、受保护/豁免工具不折、小输出不折、已回取 handle 不折回引用。
- 状态与观测落 `~/.pi/state/ctx-govern/`（会话状态 + `observations.jsonl`），配置覆盖走同目录 `config.json`。

## pi 与其它宿主的语义差异

pi 的 `context` 钩子只改本次请求的消息副本，不改会话投影；折叠无法像 freehand 那样就地写回 transcript，也无法像 dsh 那样替换 surface 节点。因此 pi 侧折叠是**按内容确定性重放**：同一原文每轮生成同一摘录，落盘指纹命中时复用首次 handle，前缀稳定；重武装只用于 `session_before_compact` 的压缩门控，不用于锁定折叠。

## 取舍

- 通道选 wasm 内嵌而非 `atools` 子进程（`pi-language-zh` 的既有通道）：治理在每次 LLM 调用前执行且需多次往返（阈值、分类、摘录、判定），子进程开销与往返次数不划算；wasm 与 dsh 共用同一份产物。
- CCR 摘录、阈值换算、候选分类、折叠通知不在 pi 侧重写：内核是唯一实体，pi 只做消息结构适配与落盘/回取。
