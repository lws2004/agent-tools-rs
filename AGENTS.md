# AGENTS.md

跨 agent 共享的 Rust shim / hook 工作区，单一入口 `atools`。工程门禁、提交与版本、依赖与决策规则见 [CONTRIBUTING.md](CONTRIBUTING.md)，分层契约与历史决策见 [docs/adr](docs/adr/README.md)。

## 每会话必做

- 改动前先读 CONTRIBUTING 与相关 ADR；完成后跑 `./scripts/check.sh` 全绿再提交（门禁项见 CONTRIBUTING）。
- 改 `crates/` 且自最近一次 `chore(release)` 未升版时，按 CONTRIBUTING 的版本规则补 `chore(release)` 提交；改活跃入口后运行 `scripts/deploy.sh`。
- 改 shim / hook 在对应 `scripts/regress-*.py` 补行为回归用例（详见 CONTRIBUTING「契约与回归」）。
- 架构 / 行为 / 依赖决策写 `docs/adr/NNNN-*.md` 并更新索引，已接受 ADR 不原地改结论。

## 工程护栏（已机器化）

- `unsafe_code = "forbid"`、`clippy::unwrap_used` / `expect_used` 由 `[workspace.lints]` 与 `clippy.toml` 强制；`cargo clippy -- -D warnings`、`cargo deny check` 与文档构建须全绿。
- 工具链由 `rust-toolchain.toml` 固定，MSRV 由 `Cargo.toml` 的 `rust-version` 声明。
- 过大单文件拆分先查 codebase-memory 图谱与影响面，`/tmp` 副本验证等价、全绿后再写回；小体量强耦合模块不机械拆。

## 文档与写作

- 文档描述当前契约（行为、失败、时机、归属），不写实现过程、测试走查或状态标注；历史留在 git、CHANGELOG 与 ADR。
- 每条规则只写一个家（本文件 / CONTRIBUTING / ADR / README），别处链接不重复；本文件只留每会话必读的常驻规则，细则下沉到所属文档。
- 文件尾恰一个换行，相对链接不写行号锚点；`scripts/check-docs.py`（已入 `check.sh`）校验链接、尾换行与 AGENTS.md 行数预算。
- 代码注释写局部契约（行为、失败、所有权、时序），不复述代码或叙述修改过程。

本文件是 agent 规范唯一实体；`CLAUDE.md` 只是指向本文件的入口页，规则改动只改本文件。
