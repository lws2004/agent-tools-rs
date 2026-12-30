# 0038: 上下文治理判定抽成共享 Rust 内核，两个宿主薄入口

状态: Accepted
日期: 2026-12-30

## 背景

freehand 的 `fh-hook-ctx-govern`（`atools fh govern` / `fh hook ctx-govern`）与 dsh 的
`dsh-compact-governor` 插件都在实现同一套触发纪律：三条件（压力门槛 / 未治理体量 /
增长步长）、重武装、相对收益闸门、紧急兜底、窗口变小预压、选区预算与守边界。
两边各写一份，阈值与边界只有靠人肉同步（dsh 侧 README 有对照表，口径已经对齐过一次）。

## 决策

- 判定内核抽成 `crates/shared/ctx-govern-core`（纯函数、无 IO、无宿主依赖）：
  配置默认值（`GovernConfig`）、阈值换算（`threshold`）、三条件判定与重武装
  （`decide`）、档位判定（`tier`，freehand 的 full/ccr/discard 口径）、压缩选区
  （`selection`，含尾部保护区间与最近 N 保留切分）、形态草图与文档判定（`sketch`）、
  摘录裁剪与折叠通知（`excerpt` / `notice`，含最小摘录预算）、
  内容块识别（`content`：图片块类型词表与内联图片判定）、候选输出分类次序（`classify`：
  已折叠 → 过小 → 低收益 → 文档豁免 → 去重 → 折叠，含未治理判定与受保护工具名匹配）、
  调用参数压缩（`args`）；JSON 键名与 dsh `DEFAULT_CONFIG` 同源。
- 两侧只保留宿主对接：会话/事件读取、tokenMeter 计价、状态容器、落盘与回取工具注册、
  执行引擎调用、各自文案渲染。判定、阈值、分类次序、裁剪与压缩规则都在内核；判定相关
  默认值（`GovernConfig`）同样单源：freehand 的 CLI 参数默认值与 dsh 的 `DEFAULT_CONFIG`
  都取自内核默认，不再各自写一份数字。
- freehand 侧 `fh-hook-ctx-govern` 直接依赖该 crate（`rlib`），阈值推导与换算委托内核。
- dsh 侧插件以 wasm 同步内嵌同一内核（`crate-type` 含 `cdylib`，`wasm` 模块用
  `wasm-bindgen` 导出 JSON 接口；产物由 `scripts/build-ctx-govern-wasm.sh` 同步到插件
  `wasm/`）。插件里的 `lib/core.js` 负责装载，`lib/policy.js` 只留宿主适配：
  配置白名单、`tokenMeter` 读数、会话级状态容器、把会话事实折算成内核入参。
- 判定不是单值而是「原因码」：内核 `tier::TierReason` 给结构化原因与档位，宿主各自
  渲染自己的文案（freehand 的中文说明逐字锁在 golden 里，dsh 的 status 文案另有格式）。
  这样改判定只改内核，改文案只改宿主。
- 形态判定与草图（`shape_sketch` / `looks_like_document` / `content_kind`）单份实体：
  freehand 与 dsh 原先各写一套，现统一到内核；草图覆盖 JSON / 代码 / 文件清单 / 测试 /
  grep 命中五类分支。形态判定不看长度（超长文档仍是文档），长度上限只约束「文档豁免」。
- 内容裁剪（`excerpt`）也归内核：`Document` 给骨架（frontmatter + `标题:` 行 + `首段:` 行）、
  `Code` 给头部、`Log` 与尾部命中信号（报错/结论/JSON 闭合）给头尾，正文总长贴满预算。
  freehand 的 `excerpt_content` 与 dsh 的 `ccrExcerpt` 共用这一份算法，差别只在通知里的
  「怎么取回」写法。
- 阈值衍生量（压力比例、封顶压力比例、有效窗口、未治理输出判定、CCR 两级阈值、
  chars→tokens 回退换算）全部收进内核：dsh 侧的 JS 只留宿主读数与状态容器，不再重算公式。
- 一次折叠收敛为内核 `fold_notice_and_body`：通知 + 正文 + 「省得够不够」判定同处。
  正文预算按字符硬约束（`budget` 含头尾之间的省略标记，正文总长恰为 budget）；日志形态
  固定取「头 8 行 + 尾 8 行」窗口（中间的重复行才是要省的），不因原文短于预算就整段保留。
- 内核正则改用 `regex-lite`（原 `regex` 带整套 Unicode/DFA 表）：wasm 产物 1.2MB → 430KB，
  有 `wasm-opt` 时再过一遍 `-Oz` 到 389KB；freehand 侧随之删掉不再使用的 `regex` /
  `aho-corasick` 直接依赖。
- 折叠通知文案统一由 `notice::FoldNotice` 生成，吸收两侧长处：给出可照抄的回取写法与
  「无损」结论、量化信息（tokens/chars/行数/草图）、裁剪模式标签，以及「不要假设内容仍在
  主上下文」的提醒。宿主只填「怎么回取」（freehand 传侧车文件路径，dsh 传
  `snap_retrieve("handle")`）。标记常量与「是否已折叠」判定同在内核，旧标记载入兼容。
- 两个宿主仍各自保留自己的薄入口与宿主语义：freehand 的 transcript 编辑、sidecar、
  中文文案；dsh 的 Cordis 插件、surface 快照、CCR 落盘与宿主压缩引擎调用。

## 为什么是 wasm 而不是子进程或 napi

- 子进程不合适：dsh 在 `agent/pre-step` 每轮调用一次，实测 `spawn atools --version`
  平均 3.45ms，会把该插件的整条链路从 0.12–0.4ms 量级放大一个数量级以上；
  且判定要读写会话级可变状态，跨进程会让状态归属错位。
- napi 不合适：要按平台出 `.node`、发布 npm 需 per-platform 包；本仓与插件仓库都是
  纯 JS / 单二进制分发，加原生构建矩阵不划算；共享的是纯函数判定，用不上免序列化收益。
- wasm 实测：原生产物 211KB，Node v26 同步调用 `decide` 约 33µs/次、选区约 27µs/次，
  每轮一次可忽略；wasm trap 只影响当前调用，不会像原生 addon 那样带崩宿主进程。
- 版本：`wasm-bindgen` / `wasm-bindgen-cli` 钉 0.2.131（与本仓 `Cargo.lock` 已有版本一致）；
  `wasm32-unknown-unknown` 目标随 `rust-toolchain.toml` 的 1.101.0 安装。

## 后果

- 阈值与触发口径只有一份实体：改内核即两端同改，`ctx-govern-core` 单测锁共享行为，
  dsh 侧 `test/core-parity.test.js` 锁 JS `DEFAULT_CONFIG` 与 Rust 默认值逐键一致。
- dsh 插件多一个构建产物（`wasm/`）与装载失败即报错的约束（不静默回退 JS 实现）。
- 复用内核的 wasm 需要 `wasm-bindgen-cli`（构建时，非运行时）；`scripts/check.sh` 已
  接入 `build-ctx-govern-wasm.sh --check`（缺少该工具时显式提示跳过），产物旧于源码即拦下。
- dsh 侧 `DEFAULT_CONFIG` 收成「内核默认值 + 四个宿主键」（落盘目录、TTL、溢出恢复），
  默认值只在内核维护一处。
