# 0004: post_turn 上下文治理纯 Rust 化

状态: Accepted（Supersedes 0003 第 3 项）
日期: 2026-12-25

## 背景

0003 判定 `post_turn` 保留 Python 原实现，依据是「单次 dry-run ~60ms、每轮仅一次、绝对收益 ~55ms」。
2026-12-25 实测复核推翻了这个依据：

- 真实会话（464KB transcript）单次 hook 159.9ms（不是 60ms），其中 Python 解释器启动 + `import govern` ≈ 55ms、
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

## 依赖选型与调研（2026-12-25）

动手前经 crates.io / docs.rs 调研后选用的成熟库（而非手写）：

- `ureq` 3.6（`default-features = false`，纯 HTTP）：阻塞客户端、无 async 栈；比较 reqwest（tokio 重依赖）后
  选择轻量方案；`http_status_as_error(false)` 对齐 Python urllib 的 4xx/5xx 处理；
- `serde_json` 官方 `Formatter` 扩展点（Python 默认 `", "` / `": "` 分隔符）：
  `dumps` 与 `char_len` 共用只覆盖分隔符的 `FastPyFormatter`，字符串转义走 serde_json 默认整段写入。
  实测 `serde-json-fmt` 0.2 的 `write_string_fragment` 逐字符写入，长字符串下比默认整段写入慢约 2.4x
  （1.5MB/729 条 transcript：`dumps` 5.0–6.0ms → 2.1–2.5ms），故移除 `serde-json-fmt` 依赖；
  `char_len` 进一步利用合法 UTF-8 的非续字节计数（729 条 3.3–4.1ms → 1.3–1.6ms），
  单测约束 `char_len == dumps.chars().count()`；
- `aho-corasick` 1.1（`ascii_case_insensitive`）：多关键词预筛（日志/代码/通过失败词表），非 ASCII 大小写折叠
  风险字符（İ/ı/ſ/K）保守回退 regex 全量判定；
- `regex` 1.13：日志行/文档标题/代码行等判定；
- `tempfile` 3：transcript 原子写回（同目录临时文件 + persist 替换），替代手写临时文件命名与 rename。

薄 Python 语义适配（`py_splitlines` 按 `\n`/`\r\n`/`\r` 切分、`plain_text`、`clip`）未找到对等 crate，
保留小函数并由对拍脚本约束行为。

## 第二轮热路径优化（2026-12-25）

- `content_kind` / `shape_sketch` 用 `aho-corasick` 做关键词预筛，判定仍由 `regex` 完成；PASS/FAIL 合并为一次
  正则扫描；字符截取用零拷贝切片，避免逐条复制；
- `stats` 阶段把每个输出的文档形态判定（`looks_like_document`）写入缓存，`classify` 阶段复用，消除同一输出
  重复检测；`governable_stats_both` 单次遍历同时产出排除后与全量两套体量；
- `compact_data` 取走 items 避免深拷贝、`output_payload` 改 `Cow` 借用、增量累计 `content_chars_after`
  （仅重算被改写项）、去除无用类型 String 分配；
- `journal_tokens` 逆序扫描仅解析含 model_call 的行；会话 config 单次读取复用；
- 实测 13.5ms → 11.8ms（464KB 会话），启动基线对照：最小 Rust 二进制 3.0ms、`/usr/bin/true` 1.9ms、
  `atools --version` 4.0ms，剩余耗时已集中在进程启动、transcript 解析与必要的摘录生成。

## 后果

- 单次 hook 159.9ms → 11.8ms（约 13.6x；3MB 会话 10.6ms，非 replied/done 3.9ms ≈ Rust 进程启动基线），每天交互尾延迟累计省 10–20s；进程启动即返回的路径（非 replied/done）≈4ms；
- 上下文治理算法与入口单源：Python 原版仅存 `tests/baseline/` 对拍基线，skill 手动流程改指 `atools ctx-govern`；
- 放弃 0003「不迁移第 3 项」的结论，其余边界（第 4 项 patch.py）不变。
