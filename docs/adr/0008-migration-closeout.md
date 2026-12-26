# 0008: 迁移收尾——删除原版实现，对拍转为行为回归

状态: Accepted
日期: 2026-12-26

## 背景

0001–0007 已把 shim / hook / fhctx / ctx-govern 全部迁为纯 Rust 并切换活跃入口，
但原版 Python/shell 实现仍留在仓库 `tests/baseline/`、本机 `~/.freehand/hooks/*.py`、
`~/.freehand/context-mode/{route,ts_guard}.py` 与 `~/.agents/scripts/*`，仅作 `scripts/diff-*.py`
的差分歧线。迁移完成后这些文件不再被任何活跃入口调用，留着只会被误用（改错文件、读到过时行为）。
同时 9 个 `diff-*.py` 的判定全部依赖原版运行，一旦删除原版，门禁的集成回归覆盖就会归零。

## 决策

1. **删除原版**：仓库 `tests/baseline/`；本机 `~/.freehand/hooks/{ctx-route.py,output-ledger.py,runtime-choice.py,skill-autolink.py,state_lock.py,tests/}`、
   `~/.freehand/context-mode/{route.py,ts_guard.py}`、`~/.agents/scripts/{find-to-bfs,grep-to-ugrep,find-delete-run,shell_compat.py,link-agent-skills.sh}`。
   Rust 实现成为唯一实体，后续优化都在新版进行。
2. **对拍改为行为回归**：9 个 `scripts/diff-*.py` 重写为不依赖原版的自包含断言。
   - `diff-runtime-choice.py` / `diff-rtk-shell.py` / `diff-shim.py` / `diff-runtime-shim.py` / `diff-fhctx.py`：期望值（rc/stdout/stderr/MCP 参数/生成物）直接内联，由退役前逐条对拍锁定的契约固定，占位符归一化临时路径。
   - `diff-ctx-govern.py` / `diff-hooks.py`：golden 快照存 `tests/golden/{ctx-govern.json.gz,hooks-other.json}`（由原版在退役前采集，端口等易变值归一化）。
   - `diff-ctx-route.py`：内嵌 154 条原用例集（原在 `~/.freehand/hooks/tests/ctx-route.test.py`）；`diff-ctx-route-state.py` 重写为直接断言台账/试探/hook 模式契约。
   - 保留 `scripts/check.sh` 作为全量门禁（fmt / clippy / test / build / 行为回归并行）。
3. **修复删除原版暴露的活跃依赖**：
   - `find-to-bfs` 的 `-delete` 改写曾解析 `~/.agents/scripts/find-delete-run`；改为优先 `~/.local/bin/find-delete-run`、次选 `~/.local/bin/shims/find-delete-run`（`scripts/deploy.sh` 新增该 argv0 硬链），回退 PATH 同名程序。
   - `hook-ctx-route` 的 `cfg_path()` 主路径改指 `~/.freehand/context-mode/route.json`（唯一策略源），旧 `~/.freehand/hooks/ctx-route.json` 仅作兼容回退。
   - `wrapper verify` 不再要求 `route.py` 存在；`~/.agents/scripts/verify-{find-bfs,grep-ugrep}` 改调 `atools` 入口。
   - `README` / `CONTRIBUTING` / 各 crate 头注释的原版基线表述同步更新。

## 后果

- 全仓与本机只剩一份实现（纯 Rust），消除「改错文件」的误用面；`scripts/check.sh` 仍覆盖 185 条 shim、154 条 ctx-route、
  29 条 ctx-govern、29 条 runtime-shim、18 条 rtk-shell、37 条 fhctx、13 条 runtime-choice 与全部 hook 场景。
- `tests/golden/` 成为契约快照来源；未来行为变更需同步更新 golden，并保留 `CONTRIBUTING` 的「先调研再改」与 semver 门禁。
- 边界不变：`~/.agents/scripts/freehand-parallel/patch.py` 仍不纳入本工作区。
