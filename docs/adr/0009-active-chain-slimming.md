# 0009: 活跃链收缩——合并 hook 进程与去除薄包装

状态: Accepted
日期: 2026-12-26

## 背景

迁移收尾（ADR 0008）后活跃链仍有若干中间层，2026-12-26 实测（macOS arm64，中位）：

| 层 | 单次耗时 | 频次 |
| --- | --- | --- |
| `pre_bash`：`ctx-route` + `runtime-choice` 两次独立进程 | 7.6 + 4.6ms | 每条 bash |
| `post_turn`：`lang` + `ctx-govern` 两次独立进程 | 4.5 + 4.5ms | 每轮 |
| `~/.freehand/skills/context-mode/scripts/fhctx`（bash 包装） | 6.2ms（bash 启动占大头） | 每次取数 |
| `wrapper info`（node 子进程，fhctx 缓存失效时） | 15.8ms | 缓存失效时 |
| `post_bash` 失败命令的 `ap check last --json` 子进程 | 21.6ms | 测试/构建族失败命令 |

## 决策

- `atools hook pre-bash`：一次进程完成 `ctx-route → runtime-choice` 两段判定（顺序与 freehand 顺序执行一致：ctx-route 先判，命中即拦并保留其台账/试探副作用；未命中再判 runtime-choice）。两个单入口保留可用（个人排障/对拍）。
- `atools hook post-turn [--apply]`：一次进程完成 `lang → ctx-govern`；语义仍是观察式、始终 exit 0。
- `~/.freehand/config.json` 的 `pre_bash` / `post_turn` 改挂合并入口（**先部署含新子命令的二进制、再切配置**——本次曾先切配置导致全部 bash 被拦，详见「教训」）。
- `~/.freehand/skills/context-mode/scripts/fhctx` 由 bash 薄包装改为指向 `~/.local/bin/fhctx`（与 `atools` 硬链、argv0 直分发）的软链。
- `hook-ctx-route` / `hook-runtime-choice` / `hook-lang` / `hook-ctx-govern` 各抽出可接收已解析事件的公开函数（`verdict` / `handle_event` / `run_event`），合并入口与单入口共用同一判定实现，避免双份逻辑。

## 后果

- `post_turn` 两个进程 10.1ms → 合并 5.0ms；`pre_bash` 约省 6ms；`scripts/fhctx` 6.17ms → 4.07ms。
- 单入口契约不变，`scripts/diff-hooks.py` 新增 `combined` 组覆盖合并入口（pre-bash 五类判定 + post-turn 漂移注入/非 post_turn/坏 stdin/--help）。
- 未纳入本次：`wrapper info` 进程内化（15.8ms，需与 wrapper 唯一源逐字段对拍）、`ap check last` 子进程（21.6ms，需确认 `~/.ap/checks/` sqlite 格式）。

## 教训：切换 hook 入口前必须先部署并预检新二进制

本次先把 `config.json` 切到新子命令、再去部署，导致已部署旧二进制不认识 `pre-bash`，所有 bash 被 unknown command 拦死，
需人工恢复。顺序必须是：`scripts/deploy.sh`（含活跃子命令预检）成功 → 再改配置 → 复跑一条命令确认。
`scripts/deploy.sh` 的预检只校验候选二进制是否含 config 中声明的子命令，若在切配置后才跑，会拿**旧**二进制对新配置预检并通过，
反而给出虚假的安全感——先切配置的窗口里没有任何防护。
