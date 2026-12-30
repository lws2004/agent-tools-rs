# agent-tools-rs

跨 agent 共享的 Rust shim 与 hook 统一工作区，单一二进制入口 `atools`。

## 用法

```
# 共享（跨 agent）
atools shim <find|grep> [--command CMD | --args ... | --exec ...] [args...]
atools runtime <bun|native> add|remove|list|check [args...]
atools lang <evaluate|step|stats> < input.json
atools ovm <recall|fts|remember|write|replace|check|read|cli> [args...]

# Freehand 专用（~/.freehand 会话/配置/MCP）
atools fh hook pre-bash|post-bash|lang|skill-autolink|output-ledger|ctx-route|ctx-govern|rtk-shell [args...]
atools fh govern <summary|compact|cycle|digest|verify> [args...]
atools fh skills link [args...]
atools fh ctx <命令> [args...]
atools -h | --help | --version
```

`atools shim <name>` 无模式旗标时默认 `--exec`（等价 argv0 `find` / `grep` / `egrep` / `fgrep` 分发；`egrep`/`fgrep` 分别按 `-E`/`-F` 改写为 ugrep）；`--command` / `--args` 供 dsh 委托层改写整条命令。`-delete` 由 `atools shim find --exec` 进程内归一化退出码，无独立包装程序。

## 能力等价与性能

原版 Python/shell 实现已随迁移退役；`scripts/regress-*.py` 已转为不依赖原版的行为回归（185 条 shim、157 条 ctx-route、29 条 ctx-govern、29 条 runtime-shim、18 条 rtk-shell、37 条 fhctx、13 条 runtime-choice、全部 hook 场景），断言锁定契约与新增护栏（如 `--check` 只读、二进制文件直读拦截、JS 内联脚本无界输出拦截）；
release 版中位耗时（macOS arm64，本机实测）：

| 命令 | 迁移前（原版，历史记录） | Rust | 加速 |
| --- | --- | --- | --- |
| find shim | 45.6ms | 5.6ms | 8.1x |
| grep shim | 44.5ms | 5.4ms | 8.2x |
| hook lang (--check) | 70.7ms | 16.4ms | 4.3x |
| hook skill-autolink | 43.5ms | 5.3ms | 8.2x |
| hook ctx-route | 62.4ms | 12.8ms | 4.9x |
| govern（464KB 会话 dry-run） | 159.9ms | 11.8ms | 13.6x |
| runtime bun list | 7520ms | 6.0ms | 1250x |
| runtime bun check | 15.0ms | 4.0ms | 3.8x |
| hook rtk-shell（生成） | — | 3.9ms | 会话启动一次 |
| fhctx exec（含 MCP 往返） | 237ms | 79.9ms | 3.0x |

（上表「迁移前」列是迁移当时原版的实测值，仅作历史记录；原版代码已删除。`runtime list` 原版对 `~/.local/bin` 内每个文件起多次 grep 子进程；Rust 版单次目录遍历 + 只读文件头 3 行，无子进程。）

实际 hook 入口（stdin 模式）耗时约 3.8ms，接近进程启动下限；除 bfs/ugrep/ap 等成熟外部工具外无子进程调用。
release 二进制 4.3M（LTO thin + strip + panic=abort）；全仓零 `unsafe`（`forbid`）、零 libc 直接依赖、生产代码零 `unwrap()` / `expect()`。

## 目录与归属

本机资产按 agent 分目录：freehand 专属在 `~/.freehand/`（config / hooks / patches / AGENTS.md / sessions），pi 专属在 `~/.pi/`，dsh 专属在 `~/.dsh/`，跨 agent 共享在 `~/.agents/`。

工作区 `crates/` 按归属分组，目录即边界（见 [ADR 0027](docs/adr/0027-crates-agent-grouping.md)、[ADR 0028](docs/adr/0028-fhctx-belongs-to-freehand.md)、[ADR 0029](docs/adr/0029-link-agent-skills-belongs-to-freehand.md)、[ADR 0030](docs/adr/0030-fh-prefix-naming.md)）：

