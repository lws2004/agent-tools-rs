# 0017: lang-eval 不引入通用语言识别库

状态: Accepted
日期: 2026-12-27

## 背景

评估 `crates/lang-eval` 是否应改用 whatlang / whichlang / lingua 等成熟语言检测库。

`lang-eval` 的判定目标不是「文本属于哪种语言」，而是中文漂移的业务判定：
先剥离代码块/行内代码与技术标识符（路径、snake_case、camelCase、缩写），
再按 CJK/拉丁字母占比（≥60 字母且 CJK < 30%）与中文叙述句占比（≥25% 不算漂移）判断，
并在已提醒状态下用 20 字母敏感阈值；之上还有连续漂移升级与 3 步恢复状态机。
现有依赖已是成熟库：`regex`、`unicode-script`（`Script::Han` 判定），手写部分只是阈值与状态机。

## 调研候选（crates.io，2026-12-27）

| crate | 版本/更新 | 能力 | 结论 |
|---|---|---|---|
| whatlang | 0.18.0 / 2025-10 | 70 语言，返回单一语言/脚本/置信度 | 不适用 |
| whichlang | 0.1.1 / 2025-01 | 16 语言，返回单一 `Lang`，无置信度 | 不适用 |
| lingua | 1.8.0 / 2026-03 | 多语言置信度、短文本强 | 不采用（模型大，且短文本/混排阈值粒度用不上） |
| langram | 0.12.0 / 2026-05 | Lingua 重写，更快更准 | 不采用（同上，生态小） |

## 实测（release，样本取自现有单测）

| 样本 | 期望 drifted | lang-eval | whatlang | whichlang |
|---|---|---|---|---|
| DRIFT（整段英文） | true | true | Eng | Eng |
| SHORT_DRIFT（短英文+标识符，边界） | false | false | Ita | Eng |
| OK（中文） | false | false | Cmn | Cmn |
| ZH_TECH（中文+技术标识符） | false | false | **Eng（误判）** | Cmn |
| MIXED_ZH_EN（中文叙述夹英文引用） | false | false | **Eng（误判）** | Cmn |

吞吐：lang-eval 0.5–25 µs/op；whichlang 0.2–7 µs/op；whatlang 0.2–147 µs/op。
单次 post_turn hook 的绝对开销在微秒级，不构成瓶颈。

## 决策

不引入通用语言检测库，保留现有 `regex` + `unicode-script` 与业务判定逻辑。
通用库返回单一语言标签，无法表达「先去代码/标识符、再按占比和句子份额卡阈值、已提醒后降阈值」
这一契约；whatlang 在中文夹技术词/英文引用的样本上直接误判，whichlang 能做粗二分类但无比例与置信度。
若直接替换，会改变既有 5 组单测语义并失去漂移升级状态机的输入依据。

## 后果

- `crates/lang-eval` 依赖与实现不变，全部单测保持通过；
- 未来若需更准的代码块剥离（如围栏 `~~~`、缩进代码块），可单独评估 markdown 解析库，
  但这属于「去代码」而非「语言检测」，与本次选型无关；
- 复评时先按上表样本对比，避免重复调研。
