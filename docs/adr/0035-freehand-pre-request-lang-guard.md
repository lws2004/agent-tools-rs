# 0035: freehand 语言漂移改请求前检测（临时注入不落盘）

状态: Accepted
日期: 2026-12-28

Supersedes [0005](0005-hook-lang-drift-guard.md) 的触发点与注入通道部分（共享判定核心与阈值不变），替代 0024/0026 的 hook 触发边界。

## 背景

- freehand 现成 hook 只有 `on_session_start` / `pre_bash` / `post_bash` / `post_turn`，没有请求前事件；检测只能落在 bash 后或整轮结束，非 bash 步的漂移要等整轮结束。
- 旧注入通道是 hook 写 `.state/lang_reminder.pending`，由 `lang-append-note` 桥补丁在下一请求前 `append_note`（提醒进 `self.items` 并随 `save_transcript` 落盘），桥不可用时回退改 `transcript.json` 并靠 `lang-silent` 隐藏编辑提示。
- pi 的 `context` 钩子每次 LLM 请求前检测，提醒只进本次请求、不落盘。

## 决策

- 本地补丁 `~/.freehand/patches/lang-pre-request/` 在 `runtime/agent.py` 的 `_send_once` 包住 `provider.send`：请求前增量读 `journal.jsonl` 新增 `kind=reasoning` 行，调 `atools lang step`（共享状态机，状态存 agent 实例内存），`inject` 时临时把 `provider.note` 追加到 `self.items`，`finally` 删除；不写 `transcript.json`、不写 pending、不落盘状态。`journal` 仍记一条 `lang_reminder` 观测日志（不进模型上下文）。
- 退役 `lang-append-note` 与 `lang-silent` 补丁：撤销源码补丁段并删除目录，`apply.py` 只注册 `lang-pre-request`。
- `atools hook post-bash` / `post-turn` 合并入口移除 lang 段（`post_bash` 保留 ctx-route 观测台账，`post_turn` 保留 ctx-govern）；`atools hook lang` 保留为共享判定与诊断入口。
- 判定、阈值、文案仍由共享核心 `lang-eval` 提供，与 pi / dsh 同源。

## 后果

- freehand 覆盖每次 LLM 请求前（含无工具调用的连续思考步），提醒不落盘、不触发 transcript 外部编辑提示，与 pi 形态一致。
- 补丁需随 freehand 升级维护锚点（`apply.py --ensure` 自动重打，失配报错）；每次请求多一次约 10ms 的 `atools` 子进程检测。
- 状态在进程内存，重启重置（与 pi 一致）；存量 `.state/lang_drift.json` 不再被读取。

## 后续：提醒降频（2026-12-29，ADR 0037）

实测 `lang-pre-request` 在长技术任务中提醒偏密（本会话 40 条 reasoning 触发 15 次，约每 2.7 步一次），且提醒后 3 步内仍有 36%–52% 英文 reasoning。共享核心 `lang-eval` 将连续漂移提醒间隔 `DRIFT_ESCALATE_EVERY` 从 1 调整为 2（先试 3，后按实测折中回调）：首次漂移仍立即最强文案，冷却期内继续判 `drifted=true` 并保留短英文累计，但不重复注入；3 步中文恢复后复位。近因/持久提醒按 ADR 0005 与 0021 的结论不恢复（持久近因无效、纯指向显著更差）。
