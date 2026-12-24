#!/usr/bin/env bash
# native-shim.sh —— 让 PATH 前置目录直接指向包的**原生二进制**，跳过 node/bun 包装器。
#
# 背景:codex、jscpd 这类包的 bin 只是包装器(node 加载 → spawn 原生进程),
#       直调原生能省掉整层运行时启动。实测 codex 48ms→11.4ms、jscpd 62.7ms→10.9ms。
# 与 bun-shim.sh 的分工:
#   bun-shim.sh    -> 纯 JS 包,把解释器从 node 换成 bun
#   native-shim.sh -> 自带原生二进制的包,跳过包装器直接 exec 原生
#
# 用法:
#   native-shim.sh add <name> <native-binary>   建 shim(默认目录 ~/.local/bin)
#   native-shim.sh remove <name>                删 shim(回滚)
#   native-shim.sh list                         列出所有 native shim
#   native-shim.sh check                        检查 PATH 顺序能否遮蔽
set -euo pipefail

SHIM_DIR="${NATIVE_SHIM_DIR:-$HOME/.local/bin}"
MARK="native-shim"

usage() { sed -n '3,16p' "$0" | sed 's/^# \{0,1\}//'; exit "${1:-0}"; }

cmd_add() {
  local name="${1:-}" entry="${2:-}"
  [ -n "$name" ] && [ -n "$entry" ] || { echo "用法: native-shim.sh add <name> <native-binary>" >&2; exit 1; }
  [ -f "$entry" ] || { echo "错误:原生二进制不存在: $entry" >&2; exit 1; }
  [ -x "$entry" ] || { echo "错误:目标不可执行: $entry" >&2; exit 1; }
  mkdir -p "$SHIM_DIR"
  local f="$SHIM_DIR/$name"
  if [ -e "$f" ] && ! grep -q "$MARK" "$f" 2>/dev/null; then
    echo "错误:$f 已存在且不是本工具生成的 shim,拒绝覆盖" >&2; exit 1
  fi
  cat > "$f" <<EOF
#!/bin/sh
# $MARK: $name — 直调原生二进制,跳过 node/bun 包装器;删除本文件即回滚
# 入口: $entry
# 生成: $(date '+%Y-%m-%d %H:%M')
exec "$entry" "\$@"
EOF
  chmod +x "$f"
  echo "已建立 native shim: $f -> $entry"
}

cmd_remove() {
  local f="$SHIM_DIR/${1:-}"
  if [ ! -e "$f" ]; then echo "未找到: $f"; exit 0; fi
  if ! grep -q "$MARK" "$f" 2>/dev/null; then
    echo "拒绝删除:$f 不是本工具生成的 shim" >&2; exit 1
  fi
  rm -f "$f"
  echo "已删除 shim(回滚完成): $f"
}

cmd_list() {
  local found=0
  for f in "$SHIM_DIR"/*; do
    [ -f "$f" ] || continue
    grep -q "^# $MARK:" "$f" 2>/dev/null || continue
    printf '%s\n' "$(basename "$f")  ->  $(grep -m1 '^# 入口:' "$f" | sed 's/^# 入口: //')"
    found=1
  done
  [ "$found" = 1 ] || echo "(无 native shim 位于 $SHIM_DIR)"
}

cmd_check() {
  local shim_pos bun_pos
  shim_pos=$(printf '%s' "$PATH" | tr ':' '\n' | grep -n -x "$SHIM_DIR" | head -1 | cut -d: -f1)
  bun_pos=$(printf '%s' "$PATH" | tr ':' '\n' | grep -n -x "$HOME/.bun/bin" | head -1 | cut -d: -f1)
  echo "shim 目录 $SHIM_DIR 位于 PATH 第 ${shim_pos:-未找到} 位"
  echo "bun  目录 $HOME/.bun/bin 位于 PATH 第 ${bun_pos:-未找到} 位"
  if [ -n "$shim_pos" ] && [ -n "$bun_pos" ] && [ "$shim_pos" -lt "$bun_pos" ]; then
    echo "结论:顺序正确,shim 能遮蔽 ~/.bun/bin 的 symlink"
  else
    echo "结论:顺序不满足遮蔽条件,shim 不会生效" >&2; exit 1
  fi
}

case "${1:-}" in
  add)    shift; cmd_add "$@" ;;
  remove) shift; cmd_remove "$@" ;;
  list)   cmd_list ;;
  check)  cmd_check ;;
  *)      usage 0 ;;
esac
