# 0006: fhctx 前端纯 Rust 化

状态: Accepted
日期: 2026-12-25

## 背景

`~/.local/bin/fhctx` → `~/.freehand/skills/context-mode/scripts/fhctx`（404 行 bash）是
ctx-route 改写命令与大输出取数的统一前端，经 `freehand mcp call` 访问常驻 context-mode 桥。
2026-12-25 本机实测中位数：

| 层 | 耗时 |
| --- | --- |
| `fhctx exec "echo hi"` 全流程 | 237ms |
| `freehand mcp call` / `mcp tools` | 63–65ms |
| `python3 -c pass`（脚本内 JSON 拼接、cwd 拼接、spill 过滤共 3 次） | ~29ms/次 |
| `jq`（cache info 解析 2 次） | ~4.5ms/次 |
| bash 启动、`USAGE` 读取 | ~23ms |

约 110–130ms 是纯胶水子进程开销；常驻 bun bridge 与 magpie 往返 ~65ms 与前端语言无关。

## 决策

把 fhctx 前端移植为 Rust crate `fhctx`，挂到 `atools fhctx` 单一入口；
`~/.local/bin/fhctx` 变为薄包装 `exec ~/.local/bin/atools fhctx "$@"`。

- 纯 Rust 实现参数解析、JSON 拼装（`serde_json`）、cwd 前缀（`at-core::shlex::quote`）、
  SHA-256 缓存 hash（`sha2`）、spill 截断、外部路径暂存与 cache 命中校验，零内联 Python/jq 子进程；
- 后端通道契约不变：仍经 `freehand mcp call <hub> <tool> <args>`，注入 `_cwd`，
  `ctx_info` 缓存与 `wrapper info` 漂移检测保持一致；
- `crates/hook-ctx-route` 的 `CTX_CMD = "fhctx"` 与 `⟦CTX⟧` 改写建议无需改动；
- `tests/baseline/fhctx.sh` 为对拍基线，`scripts/diff-fhctx.py` 用可控 fake `freehand`
  逐项比较 rc/stdout/stderr 与实际传给 MCP 的 JSON 参数，覆盖 36 条用例。

## 结果

- 全流程 `fhctx exec` 237ms → 79.9ms（约 3.0x），`--help` 22.7ms → 11.1ms，
  `selftest` 95.2ms → 12.5ms；剩余约 65ms 为 magpie 常驻桥往返下限。
- 对拍中发现并修正原版与迁移的差异点：无参帮助应写 stderr 且退出 1；
  `printf %q` 对无特殊字符 cwd 不加引号；bash `$(cat)` 去掉尾换行；
  外部文件暂存根取 `PWD` 而非 `$HOME` 目录。
按真实会话环境复核：`FHCTX_STAGE_DIR` 优先，其次 `FREEHAND_SESSION`（指向 `sessions` 目录时映射到 `~/.freehand/workspaces/<id>`，其余用原值），都为空时回退 `PWD`；若 `FHCTX_STAGE_DIR` 落在 context-mode 工作区外，bridge 会拒绝该路径并给出降级提示（与基线一致）。
- 边界：Rust 前端依赖 `atools` 二进制部署；`fhctx cache` 仍依赖 `ctx_search` 返回的
  `Source "..." in order, bytes` 文本格式，属跨进程契约，后端变更时需同步对拍。

## 依赖选型

仅用工作区已有 `serde_json`、`at-core`，新增 `sha2`（SHA-256 缓存 hash 等价 `shasum -a 256`），
无网络/HTTP/异步依赖，符合 0002 的零 unsafe 边界。
