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
`~/.local/bin/fhctx` 为 `~/.local/bin/atools` 硬链，argv0 直分发（首轮曾为薄包装，第三轮消除 bash 启动）；见「第二轮」「后果」节。

- 纯 Rust 实现参数解析、JSON 拼装（`serde_json`）、cwd 前缀（`at-core::shlex::quote`）、
  SHA-256 缓存 hash（`sha2`）、spill 截断、外部路径暂存与 cache 命中校验，零内联 Python/jq 子进程；
- 后端通道契约：首轮经 `freehand mcp call <hub> <tool> <args>` 并注入 `_cwd`；第二轮起直连常驻桥 Unix socket，仅 ACP 覆盖或不可用时回退 CLI，
  `ctx_info` 缓存与 `wrapper info` 漂移检测保持一致；
- `crates/hook-ctx-route` 的 `CTX_CMD = "fhctx"` 与 `⟦CTX⟧` 改写建议无需改动；
- `tests/baseline/fhctx.sh` 为对拍基线，`scripts/diff-fhctx.py` 用可控 fake `freehand`
  逐项比较 rc/stdout/stderr 与实际传给 MCP 的 JSON 参数，覆盖 36 条用例。

## 第二轮：直连常驻桥 Unix socket（2026-12-25）

首轮 Rust 化后 `fhctx exec` 降到 ~80ms，剩余开销几乎全在 `freehand mcp call` 的 `magpie` + Python CLI 转发层（实测 63–65ms）。
`freehand` 对 `persistent: true` 的 stdio MCP server 在 `~/.freehand/mcp/<name>-<sig>.sock` 上维持常驻 JSON 行代理，
协议为 `{"op":"call","tool":name,"arguments":obj,"timeout":600}` → `{"result":{"content":[{"type":"text","text":...}]}}`。

Rust 前端新增直连快路径：
- 按 `~/.freehand/config.json` + `freehand/mcp.py:_socket_path` 等价规则派生 socket 签名（Python `json.dumps(sort_keys=True)` 的 `", "` / `": "` 分隔符与 `${NAME}` 展开必须逐字对齐，否则签名哈希不同）；
- 仅当 `persistent: true`、无 `url`、socket 存在且会话无 ACP 绑定覆盖（`FREEHAND_SESSION/.state/acp-mcp.json`）时直连；其余回退 `freehand mcp call`；
- 直连失败（连接/协议/超时）一律透明回退，不引入新失败模式。

实测单次 `ctx_execute` 往返 63.5ms → 4.0ms，`fhctx exec` 80ms → 18.4ms。
第三轮把 `~/.local/bin/fhctx` 由 bash 薄包装改为与 `atools` 硬链、由 argv0 分发直入 `fhctx::run`，
消除 bash 进程启动（~8ms），`fhctx exec` 最终 10.7ms；相对最初的 bash+Python 版 237ms 约 22x，
与最小二进制启动基线 `atools --version` 4.2ms 相差 ~6.5ms（配置/缓存读取 + socket 往返 + 输出封装）。


## 结果

- 全流程 `fhctx exec` 237ms → 79.9ms（约 3.0x），`--help` 22.7ms → 11.1ms，
  `selftest` 95.2ms → 12.5ms；第二轮直连 socket 后进一步降至 18.4ms，见上节。
- 对拍中发现并修正原版与迁移的差异点：无参帮助应写 stderr 且退出 1；
  `printf %q` 对无特殊字符 cwd 不加引号；bash `$(cat)` 去掉尾换行；
  外部文件暂存根取 `PWD` 而非 `$HOME` 目录。
按真实会话环境复核：`FHCTX_STAGE_DIR` 优先，其次 `FREEHAND_SESSION`（指向 `sessions` 目录时映射到 `~/.freehand/workspaces/<id>`，其余用原值），都为空时回退 `PWD`；若 `FHCTX_STAGE_DIR` 落在 context-mode 工作区外，bridge 会拒绝该路径并给出降级提示（与基线一致）。
- 边界：Rust 前端依赖 `atools` 二进制部署；`fhctx cache` 仍依赖 `ctx_search` 返回的
  `Source "..." in order, bytes` 文本格式，属跨进程契约，后端变更时需同步对拍。

## 依赖选型

仅用工作区已有 `serde_json`、`at-core`，新增 `sha2`（SHA-256 缓存 hash 等价 `shasum -a 256`），
无网络/HTTP/异步依赖，符合 0002 的零 unsafe 边界。
