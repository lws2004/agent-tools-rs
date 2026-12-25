# 0004: post_turn 上下文治理纯 Rust 化

状态: Accepted（Supersedes 0003 第 3 项）
日期: 2026-12-25

## 背景

0003 判定 `post_turn` 保留 Python 原实现，依据是「单次 dry-run ~60ms、每轮仅一次、绝对收益 ~55ms」。
2026-12-25 实测复核推翻了这个依据：

- 真实会话（464KB transcript）单次 hook 161.5ms（不是 60ms），其中 Python 解释器启动 + `import govern` ≈ 55ms、
  spawn `govern.py` 子进程 ≈ 50ms、实际门槛判定与解析 ≈ 40ms；
- 使用频率：Freehand 每轮一次 post_turn，本机近期每天 60–160 条 user 轮次；hook 在交互尾延迟同步路径上；
- 同时 `post_turn.py` 依赖的 `govern.py` 是纯文件/JSON/正则变换（零 subprocess），只有语义检查点走本机
  gateway 明文 HTTP；外部唯一手动入口也是 `govern.py`，与 hook 双份入口。

## 决策

把 `post_turn.py`（746 行）与 `govern.py`（1602 行）整体移植为 Rust，纳入 `atools` 单一入口：

- crate `hook-ctx-govern`，按职责分层：`args`（参数解析）、`text`/`excerpt`（条目文本与摘录）、
  `govern/{store,summary,stats,compact,write,digest}`（治理核心）、`post_turn/{event,checkpoint}`（hook 流程）、
  `http`（本机 gateway 明文 HTTP/1.1 最小客户端）；
- hook 入口：`atools hook ctx-govern [--apply ...]`（stdin 事件，替代 `post_turn.py --apply`）；
- 手动治理入口：`atools ctx-govern summary|compact|cycle|digest|verify`（替代 `govern.py`）；
- 命名沿用现有 `hook-ctx-route` / `atools hook ctx-route` 的 `ctx-*` 语义对：表达「上下文治理」而非触发时机
  `post_turn`；原文件名仅留在对拍基线与迁移说明中。

## 等价与风险控制

- `tests/baseline/post_turn.py`、`tests/baseline/govern.py` 作为对拍基线；
  `scripts/diff-ctx-govern.py` 覆盖 29 条用例（summary/compact/cycle/digest/verify + post_turn 各触发路径 +
  本地 mock gateway 的语义检查点成功/重试/失败回退），逐项比较 rc/stdout/stderr/transcript/state/sidecar/obs；
- 保持原版契约与既有缺陷修复：prompt cache 门槛、tier 分档、sidecar 摘录、cooldown、digest 语义、
  检查点语义去重逐条对齐；生产代码零 `unwrap()`；
- 语义检查点 HTTP 只连本机 gateway（`http://127.0.0.1`），不可达或非 2xx 回退确定性摘录，与 Python 行为一致。

## 后果

- 单次 hook 161.5ms → 28.6ms（约 5.6x），每天交互尾延迟累计省 10–20s；进程启动即返回的路径（非 replied/done）≈4ms；
- 上下文治理算法与入口单源：Python 原版仅存 `tests/baseline/` 对拍基线，skill 手动流程改指 `atools ctx-govern`；
- 放弃 0003「不迁移第 3 项」的结论，其余边界（第 4 项 patch.py）不变。
