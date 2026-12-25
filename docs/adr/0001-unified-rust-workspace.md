# ADR 0001: 统一 Rust 工作区承载跨 agent shim 与 hook

状态：Accepted

## 背景
跨 agent 的 PATH 兼容层（find/grep 等）与 Freehand 会话 hook 原先用 Python/Bash 分散实现，
调用链长、启动开销高、行为等价性靠人工维护。

## 决策
- 以 `~/workspace/agent-tools-rs` 单一 Cargo workspace 统管全部 shim 与 hook。
- `at-core` 提供 shlex、正则、状态锁、进程 exec、路径等底层能力；
  各 `find-to-bfs` / `grep-to-ugrep` / `hook-*` 为独立 crate，遵循依赖倒置，核心不反向依赖高层。
- `atools` 为唯一二进制入口，通过 `argv0` 与 `shim/hook` 子命令分发。
- 每个能力提供 `scripts/diff-*.py` 与 Python 原版逐条对拍，门禁保证关键契约一致；原版缺陷直接在新实现修正并单列用例，不机械追求与缺陷逐字节等价。

## 边界
- 外部工具（bfs / ugrep / ap）由最终 exec 层调用，不在 Rust 内重实现其语义。
- hook 保持 observational：异常不阻断会话。