- `crates/shared/`（跨 agent 共享核心，不含任何 agent 路径或协议）：`at-core`、`lang-eval`、`shell-compat`、`find-to-bfs`、`grep-to-ugrep`、`runtime-shim`、`ovm`、`ctx-govern-core`（上下文治理判定内核，wasm 供 dsh 插件与 pi 扩展内嵌，见 [ADR 0038](docs/adr/0038-ctx-govern-shared-core.md)、[ADR 0040](docs/adr/0040-pi-ctx-govern-adapter.md)）；宿主无关适配层在 `js/ctx-govern-host/`（单一源码，脚本同步到各宿主 `lib/shared/`，见 [ADR 0041](docs/adr/0041-ctx-govern-host-shared-js.md)）
- `crates/freehand/`（freehand 适配，读 `~/.freehand` 会话、配置与 MCP 协议，包名统一 `fh-` 前缀）：`fhctx`、`fh-link-agent-skills`（含 on_session_start 自动投影）、`fh-hook-lang`、`fh-hook-ctx-route`（含 post_bash 观测台账）、`fh-hook-rtk-shell`、`fh-hook-ctx-govern`
- `crates/atools/`：装配入口，依赖两侧，不归任一侧

依赖方向：`freehand/*` 可依赖 `shared/*`，`shared/*` 不得依赖 `freehand/*`。

## 覆盖范围与已知边界

已由本工作区承接并生效的入口：

- `~/.local/bin/fhctx`（与 `atools` 硬链、argv0 直分发，替代原 404 行 bash 脚本；见 ADR 0006）
- `~/.freehand/config.json` 的 hook：`on_session_start`（skill-autolink + 本地补丁 apply）、`pre_bash`（ctx-route）、`post_bash`（ctx-route 观测台账）、`post_turn --apply`（ctx-govern），均一次进程完成；语言漂移由本地 `lang-pre-request` 补丁在每次请求前检测并临时注入
- PATH 前置 `~/.local/bin/shims` 下的 `find` / `grep`
- `~/.local/bin/atools` 与 `~/.local/bin/link-agent-skills.sh`（薄包装转发到 `atools fh skills link`）
- `~/.local/bin/ovm`（与 `atools` 硬链，argv0 `ovm` 分发；见 ADR 0014；`check` 仍委托 `ov-check.sh`）
- `~/.agents/skills/bun-shim/scripts/{bun-shim,native-shim}.sh`（薄包装转发到 `atools runtime bun|native`）
- `~/.bash_profile` 的 `rtk-shim` 加载点（`FREEHAND_SESSION` 下 `eval "$(atools fh hook rtk-shell)"`）
- 上下文治理：常规仅由 `post_turn --apply`（`atools fh hook ctx-govern --apply`）自动写回，模型不要手工编辑 `transcript.json`；`atools fh govern summary|compact|cycle|digest|verify` 仅作 dry-run 诊断/应急（默认不写回，`--apply` 需谨慎）

未纳入本工作区、仍保留原实现的入口：

- freehand 本地补丁：`~/.freehand/patches/`（`apply.py` 统一调度，含 parallel-bash / truncation-hint / lang-pre-request），由 `on_session_start` 自动重打，不纳入本工作区。
- `~/.agents/skills/typed-decide/scripts/memory_route.py` 等判定脚本：低频、依赖 `gateway_client.py` / `state_frame.py` / `calibration.json` 单一真源，仅由 `ovm write` 调用，不单独迁移。

迁移收尾：原版 Python/shell 实现已删除（本机 `~/.freehand/hooks/*.py`、`~/.freehand/context-mode/{route,ts_guard}.py`、`~/.agents/scripts/{find-to-bfs,grep-to-ugrep,find-delete-run,shell_compat.py,link-agent-skills.sh}` 与仓库 `tests/baseline/` 中除 ovm 外的全部脚本），避免误用；Rust 实现是唯一实体，后续优化都在新版进行（见 ADR 0008）。`scripts/regress-*.py` 已改为行为回归：8 个脚本不依赖原版、直接断言固定期望值或 `tests/golden/` 快照；`regress-ovm.py` 仍实时对比 `tests/baseline/ovm/` 归档脚本（fts/recall 输出随本机 viking 数据变化，见 ADR 0014）。

## 开发

```
./scripts/check.sh        # 版本 / 文档 / fmt / clippy / test / doc / build / release / cargo-deny / 行为回归
python3 scripts/regress-*.py # 不依赖原版的行为回归（可由 --rust-bin 指定二进制）
```

工具链固定在 `rust-toolchain.toml`（MSRV 见 `Cargo.toml` 的 `rust-version`），依赖审计配置见 `deny.toml`（需 `cargo-deny`）。贡献流程见 [CONTRIBUTING.md](CONTRIBUTING.md)，变更记录见 [CHANGELOG.md](CHANGELOG.md)，安全披露见 [SECURITY.md](SECURITY.md)。

## 架构决策

见 [docs/adr](docs/adr/README.md)；剩余入口的收益/风险与迁移优先级见 [ADR 0003](docs/adr/0003-remaining-migration-scope.md)，fhctx 迁移见 [ADR 0006](docs/adr/0006-fhctx-rust.md)。
