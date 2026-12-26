# 0013: 去掉 egrep / fgrep 入口

## 背景

`egrep` / `fgrep` 是 grep 的旧语法别名（`-E` 扩展正则 / `-F` 固定字符串），POSIX 已标记
废弃。atools 曾为它们建 argv0 硬链、`atools shim egrep|fgrep` 子命令与 PATH 软链
`~/.local/bin/shims/{egrep,fgrep}`，使其同样被改写为 `ugrep -E/-F`。

实际使用为零（本机仅回归/验证脚本引用），系统自带 `/usr/bin/egrep`、`/usr/bin/fgrep`
（macOS BSD grep）功能等价，删掉入口后自动回落。

## 决策

- 删除 argv0 `egrep` / `fgrep` 分发、`atools shim egrep|fgrep` 子命令与 PATH 软链。
- 保留 `grep-to-ugrep` 内部对 `egrep`/`fgrep` 的识别：`--command` 改写整条命令时仍把
  `egrep`/`fgrep` 段转为 `ugrep -E/-F`（dsh 委托层命令串）；`hook ctx-route` 仍把
  `egrep`/`fgrep` 视为 grep 家族做路由与护栏判定。
- 版本升至 0.12.0；同步 `scripts/diff-shim.py`、`verify-grep-ugrep` 与技能引用。
