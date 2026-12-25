#!/usr/bin/env bash
# 原子部署 atools 与硬链入口 fhctx；切换 hook 前先验证目标二进制包含全部活跃 hook 子命令。
# 用法: scripts/deploy.sh [release|debug]
set -euo pipefail
cd "$(dirname "$0")/.."
mode="${1:-release}"
cargo build --release
src="target/release/atools"
dst="$HOME/.local/bin/atools"
tmp="$(mktemp "$HOME/.local/bin/.atools.XXXXXX")"
trap 'rm -f "$tmp"' EXIT
cp "$src" "$tmp"
chmod 755 "$tmp"
# 预检：~/.freehand/config.json 中全部 atools hook 子命令必须在候选二进制中存在
for cmd in $(jq -r '.hooks | to_entries[] | .value[]? | select(type == "object") | .command | select(type == "string" and startswith("/") and contains("atools hook")) | split(" ")[2]' "$HOME/.freehand/config.json" | sort -u); do
  printf '{"command":"jq -n 1"}' | "$tmp" hook "$cmd" >/dev/null 2>&1 || {
    echo "deploy: 候选二进制缺少 hook 子命令 $cmd，中止切换" >&2
    exit 1
  }
done
mv -f "$tmp" "$dst"
trap - EXIT
ln -f "$dst" "$HOME/.local/bin/fhctx"
echo "deploy: ok ($dst, fhctx hardlink)"
