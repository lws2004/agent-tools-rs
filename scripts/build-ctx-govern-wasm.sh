#!/usr/bin/env bash
# 构建 ctx-govern-core 的 wasm 产物并同步到 dsh-compact-governor 插件。
# 用法: scripts/build-ctx-govern-wasm.sh [--check]
#   --check 只校验插件内产物与当前源码构建一致（不写回）
set -euo pipefail
cd "$(dirname "$0")/.."
PLUGIN="${CTX_GOVERN_PLUGIN_DIR:-$HOME/workspace/deepseek-harness-plugins/dsh-compact-governor}"
OUT="$PLUGIN/wasm"
check=0
[ "${1:-}" = "--check" ] && check=1
command -v wasm-bindgen >/dev/null || { echo "build-wasm: 缺少 wasm-bindgen-cli（cargo install wasm-bindgen-cli --version 0.2.131 --locked）" >&2; exit 1; }
cargo build --locked --release -p ctx-govern-core --target wasm32-unknown-unknown
tmp="$(mktemp -d "${TMPDIR:-/tmp}/cgc-wasm.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
wasm-bindgen --target web --out-dir "$tmp" --out-name ctx_govern_core \
  target/wasm32-unknown-unknown/release/ctx_govern_core.wasm
# 可选二次压缩：有 wasm-opt 就过一遍 -Oz（429K → 389K）；没有就跳过，产物仍可用。
if command -v wasm-opt >/dev/null 2>&1; then
  wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int \
    --enable-sign-ext --enable-mutable-globals \
    "$tmp/ctx_govern_core_bg.wasm" -o "$tmp/ctx_govern_core_bg.wasm.opt"
  mv "$tmp/ctx_govern_core_bg.wasm.opt" "$tmp/ctx_govern_core_bg.wasm"
fi
if [ "$check" -eq 1 ]; then
  for f in ctx_govern_core.js ctx_govern_core_bg.wasm ctx_govern_core.d.ts; do
    cmp -s "$tmp/$f" "$OUT/$f" || { echo "build-wasm: $f 与当前源码不一致，请重跑 scripts/build-ctx-govern-wasm.sh" >&2; exit 1; }
  done
  echo "build-wasm: 插件产物与源码一致"
  exit 0
fi
mkdir -p "$OUT"
for f in ctx_govern_core.js ctx_govern_core_bg.wasm ctx_govern_core.d.ts; do
  cp "$tmp/$f" "$OUT/$f"
done
echo "build-wasm: 已同步到 $OUT"
