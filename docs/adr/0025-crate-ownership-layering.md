# 0025: 单 agent 资产按目录归属，工作区 crate 不按 agent 拆目录

状态: Accepted
日期: 2026-12-28

## 背景

`hook-lang` 等 crate 只服务 freehand（读 `~/.freehand` 会话与配置），`lang-eval` 等为跨 agent 共享核心。
讨论是否应把单 agent 相关资产归独立目录管理：本机资产已分（`~/.freehand` / `~/.pi` / `~/.dsh` 各 agent 独立，`~/.agents` 共享），
工作区 `crates/` 目前按能力命名，未按 agent 分组。

## 决策

1. **本机资产**：单 agent 资产留在该 agent 目录（freehand 的补丁在 `~/.freehand/patches/`，hook 配置在 `~/.freehand/config.json`），不放进 `~/.agents` 共享目录。
2. **工作区 crate**：保持按能力分层，不建 `crates/freehand/...` 这类按 agent 的目录。共享核心（`at-core`、`lang-eval`、`shell-compat`、`find-to-bfs`、`grep-to-ugrep`、`runtime-shim`、`link-agent-skills`、`ovm`、`fhctx`、`atools`）与 freehand 适配（`hook-lang`、`hook-ctx-route`、`hook-ctx-govern`、`hook-output-ledger`、`hook-rtk-shell`、`hook-runtime-choice`、`hook-skill-autolink`）的归属登记在 `README` 的「目录与归属」表；crate 头注释标明所属 agent。
3. **触发条件**：第二个 agent 的适配（如 pi/dsh hook 适配层）进入本工作区时，再按 agent 建目录并新增 ADR 记录，不提前预支迁移。

## 后果

- 不迁移现有路径、包名、脚本与 golden；归属靠 crate 分层与 README 表即可查。
- 单 agent 逻辑不得下沉到共享核心：跨 agent 判定/文案放 `lang-eval` 这类纯函数 crate，freehand 专有适配（事件、路径、状态文件）留在 `hook-*` 与本地补丁。
