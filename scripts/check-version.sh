#!/usr/bin/env bash
# 版本门禁：工作区版本与 Cargo.lock 一致，且自最近一次版本提交以来的常规提交
# 已反映到当前版本号（由 release-plz 按 conventional commits 计算）。
set -euo pipefail
cd "$(dirname "$0")/.."
USAGE='用法: scripts/check-version.sh

版本门禁：Cargo.toml 与 Cargo.lock(atools) 版本一致；自最近一次 chore(release)
提交以来，若存在会触发发版的常规提交（feat|fix|perf|refactor|build，含破坏性
标记），则当前版本必须高于基线版本（由 release-plz update 计算）。
docs/chore/style/test/ci 与纯注释改动不要求升版。

参数:
  -h, --help  显示本用法并退出 0

退出码:
  0  版本一致且满足门禁（或无需升版）
  1  版本不一致或存在未升版的行为提交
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

base="$(git --no-pager log --format=%H --grep='^chore(release)' -1 || true)"
if [ -z "$base" ]; then
  echo "check-version: 未找到版本基线提交，跳过" >&2
  exit 0
fi
base_ver="$(git show "$base:Cargo.toml" | workspace_version /dev/stdin)"
# 与 release-plz.toml 的 release_commits + 路径 diff 语义对齐：
# 需要同时存在会触发发版的常规提交，且 crates/ 自基线有改动。
# 纯注释/文档/测试若以 docs/chore/style/test/ci 提交则不触发升版。
if git --no-pager log --format=%s "$base..HEAD" \
  | grep -Eq '^(feat|fix|perf|refactor|build)(\(.+\))?(!)?: ' \
  && ! git diff --quiet "$base" -- crates ':!*.md' ':!*/doc.rs'; then
  if [ "$cur" = "$base_ver" ]; then
    echo "check-version: 自 $base ($base_ver) 以来存在行为/API 变更提交，但版本仍为 $cur" >&2
    echo "  请运行 scripts/release.sh（release-plz update）生成版本与单独提交" >&2
    git --no-pager log --oneline "$base..HEAD" --format='  %h %s' \
      --grep='^(feat|fix|perf|refactor|build)(\(.+\))?(!)?: ' >&2 || true
    exit 1
  fi
fi
