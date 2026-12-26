# 0013: 去掉 egrep / fgrep 入口

## 背景

`egrep` / `fgrep` 是 grep 的旧语法别名（`-E` 扩展正则 / `-F` 固定字符串），POSIX 已标记
废弃。atools 曾为它们建 argv0 硬链、`atools shim egrep|fgrep` 子命令与 PATH 软链
`~/.local/bin/shims/{egrep,fgrep}`，使其同样被改写为 `ugrep -E/-F`。

实际使用为零（本机仅回归/验证脚本引用），系统自带 `/usr/bin/egrep`、`/usr/bin/fgrep`
（macOS BSD grep）功能等价，删掉入口后自动回落。

## 决策

- 删除 argv0 `egrep` / `fgrep` 分发、`atools shim egrep|fgrep` 子命令与 PATH 软链。
- `grep-to-ugrep` 同步去掉 `egrep`/`fgrep` 识别：`--command`/`--args` 遇 `egrep`/`fgrep`
  一律透传（exit 1），与直接执行系统原生命令一致，消除「经 dsh 委托层走 ugrep、直接敲走
  BSD grep」的双路径差异；dsh 委托层预筛也只匹配 `grep`。
- `hook ctx-route` 仍把 `egrep`/`fgrep` 视为 grep 家族，按「首词换成 grep 后的同族安全性」
  判定：安全段放行（与 grep 一致，零额外摩擦，交回系统原生命令执行），不安全段（如 `-P`）
  拦截并提示改用 `grep -E/-F` 或 `ugrep -E/-F`。
- 版本升至 0.13.1；同步 `scripts/diff-shim.py`、`verify-grep-ugrep`、dsh-rtk-proxy 测试与技能引用。
