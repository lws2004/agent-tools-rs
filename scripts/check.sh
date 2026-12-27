#!/usr/bin/env bash
# 本地与 CI 同口径门禁：fmt / clippy / test / release build
set -euo pipefail
cd "$(dirname "$0")/.."
bash -n scripts/deploy.sh
bash -n scripts/check-version.sh
./scripts/check-version.sh
python3 scripts/check-docs.py
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
if [ -x "$HOME/.agents/scripts/ap-run-check" ]; then
  "$HOME/.agents/scripts/ap-run-check" cargo test --workspace
else
  cargo test --workspace
fi
cargo build
cargo build --release
# 各差分脚本使用独立临时 HOME/PATH，并行执行缩短门禁耗时。
log_dir="$(mktemp -d "${TMPDIR:-/tmp}/atools-diff.XXXXXX")"
trap 'rm -rf "$log_dir"' EXIT
pids=()
scripts=()
for s in scripts/diff-*.py; do
  log="$log_dir/$(basename "$s").log"
  python3 "$s" > "$log" 2>&1 &
  pids+=("$!")
  scripts+=("$s")
done
status=0
for i in "${!pids[@]}"; do
  log="$log_dir/$(basename "${scripts[$i]}").log"
  if ! wait "${pids[$i]}"; then
    printf '差分对拍失败: %s\n' "${scripts[$i]}" >&2
    cat "$log" >&2
    status=1
  fi
done
[ "$status" -eq 0 ]
