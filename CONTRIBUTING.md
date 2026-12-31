# 贡献约定

分层契约与重构边界见 [docs/adr](docs/adr/README.md)；agent 每会话规则见 [AGENTS.md](AGENTS.md)；变更记录见 [CHANGELOG.md](CHANGELOG.md)；安全披露见 [SECURITY.md](SECURITY.md)。

## 门禁

提交前运行 `./scripts/check.sh`，须全绿：版本门禁 / 文档检查 / `cargo fmt --all -- --check` / `cargo clippy --locked --workspace --all-targets -- -D warnings` / `cargo test --locked --workspace` / `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked` / debug+release build / `cargo deny check` / `scripts/regress-*.py` 行为回归。

- 工具链由 `rust-toolchain.toml` 固定（rustup 自动安装）；MSRV 为 `Cargo.toml` 的 `rust-version`，CI 独立 job 验证。
- 依赖审计需要 `cargo-deny`（`brew install cargo-deny` 或 `cargo install cargo-deny --locked`），配置见 `deny.toml`。
- 测试或检查失败不得跳过、删断言或降级绕过；配置或输入错误尽早显式报错，不静默跳过；只报告实际执行过的检查。
- CI（`.github/workflows/ci.yml`）在 macOS 上调用同一 `scripts/check.sh`；项目只适配本机 macOS，其它平台暂不适配。

## 提交与版本

- 提交用 conventional commits（`feat|fix|refactor|perf|docs|chore(scope): …`）；版本提交单独为 `chore(release): X.Y.Z`，不与功能/修复混提。
- 按 semver 管理工作区统一版本：纯修复升 patch、行为/能力变更升 minor、破坏性变更升 major；版本由 `release-plz` 依据 conventional commits 计算，详见 `release-plz.toml`（0.x 阶段 `feat` 也升 minor；`docs/chore/style/test/ci` 与纯注释改动不触发升版）。
- 准备发版时运行 `scripts/release.sh`（`release-plz update`）生成新工作区版本与 `Cargo.lock`，确认后单独提交 `chore(release): X.Y.Z`；主分支推送由 `.github/workflows/release.yml` 校验版本 tag 与 `Cargo.toml` 一致；推送 `atools-vX.Y.Z` tag 时由同一工作流为 macOS arm64/x64 与 Linux x64/arm64 编译并发布 `atools` 二进制与 sha256 校验文件；不发布到 crates.io，也不由 CI 自动建 tag。
- `scripts/check-version.sh` 为自动版本门禁（已接入 `check.sh` 与 `deploy.sh`）：校验 `Cargo.toml` 与 `Cargo.lock(atools)` 一致，且自最近一次 `chore(release)` 以来若有 `feat|fix|perf|refactor|build` 常规提交则当前版本必须已升级；纯注释、文档、测试与杂务改动不要求升版；纯注释改动建议用 `docs(scope):` 提交，以便与 `release-plz` 语义一致。
- 活跃入口更新后执行 `scripts/deploy.sh`（会原子替换 `~/.local/bin/atools`、硬链 `fhctx` / `ovm` 并预检全部活跃 hook 子命令），再核对 `atools --version` 与已部署二进制哈希。
- 每个版本在 [CHANGELOG.md](CHANGELOG.md) 的 `Unreleased` 下按类型记录显著变更。

## 契约与回归

- 单一入口 `atools`：活跃入口改为薄包装转发；原版实现已删除（见 ADR 0008），Rust 是唯一实体，后续优化都在新版进行。
- 子命令提供 `-h/--help`（含用法、参数、退出码）并返回 0；新增能力挂既有分组。
- 新增或修改 shim / hook 时，在 `scripts/regress-*.py` 补行为回归用例（rc / stdout / stderr / 生成物与权限位），golden 快照存 `tests/golden/`；原版已退役，行为以新实现为准，修正的原版缺陷单列用例。
- 短命进程热路径优先低开销：单次目录遍历、只读必要文件头、单次 PATH 解析，避免按条目起子进程或重复读盘。
- 生产代码零 `unsafe`（workspace lints `unsafe_code = "forbid"`）、零 `libc` 直接依赖、零 `unwrap()` / `expect()`（`clippy.toml` 对测试放行）；仅 bfs / ugrep / ap 等成熟外部工具不可替代时才 `exec`，自研逻辑纯 Rust。
- 函数规模与复杂度由 `clippy.toml` 阈值（100 行 / 认知复杂度 25 / 嵌套 5 层 / 参数 7 个）与 `[workspace.lints.clippy]` 强制；不新增无理由的 `#[allow]` 豁免，规则见 [ADR 0019](docs/adr/0019-code-size-debt.md)。

## 依赖与决策

- 架构 / 行为 / 依赖决策写 `docs/adr/NNNN-*.md` 并更新 `docs/adr/README.md`；已接受 ADR 不原地改结论，新增篇标 `Supersedes`。
- 新增、重写或优化实现、引入或替换依赖前，先联网调研 crates.io / 官方文档，优先复用成熟库与工作区既有依赖（`at-core`）；确需自研或替换依赖时在 ADR 记明调研结论（候选、版本、维护状态、取舍）与实测依据；复用既有依赖的薄封装与一次性验证脚本可不出调研记录。
- 依赖许可、通配符与安全告警由 `deny.toml` 与 `cargo deny check` 治理。

## 文档与发布

- 文档描述当前契约（行为、失败、时机、归属），不写实现过程、测试走查或状态标注；历史留在 git、CHANGELOG 与 ADR。
- `scripts/check-docs.py`（已入 `check.sh`）校验受管 Markdown 的链接、尾换行与 AGENTS.md 行数预算。
- PR 自检项见 `.github/pull_request_template.md`。
