# AGENTS.md

跨 agent 共享的 Rust shim / hook 工作区，单一入口 `atools`。人类贡献约定见 [CONTRIBUTING.md](CONTRIBUTING.md)，分层契约与历史决策见 [docs/adr](docs/adr/README.md)。

## 改动闭环

- 完成后跑 `./scripts/check.sh`（fmt / clippy -D warnings / test / build / release build / `scripts/diff-*.py` 行为回归），全绿再提交。
- `crates/` 有变更且自最近一次 `chore(release)` 未升版时，先单独提交 semver 升版（纯修复 patch、行为/能力变更 minor、破坏性 major）；`scripts/check-version.sh` 会拦。
- 提交用 conventional commits（`feat|fix|refactor|perf|docs|chore(scope): …`），版本提交单独为 `chore(release): X.Y.Z`；改完即本地提交并推送。
- 改活跃入口（shim / hook / fhctx / ovm）后运行 `scripts/deploy.sh` 原子部署（替换 `~/.local/bin/atools` 并硬链 `fhctx` / `ovm`，切换前预检全部活跃 hook 子命令）。

## 契约与回归

- 改 shim / hook 在对应 `scripts/diff-*.py` 补行为回归用例（rc / stdout / stderr / 生成物 / 权限位），golden 快照存 `tests/golden/`；原版已退役，行为以新实现为准，修正的原版缺陷单列用例。
- 子命令提供 `-h/--help`（用法、参数、退出码）并返回 0；新增能力挂既有分组，保持单一入口 `atools`。
- 生产代码零 `unsafe`、零 `libc` 直接依赖、零 `unwrap()`；仅 bfs / ugrep / ap 等成熟外部工具不可替代时才 `exec`，自研逻辑纯 Rust。
- 测试或检查失败不得跳过、删断言或降级绕过；配置或输入错误尽早显式报错，不静默跳过；只报告实际执行过的检查。

## 决策与依赖

- 架构 / 行为 / 依赖决策写 `docs/adr/NNNN-*.md` 并更新 `docs/adr/README.md`；已接受 ADR 不原地改结论，新增篇标 `Supersedes`。
- 新增或替换依赖前先联网调研（crates.io / 官方文档），取舍与实测依据记入 ADR；优先复用工作区既有依赖与 `at-core`。
- 过大单文件拆分先查 codebase-memory 图谱与影响面，`/tmp` 副本验证等价、全绿后再写回；小体量强耦合模块不机械拆。

## 文档与写作

- 文档描述当前契约（行为、失败、时机、归属），不写实现过程、测试走查或状态标注；历史留在 git 与 ADR。
- 每条规则只写一个家（本文件 / CONTRIBUTING / ADR / README），别处链接不重复；本文件只留每会话必读的常驻规则，细则下沉到所属文档。
- 每段一个物理行，文件尾恰一个换行，相对链接不写行号锚点；`scripts/check-docs.py`（已入 `check.sh`）校验链接、尾换行与 AGENTS.md 行数预算。
- 代码注释写局部契约（行为、失败、所有权、时序），不复述代码或叙述修改过程。

本文件是 agent 规范唯一实体；`CLAUDE.md` 只是指向本文件的入口页，规则改动只改本文件。
