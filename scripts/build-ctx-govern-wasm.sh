#!/usr/bin/env bash
# 构建 ctx-govern-core 的 wasm 产物并同步共享宿主适配层（js/ctx-govern-host）到各宿主包
# （dsh 插件、pi 扩展的 lib/shared/）。
# 用法: scripts/build-ctx-govern-wasm.sh [--check]
#   --check 只校验各包内产物与当前源码构建一致（不写回）
set -euo pipefail
cd "$(dirname "$0")/.."
DSH_PLUGIN="${CTX_GOVERN_PLUGIN_DIR:-$HOME/workspace/deepseek-harness-plugins/dsh-compact-governor}"
PI_PLUGIN="${CTX_GOVERN_PI_PLUGIN_DIR:-$HOME/workspace/pi-extensions/pi-ctx-govern}"
TARGETS=("$DSH_PLUGIN/wasm" "$PI_PLUGIN/wasm")
SHARED_SRC="js/ctx-govern-host"
SHARED_TARGETS=("$DSH_PLUGIN/lib/shared" "$PI_PLUGIN/lib/shared")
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
shared_files=$(cd "$SHARED_SRC" && ls *.js)
if [ "$check" -eq 1 ]; then
  for out in "${TARGETS[@]}"; do
    for f in ctx_govern_core.js ctx_govern_core_bg.wasm ctx_govern_core.d.ts; do
      cmp -s "$tmp/$f" "$out/$f" || { echo "build-wasm: $out/$f 与当前源码不一致，请重跑 scripts/build-ctx-govern-wasm.sh" >&2; exit 1; }
    done
  done
  for out in "${SHARED_TARGETS[@]}"; do
    for f in $shared_files; do
      cmp -s "$SHARED_SRC/$f" "$out/$f" || { echo "build-wasm: $out/$f 与 $SHARED_SRC 不一致，请重跑 scripts/build-ctx-govern-wasm.sh" >&2; exit 1; }
    done
    extra=$(cd "$out" 2>/dev/null && ls *.js | grep -vxF "$(printf '%s\n' $shared_files)" || true)
    [ -z "$extra" ] || { echo "build-wasm: $out 有源码外的残留文件: $extra" >&2; exit 1; }
  done
  echo "build-wasm: 各宿主包产物与源码一致"
  exit 0
fi
for out in "${TARGETS[@]}"; do
  mkdir -p "$out"
  for f in ctx_govern_core.js ctx_govern_core_bg.wasm ctx_govern_core.d.ts; do
    cp "$tmp/$f" "$out/$f"
  done
  echo "build-wasm: 已同步到 $out"
done
for out in "${SHARED_TARGETS[@]}"; do
  mkdir -p "$out"
  rm -f "$out"/*.js
  for f in $shared_files; do cp "$SHARED_SRC/$f" "$out/$f"; done
  echo "build-wasm: 已同步共享适配层到 $out"
done
