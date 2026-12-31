# Changelog

所有显著变更记录在此。格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循 [SemVer](https://semver.org/lang/zh-CN/)。

## [Unreleased]

### 新增
- **fhctx auto**：`fhctx auto PATH|- [--intent CMD] [--session ID] [--error]` 把命令输出交 context-mode 引擎做自动索引+按意图摘录替换，输出摘录 + `ctx_search` 句柄；引擎未替换 exit 3（调用方回退截断）。freehand 输出治理补丁在 `tool_bash` 输出超自动阈值（默认 16384 字符，`FH_CTX_AUTO_MAX` 可调，与截断 `limit`/`tool_output_ceiling_chars` 解耦）且未一次性放行时自动调用它；常驻桥新增不出现在工具清单的内部入口 `ctx_auto_replace`，复用 context-mode 引擎的 pi `tool_result` 钩子；ADR 0044
- **发布产物**：`release.yml` 在 `atools-v*` tag 推送时编译 macOS arm64/x64 与 Linux x64/arm64 四个平台的 `atools` release 二进制，随 GitHub Release 发布 tar.gz 与 sha256 校验文件

### 修复
- **CI**：补齐 macOS runner 外部工具（`bash`/`bfs`/`bun`/`cargo-deny`/`gnu-sed`/`ugrep`）与 hooks 回归纪律文件夹具；`ovm` 回归改为离线 ov CLI 与落点判定夹具，不再依赖本机 OpenViking 服务与记忆数据；`release.yml` 的版本 tag 校验改为确认基线 tag 存在，不要求指向每次提交

### 变更
- **版本脚本自算**：`scripts/release.sh` 与 `scripts/check-version.sh` 改为共用 `scripts/release_version.py`（基线取最近一次 `chore(release)` 提交，触发与门禁完全同口径；patch/minor/major 规则不变），移除 `release-plz.toml` 与 release-plz 外部依赖
- **ctx-govern 豁免下沉内核**：`ctx-govern-core` 新增 `is_exempt_tool`（受保护工具 ∪ CCR 豁免工具，含 MCP 前缀匹配），`is_unmanaged` 直接接收豁免名单；wasm 导出 `govern_is_exempt_tool`，共享 JS 层新增 `coreIsExemptTool`（`coreIsUnmanaged` 加 `ccrExemptTools` 参数）；freehand、pi、dsh 三宿主统一调用内核判定，不再各自拼名单或写 `includes`
- **ctx-govern 豁免**：freehand govern 新增 `--ccr-exempt-tools`（默认 `snap_retrieve,read,ctx_execute,ctx_search`，取内核 `ccrExemptTools`，与 pi 同口径）：豁免工具的输出不计未治理体量、不折叠，`ctx_search` 全量回读的大结果不再被 post_turn govern 折成 sidecar；自动 context-mode 的摘录（数百字符 ≈ 100+ tokens）本就低于 `keepSmallTokens`（228 tokens），不会被 govern 折叠
- **freehand 输出治理**：`~/.freehand/config.json` 移除 `pre_bash`（ctx-route 拦截退役，不再用拦截报错让模型改走 `fhctx` 产生额外往返）；大输出改由输出治理补丁自动 context-mode（索引 + 摘录 + 句柄），失败回退截断提示；`atools fh hook ctx-route` 保留作手动诊断，post_bash 仍写失败命令台账；ADR 0044
- **门禁防旧二进制**：所有 `scripts/regress-*.py` 默认改测刚构建的 `target/release/atools`（不再用 `target/debug`，保留 `--rust-bin` / `ATOOLS_BIN` 覆盖）；`scripts/check.sh` 在行为回归前用 `cmp` 校验 `target/release/atools` 与部署态 `~/.local/bin/atools` 一致，不一致直接提示 `scripts/deploy.sh`

### 修复
- **runtime-shim**：`add` 以同目录临时文件 + 原子 `rename` 写入并固定 0755 权限，名称校验拒绝控制字符/前导点/空白；`symlink_metadata` 防止断链 symlink 被覆盖，`remove` 允许删除断链以回滚；单元与行为回归覆盖新边界

- **ctx-govern 宿主适配层共享**：`js/ctx-govern-host/`（core/ccr/policy）为 dsh 与 pi 的唯一适配源，由 `scripts/build-ctx-govern-wasm.sh` 同步到两包 `lib/shared/` 并校验一致；两包 `lib/{core,ccr,policy}` 改薄壳；ADR 0041
### 新增
- **pi 接入共享内核**：新扩展包 `pi-ctx-govern`（`~/workspace/pi-extensions` 统一仓库）内嵌 `ctx-govern-core` wasm，`context` 钩子做大工具输出无 LLM 折叠 + `snap_retrieve` 侧车回取，`session_before_compact` 用三条件 + 重武装门控 pi 原生阈值压缩；`scripts/build-ctx-govern-wasm.sh` 同步 dsh 与 pi 两个目标并分别校验；ADR 0040
- **ctx-govern-core**：上下文治理判定抽成共享 Rust 内核（阈值换算 / 三条件触发 / 重武装 / 档位判定 / 选区边界与保留预算 / 形态草图与文档判定 / 内容裁剪与折叠通知 / 折叠一次判定 / 压力比例与有效窗口 / CCR 两级阈值 / 候选输出分类次序与未治理判定 / 受保护工具名匹配 / 尾部保护区间与最近 N 保留 / 调用参数压缩 / 增长余量与 token 节省估算），freehand `fh-hook-ctx-govern` 直接依赖，dsh `dsh-compact-governor` 以 wasm 同步内嵌（`scripts/build-ctx-govern-wasm.sh` 同步产物到插件 `wasm/`，有 `wasm-opt` 时再过 `-Oz`）；内核正则用 `regex-lite`（wasm 1.2MB → 430KB），freehand 侧删掉不再需要的 `regex` / `aho-corasick` 依赖；ADR 0038
- **判定单源**：freehand `should_compact` 的三条件与档位（full/ccr/discard）判定改由内核 `tier::decide_tier` 给出原因码与档位，宿主只渲染自己的文案；形态草图/文档判定/内容形态两侧共用内核一份；`scripts/check.sh` 接入 wasm 产物与源码一致性校验；dsh `DEFAULT_CONFIG` 收成内核默认值 + 四个宿主键
### 变更
- **行为回归脚本**：`scripts/diff-*.py` 更名为 `scripts/regress-*.py`（9 个），`check.sh`、`AGENTS.md`、`CONTRIBUTING.md`、`README.md` 同步改用新名；历史 ADR 与 CHANGELOG 旧条目保留原名称；ADR 0039
- **lang**：连续漂移提醒从每步改为每 2 步（`DRIFT_ESCALATE_EVERY = 2`，先试 3 后按实测回调），保留首次最强文案与 3 步中文恢复复位；冷却期内仍判漂移并保留短英文累计，避免漏检；单测与 `scripts/diff-hooks.py` 同步冷却节奏

### 变更
- **CLI 归属**：Freehand 专用入口收敛到 `atools fh <...>`（`fh hook|govern|skills|ctx`），顶层只留共享 `shim|runtime|lang|ovm`；`~/.freehand/config.json` 活跃 hook、`~/.bash_profile` rtk-shim、`scripts/deploy.sh` 预检、帮助文本与 `scripts/diff-*.py` 同步切换；`atools fhctx` 顶层子命令退役（保留 `fhctx` argv0 硬链）；ADR 0036


### 文档
- **目录分组**：`crates/` 按 `shared/`（共享核心）与 `freehand/`（freehand 适配）分组，`atools` 为装配入口；ADR 0027（Supersedes 0025）
- **归属修正**：`fhctx` 移入 `crates/freehand/`（强绑定 `freehand mcp call` 与 `~/.freehand` 路径）；`at-core` 去掉硬编码 freehand 锁路径的 `StateLock::acquire()`，只保留 `acquire_at(&Path)`；ADR 0028（Supersedes 0027 归属清单）
- **聚焦**：`fh-hook-skill-autolink` 并入 `fh-link-agent-skills`（on_session_start 自动投影模块，同一技能投影链路）；删除已不在活跃 pre_bash 链路的遗留 `fh-hook-runtime-choice` 与 `diff-runtime-choice.py`；ADR 0032/0033
- **聚焦**：`fh-hook-output-ledger` 并入 `fh-hook-ctx-route`（`observe` 模块）——台账只被 ctx-route 读取，post_bash 记录与 pre_bash 判定同属一个决策闭环；`atools hook output-ledger` 子命令与 post_bash 入口不变；ADR 0031
- **命名**：`crates/freehand/` 下 crate 目录名与包名统一 `fh-` 前缀（`fh-hook-lang`、`fh-link-agent-skills` 等，`fhctx` 不变），`fh-hook-runtime-choice` 显式列入 workspace members；`atools` 子命令与二进制名不变；ADR 0030
- **归属复核**：`link-agent-skills` 移入 `crates/freehand/`（硬编码 `FREEHAND_HOME`/`~/.freehand/skills`，非 freehand client 直接报错）；`at-core` 会话 id 校验注释通用化；`ovm write` 路由脚本路径改用 `home()` 拼接；ADR 0029（Supersedes 0028 归属清单）

### 变更
- **hook lang / freehand**：freehand 语言漂移改由本地 `lang-pre-request` 补丁在每次模型调用前检测（`atools lang step`，状态内存），漂移时临时注入 developer note、发送后移除，不写 transcript/状态；退役 `lang-append-note` 与 `lang-silent` 补丁；`atools hook post-bash`/`post-turn` 移除 lang 段（保留 ctx-route/ctx-govern）；ADR 0035（Supersedes 0005 触发点部分）
- **语言纪律**：SSOT 语言条款收紧自检句（改为落笔与工具调用前核上一段思考、成段英文立即中文重述）并合并冗余表述；`lang-eval` 漂移提醒文案收紧（首次思考提醒保留工具输出例外与代码专名照原样锚点，连续性提醒最短化）；dsh-language-zh 同步断言与文档
- **清理**：去掉已合并/删除入口的修改过程注释；README 未纳入条目改为 `~/.freehand/patches/` 现状，移除已不存在的 freehand-parallel 路径
- **hook lang**：事件名不再白名单枚举（仅排除 `on_session_start`，其余带合法 `session` 的事件触发幂等增量检测）；Freehand 只有 bash 工具、不做 post_tool 补丁，ADR 0026（Supersedes 0024）

### 测试
- **lang**：新增 `scripts/lang-reminder-ab.py` 语言漂移提醒文案 A/B 验证脚本；ADR 0021 记录验证结论（指向元规则无增益，纯指向显著更差）

### 变更
- **shim**：恢复 `egrep`/`fgrep` 入口与改写（`egrep`→`ugrep -E`、`fgrep`→`ugrep -F`），`hook ctx-route` 删除 egrep 同族特例与专用提示，ADR 0020（Supersedes 0013）

### 修复
- **hook post-bash**：修复合并入口二次读 stdin 导致 post_bash 观测台账从未写入；`observe` 拆出 `run_event` 复用已解析事件，补合并入口回归；ADR 0034
- **lang**：短英文思考（单条低于 60/20 字母阈值）连续多步时跨步累计，达标触发漂移提醒；中文行清零累计、碎片与纯代码行不计（ADR 0022）；ADR 0023 记录不做流中拦截的评估结论
- **rtk-shell**：零参数命令不再经 `printf '%q '` 拼出空串参数（无参 `ls` 报 `ls: : No such file or directory`）；无参 `ls` 仍等价改写为 `rtk ls`，无参 `rg` 交由 `rtk rewrite` 判定回落原生

## [0.29.2] - 2026-12-28

### 重构
- **clippy**：清完其余 26 个超线函数与深嵌套（hook-ctx-govern / ovm / hook-ctx-route / hook-output-ledger / atools / fhctx），全部按语义拆分为子函数或状态结构体；`#[allow]` 存量豁免清零，ADR 0019 同步

## [0.29.1] - 2026-12-28

### 重构
- **clippy**：拆分 `fhctx::run`、`at-core::shlex::split`、`link-agent-skills::run_with` 三个热点函数

### 门禁
- **clippy**：启用规模类阈值与 lints（too_many_lines 100 行 / cognitive_complexity 25 / excessive_nesting 5 层 / too_many_arguments 7），存量带理由豁免（ADR 0019）

### 变更
- **toolchain**：Rust 工具链升级至 1.101.0（rustc/cargo 1.101.0、rustfmt 1.12.0、clippy 0.1.101），MSRV 仍为 1.90

## [0.29.0] - 2026-12-28
### 变更
- **engineering**：工程基线门禁（LICENSE、工作区 lints、MSRV 1.90、publish = false、cargo-deny、doc 门禁、CI 加固、ADR 0018）

## [0.28.2] - 2026-12-28
### 修复
- **deploy**：补齐 ovm 硬链，避免部署后 ovm 停留旧版本
- **help**：补齐帮助契约退出码并消除生产 unwrap

### 文档
- **adr**：记录 lang-eval 不引入通用语言检测库的评估
- **agents**：建立项目 AGENTS.md 与文档门禁
- **agents**：移除未门禁化的每段一行规则

## [0.28.1] - 2026-12-27
### 重构
- **lang**：移除已废弃的 base_hint 协议与 near-hint 旧兜底文案

## [0.28.0] - 2026-12-27
### 新增
- **lang**：强化抑制：强文案 + developer 角色 + 连续漂移敏感阈值

## [0.27.0] - 2026-12-27
### 新增
- **lang**：剔除技术标识符与中文句占比判定，桥失效回退 transcript

## [0.26.0] - 2026-12-27
### 新增
- **lang**：思考漂移提醒文案改为「思考过程必须中文」

## [0.25.0] - 2026-12-26
### 新增
- **lang**：漂移阈值 30%、两步才恢复、每步重提醒并精简文案

## [0.24.0] - 2026-12-26
### 新增
- **lang**：抽出跨 agent 共享语言漂移判定核心
- **hook**：post_bash 合并入口提前触发语言漂移提醒
- **lang**：共享增量状态机 lang step
- **lang**：暴露共享 lang stats 子命令
- **hook**：标记语言漂移提醒为静默渲染
- **hook**：语言漂移提醒改走 Freehand append_note 桥（无桥回退 transcript）
- **lang**：漂移提醒首次即最强文案，并区分思考漂移与结果输出漂移

### 修复
- **hook**：治理写回后同步 Freehand transcript_sha
- **hook**：连续语言漂移升级提醒而非只提醒一次
- **hook**：校准连续漂移升级节奏为首次后隔两轮
- **hook**：按每条 reasoning 逐步检测语言漂移

### 性能
- **hook**：仅读取新增 journal 字节，不扫描历史
- **lang**：降低连续漂移提醒频率与文案噪音

### 杂项
- **hook**：清理 hook-lang 增量读取后的无用代码

## [0.23.0] - 2026-12-26
### 新增
- **hook**：移除内联 Python 改道并放行有界 curl/sed 管道

### 文档
- 同步覆盖范围与 typed-decide 不迁移边界

## [0.22.0] - 2026-12-26
### 重构
- 拆分过大单文件为职责子模块

### 文档
- **adr**：记录 ovm 性能收敛

## [0.21.0] - 2026-12-26
### 测试
- **ovm**：补 fts 正则与 token 提取单测

## [0.20.0] - 2026-12-26
### 性能
- **ovm**：直连原生 ov 二进制并合并 fts grep

### 文档
- **adr**：记录 ovm 热脚本收敛进 atools

## [0.19.0] - 2026-12-26
### 修复
- **atools**：修正 ovm argv0 透传重复子命令并补回归

## [0.18.0] - 2026-12-26
### 修复
- **atools**：修正 ovm read 透传并补齐 ov 别名

## [0.17.0] - 2026-12-26
### 修复
- **ovm**：write 内部直接调用 replace::run

## [0.16.0] - 2026-12-26
### 修复
- **atools**：argv0 为 ovm 时分发到 ovm 入口

## [0.15.0] - 2026-12-26
### 新增
- **ovm**：将 ovm 热脚本收敛进 atools Rust 实现

## [0.14.0] - 2026-12-26

## [升版本至] - 2026-12-26
### 修复
- **hook-ctx-route**：egrep/fgrep 安全段放行，按 grep 同族安全性判定

## [升版本至] - 2026-12-26
### 重构
- **grep**：egrep/fgrep 移出改写范围，hook 拦截并引导 grep -E/-F

## [升版本至] - 2026-12-26
### 重构
- **cli**：去掉 egrep/fgrep 入口，交回系统原生命令

## [升版本至] - 2026-12-26
### 重构
- **cli**：规整 atools 入口为顶层分组，合并重复子命令名

### 杂项
- **deploy**：移除 find-delete-run 硬链创建（入口已删）

## [升版本至] - 2026-12-26
### 重构
- **find-to-bfs**：去掉 find-delete-run 独立入口，-delete 归一化并入 --exec

## [升版本至] - 2026-12-26
### 重构
- **find-to-bfs**：find-delete-run 并入 find-to-bfs

## [升版本至] - 2026-12-26
### 性能
- **hooks**：活跃链收缩——合并 pre_bash / post_turn 入口

## [升版本至] - 2026-12-26

## [升版本至] - 2026-12-26
### 重构
- 迁移收尾——删除原版实现，对拍转为行为回归

## [升版本至] - 2026-12-26

## [升版本至] - 2026-12-26
### 修复
- **hooks**：JS 内联脚本补无界输出判定，runtime-choice 移除 env 豁免开关

## [升版本至] - 2026-12-25
### 文档
- **contributing**：明确 semver 升版检查与部署核对流程

### 杂项
- **gate**：接入自动 semver 版本门禁到检查与部署流程

## [按] - 2026-12-25
### 新增
- 统一 Rust 工作区承载跨 agent shim 与 hook
- 承接 runtime-shim 与 rtk-shell 入口并修复契约/门禁问题
- **ctx-govern**：post_turn 上下文治理纯 Rust 化并切换活跃入口
- **hook-lang**：Rust 版思考漂移兜底 hook 接管 freehand post_turn
- **fhctx**：迁移 fhctx 前端至 Rust 并接入 atools 单一入口
- **hook-runtime-choice**：迁移 runtime-choice hook 至 Rust 并修复自助豁免

### 修复
- 功能健壮性审计与工程缺口清理
- **at-core**：execv 透传 argv 时跳过 argv[0]
- 消除对拍判据秒边界竞态并让门禁失败输出原因
- **diff**：收窄 route.py 动态加载的类型并消除常量重定义
- **ctx-route**：拦截二进制文件无界直读并同步活跃入口
- **atools**：补齐分组帮助与门禁/部署预检的新版契约

### 性能
- 采用成熟 Rust crate 并优化 hook 热路径
- 消除 unsafe/libc、收紧 release 配置并优化 hook 读盘
- 复核优化 runtime-shim 与 atools 入口并加固输入校验
- **ctx-govern**：复用成熟库并消除重复扫描，hook 28.6ms→13.5ms
- **ctx-govern**：热路径 13.5ms→11.8ms（doc 判定缓存、增量体量、预筛）
- **fhctx**：直连常驻桥 Unix socket 并以 argv0 硬链消除包装层
- **hook-runtime-choice**：放行显式解释器路径并纳入门禁

### 重构
- **parallel-patch**：收敛为薄委托并移除重复 Rust 锚点
- 移除一次性补丁的委托 crate 并直连原维护脚本

### 文档
- 明确已替换入口与未纳入边界
- 沉淀剩余入口迁移的收益与风险决策
- 沉淀入口迁移与性能判据到贡献约定
- **contributing**：调研要求覆盖重写/优化并允许薄封装免记录

### 杂项
- 忽略 IDE 本地状态目录
- 工作区版本升至 0.2.1
- 工作区版本升至 0.2.2
- **hook-lang**：near-hint 兜底文案与 SSOT 精简版同步
- **deploy**：原子部署并预检全部活跃 hook 子命令
- **check**：将部署脚本语法检查纳入门禁

### 其他
- perf+fix: 收敛策略读取、加固并发与契约、清理死代码
- perf+fix(at-core,ctx-govern): 统一高速 Python JSON 序列化、并发安全原子写与门禁并行化
