# agent-tools-rs

[![CI](https://github.com/lws2004/agent-tools-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/lws2004/agent-tools-rs/actions/workflows/ci.yml)
[![Release](https://github.com/lws2004/agent-tools-rs/actions/workflows/release.yml/badge.svg)](https://github.com/lws2004/agent-tools-rs/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**用单个 Rust 二进制，把 AI agent 的命令行兼容层、运行时与上下文治理收敛到一处。**

不同 agent 各自包一层 Python/shell 脚本，既慢又难维护。`agent-tools-rs` 把跨 agent 共享的能力做成纯 Rust 实现，对外只暴露 `atools`（以及 `fhctx`、`ovm` 硬链和 `find`/`grep`/`egrep`/`fgrep` argv0 入口）；无宿主耦合的判定逻辑还可作为 Rust crate 或 wasm 直接复用。

**为什么值得用**

- **一个入口，多处复用**：`atools` 统一分发 shim、runtime、语言判定、记忆入口与 Freehand hook；`crates/shared/` 不含任何 agent 路径或协议，可独立依赖，也可编译为 wasm 内嵌到 JS 宿主。
- **快在热路径**：`find` / `grep` 兼容层改写后直 exec `bfs` / `ugrep`，hook 入口实测约 3.8ms（接近进程启动下限），`runtime bun list` 从 7520ms 降至 6.0ms（历史实测，见 [CHANGELOG.md](CHANGELOG.md)）。
- **行为可回归**：`scripts/regress-*.py` 以固定期望值与快照锁定契约，不依赖已退役的原版实现；`./scripts/check.sh` 一次覆盖 fmt / clippy / test / doc / 安全审计 / wasm 产物 / 行为回归。
- **零外部运行时**：release 二进制约 5.5MB，除 `bfs` / `ugrep` 等成熟外部工具外热路径无子进程调用；MIT 许可、平台发布包自带 `.sha256` 校验，固定 Rust 工具链、依赖审计通过。

## 目录

- [快速开始](#快速开始)
- [按场景使用](#按场景使用)
- [共享 crate（Rust 库边界）](#共享-craterust-库边界)
- [开发](#开发)
- [获取帮助与贡献](#获取帮助与贡献)

## 快速开始

从 GitHub Releases 下载对应平台的 `atools-<版本>-<target>.tar.gz`（附 `.sha256`）并解压：

```sh
shasum -a 256 -c atools-*.tar.gz.sha256
tar -xzf atools-*.tar.gz
cp atools-*/atools ~/.local/bin/atools
chmod +x ~/.local/bin/atools
ln -f ~/.local/bin/atools ~/.local/bin/fhctx
ln -f ~/.local/bin/atools ~/.local/bin/ovm
atools --version
```

`~/.local/bin` 需在 `PATH` 中；`fhctx` 与 `ovm` 必须与 `atools` 指向同一二进制（硬链或副本），分流依据是 argv0 名称。要从源码构建，执行 `cargo build --release --bin atools`，产物在 `target/release/atools`；在本机部署并预检活跃 hook 用 `./scripts/deploy.sh`（见 [CONTRIBUTING.md](CONTRIBUTING.md)）。

首次验证：

```sh
atools --help
atools shim find -h
atools fh hook ctx-route --check 'find . -name "*.rs"'
```

所有分组及绝大多数子命令都支持 `-h` / `--help`；具体参数、退出码以对应帮助为准。

## 按场景使用

### 1. 兼容层：`find` / `grep` 改走 `bfs` / `ugrep`

把 `find` / `grep` / `egrep` / `fgrep` 作为 PATH 前置 shim 安装时，命令直接按原习惯使用；无模式旗标等价于 `--exec`，无法改写的语法（如原生 `--help`、BSD/GNU 语义差异）自动透传原生命令。

手动调用或供其他工具改写整条命令时：

```sh
atools shim find --exec . -name '*.rs' -delete   # 直接 exec bfs；-delete 由进程内归一化退出码
atools shim find --command 'find . -name "*.rs"' # 输出改写后的完整 shell 命令
atools shim find --args . -name '*.rs'           # 输出 bfs 参数的 JSON 数组
atools shim grep --exec -n 'TODO' src/           # 直接 exec ugrep
atools shim egrep --exec 'foo|bar' src/          # 等价于 ugrep -E
atools shim fgrep --exec 'literal' src/          # 等价于 ugrep -F
```

退出码：`0` 发生改写、`1` 透传、`2` 参数错误；`--exec` 模式下转发底层命令的退出码。语义与透传判据见 [ADR 0010](docs/adr/0010-merge-find-delete-run.md)、[ADR 0020](docs/adr/0020-restore-egrep-fgrep-entries.md)。

### 2. 运行时 shim：bun / native

```sh
atools runtime bun add <name> <entry.js>
atools runtime bun list
atools runtime bun check
atools runtime native remove <name>
```

管理 PATH 前置的脚本 shim（`# bun-shim:` / `# native-shim:` 标记），用于让 `bun` 执行入口脚本时零改源码；删除 shim 即回滚。shim 目录可用 `BUN_SHIM_DIR` / `NATIVE_SHIM_DIR` 覆盖（默认 `$HOME/.local/bin`）。

### 3. 语言漂移判定（跨 agent 共享）

```sh
echo '{"text":"..."}' | atools lang evaluate
echo '{"text":"..."}' | atools lang step
echo '{"text":"..."}' | atools lang stats
```

从 stdin 读 JSON、向 stdout 输出 JSON，纯函数、无宿主耦合；`evaluate` 判定是否漂移并给出提醒文案，`step` 处理连续漂移升级策略，`stats` 统计 CJK / 拉丁字母与占比。阈值与升级节奏见 `lang-eval` crate 文档与 [ADR 0017](docs/adr/0017-lang-eval-no-generic-lang-detect.md)。

### 4. OpenViking 记忆入口

`ovm` 是 `atools ovm` 的硬链别名，热路径（`recall` / `fts` / `remember` / `write` / `replace`）由 Rust 实现，其余子命令透传 `ov` CLI：

```sh
ovm recall "查询词" -n 8
ovm fts "关键词" --json
ovm remember "需要记住的结论"
ovm write --file ./note.md --title "标题" --dry-run
ovm replace <uri> --content "正文" --mode replace
ovm check
ovm read <viking://uri>
ovm cli search "关键词"
```

`ovm -h` 列出每个子命令的参数与退出码；`check` 由本机 OpenViking 检查脚本承担。实现边界见 [ADR 0014](docs/adr/0014-ovm-rust.md)。

### 5. Freehand 专用入口

以下入口读写 `~/.freehand` 会话、配置与本地 MCP 桥，只供 freehand 使用；其他 agent 不应调用。

| 入口 | 用途 |
| --- | --- |
| `atools fh hook pre-bash` / `post-bash` | 配置中的合并 hook：pre 从 stdin 读 JSON 事件，判定是否应改走 `⟦CTX⟧`（exit 2 拦截）；post 记录输出台账，始终 exit 0 |
| `atools fh hook ctx-route [--check COMMAND]` | 命令路由内核，供诊断与回归；`--check` 打印 `ALLOW` / `BLOCK` |
| `atools fh hook lang [--clean \| --check]` | 思考漂移兜底 hook；`--check` 只读检查旧注入残留 |
| `atools fh hook output-ledger` | post_bash 输出字节与失败摘要记录 |
| `atools fh hook rtk-shell` | 输出 rtk 改写 shell function，供 `eval "$(atools fh hook rtk-shell)"` 加载 |
| `atools fh hook ctx-govern [--apply]` | post_turn 上下文治理 hook，默认 dry-run |
| `atools fh govern <summary\|compact\|cycle\|digest\|verify>` | 手动治理诊断与应急，默认不写回，`--apply` 才会修改 `transcript.json` |
| `atools fh ctx <命令>` / `fhctx <命令>` | context-mode 前端，经本地桥取数；`fhctx -h` 列出 `exec` / `file` / `cache` / `batch` / `index` / `search` / `auto` 等命令与示例 |

上下文治理的自动写回只由 `post_turn --apply` 负责，模型不要手工编辑 `transcript.json`。退出码与参数见各子命令 `-h`；hook 接线与退役入口见 [ADR 0044](docs/adr/0044-freehand-auto-context-mode.md)、[ADR 0036](docs/adr/0036-fh-command-namespace.md)。

## 共享 crate（Rust 库边界）

`crates/shared/` 中的 crate 不含任何 agent 路径或协议，可在 Rust 宿主中直接依赖：

| crate | 能力 |
| --- | --- |
| `at-core` | 正则封装、Python shlex 等价、POSIX 路径、状态文件锁、时间戳、进程 exec |
| `shell-compat` | `find-to-bfs` / `grep-to-ugrep` / `ctx-route` 共用的 shell 段解析与元字符判定 |
| `find-to-bfs` | `find` → `bfs` 改写与 `-delete` 归一化 |
| `grep-to-ugrep` | `grep` / `egrep` / `fgrep` → `ugrep` 改写 |
| `lang-eval` | 语言漂移纯函数判定与升级策略 |
| `runtime-shim` | bun / native shim 管理 |
| `ovm` | OpenViking 热路径记忆读写 |
| `ctx-govern-core` | 上下文治理判定内核（纯函数，无 IO）；另以 `cdylib` 编译 wasm，供 dsh 插件与 pi 扩展内嵌，JS 宿主适配层在 `js/ctx-govern-host/` |

`crates/freehand/` 是 freehand 适配层（`fh-` 前缀），只依赖 `crates/shared/`；`crates/atools/` 是装配入口。依赖方向不可反转，归属判据见 [ADR 0027](docs/adr/0027-crates-agent-grouping.md)、[ADR 0038](docs/adr/0038-ctx-govern-shared-core.md)、[ADR 0041](docs/adr/0041-ctx-govern-host-shared-js.md)。

## 开发

```sh
./scripts/check.sh                 # 版本 / 文档 / fmt / clippy / test / doc / build / release / cargo-deny / wasm 产物 / 行为回归
python3 scripts/regress-*.py       # 不依赖原版实现的行为回归（可用 --rust-bin 指定二进制）
```

提交前门禁、版本与发布流程、回归用例约定见 [CONTRIBUTING.md](CONTRIBUTING.md)；架构决策索引见 [docs/adr/README.md](docs/adr/README.md)；变更记录见 [CHANGELOG.md](CHANGELOG.md)。

## 获取帮助与贡献

- 仓库：<https://github.com/lws2004/agent-tools-rs>；许可：MIT（[LICENSE](LICENSE)）
- 版本：`atools --version` 或 [`Cargo.toml`](Cargo.toml) 的 `[workspace.package].version`；平台：macOS arm64 / x64，发布包另提供 Linux x64 / arm64（见 [ADR 0043](docs/adr/0043-platform-release-assets.md)）；工具链与 MSRV 见 `rust-toolchain.toml` 与 `Cargo.toml`
- 命令用法与退出码：`atools --help` 及各子命令 `-h`；文档与代码问题可提 [Issue](https://github.com/lws2004/agent-tools-rs/issues)
- 贡献流程与本地门禁：[CONTRIBUTING.md](CONTRIBUTING.md)、[PR 模板](.github/pull_request_template.md)
- 安全漏洞：不要开公开 issue，按 [SECURITY.md](SECURITY.md) 走私密漏洞报告
