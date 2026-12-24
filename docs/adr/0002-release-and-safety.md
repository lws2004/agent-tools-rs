# 0002: 发布配置与零 unsafe 边界

状态: 已接受

## 决策

- `profile.release` 采用 `opt-level = 3`、`lto = "thin"`、`codegen-units = 1`、`strip = true`、`panic = "abort"`。实测相比 `opt-level="s"/"z" + fat LTO` 更快，体积 4.4M 可接受；shim/hook 都是短命进程，启动与热路径优先于极限体积。
- 禁止直接 `unsafe` 与 `libc` 依赖：文件锁用 `fs2::FileExt`，进程替换用 `std::os::unix::process::CommandExt::exec`，用户目录用 `home`。这样 `cargo clippy -D warnings` 之外还可用 `grep -rn 'unsafe' crates/*/src` 做机械门禁。
- hook 热路径单次读取 SSOT/AGENTS，避免按 session 重复读盘；纯 Rust 词法校验替代 `python3` 子进程。

## 边界

- 仅在 bfs/ugrep/ap 等成熟外部工具不可替代时 `exec`/`Command`；自研逻辑一律纯 Rust。
