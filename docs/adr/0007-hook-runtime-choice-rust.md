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
