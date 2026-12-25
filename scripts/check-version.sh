#!/usr/bin/env bash
# semver 门禁：自最近一次版本提交以来 crates/ 有变更时，工作区版本必须已升级且与 Cargo.lock 一致。
set -euo pipefail
cd "$(dirname "$0")/.."

workspace_version() {
  awk '
    /^\[workspace\.package\]/ { in_ws = 1; next }
    in_ws && /^\[/ { exit }
    in_ws && /^version = "/ {
      gsub(/^version = "|"$/, "")
      print
      exit
    }
  ' "$1"
}

cur="$(workspace_version Cargo.toml)"
if [ -z "$cur" ]; then
  echo "check-version: 无法从 [workspace.package] 读取版本" >&2
  exit 1
fi
lock_ver="$(awk '/^name = "atools"/{getline; gsub(/^version = "|"$/, ""); print; exit}' Cargo.lock)"
if [ "$lock_ver" != "$cur" ]; then
  echo "check-version: Cargo.toml=$cur 与 Cargo.lock(atools)=$lock_ver 不一致，请运行 cargo check 同步锁文件" >&2
  exit 1
fi

# 以最近一次单独的版本提交为基线：其之后的任何 crates/ 改动都必须伴随下一次升版。
base="$(git --no-pager log --format=%H --grep='^chore(release)' -1 || true)"
if [ -z "$base" ]; then
  echo "check-version: 未找到版本基线提交，跳过" >&2
  exit 0
fi
base_ver="$(git show "$base:Cargo.toml" | workspace_version /dev/stdin)"
code_changed=0
if ! git diff --quiet "$base" -- crates; then code_changed=1; fi
if [ -n "$(git ls-files --others --exclude-standard -- crates)" ]; then code_changed=1; fi
if [ "$code_changed" -eq 1 ] && [ "$cur" = "$base_ver" ]; then
  echo "check-version: 自 $base ($base_ver) 以来 crates/ 有代码变更，但版本仍为 $cur" >&2
  echo "  请按 semver 单独提交版本更新（行为变更升 minor，纯修复升 patch）" >&2
  git --no-pager log --oneline "$base..HEAD" -- crates >&2 || true
  exit 1
fi
