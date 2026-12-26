# 0010: find-delete-run 并入 find-to-bfs

状态: Accepted
日期: 2026-12-26

## 背景

`crates/find-delete-run` 只有 80 行、零依赖，且只在 `-delete` 场景被 `find-to-bfs` 调用：
- `find-to-bfs::bfs_program` 把 `-delete` 的改写目标指向 `find-delete-run`；
- 两个 crate 各自维护一份相同的副作用动作清单（`DELETE_UNSAFE_ACTIONS` / `SIDE_EFFECT_ACTIONS`）。

两者语义上是一个能力的两半：「find → bfs 兼容层」与「-delete 的退出码归一化」。

## 决策

- 把 `find-delete-run` 实现移入 `crates/find-to-bfs/src/delete_run.rs`（`pub mod delete_run`）；
- `atools shim find-delete-run` 与 argv0=`find-delete-run` 分发改调 `find_to_bfs::delete_run::run`，
  对外契约（用法文本、退出码、`BFS_BIN` 覆盖）保持不变；
- 副作用动作清单合并为一份 `DELETE_UNSAFE_ACTIONS`，`delete_run` 直接复用；
- 删除 `crates/find-delete-run`（Cargo.toml 成员与 workspace 依赖、atools 依赖同步移除）。

## 后果

- 工作区少一个 crate（15 → 14），`-delete` 相关逻辑集中一处，避免两份清单漂移；
- CLI 与硬链入口（`~/.local/bin/shims/find-delete-run`）、`find-to-bfs` 改写结果均不变，
  `scripts/diff-shim.py` 185 条与 `verify-find-bfs` 全部通过；
- 未来若要给 `-delete` 增加行为，改一个文件即可，不必跨 crate 对齐。
