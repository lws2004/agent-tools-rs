#!/usr/bin/env bash
# 原子部署 atools 与硬链入口 fhctx；切换 hook 前先验证目标二进制包含全部活跃 hook 子命令。
set -euo pipefail
cd "$(dirname "$0")/.."
USAGE='用法: scripts/deploy.sh

原子部署 atools 到 ~/.local/bin 并硬链 fhctx / ovm；切换前预检 ~/.freehand/config.json 中全部活跃 hook 子命令。

参数:
  -h, --help  显示本用法并退出 0

退出码:
  0  部署成功
  1  版本门禁、构建或活跃子命令预检失败
  2  参数错误'
case "${1:-}" in
  -h|--help)
    printf '%s\n' "$USAGE"
    exit 0
    ;;
esac
if [ "$#" -gt 0 ]; then
  printf '%s\n' "$USAGE" >&2
  exit 2
fi
./scripts/check-version.sh
cargo build --release
src="target/release/atools"
dst="$HOME/.local/bin/atools"
tmp="$(mktemp "$HOME/.local/bin/.atools.XXXXXX")"
trap 'rm -f "$tmp"' EXIT
cp "$src" "$tmp"
chmod 755 "$tmp"
# 预检：~/.freehand/config.json 中全部活跃 atools 子命令必须在候选二进制中存在
subcmds="$(jq -r '
  .hooks | to_entries[] | .value[]?
  | (if type == "object" then .command else . end)
  | select(type == "string")
  | select(test("(^|/)atools "))
  | sub("^.*(/| )atools "; "")
  | split(" ")[0:3] | join(" ")
' "$HOME/.freehand/config.json" | sort -u)"
while IFS= read -r subcmd; do
  # shellcheck disable=SC2086
  "$tmp" $subcmd -h >/dev/null 2>&1 || {
    echo "deploy: 候选二进制缺少子命令 $subcmd，中止切换" >&2
    exit 1
  }
done <<< "$subcmds"
mv -f "$tmp" "$dst"
trap - EXIT
ln -f "$dst" "$HOME/.local/bin/fhctx"
ln -f "$dst" "$HOME/.local/bin/ovm"
echo "deploy: ok ($dst, fhctx+ovm hardlinks)"
