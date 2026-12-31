#!/usr/bin/env bash
# 计算并写入工作区下一版本（与 check-version.sh 共用 scripts/release_version.py 规则）。
set -euo pipefail
cd "$(dirname "$0")/.."
exec python3 scripts/release_version.py --apply
