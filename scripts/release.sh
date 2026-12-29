#!/usr/bin/env bash
# 按 conventional commits 计算工作区下一版本（release-plz update），供单独版本提交使用。
set -euo pipefail
cd "$(dirname "$0")/.."
if ! command -v release-plz >/dev/null 2>&1; then
  echo 'release: 缺少 release-plz（安装: cargo install release-plz --locked）' >&2
  exit 1
fi
# git_only 模式下 release-plz 从 git tag 重建基线；首次接入无 tag 时，
# 采用 Cargo.toml 当前版本作为基线，仅应用基线之后的常规提交。
base_ver="$(awk '
  /^\[workspace\.package\]/ { in_ws = 1; next }
  in_ws && /^\[/ { exit }
  in_ws && /^version = "/ { gsub(/^version = "|"$/, ""); print; exit }
' Cargo.toml)"
if [ -z "$(git tag -l 'atools-v*')" ]; then
  base_commit="$(git --no-pager log --format=%H --grep="^chore(release): $base_ver$" -1)"
  if [ -z "$base_commit" ]; then
    echo "release: 找不到版本基线提交 chore(release): $base_ver，中止" >&2
    exit 1
  fi
  echo "release: 未发现 atools-v* 基线 tag，在 $base_commit 创建 atools-v$base_ver 后由 release-plz 计算下一版本" >&2
  git tag "atools-v$base_ver" "$base_commit"
fi
release-plz update --allow-dirty
new_ver="$(awk '
  /^\[workspace\.package\]/ { in_ws = 1; next }
  in_ws && /^\[/ { exit }
  in_ws && /^version = "/ { gsub(/^version = "|"$/, ""); print; exit }
' Cargo.toml)"
echo "release: 工作区版本现为 $new_ver（请检查 Cargo.toml / Cargo.lock 后单独提交 chore(release): $new_ver 与 tag atools-v$new_ver）"
