# 0019: 代码规模与复杂度门禁

状态: 已接受

## 背景

Rust 社区没有文件行数的正式硬阈值（Rust API Guidelines 不设行数限制），函数级阈值来自 Clippy 可配置 lint：`too_many_lines` 默认 100 行、`cognitive_complexity` 默认 25、`excessive_nesting` 默认阈值 0 需在 `clippy.toml` 配置、`too_many_arguments` 默认 7。此前 `clippy.toml` 只有测试放行 unwrap/expect 两项，规模类 lint 全未启用，超大函数与深嵌套没有门禁。

## 决策

- `clippy.toml` 阈值：`too-many-lines-threshold = 100`、`cognitive-complexity-threshold = 25`、`excessive-nesting-threshold = 5`、`too-many-arguments-threshold = 7`。
- `[workspace.lints.clippy]` 启用 `too_many_lines`、`cognitive_complexity`、`excessive_nesting` = `warn`，在门禁的 `-D warnings` 下等同拒绝。
- 存量债务：29 个函数曾以函数级 `#[allow(...)]` 豁免（注释「存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除」），0.29.2 已全部按语义拆分清零（`grep -rn '存量规模豁免' crates` 为空）。规则保持：新代码不得新增豁免；确需豁免须写明理由并更新本 ADR。
- 已拆分的热点：`fhctx/src/commands.rs` 的 `run`（271 行 → 按子命令拆成 8 个子函数）；`at-core/src/shlex.rs` 的 `split`（118 行 → `Lexer` 状态机）；`link-agent-skills/src/lib.rs` 的 `run_with`（204 行 → `parse_args` / `resolve_paths` / `link_one` / `prune_links` / `print_summary`）。
- 0.29.2 清完其余 26 个：`hook-ctx-govern`（`args`/`compact`/`plan`/`rewrite`/`digest`/`stats`/`write`/`post_turn`/`checkpoint/build`/`tests`）、`ovm`（`recall`/`fts`/`replace`/`write`）、`hook-ctx-route`（`lib::reason_for`/`scripts`/`py_verdict`）、`hook-output-ledger`（`ap_sieve_id`）、`atools::main`、`fhctx::stage_external_file`，均拆为语义子函数或状态结构体（如 `Rewriter`）。

## 边界

- 不按行数机械拆分：拆分为语义单位，小体量强耦合入口保持单文件。
- 阈值调整需新 ADR 取代本篇。
