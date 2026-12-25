#!/usr/bin/env bash
# 本地与 CI 同口径门禁：fmt / clippy / test / release build
set -euo pipefail
cd "$(dirname "$0")/.."
bash -n scripts/deploy.sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
if [ -x "$HOME/.agents/scripts/ap-run-check" ]; then
  "$HOME/.agents/scripts/ap-run-check" cargo test --workspace
else
  cargo test --workspace
fi
cargo build
cargo build --release
for s in scripts/diff-*.py; do
  out=$(python3 "$s" 2>&1) || { printf '%s\n' "$out"; exit 1; }
done
