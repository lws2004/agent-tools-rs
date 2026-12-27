# 0018: 工程基线与依赖治理门禁

状态: 已接受

## 背景

门禁此前已覆盖 fmt / clippy / test / build / 行为回归、分层 ADR 与 semver 门禁，但「零 unsafe / 零 unwrap / 零 libc 直接依赖」只写在文档、无机器强制；缺少 MSRV、依赖审计、许可检查与文档构建门禁；CI 缺少权限收敛、并发取消与 action 固定。

## 决策

- 工作区 lints：`[workspace.lints.rust] unsafe_code = "forbid"`；`[workspace.lints.clippy] unwrap_used = "deny"`、`expect_used = "deny"`；`clippy.toml` 设 `allow-unwrap-in-tests = true`、`allow-expect-in-tests = true`，测试放行、生产禁止。
- MSRV：`[workspace.package] rust-version = "1.90"`（依赖声明的最低版本上限）由各 crate 继承；工具链由 `rust-toolchain.toml` 固定 `1.100.1`（rustfmt、clippy）；CI `msrv` job 以 `RUSTUP_TOOLCHAIN=1.90.0 cargo test --workspace --locked` 验证。
- 发布边界：`[workspace.package] publish = false` 由各 crate 继承；补 `LICENSE`（MIT）与 Cargo 元数据对齐。
- 依赖审计：`deny.toml` + `cargo-deny` 的 advisories / licenses / bans / sources 接入 `scripts/check.sh`。`bans.allow-wildcard-paths = true` 放行 workspace 路径依赖，registry 通配符仍拒绝；`advisories.ignore` 记录 `RUSTSEC-2026-0543`（chrono 0.4.46 被标记 unmaintained，无安全升级，当前仅用于本地时间格式化，迁移 jiff/time 待单独评估）。
- 文档构建：`RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked` 接入 `check.sh`；修掉既有坏 intra-doc link 与未转义 HTML 标签。
- CI 只跑 `macos-latest`（项目只适配本机 macOS，其它平台暂不适配）；`permissions: contents: read`、`concurrency` 取消同分支重复运行；action 固定到 commit SHA（`actions/checkout` v4、`actions-rust-lang/setup-rust-toolchain` v1.9.0）；`brew install cargo-deny` 后跑 `scripts/check.sh`。
- 治理文档：补 `CHANGELOG.md`（Keep a Changelog，按提交历史生成）、`SECURITY.md`、`.github/pull_request_template.md`；`CONTRIBUTING.md` 为工程规则唯一实体，`AGENTS.md` 只留 agent 每会话常驻规则并链接。

## 依赖与调研

- cargo-deny 0.22.3（Embark Studios；<https://embarkstudios.github.io/cargo-deny/>，活跃维护）：advisories / licenses / bans / sources 四类检查；比 `cargo-audit` 多许可与禁用项检查，故选用。
- actions-rust-lang/setup-rust-toolchain v1.9.0：读取 `rust-toolchain.toml` 并自带缓存，避免 workflow 重复工具链版本。
- 未引入 `cargo-semver-checks`：对外契约为 CLI（由 `scripts/diff-*.py` 与 golden 覆盖），非 crates.io 公共库 API。
- 未引入覆盖率（`cargo-llvm-cov`）与 `criterion` 基准：当前无门槛需求，行为回归覆盖 CLI 契约，需要时单独评估。

## 边界

- 构建工具链不容器化：本机部署与毫秒级性能验证依赖本机二进制，rustup 已按版本隔离工具链并由 `rust-toolchain.toml` 固定。
- 本次未做其它平台适配（无 Linux CI、无跨平台差分脚本改动）。
