# 0011: 去掉 find-delete-run 独立入口，-delete 归一化并入 find-to-bfs --exec

状态: Accepted（Supersedes 0010 的入口保留决定）
日期: 2026-12-26

## 背景

ADR 0010 把 `find-delete-run` 的实现并入 `crates/find-to-bfs`，但保留了两样东西：
`atools shim find-delete-run`（含 argv0 硬链 `~/.local/bin/shims/find-delete-run`），
以及 `-delete` 改写产出「指向该包装程序」的命令串。

实测这条链是多余的：
- `-delete` 的改写只发生在 `find-to-bfs` 内部，外部没有任何调用方直接调 `find-delete-run`；
- `--exec` 路径本来就是 atools 进程内跑 bfs，归一化可以直接在同一进程里做，不需要再 exec 一个包装程序；
- 那个硬链要 `deploy.sh` 额外维护，且 `--command` 输出里带一个「用户看不到实体」的程序名。

## 决策

- 删掉 `atools shim find-delete-run` 与 argv0 `find-delete-run` 分发，`deploy.sh` 不再建该硬链；
- `delete_run.rs` 只保留 `run_normalized(argv)`（bfs 参数，不含程序名）；
- `find-to-bfs --exec` 在 `-delete` 时直接 `run_normalized`（进程内归一化，退出码语义不变）；
- `--command` / `--args` 的 `-delete` 改写目标改为 `<atools> shim find-to-bfs --exec ...`；
- `DELETE_UNSAFE_ACTIONS`（副作用动作组合透传）判定不变，`-delete` 与它们同现时仍透传原生 find。

## 后果

- 少一个硬链与一个分发名；`-delete` 归一化只有一个实现、一个入口（`find-to-bfs --exec`）；
- 行为不变：删除失败→0（对齐 macOS find）、遍历错误→1、成功→0、副作用组合→透传原生；
- `scripts/diff-shim.py` 185 条（`-delete` golden 改为 `<ATOOLS> shim find-to-bfs --exec ...`）、
  本机 `verify-find-bfs` 80/80、`dsh-rtk-proxy` 22 项测试全部更新并通过。
