#!/usr/bin/env bash
# 版本门禁：与 scripts/release.sh 共用 scripts/release_version.py 的基线与升版规则。
set -euo pipefail
cd "$(dirname "$0")/.."
USAGE='用法: scripts/check-version.sh

版本门禁：Cargo.toml 与 Cargo.lock(atools) 版本一致；自最近一次 chore(release)
提交以来，若存在会触发发版的提交（feat|fix|perf|refactor|build）且 crates/ 非文档
路径有改动，则当前版本必须高于基线版本（规则见 scripts/release_version.py）。

退出码: 0 通过或无需升版；1 不一致或未升版；2 参数错误'
case "${1:-}" in
  -h|--help) printf '%s\n' "$USAGE"; exit 0 ;;
esac
if [ "$#" -gt 0 ]; then
  printf '%s\n' "$USAGE" >&2
  exit 2
fi
exec python3 scripts/release_version.py --check
