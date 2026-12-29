# ADR 0036: Freehand 专用入口收敛到 `atools fh <...>`

状态: Accepted（2026-12-29）

## 背景

`atools` 是跨 agent 共享的单一二进制入口，但命令分组此前按「命令形态」（`shim` / `hook` / `govern` / `skills` / `fhctx` / `runtime` / `lang` / `ovm`）组织，而非按归属组织。`crates/shared/` 与 `crates/freehand/` 的目录边界已明确（ADR 0027/0028/0029/0030），CLI 入口却把 freehand 专用命令与共享命令平铺在同一层：

- `hook` 全部依赖 `~/.freehand` 会话、配置或 MCP；
- `govern`、`skills link`、`fhctx` 实际都是 freehand 适配，`govern` 与 `skills` 尤其容易被误认为通用能力；
- `hook lang` 与共享 `lang` 同名但归属不同。

## 决策

顶层只保留共享入口：`atools shim|runtime|lang|ovm`；所有 freehand 专用入口收敛到 `atools fh <...>`：

- `atools fh hook pre-bash|post-bash|lang|skill-autolink|output-ledger|ctx-route|rtk-shell|ctx-govern`
- `atools fh govern <summary|compact|cycle|digest|verify>`（dry-run 诊断/应急，默认不写回）
- `atools fh skills link [args...]`
- `atools fh ctx <命令> [args...]`（保留 argv0 `fhctx` 硬链直分发，`atools fhctx` 子命令退役）

`~/.freehand/config.json` 的活跃 hook、`~/.bash_profile` 的 `rtk-shim` 加载点、`scripts/deploy.sh` 的活跃子命令预检、各 crate 帮助文本与 `scripts/diff-*.py` 行为回归同步切换。不保留旧入口别名，避免双轨归属继续模糊。

## 后果

- 入口归属与 `crates/shared/` / `crates/freehand/` 目录边界一致，`atools --help` 按「共享 / Freehand 专用」两段展示；
- `deploy.sh` 预检按 `atools` 后前三段匹配，覆盖 `atools fh hook <name>` 与 `atools fh govern <sub>`；
- 破坏性变更：已配置的旧命令须一次迁移到 `atools fh ...`；历史会话记录中的旧命令仅作历史档案，不回改；
- 顺带刷新了 `tests/golden/ctx-govern.json.gz`（工作区既有的 `prefix_break_index` / `items_before` 等观测字段漂移，与本决策无关）。
