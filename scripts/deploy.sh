#!/usr/bin/env bash
# 原子部署 atools 与硬链入口 fhctx；切换 hook 前先验证目标二进制包含全部活跃 hook 子命令。
# 用法: scripts/deploy.sh
set -euo pipefail
cd "$(dirname "$0")/.."
./scripts/check-version.sh
if [ "$#" -gt 0 ]; then
  printf "用法: scripts/deploy.sh\n" >&2
  exit 2
fi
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
  | split(" ")[0:2] | join(" ")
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
# find-to-bfs 把 -delete 改写为 find-delete-run：以 argv0 硬链提供稳定入口。
mkdir -p "$HOME/.local/bin/shims"
ln -f "$dst" "$HOME/.local/bin/shims/find-delete-run"
echo "deploy: ok ($dst, fhctx + shims/find-delete-run hardlink)"
