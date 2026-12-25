# 0005: hook lang 从语言两层注入改为思考漂移兜底

状态: Accepted
日期: 2026-12-25

## 背景

- 语言静态锚点统一由各 agent 的 `AGENTS.md` 承担：`sync_discipline.py` 的 `SYSTEM_ANCHORED` 去掉 `freehand`，
  freehand 的 `AGENTS.md` 渲染完整语言条款（与 pi/dsh 一致），不再单独往 system（prompt.md）注入。
- 旧两层注入（prompt.md 的 `language-anchor` + prompt.md/AGENTS.md 的 `lang-near`）每轮都写，但对长轮漂移无效，
  且近因是持久消息（进 prompt 与 AGENTS 指令）——既没效果又浪费。
- 实测（2026-12-25）：
  - pi 侧 `deepseek-v4.1-flash-1214` 漂移高发（DSH 同款模型长会话 408 段 reasoning 中 347 段判漂移，85%）；
    其它模型（hy4.1 等）中文占比中位 0.62–0.93，很少漂。
  - 只有贴在当前输入末尾的 user 消息（用户打断提示）能拉回，且能维持一段时间；system 端静态提示压不住。
  - freehand 没有请求前 hook（只有 on_session_start / pre_bash / post_bash / post_turn），但 runtime
    `load_transcript_if_edited` 会在下一次模型调用前采纳被编辑的 `transcript.json`，等价于注入通道。

## 决策

`atools hook lang` 从 on_session_start 两层注入改为 **post_turn 思考漂移兜底**：

- 读 `<session>/log/journal.jsonl` 尾部（1MB），取最后一个有 `kind="reasoning"` 的 turn 的全部 reasoning 文本；
- 判据与 pi-language-zh / dsh-language-zh 同阈值：去掉代码块与行内代码后 `CJK+拉丁字母 >= 60` 且 `CJK 占比 < 10%`；
- 漂移且未处于「已提醒」状态时，在 `<session>/transcript.json` 末尾追加一条 user 中文提醒
  （`<system-reminder>` 包裹 SSOT near-hint 正文；克隆现有 user 消息的文本块形状以适配 provider 格式），
  freehand 下一次调用前由 `load_transcript_if_edited` 采纳，等价于用户打断提示；
- 状态记在 `<session>/.state/lang_drift.json` 的 `reminded_turn`：同一次漂移不重复注入；恢复中文思考后复位，
  下次再漂会重新提醒；无漂移零注入；
- `--clean` 清理存量会话 `prompt.md` 的 `language-anchor` / `lang-near` 块与 `AGENTS.md` 的 `lang-near` 块；
  `--check` 只读检查残留（退出码 1 表示还有残留）；
- 退役 `~/.freehand/hooks/lang.py`：不再维护 Python 原版，Rust 版是唯一实体（用户 2026-12-25 口径）；
  `~/.freehand/config.json` 的 `on_session_start` 移除 `atools hook lang`，`post_turn` 挂上它；
- 对拍：`scripts/diff-hooks.py` 的 lang 用例改为 Rust 行为断言（`--clean` 清理快照、`--check` 幂等、
  post_turn 漂移注入/去重/恢复后重提醒、非 post_turn 事件与非法 stdin 容错、`--help` 返回 0）。

## 依赖选型与调研（2026-12-25，crates.io）

| 候选 | 版本 / 维护 | 取舍 |
| --- | --- | --- |
| `regex` | 1.13.2，16.1 亿下载，2026-11-19 更新 | **采用**：一次替换剥离围栏代码块与行内代码；比已有 fancy-regex 快且无回溯 |
| `unicode-script` | 0.5.9，8468 万下载，2026-11-02 更新 | **采用**：`Script::Han` 判 CJK，覆盖扩展区，替代手写 `0x4e00..=0x9fff` 范围 |
| `whatlang` | 0.18.0，654 万下载，2025-10 更新 | 不采用：整段语言检测，中英混合易误判，不直接给占比 |
| `serde_json` | 沿用 workspace | JSON 读写沿用 |

## 后果

- freehand 的静态语言约束由 `AGENTS.md` 承担，与 pi/dsh 一致；system 里不再重复注入语言条；
- 漂移时才注入一条提醒（贴尾部），无漂移零成本；不再每轮堆持久近因；
- `atools hook lang` 成为唯一实体，Python 原版删除；`README` 性能表中的旧对照仅作历史记录。
