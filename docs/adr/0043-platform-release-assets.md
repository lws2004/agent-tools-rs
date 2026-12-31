# 0043: 按平台编译发布 atools 二进制

状态: Accepted

## 背景

`scripts/release.sh` 计算工作区版本并供人提交 `chore(release)`，`.github/workflows/release.yml` 原先只校验版本 tag 是否存在，GitHub Releases 没有任何资产；用户需要直接下载各平台编译好的 `atools` 入口。

## 决策

- `release.yml` 在分支推送时继续做版本 tag 校验；推送 `atools-vX.Y.Z` tag 时并行编译四个目标：`aarch64-apple-darwin` 与 `x86_64-apple-darwin` 都在 `macos-15-intel` 上交叉编译（避开 GitHub arm64 runner 的容量排队）、`x86_64-unknown-linux-gnu`（ubuntu-24.04）、`aarch64-unknown-linux-gnu`（ubuntu-24.04-arm）。
- 每个目标在镜像预装 rustup 上 `rustup target add` 后按 `Cargo.toml` 的 `profile.release` 构建 `--bin atools`，校验 tag 版本与工作区版本一致，烟测自适应宿主架构：宿主与目标一致时直接跑 `--version` 与关键子命令帮助，不一致（交叉编译）时用 `file` 校验二进制架构，再打包 `atools` + `README.md` + `LICENSE` 为 `atools-<version>-<target>.tar.gz` 并生成 sha256。
- `publish` job 汇总四平台产物，调用 `softprops/action-gh-release@v2` 发布到对应 tag。仍不发布到 crates.io，也不由 CI 自动建 tag。
- 项目仅支持 Unix 平台（代码直接使用 `std::os::unix`），不提供 Windows 目标。

## 边界

- 产物契约以 tag 对应的源码为准；tag 必须指向 `chore(release): X.Y.Z` 且该提交 `Cargo.toml` 版本为 `X.Y.Z`。
- 平台产物不携带 `bfs`/`ugrep`/`ov` 等外部工具，运行时依赖目标机器自备。
