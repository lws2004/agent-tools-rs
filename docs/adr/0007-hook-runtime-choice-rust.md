# 0007: runtime-choice hook 纯 Rust 化与成本纠偏

状态: Accepted
日期: 2026-12-25

## 背景

`~/.freehand/hooks/runtime-choice.py` 是 `pre_bash` hook，按「顺手内联 Python 脚本」语法形态拦命令改道 bun。
2026-12-25 本机实测与会话回放（134 次 bash 中 6 次真实拦截、零次成功改道）：

| 项 | 中位耗时 |
| --- | --- |
| `runtime-choice.py` 每次 pre_bash | 26.8ms |
| `python3 -c pass` | 20.5ms |
| `bun -e ''` | 6.3ms |
| `uv run python -c pass` | 18.4ms |

即便最理想改道（python3 → bun），省 14.2ms 却先付 26.8ms，净亏 ~12.6ms/次，未计重想与重跑一轮的成本。
6 条真实拦截中，5 条依赖 Python 特定解释器环境或标准库脚本，仅 1 条（顺手 `python3 -c` 读 JSON）适合 `jq`；
且原版提示中的「由宿主进程设置 `FH_ALLOW_PYTHON_INLINE=1`」在单条命令里无法生效（hook 读自身进程环境），
形成无自助出口的死路。

## 决策

按 0004/0006 的迁移纪律，把 `runtime-choice.py` 等价迁为 Rust，纳入 `atools` 单一入口：

- 新增 `crates/hook-runtime-choice`，入口 `atools hook runtime-choice`（stdin JSON `{"command": ...}`，rc 0/2）；
- `~/.freehand/config.json` 的 `pre_bash` 切换到 `atools hook runtime-choice`，原版归档 `tests/baseline/runtime-choice.py`；
- 修原版缺陷：识别命令前缀 `FH_ALLOW_PYTHON_INLINE=1`，使单条命令可自助豁免；提示语改为「设置 FH_ALLOW_PYTHON_INLINE=1」，不再误导「由宿主进程设置」；
- 判定逻辑保持保守等价：仅拦顶层 `python/python3` 的 `-c`/stdin heredoc 内联脚本，命中 `PY_ONLY`（生态/二进制特征）或 `uv` 调用即放行；
- 纪律 SSOT `~/.agents/discipline/global-discipline.md` 同步补「依赖特定解释器环境或沿用既有 Python 脚本仍用 python3；单条命令确需放行时前置 `FH_ALLOW_PYTHON_INLINE=1`」，经 `sync_discipline.py` 渲染到全部 agent。

## 后果

- 单次 hook 26.8ms → 3.2ms（约 8.4x），成本账由净亏转正；
- `scripts/diff-runtime-choice.py` 12 条用例（11 条等价对拍 + 1 条新增行为）全过；`./scripts/check.sh` 全量门禁通过；
- 单条命令自助豁免落地，拦截文案与可执行动作一致；
- 纪律与实现同步生效，不再出现「规则说可豁免但 hook 不认」的失效引导。

## 修订（2026-12-25 晚）：移除环境变量豁免开关

会话回放（全库 287 会话 / 16,280 条 bash）显示 runtime-choice 真实拦截 11 次，集中在 3 个会话，
其中 `/tmp` 自测与探针占多数；且其改道方向 `bun -e` 当时在 ctx-route 侧完全不被检测
（`ts_guard::analyze` 直接解析带 shell 引号的 body，整段被当作字符串字面量；
`ast_clears_wrapped` 又用 Python AST 给 JS 翻案）。等于把模型从「被保护的 Python 内联」
推向「无保护的 Bun 内联」。同期 `FH_ALLOW_PYTHON_INLINE=1` 前缀豁免被用于本体改造与自测，
门禁等于自带钥匙。

决策与后果：

- `crates/hook-ctx-route` 修 `ts_guard`：非 Python 语言先剥 shell 外层引号再建树；
  `ast_clears_wrapped` 仅对 Python 生效（`scripts/diff-ctx-route.py` 新增 4 条 JS 新行为用例）；
- `crates/hook-runtime-choice` 移除 `FH_ALLOW_PYTHON_INLINE` 豁免：命令行前缀与宿主进程 env 都不再放行，
  提示语不再提该变量；`scripts/diff-runtime-choice.py` 的 NEW_BEHAVIOR 改为断言 `rc=2`；
- 纪律 SSOT 的「单条豁免前置 FH_ALLOW_PYTHON_INLINE=1」改为「确需 Python 仍走 `uv run python`」，经
  `sync_discipline.py` 同步到全部 agent 落点。
