# 贡献约定

提交前运行 `./scripts/check.sh`，须全绿（fmt / clippy -D warnings / test / debug+release build / 差分对拍）。

新增或修改 shim / hook 时，在 `scripts/diff-*.py` 补行为回归用例（原版已退役，不再依赖 Python/shell 原版基线；golden 快照存 `tests/golden/`），关键契约保持一致。
分层契约与重构边界见 [docs/adr](docs/adr/README.md)，agent 工作约定见 [AGENTS.md](AGENTS.md)。

## 入口迁移与性能判据

- 单一入口 `atools`：活跃入口改为薄包装转发；原版实现已删除（见 ADR 0008），Rust 是唯一实体，后续优化都在新版进行。
- 行为回归覆盖 rc / stdout / stderr / 生成物与权限位；原版契约缺陷（如退出码被吞、缺少防递归守卫）已在新实现修正并单列用例。
- 短命进程热路径优先低开销：单次目录遍历、只读必要文件头、单次 PATH 解析，避免按条目起子进程或重复读盘。
- 新增、重写或优化实现、引入或替换依赖前，先联网调研 crates.io / 官方文档，优先复用成熟库（HTTP、JSON/转义、正则/多模式匹配、临时文件、时间格式、shell 转义、路径处理等）；确需自研或替换依赖时在 ADR/决策文档记明调研结论（候选、版本、维护状态、取舍）与实测依据（如 `ureq` / `serde_json` / `aho-corasick` / `regex` / `tempfile` / `chrono` / `shlex` / `at-core`）；复用既有依赖的薄封装与一次性验证脚本可不出调研记录。
- 命令行子命令提供 `-h/--help`（含用法、参数、退出码）并返回 0。

## 版本与部署

- 按 semver 管理版本（工作区统一版本）：纯修复升 patch、行为/能力变更升 minor、破坏性变更升 major；版本更新单独提交，不与功能/修复混提。每次提交或部署前先对照最近变更确认是否需要升版本。
- 活跃入口更新后执行 `scripts/deploy.sh`（会原子替换 `~/.local/bin/atools`、硬链 `fhctx` 并预检全部活跃 hook 子命令），再核对 `atools --version` 与已部署二进制哈希。
- `scripts/check-version.sh` 为自动 semver 门禁（已接入 `check.sh` 与 `deploy.sh`）：自最近一次 `chore(release)` 提交以来 `crates/` 有代码/新增 crate 变更时，工作区版本必须已单独升级，且 `Cargo.toml` 与 `Cargo.lock` 一致；否则直接拒绝检查或部署。
