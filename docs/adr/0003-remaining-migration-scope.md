# 0003: 剩余入口的迁移边界与收益评估

状态: Accepted (第 1、2 项已落地；第 3、4 项不迁移)

## 背景

`atools` 已承接 on_session_start / pre_bash / post_bash 全部 Freehand hook、
PATH 前置 `find`/`grep`/`egrep`/`fgrep` shim 与 `link-agent-skills`。
本机仍有三类入口由原 Python/shell 实现承担，需要以可量化收益决定是否纳入本工作区。

## 决策

按「频率 × 迁移成本/风险 × 具体收益」排序：

### 1. `bun-shim` / `native-shim` 管理工具（值得，低风险）

- 现状: `~/.agents/skills/bun-shim/scripts/{bun-shim,native-shim}.sh` 约 130 行 shell，
  管理 15 个已生成 shim（13 个 bun、2 个 native）；生成物是 `#!/bin/sh exec bun|native` 最优形态。
- 迁移成本/风险: 低。纯文件管理与 PATH 顺序校验；保持 `# bun-shim:` / `# native-shim:` 标记
  与生成格式兼容，不动已生成产物，零回滚风险。
- 收益:
  - 管理端单次耗时 ~60ms → ~4ms（约 15x；`list` 冷盘 1.33s 主要是目录遍历 + 多次 grep 子进程）；
  - 纳入统一 `atools` 与 `./scripts/check.sh` 门禁，获得可单元测试能力。
- 方式: 新增 `atools runtime-shim <bun|native> add|remove|list|check`，配与原脚本的差分对拍。
- 落地: `crates/runtime-shim` + `scripts/diff-runtime-shim.py`（29 条对拍全过），原版归档 `tests/baseline/`；
  `~/.agents/skills/bun-shim/scripts/*.sh` 转为薄包装。实测 `list` 7520ms → 6.0ms，`check` 15.0ms → 4.0ms。

### 2. `rtk-shim.sh`（谨慎值得，高频，收益潜力最大）

- 现状: `~/.bash_profile` 仅在 `FREEHAND_SESSION` 下 source；49 行 shell function 包裹
  `rg`/`ls`/`cat`/只读 `git`，调用 `rtk rewrite` 后 eval 改写结果，否则回落原生命令。
- 迁移成本/风险: 中。由 shell function 改为 PATH 可执行 shim 会影响全局命令；必须逐条对拍
  `rtk rewrite` 退出码契约（0/3 采纳改写，1/2 回落原生）、无参 `cat` 重定向、以及 `git` 写子命令回落。
- 收益:
  - `rtk rewrite` 实测 ~10ms/次，高频只读命令累计开销明显；
  - 统一纳入差分对拍与工程门禁。
- 方式: 先做零风险的 `atools hook rtk-shell` 生成同款 shell function（语义等价），
  验证通过后再评估 PATH 前置可执行 shim。
- 落地: `crates/hook-rtk-shell` + `scripts/diff-rtk-shell.py`（17 条对拍全过），
  `~/.bash_profile` 改为 `eval "$(atools hook rtk-shell)"`。过程中修复原脚本两处缺陷：
  ① `rewritten=$(...) || true; rc=$?` 使退出码恒为 0，rc=2 且带消息时会误 eval 被 deny 的改写；
  ② 改写结果与原命令仅差尾随空格时可能递归调用本 shim，改为按 `rtk` 前缀守卫。
  热路径仍为单次 `rtk rewrite` 调用，无新增子进程；PATH 前置可执行 shim 留待后续评估。

### 3. `post_turn`（不值得，明确边界）

- 现状: `~/.freehand/skills/context-compaction/scripts/post_turn.py --apply`（746 行）
  调用 `govern.py`（1602 行），含 HTTP `urllib`、确定性 transcript 压缩、digest、
  checkpoint 写入与 prompt cache 保持；单次 dry-run 实测 ~60ms，每轮仅一次。
- 迁移成本/风险: 高，算法与 prompt cache 语义等价重写风险显著。
- 收益: ~60ms → 预估 ~5ms（约 12x），但每轮仅一次，绝对收益 ~55ms。
- 结论: 保留 Python 原实现，不纳入本工作区。

## 后果

- 上述四项不阻塞当前 `atools` 生效入口；README 的「覆盖范围与已知边界」列明现状。
- 第 1、2 项已承接为 `atools` 子命令并切换活跃入口，原版仅作 `tests/baseline/` 对拍基线；
  第 3 项仅在治理算法本身重构时重新评估。

### 4. `freehand-parallel/patch.py`（不值得，一次性补丁）

- 现状: `~/.agents/scripts/freehand-parallel/patch.py` 维护 freehand-ai 0.1.6 的一次性并发与 ACP 工具 ID 补丁锚点，
  同一维护脚本承担 `--check` / `--ensure` / `--dry-run` / `--verify`，随 `on_session_start` 自动重打。
- 结论: 锚点随上游版本变化而失效，复制进 Rust 会造成双份维护与对拍漂移；`atools hook parallel-patch`
  收敛为薄委托入口，保持单一维护源与既有 hook 契约。
