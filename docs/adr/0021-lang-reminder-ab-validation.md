# 0021: 语言漂移提醒文案 A/B 验证（指向元规则无增益）

## 背景

讨论「语言漂移提醒改成指向元规则（`AGENTS.md` 的『语言(最高优先,含内部推理)』条款）是否更有效」。
需实测比较现状自包含文案与指向元规则文案对下一步思考语言恢复的效果。

## 验证方法

- 脚本：`scripts/lang-reminder-ab.py`（`-h` 有完整用法与退出码）。
- 样本：从 `20261228-002732-c06b29` 会话 trace 还原 19 个「提醒首次注入」请求。trace 的
  `blobs.jsonl` 存 item，`requests.jsonl` 的 `keep`/`add` 按前缀增量重建请求 items；`frame`
  提供 `instructions`/`model`/`tools`/`reasoning`（`frame.input` 是 `<items>` 占位）。
- 上下文截为 `item0`（含 AGENTS.md 语言元规则原文）+ 提醒前最近 15 条 + 提醒；同一样本只替换
  reminder 文本，`<system-reminder>` 包装一致。
- 条件：A 现状自包含；B1 指向+动作；B2 纯指向；B3 指向+元规则原文要点。每条件 2 轮（n=38），
  调用本地 gateway `/v1/responses`（`auto/deepseek-v4.1-flash`，`reasoning` high/auto，无流式）。
- 判定：响应 reasoning summary 即 journal 的 `kind=reasoning` 文本，用生产同一套
  `atools lang evaluate/stats` 计算漂移与 CJK 占比。

## 结果（每条件 n=38）

| 条件 | 思考漂移 | CJK 占比中位 | 空 reasoning |
| --- | --- | --- | --- |
| A 现状自包含 | 0/38 | 0.865 | 1 |
| B1 指向+动作 | 2/38 | 0.905 | 5 |
| B2 纯指向 | 15/38 | 0.410 | 4 |
| B3 指向+原文要点 | 1/38 | 0.889 | 2 |

排除空 reasoning 后：A 0/37、B1 2/33、B2 15/34、B3 1/36。

## 决策

保持现状自包含文案，不改指向元规则：

- 纯指向显著更差（约四成仍漂），样本中可见模型「引用元规则但继续英文」的元思考；
- 指向+动作 / 指向+原文与现状无显著差异，无增益；
- 与 ADR 0005「system 端静态提示压不住、贴尾部直接动作指令有效」一致。

## 局限

测的是「提醒注入后下一步思考是否恢复中文」；上下文截短至约 17k tokens；样本为单会话单模型；
未覆盖提醒后多步的持续恢复。复跑：`python3 scripts/lang-reminder-ab.py --session 20261228-002732-c06b29`。
