#!/usr/bin/env bash
# 本地与 CI 同口径门禁：版本 / 文档 / fmt / clippy / test / doc / build / release build / 依赖审计 / 行为回归
set -euo pipefail
cd "$(dirname "$0")/.."
USAGE='用法: scripts/check.sh

本地与 CI 同口径门禁：版本 / 文档 / fmt / clippy / test / doc / build / release build / cargo-deny / 行为回归。

参数:
  -h, --help  显示本用法并退出 0

退出码:
  0  全部门禁通过
  1  任一检查或行为回归失败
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
bash -n scripts/deploy.sh
bash -n scripts/check-version.sh
bash -n scripts/release.sh
./scripts/check-version.sh
python3 scripts/check-docs.py
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
cargo build --locked
cargo build --locked --release
if ! command -v cargo-deny >/dev/null 2>&1; then
  echo 'check: 缺少 cargo-deny（安装: brew install cargo-deny 或 cargo install cargo-deny --locked）' >&2
  exit 1
fi
cargo deny check
# 内核 wasm 产物须与当前源码一致：产物旧但能装载时 dsh 侧会静默用旧判定。
if command -v wasm-bindgen >/dev/null 2>&1; then
  ./scripts/build-ctx-govern-wasm.sh --check
else
  echo 'check: 跳过 wasm 产物校验（缺少 wasm-bindgen-cli：cargo install wasm-bindgen-cli --version 0.2.131 --locked）'
fi
# 本机部署态二进制必须与刚构建的 release 产物一致，防止回归/生产用旧二进制（哈希比对，非仅版本号）。
# CI runner 无部署态，跳过；行为回归仍统一测 target/release/atools。
if [ -f "$HOME/.local/bin/atools" ] && ! cmp -s target/release/atools "$HOME/.local/bin/atools"; then
  echo 'check: ~/.local/bin/atools 与 target/release/atools 不一致，先运行 scripts/deploy.sh' >&2
  exit 1
fi
# 各行为回归脚本使用独立临时 HOME/PATH，并行执行缩短门禁耗时。
log_dir="$(mktemp -d "${TMPDIR:-/tmp}/atools-diff.XXXXXX")"
trap 'rm -rf "$log_dir"' EXIT
pids=()
scripts=()
for s in scripts/regress-*.py; do
  log="$log_dir/$(basename "$s").log"
  python3 "$s" > "$log" 2>&1 &
  pids+=("$!")
  scripts+=("$s")
done
status=0
for i in "${!pids[@]}"; do
  log="$log_dir/$(basename "${scripts[$i]}").log"
  if ! wait "${pids[$i]}"; then
    printf '行为回归失败: %s\n' "${scripts[$i]}" >&2
    cat "$log" >&2
    status=1
  fi
done
[ "$status" -eq 0 ]
