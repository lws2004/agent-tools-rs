# 0015: ovm 性能收敛（原生 ov 二进制 + fts 单 grep + check 并发）

状态: Accepted (0.21.0 已落地并部署)

## 背景

ADR 0014 完成工具收敛后，`ovm` 仍是高频入口（489 次/14 活跃日）。继续剖析剩余开销：
- `~/.local/bin/ov` 是 Python 启动器，仅查找并 `execv` wheel 自带原生 Rust 二进制，额外 15–20ms/次；
- `fts` 对每个 token 各发一次 `ov grep`、对 top-n 各发一次 `ov read`，多 token 串行叠加；
- `ov-check.sh` 串行执行 7 个探针（launchd / MCP / embedding / rerank / vlm / oMLX / uv tool list）。

## 决策

1. `crates/ovm/src/ovbin.rs` 解析 `OV_BIN` 或 wheel 自带原生 `ov` 二进制，跳过 Python 启动器；
   `atools ovm` 的 `read`/`cli`/`ov` 别名透传同步改用该二进制。
2. `fts` 多 token 合并为一次 `ov grep --strict -i -o json` 正则查询，命中行还原 token 计数；
   片段从 OpenViking 磁盘同一份文件读取（去 `MEMORY_FIELDS` 尾注与尾空行，已验证与 `ov read` 逐字等价），
   缺失才回退 `ov read`；单 token 沿用 `-l`/内容模式顺序。输出与 `tests/baseline/ovm/ov-fts-search.py` 逐字节对拍一致。
3. `ov-check.sh` 的探针并发执行、按固定标题顺序输出，输出与串行版逐字节一致。

## 实测（macOS arm64，本机）

| 命令 | 优化前 | 优化后 |
| --- | --- | --- |
| `ovm recall "test" -n 5` | 243ms | 184–216ms |
| `ovm fts "test" -n 5` | 819ms | 431ms |
| `ovm fts "OpenViking 记忆栈 检索" -n 5` | 1312ms | 421–450ms |
| `ovm read <uri>` | 171ms | 139–145ms |
| `ovm check` | 706–1154ms | 580–603ms（脚本直测） |

## 边界

剩余耗时集中在服务端向量/重排/模型推理与 `ov grep --strict` 全库遍历（约 420ms 下限）；
进一步提速必须改 REST 协议或服务实现，属高成本/高回归风险，不在本轮范围。
