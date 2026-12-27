# 0020: 恢复 egrep / fgrep shim 入口

Supersedes [0013](0013-drop-egrep-fgrep-entries.md)。

## 背景

0013 以「实际使用为零」为由删掉 `egrep` / `fgrep` 入口并交回系统原生命令。实测缺口暴露：
误用 `fgrep` 做文本搜索时，命令不经过 PATH shim，落到 BSD grep 串行扫 3GB 目录约 22 秒；
同范围 `grep`（→ `ugrep`）约 0.13 秒。`egrep`/`fgrep` 仍被 agent 与模型习惯性写出，
与其在 `hook ctx-route` 里为它们维持同族特例与专用提示（仅 freehand 生效、且是额外维护），
不如让它们进入同一 shim 改写路径。

固定串语义不变：`fgrep` 等价 `-F`，调用方把 `\|` 写成交替时仍不匹配，这是调用方模式问题，
不是入口覆盖问题。

## 决策

- 恢复 argv0 `egrep` / `fgrep` 分发与 `atools shim egrep|fgrep` 子命令，与 `grep` 共用
  `grep-to-ugrep` 兼容层；改写规则 `egrep→ugrep -E`、`fgrep→ugrep -F`。
- 恢复 `~/.local/bin/shims/{egrep,fgrep}` 软链到 `atools`（与 `grep`/`find` 同构）。
- `hook ctx-route` 删除 `egrep_as_grep` 同族特例与专用拦截提示：`egrep`/`fgrep` 与 `grep`
  走同一改写判定（安全段放行、不安全段拦截），净减少一处特例。
- dsh 委托层 `dsh-rtk-proxy` 共用 `atools shim grep --command/--args`，随兼容层恢复即等价支持；
  其预筛正则是否包含 egrep/fgrep 不影响正确性（未预筛时 PATH shim 仍接管）。
- `diff-shim.py` 恢复 egrep/fgrep 改写与 argv0 分发行为断言；版本升至 0.30.0。
