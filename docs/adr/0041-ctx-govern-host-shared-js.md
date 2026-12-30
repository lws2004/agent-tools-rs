# 0041: ctx-govern 宿主适配层抽成共享 JS 源，dsh 与 pi 各留薄壳

状态: Accepted
日期: 2026-12-30

## 背景

ADR 0038 把上下文治理判定抽成共享 Rust 内核 `ctx-govern-core`，ADR 0040 让 pi 经 wasm 接入。
内核之外，dsh 与 pi 在宿主侧各复制了一份适配层：`lib/core.js`（wasm 封装）、`lib/ccr.js`
（大输出落盘/指纹/回取/摘录组装）、`lib/policy.js`（配置白名单、状态容器、判定与选区折算），
函数同名同语义，改一处要同步改两处。

## 决策

- 宿主无关适配层收进本仓库 `js/ctx-govern-host/`（`core.js`、`ccr.js`、`policy.js`），单一源码实体。
- `scripts/build-ctx-govern-wasm.sh` 与 wasm 产物一并同步到 dsh 插件与 pi 扩展的 `lib/shared/`；
  产物不入库（宿主包 `.gitignore` 排除），`--check` 校验两包与源码逐文件一致，已入 `scripts/check.sh`。
- 各宿主 `lib/{core,ccr,policy}` 变薄壳：重导出共享层，只保留宿主差异——
  dsh：默认落盘目录、tokenMeter 窗口读数、回取工具定义、宿主配置键（溢出恢复/落盘目录/TTL）；
  pi：默认落盘目录、状态文件与观测台账、配置读取、签名兼容包装。
- freehand 侧继续直接用 Rust 内核，不引入 JS 层。

## 影响

- 判定、摘录、落盘/回取、选区折算的改动只改 `js/ctx-govern-host/` 一处；宿主壳只留差异与薄包装。
- 同步布局固定为「宿主包 `lib/shared/*.js` + 包根 `wasm/`」，共享 `core.js` 以
  `../../wasm/` 定位产物。
- pi 侧 `tsconfig.json` 开 `allowJs` 以从共享 JS 推断类型；`coreIsUnmanaged` 等签名差异在 pi 壳做兼容包装。
