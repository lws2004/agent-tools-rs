# agent-tools-rs

[![CI](https://github.com/lws2004/agent-tools-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/lws2004/agent-tools-rs/actions/workflows/ci.yml)
[![Release](https://github.com/lws2004/agent-tools-rs/actions/workflows/release.yml/badge.svg)](https://github.com/lws2004/agent-tools-rs/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

## 一句话简介

用单个 Rust 二进制，为 AI agent 提速 `find` / `grep`、运行时入口与上下文治理，不改变原有命令习惯。

`agent-tools-rs` 把跨 agent 共享的能力做成纯 Rust 实现，对外只暴露 `atools`（以及 `fhctx`、`ovm` 硬链和 `find`/`grep`/`egrep`/`fgrep` argv0 入口）；无宿主耦合的判定逻辑还可作为 Rust crate 或 wasm 直接复用。

## 收益一：速度

shim 把原命令透明改写到更快的 `bfs` / `ugrep`，其余热路径收进单个 Rust 二进制（LTO thin + strip + panic=abort，release 约 4.3MB），JS 宿主通过 wasm 同步内嵌判定内核。下面给出当前实现在 macOS arm64 上的实测耗时；与原生命令的对照见各场景节。

| 场景 | 实测耗时 |
| --- | --- |
| find shim | 5.6ms（含 shim 解析与 exec 的包装开销） |
| grep shim | 5.4ms（含 shim 解析与 exec 的包装开销；底层 `ugrep` 见下方官方基准） |
| `runtime bun list` | 6.0ms |
| `runtime bun check` | 4.0ms |
| Freehand `hook lang --check` | 16.4ms |
| Freehand `hook ctx-route` | 12.8ms |
| Freehand `govern`（464KB dry-run） | 11.8ms |
| Freehand `fhctx exec`（含 MCP 往返） | 79.9ms |
| dsh 每轮治理判定（`agent/pre-step`） | 约 33µs（wasm 同步，选区约 27µs） |

> macOS arm64，release 版中位耗时；实际 stdin hook 入口约 3.8ms，接近进程启动下限。当前版本契约由 `./scripts/check.sh` 的行为回归锁定。

**shim 提速为什么成立**：底层引擎的提速有官方基准背书——[ugrep-benchmarks](https://github.com/Genivia/ugrep-benchmarks) 在 macOS arm64 上搜索 OpenSSL 源码目录 `FIXME|TODO`，`ugrep -n` 0.03s、GNU `grep -nr` 0.11s（同报告其余仓库目录检索普遍 2–5x）；[bfs](https://github.com/tavianator/bfs) 官方说明广度优先通常更快找到目标文件。`atools` 的额外成本仅是本机一次 argv0 解析与 `exec`（中位约 5.5ms / 5.6ms），在真实项目规模下相对脚本包装层与大目录原生扫描仍有明显净收益；本地 2400 文件目录实测 `grep -r -n TODO` 原生 BSD `grep` 44.9ms、`ugrep` 5.9ms（约 7.6x）。

## 收益二：功能本身解决的问题（省 token / 少往返 / 口径单源）

速度之外，这些能力直接改善 agent 的上下文与交互成本：

| 解决的问题 | 能力 | 功能收益（机制与出处） |
| --- | --- | --- |
| 大输出灌爆上下文、模型反复发一轮请求改用 `fhctx file` / sed 分块 | `fhctx auto` + `post_bash` / `ctx-route` 输出治理（[ADR 0044](docs/adr/0044-freehand-auto-context-mode.md)） | 工具结果超默认 16384 字符时自动索引进本地引擎，替换为几百字符的意图摘录 + `ctx_search` 句柄（≈100+ tokens，低于 228 tokens 小输出阈值），**一次返回即拿到结果，省掉整套原始输出占用的 token 与一轮摩擦往返**；引擎不可用时回退截断提示，不阻塞命令 |
| 会话变长后上下文压力上升、重复折叠或折错区域 | `ctx-govern-core` 三条件判定 + 选区预算 + 折叠通知（[ADR 0038](docs/adr/0038-ctx-govern-shared-core.md)） | 统一「压力门槛 / 未治理体量 / 增长步长」与相对收益闸门，按头部尾部保护区间选区、按字符硬预算折叠并告知「省得够不够」；CCR 豁免工具（如 `ctx_search`）不被二次折叠，避免「回读 → 被折 → 再回读」 |
| 同一个判定在多个 agent 各写一份、阈值靠人肉同步 | `crates/shared/*` + wasm + `js/ctx-govern-host/`（[ADR 0041](docs/adr/0041-ctx-govern-host-shared-js.md)） | Rust 宿主直接调 crate、dsh/pi 内嵌同一份 wasm 与共享 JS 适配层；阈值、选区、落盘回取口径单源，改一处即三端同改，不再各自维护第二套 |
| `find` / `grep` 调用慢、跨平台语法差异（附带） | `find`/`grep`/`egrep`/`fgrep` shim（[ADR 0010](docs/adr/0010-merge-find-delete-run.md)、[ADR 0020](docs/adr/0020-restore-egrep-fgrep-entries.md)） | 主价值是提速：`grep -r` 2400 文件目录 44.9ms → 5.9ms；附带归一化 `-delete` 退出码、补齐 GNU 语法，BSD/GNU 差异与原生 `--help` 透传原生命令，调用方零改造 |
| 换 bun / native 入口要改源码，回滚困难 | `atools runtime bun / native` | PATH 前置 shim + 来源标记，零改源码即可让 `bun` 执行入口脚本；`check` 可检 PATH 顺序，删 shim 即回滚 |
| 思考语言漂移、会话/配置/MCP 桥接散落多个脚本 | `atools lang` + `atools fh hook …` / `fhctx` | 纯函数漂移判定与连续漂移升级策略跨 agent 复用；Freehand hook 一次进程完成路由、台账、rtk 改写与治理写回，诊断默认只读不写回 |

## 各接入方怎么接

| 接入方 | 接入方式 | 主要收益 |
| --- | --- | --- |
| 通用 shell / CLI | PATH 前置 `find` / `grep` / `egrep` / `fgrep` shim，或 `atools shim …` | 提速为主：不改命令习惯即走 `bfs` / `ugrep`（`grep -r` 44.9ms → 5.9ms）；附带补齐 GNU 语义、PCRE2、布尔检索与忽略规则 |
| 使用 bun / native 入口的项目 | `atools runtime bun / native add / list / check / remove` | `bun list` 6.0ms、`bun check` 4.0ms；零改源码、删除即回滚 |
| 任意 agent（Rust 或 JSON 管道） | `atools lang evaluate / step / stats`（stdin JSON → stdout JSON） | 纯函数、无宿主耦合，阈值与升级节奏统一 |
| OpenViking 用户 / agent | `ovm` 硬链入口（热路径 Rust 实现，其余透传 `ov` CLI） | 热路径无解释器开销，输出形态与退出码统一 |
| Freehand | `atools fh hook …`、`atools fh govern`、`fhctx` 硬链 | hook ctx-route 12.8ms、govern 11.8ms、fhctx exec 79.9ms；大输出自动 context-mode 省 token、少往返；治理默认只读 |
| dsh（Cordis 插件） | `ctx-govern-core` 编译为 wasm 内嵌 + `js/ctx-govern-host/` 共享 JS 适配层 | 每轮判定约 33µs（wasm 同步）；与 Rust 内核口径逐键一致 |
| pi（扩展） | 同一份 wasm 与共享 JS 适配层，仅留薄宿主壳 | 复用 dsh 同款治理判定与 SR/CCR 落盘回取，改动只改共享层一处 |
| Rust 宿主 / 其他 agent | 直接依赖 `crates/shared/*` | 不含 agent 路径或协议，依赖方向单向可控；零 `unsafe`、生产代码零 `unwrap()` / `expect()` |

## 目录

- [快速开始](#快速开始)
- [运行依赖](#运行依赖)
- [按场景使用](#按场景使用)
- [共享 crate（Rust 库边界）](#共享-craterust-库边界)
- [开发](#开发)
- [相关生态](#相关生态)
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
atools doctor          # 按入口自检运行依赖并给出修复提示
atools --help
atools shim find -h
atools fh hook ctx-route --check 'find . -name "*.rs"'
```

所有分组及绝大多数子命令都支持 `-h` / `--help`；具体参数、退出码以对应帮助为准。

## 运行依赖

`atools` 本身是静态链接的单一二进制，但部分入口依赖本机外部工具或宿主服务。安装后直接运行自检，按入口给出就绪状态、影响面与修复提示：

```sh
atools doctor          # 可读诊断
atools doctor --json   # 机器可读诊断（ok / missing / checks[].impact / checks[].fix）
```

`doctor` 覆盖 `bfs`、`ugrep`、runtime shim 目录、`bun`、`ov` / OpenViking 服务，以及 Freehand 的 context-mode 配置、wrapper、常驻桥与 `freehand` CLI；每项输出「就绪 / 缺失」，缺失项附带 **影响面**（受影响入口、错误表现与不受影响的范围）和 `fix:` 修复提示。共享入口必需依赖缺失时退出码 `1`，可选/宿主依赖缺失只影响对应入口。各命令在直接调用且缺依赖时也会立即报告并指向 `atools doctor`。

### 按入口的边界说明

| 入口 | 依赖与行为边界 |
| --- | --- |
| `atools shim find` / `grep`、`find` / `grep` / `egrep` / `fgrep` argv0 入口 | 可改写的命令需要 `bfs`、`ugrep` 在 `PATH` 中可用（`bfs` 需支持 `-regextype findutils-default`）；缺失时直接报缺少运行依赖并退出 `127`。不可改写的语法透传 `/usr/bin/find`、`/usr/bin/grep` |
| `atools runtime bun / native` | shim 目录需可写（默认 `$HOME/.local/bin`，可用 `BUN_SHIM_DIR` / `NATIVE_SHIM_DIR` 覆盖）；`bun` 入口需本机已装 `bun`，`native` 入口需目标原生二进制在 `PATH` 中；`check` 可检 PATH 顺序是否被 `~/.bun/bin` 遮蔽 |
| `atools lang` | 无外部依赖（stdin JSON → stdout JSON） |
| `ovm` / `atools ovm` | 热路径需要 OpenViking 服务（默认 `http://127.0.0.1:1933`，`OV_ENDPOINT` 可覆盖）与 `ov` 二进制（自动探测 wheel 自带 Rust 二进制，`OV_BIN` 可指定）；缺失时报错并指向 `atools doctor` / `ovm check`；`check` / `read` / `cli` 透传 `ov` CLI |
| Freehand hook（`atools fh hook …`、`atools fh govern`） | 仅 Freehand 环境可用，依赖 `~/.freehand/config.json` 与 `~/.freehand/context-mode/`（策略 `route.json`、会话与输出台账）；`rtk-shell` 需 `FREEHAND_SESSION` 环境 |
| `fhctx` / `atools fh ctx` | **仅 Freehand 环境可用**：context-mode 常驻桥（`~/.freehand/context-mode/bridge.mjs` + Unix socket）、MCP hub 配置（`~/.config/magpie/library.json`、`~/.freehand/config.json`）、wrapper（`~/.freehand/skills/context-mode/scripts/wrapper`）与 `bun`；目标文件需在 context-mode 工作区内。桥未启动或 server 未配置时退出 `2`（MCP 调用失败）并提示「不要反复重试 ctx_*，改用有界原生命令」；输出未超阈值时退出 `3`（引擎未替换），调用方回退截断；路径在工作区外时提示先复制到当前工作区 |

## 按场景使用

下表汇总各接入方的能力价值；后续按场景给出命令契约与边界。

### 1. 提速 shim：`find` / `grep` 改走 `bfs` / `ugrep`

**接入价值（通用 shell / CLI）**：主价值是**提速**——不改命令习惯、不改脚本，PATH 前置后 `find` / `grep` 自动走 `bfs` / `ugrep`。2400 文件目录实测 `grep -r -n TODO` 原生 BSD `grep` 44.9ms、`ugrep` 5.9ms（约 7.6x）；find shim 5.6ms、grep shim 5.4ms（含 shim 自身开销，macOS arm64 release 中位）。**兼容是附带收益**：BSD/GNU 差异与原生 `--help` 透传兜底；`--command` / `--args` 供 dsh 委托层改写整条命令。

**安装为 PATH 前置 shim**：给 `atools` 建四个硬链（或副本），命名为 `find` / `grep` / `egrep` / `fgrep`，放到单独的目录（如 `~/.local/bin/shims`）并把该目录放在 `PATH` 中、`/usr/bin` 之前。调用时按 argv0 名称自动进入 `--exec` 模式，原命令习惯不变：

```sh
mkdir -p ~/.local/bin/shims
for n in find grep egrep fgrep; do ln -f ~/.local/bin/atools ~/.local/bin/shims/$n; done
export PATH="$HOME/.local/bin/shims:$PATH"   # 写入 ~/.bash_profile / ~/.zshrc 持久化

find . -maxdepth 1 -name '*.rs'   # 实际走 bfs
grep -n 'TODO' src/               # 实际走 ugrep
```

依赖 `bfs` 与 `ugrep` 在 PATH 中可用；无法改写的语法（如原生 `--help`、BSD/GNU 语义差异）自动透传 `/usr/bin/find`、`/usr/bin/grep`。**卸载**：删掉 `~/.local/bin/shims` 并从 `PATH` 移除该目录即可，不改动系统原生命令。

**与原生 `find` / `grep` 的对照（macOS 实测）**：原生 BSD 在 macOS 上既慢（`grep -r` 目录扫描）又缺 GNU 常用写法；shim 的首要收益是提速，附带补齐语义并保留原命令习惯与透传兜底。

| 场景 | 原生 BSD `find` / `grep`（macOS `/usr/bin`） | 经 shim 改走 `bfs` / `ugrep` |
| --- | --- | --- |
| `grep -r -n` 扫 2400 文件目录 | 44.9ms | 5.9ms（`ugrep`，约 7.6x）；加上 shim 包装约 5.5ms 后仍远低于原生 |
| `find -type f -name` 扫 2400 文件目录 | 6.1ms | 5.8ms（`bfs`） |
| `find -printf '%p\n'`、`find -regextype posix-extended -regex …` | `unknown primary or operator` | 支持 GNU 风格格式化与正则类型 |
| `find -exclude -name '*.txt'` | `unknown primary or operator` | 支持 `-exclude` 子树剪枝（另有 `-j` 多线程、`-s` 排序遍历） |
| `grep -P 'TODO:\s\w+'` | `invalid option -- P` | 支持 PCRE2 正则 |
| `grep -r --include='*.txt' 'TODO'` | 不支持 `--include` | 支持 `--include` / 布尔检索 `foo AND bar` / `-z` 搜压缩包 |
| `grep -r` 扫到 `.git/` 等隐藏目录 | 命中 3 行（含 `.git/secret`） | 默认忽略隐藏与 `.gitignore` 文件，命中 2 行 |
| `-delete` 退出码、BSD/GNU `--help` 等差异 | 原生语义各自为政 | `-delete` 归一化退出码；无法改写时自动透传原生命令 |

不想改 PATH，也可以显式调用或供其他工具改写整条命令：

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

**为什么用 runtime shim**：不改入口脚本源码、不改 `package.json` 的 `bin` 指向，也不用复制包装脚本到项目里；在 `PATH` 前置目录放一个带 `# bun-shim:` / `# native-shim:` 标记的可执行文件即可让 `bun` 执行入口 JS，或让原生二进制绕过 node/bun 包装器。删除 shim 即回滚；`check` 提前发现 PATH 被 `~/.bun/bin` 遮蔽。

```sh
atools runtime bun add <name> <entry.js>
atools runtime bun list
atools runtime bun check
atools runtime native remove <name>
```

管理 PATH 前置的脚本 shim（`# bun-shim:` / `# native-shim:` 标记），用于让 `bun` 执行入口脚本时零改源码；删除 shim 即回滚。shim 目录可用 `BUN_SHIM_DIR` / `NATIVE_SHIM_DIR` 覆盖（默认 `$HOME/.local/bin`）。`runtime bun list` 6.0ms（单次目录遍历 + 只读文件头 3 行、无子进程），`runtime bun check` 4.0ms。

### 3. 语言漂移判定（跨 agent 共享）

**为什么用 `atools lang`**：「中文思考里混入过多英文术语」的阈值判定与连续漂移升级策略做成一份纯函数，stdin/stdout JSON 契约让任何语言都能接入；相比在每个 agent 的 prompt/hook 里各写一份正则与提醒文案，阈值与升级节奏只有一处口径，宿主只需做协议对接。

```sh
echo '{"text":"..."}' | atools lang evaluate
echo '{"text":"..."}' | atools lang step
echo '{"text":"..."}' | atools lang stats
```

从 stdin 读 JSON、向 stdout 输出 JSON，纯函数、无宿主耦合；`evaluate` 判定是否漂移并给出提醒文案，`step` 处理连续漂移升级策略，`stats` 统计 CJK / 拉丁字母与占比。与 Freehand 的 `fh hook lang` 共用同一套阈值和升级节奏（口径单源，不随宿主漂移）。阈值与升级节奏见 `lang-eval` crate 文档与 [ADR 0017](docs/adr/0017-lang-eval-no-generic-lang-detect.md)。

### 4. OpenViking 记忆入口

**为什么用 `ovm`**：`recall` / `fts` / `remember` / `write` / `replace` 走 Rust 实现并直连本机 OpenViking 服务（`ovm recall` 调用 wheel 自带 `ov` 二进制、`ovm fts` 并发服务端 grep），不经过 Python 启动器；`check` / `read` / `cli` 透传 `ov` CLI，不重写服务端协议。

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

### 5. Freehand、dsh、pi 与 Rust 宿主

**接入价值（Freehand）**：会话/配置/MCP 桥接一次进程完成——命令路由、输出台账、思考漂移兜底、rtk shell 改写、上下文治理自动写回；诊断命令默认只读，`post_turn --apply` 是唯一自动写回点。

**为什么用 wasm 内嵌（dsh / pi）**：每轮 `agent/pre-step` 都要判定一次，若起子进程调用外部 CLI（实测 `3.45ms/次`）会把整条链路放大一个数量级；`ctx-govern-core` 编译为 `211KB` wasm 由 Node 同步调用（`decide` 约 `33µs`/次、选区约 `27µs`/次），且判定需读写会话级可变状态，进程内调用不会让状态归属错位；wasm trap 只影响本次调用，不会带崩宿主。`js/ctx-govern-host/` 把 wasm 封装、大输出落盘/回取、配置与状态适配做成单一 JS 源，两个宿主只留薄壳。详见 [ADR 0038](docs/adr/0038-ctx-govern-shared-core.md)、[ADR 0041](docs/adr/0041-ctx-govern-host-shared-js.md)。

**接入价值（Rust 宿主 / 其他 agent）**：`crates/shared/` 不含任何 agent 路径或协议，可直接依赖 `shell-compat`、find-to-bfs、grep-to-ugrep、lang-eval、runtime-shim、ovm 与 ctx-govern-core，依赖方向单向可控（见下一节）。

以下入口读写 `~/.freehand` 会话、配置与本地 MCP 桥，只供 freehand 使用；其他 agent 不应调用。

| 入口 | 用途 |
| --- | --- |
| `atools fh hook pre-bash` / `post-bash` | 配置中的合并 hook：pre 从 stdin 读 JSON 事件，判定是否应改走 `⟦CTX⟧`（exit 2 拦截）；post 记录输出台账，始终 exit 0 |
| `atools fh hook ctx-route [--check COMMAND]` | 命令路由内核，供诊断与回归；`--check` 打印 `ALLOW` / `BLOCK` |
| `atools fh hook lang [--clean / --check]` | 思考漂移兜底 hook；`--check` 只读检查旧注入残留 |
| `atools fh hook output-ledger` | post_bash 输出字节与失败摘要记录 |
| `atools fh hook rtk-shell` | 输出 rtk 改写 shell function，供 `eval "$(atools fh hook rtk-shell)"` 加载 |
| `atools fh hook ctx-govern [--apply]` | post_turn 上下文治理 hook，默认 dry-run |
| `atools fh govern <summary / compact / cycle / digest / verify>` | 手动治理诊断与应急，默认不写回，`--apply` 才会修改 `transcript.json` |
| `atools fh ctx <命令>` / `fhctx <命令>` | context-mode 前端，经本地桥取数（依赖见「运行依赖」，非 Freehand 环境不可用）；`fhctx -h` 列出 `exec` / `file` / `cache` / `batch` / `index` / `search` / `auto` 等命令与示例 |

**接入价值（Freehand 实测）**：中位耗时 hook ctx-route 12.8ms、govern（464KB 会话 dry-run）11.8ms、hook rtk-shell（生成）3.9ms（会话启动一次）、fhctx exec（含 MCP 往返）79.9ms；实际 hook 入口 stdin 模式约 3.8ms，接近进程启动下限。上下文治理的自动写回只由 `post_turn --apply` 负责，模型不要手工编辑 `transcript.json`。退出码与参数见各子命令 `-h`；hook 接线见 [ADR 0044](docs/adr/0044-freehand-auto-context-mode.md)、[ADR 0036](docs/adr/0036-fh-command-namespace.md)。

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
python3 scripts/regress-*.py       # 行为回归（可用 --rust-bin 指定二进制）
```

提交前门禁、版本与发布流程、回归用例约定见 [CONTRIBUTING.md](CONTRIBUTING.md)；架构决策索引见 [docs/adr/README.md](docs/adr/README.md)；变更记录见 [CHANGELOG.md](CHANGELOG.md)。

## 相关生态

`atools` 服务于多个 agent 宿主与外部工具，下面列出可直接对照的官方仓库：

- 宿主：
  - [FreeHand](https://github.com/lws2004/FreeHand) — `fhctx` / `atools fh hook …` 的宿主；上下文治理与输出策略见 [ADR 0044](docs/adr/0044-freehand-auto-context-mode.md)
  - [DeepSeek Harness (dsh)](https://github.com/deepseek-ai/deepseek-harness) — `dsh-plugin` 插件体系通过 wasm 内嵌 `ctx-govern-core`
  - [Pi](https://github.com/earendil-works/pi) — `pi-agent-extension` 扩展通过共享 wasm 与 JS 适配层接入上下文治理
- 依赖与引擎：
  - [context-mode](https://github.com/mksglu/context-mode) — `fhctx` 的大输出索引与摘录回取引擎
  - [bfs](https://github.com/tavianator/bfs) / [ugrep](https://github.com/Genivia/ugrep) — `find` / `grep` shim 的底层工具
  - [OpenViking](https://github.com/volcengine/OpenViking) — `ovm` 对接的记忆服务

## 获取帮助与贡献

- 仓库：<https://github.com/lws2004/agent-tools-rs>；许可：MIT（[LICENSE](LICENSE)）
- 版本：`atools --version` 或 [`Cargo.toml`](Cargo.toml) 的 `[workspace.package].version`；平台：macOS arm64 / x64，发布包另提供 Linux x64 / arm64（见 [ADR 0043](docs/adr/0043-platform-release-assets.md)）；工具链与 MSRV 见 `rust-toolchain.toml` 与 `Cargo.toml`
- 命令用法与退出码：`atools --help` 及各子命令 `-h`；文档与代码问题可提 [Issue](https://github.com/lws2004/agent-tools-rs/issues)
- 贡献流程与本地门禁：[CONTRIBUTING.md](CONTRIBUTING.md)、[PR 模板](.github/pull_request_template.md)
- 安全漏洞：不要开公开 issue，按 [SECURITY.md](SECURITY.md) 走私密漏洞报告
