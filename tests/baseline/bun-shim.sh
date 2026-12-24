#!/usr/bin/env bash
# bun 运行时 shim 管理(零改源码,让 bun 接管 node-shebang CLI)
#
# 原理:在内核读 shebang 之前拦截——把同名 shim 放在 PATH 更前的目录,
#       它 exec bun <真实入口> "$@";包目录一个字节都不动。
# 回滚:删除 shim 文件即恢复(后面 ~/.bun/bin 的 symlink 自动接管)。
#
# 用法:
#   bun-shim.sh add <name> <entry-js>   建 shim(默认目录 ~/.local/bin)
#   bun-shim.sh remove <name>           删 shim(回滚)
#   bun-shim.sh list                    列出所有 shim
#   bun-shim.sh check                   检查 PATH 顺序是否满足遮蔽条件
set -euo pipefail

SHIM_DIR="${BUN_SHIM_DIR:-$HOME/.local/bin}"
MARK="bun-shim"

usage() { sed -n '3,12p' "$0" | sed 's/^# \{0,1\}//'; exit "${1:-0}"; }

cmd_add() {
  local name="$1" entry="$2"
  [ -f "$entry" ] || { echo "错误:入口文件不存在: $entry" >&2; exit 1; }
  mkdir -p "$SHIM_DIR"
  local f="$SHIM_DIR/$name"
  if [ -e "$f" ] && ! grep -q "^# $MARK:" "$f" 2>/dev/null; then
    echo "错误:$f 已存在且不是本工具生成的 shim,拒绝覆盖" >&2; exit 1
  fi
  cat > "$f" <<EOF
#!/bin/sh
# $MARK: $name — 强制用 bun 运行(零改源码);删除本文件即回滚到 node 运行时
# 入口: $entry
# 生成: $(date '+%Y-%m-%d %H:%M')
exec bun "$entry" "\$@"
EOF
  chmod +x "$f"
  echo "已建立 shim: $f -> bun $entry"
}

cmd_remove() {
  local f="$SHIM_DIR/$1"
  if [ ! -e "$f" ]; then echo "未找到: $f"; exit 0; fi
  if ! grep -q "^# $MARK:" "$f" 2>/dev/null; then
    echo "拒绝删除:$f 不是本工具生成的 shim" >&2; exit 1
  fi
  rm -f "$f"
  echo "已删除 shim(回滚完成): $f"
}

cmd_list() {
  local found=0
  for f in "$SHIM_DIR"/*; do
    [ -f "$f" ] || continue
    if grep -q "^# $MARK:" "$f" 2>/dev/null; then
      printf '%s\n' "$(basename "$f")  ->  $(grep -m1 '^# 入口:' "$f" | sed 's/^# 入口: //')"
      found=1
    fi
  done
  [ "$found" = 1 ] || echo "(无 shim 位于 $SHIM_DIR)"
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
