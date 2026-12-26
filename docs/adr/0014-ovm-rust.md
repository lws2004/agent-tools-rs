# 0014: ovm 热脚本收敛进 `atools`（工具收敛，非性能向重写）

状态: Accepted (0.19.0 已落地并切换活跃入口)

## 背景

`ovm` 是本机 OpenViking 记忆栈的唯一入口；按 313 个会话 `function_call` 统计，489 次调用
（`read 137 / recall 109 / fts 109 / write 27 / cli 25 / replace 23 / remember 19 / check 9`），
属于高频。其 `ovm` 壳仅 34 行，但底层 5 个热脚本分散在 bun/node/python 多运行时；
`ov check` 还需 bash 环境探测，`read`/`cli`/`ls`/`rm` 等透传原生 `ov` CLI。

性能瓶颈实测在 `ov` CLI 与服务端（`ov find` 251ms、recall 总计 261ms），换 Rust 壳每次只省 20–30ms，
因此不做 REST 直连重写（会引入随 OpenViking 版本演进的客户端维护面，且 CAS / `path_busy`
退避重试契约已在现网踩坑验证）。本次目标是工具收敛：单一二进制、单一运行时、纳入 `./scripts/check.sh` 门禁。

## 决策

- 新增 `crates/ovm`，实现 `recall` / `fts` / `remember` / `write` / `replace` 五个热子命令，
  复用 `serde_json`、`ureq`、`chrono`、`at-core`，仍经 `ov` CLI / REST 调用服务端。
- `atools ovm` 为分组入口；`~/.local/bin/ovm` 改为 `atools` 硬链，argv0 `ovm` 直接分发。
- `check` 继续走 `ov-check.sh`（launchd / `ga-keys` / curl 探测），`read`/`cli`/`ov` 及
  `ls`/`rm`/`search` 等 ov 同名别名透传原生 `ov`，参数不重复拼接。
- 原脚本与薄壳归档 `tests/baseline/ovm/` 作对拍基线；`scripts/diff-ovm.py` 纳入全量门禁。
- 本次只做等价收敛；早前 `ov-fts-search.py` 的多 token grep 并发优化已在 `~/.agents` 提交保留。

## 验证

- `scripts/diff-ovm.py`：fts/recall 多组查询逐项一致，write --dry-run、remember --help、
  argv0 透传、参数校验与帮助退出码全过。
- `cargo test`：新增 CAS/重试判据、token 提取、URI 计算三个单测；`./scripts/check.sh` 全量通过。
- 端到端实测 `write`/`replace` 写入回读、CAS 与 `ov rm` 清理；`recall` 234ms、`fts` 1322ms、
  `read` 171ms、`check` 1174ms，全部 rc=0。

## 后果

- 活跃入口统一到 `atools` 0.19.0；`~/.agents/scripts/openviking-memory/` 下 5 个热脚本不再被调用，
  仅 `ov-check.sh` 仍在执行。
- 若未来要压掉 `recall` 的 251ms 服务端/CLI 耗时，需另立 ADR 评估 REST 直连客户端的维护成本。
