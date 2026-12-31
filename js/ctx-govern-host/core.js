/**
 * ctx-govern-host：共享宿主适配层（agent-tools-rs/js/ctx-govern-host，单一源码实体）。
 *
 * 本文件由 scripts/build-ctx-govern-wasm.sh 同步到各宿主包的 `lib/shared/`，
 * 勿在宿主包内手改。wasm 内核产物位于宿主包根的 `wasm/`（同一脚本同步）。
 *
 * core.js —— wasm 内核装载：同步初始化 ctx-govern-core（Rust 共享判定内核）。
 * 用 `initSync` 在模块加载期完成实例化，之后每次调用是同步的（热路径）。
 */
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { dirname, join } from 'node:path'
import {
  initSync,
  govern_decide,
  govern_default_config,
  govern_mark_governed,
  govern_resolve_config,
  govern_scan_needed,
  govern_select_bounds,
  govern_select_range,
  govern_shadowable_unmanaged,
  govern_switch_threshold,
  govern_thresholds,
  govern_shape_sketch,
  govern_looks_like_document,
  govern_content_kind,
  govern_fold_notice,
  govern_fold_body,
  govern_pressure_ratio,
  govern_capped_pressure_ratio,
  govern_effective_window,
  govern_is_unmanaged,
  govern_ccr_thresholds,
  govern_chars_to_tokens_ceil,
  govern_is_doc_exempt,
  govern_classify,
  govern_tail_protection,
  govern_recent_call_ids,
  govern_older_split,
  govern_is_protected_tool,
  govern_is_exempt_tool,
  govern_shrink_arguments,
  govern_has_args_marker,
  govern_growth_status,
  govern_tokens_saved,
  govern_is_inline_image_part,
  govern_args_default_head_chars,
  govern_args_default_keep_small_chars,
  govern_keep_recent_tool_pairs,
  govern_below_fold_payoff,
  govern_is_folded_text,
} from '../../wasm/ctx_govern_core.js'

const dir = dirname(fileURLToPath(import.meta.url))
const wasmPath = join(dir, '..', '..', 'wasm', 'ctx_govern_core_bg.wasm')

let ready = false
try {
  initSync({ module: readFileSync(wasmPath) })
  ready = true
} catch (error) {
  // 产物缺失/版本不匹配时保留可诊断错误，调用点会显式报错而非静默回退到 JS 实现。
  console.error('[ctx-govern] wasm 内核装载失败: ' + (error instanceof Error ? error.message : String(error)))
}

/** 内核是否可用。 */
export function coreReady() {
  return ready
}

function requireCore(what) {
  if (!ready) throw new Error(`ctx-govern-core wasm 未就绪（${what}）`)
}

export function coreDecide(state, input) {
  requireCore('decide')
  return govern_decide({ state, input })
}

export function coreScanNeeded(payload) {
  requireCore('scanNeeded')
  return govern_scan_needed(payload)
}

export function coreSelectBounds(input) {
  requireCore('selectBounds')
  return govern_select_bounds(input)
}

export function coreSelectRange(input) {
  requireCore('selectRange')
  return govern_select_range(input)
}

export function coreThresholds(payload) {
  requireCore('thresholds')
  return govern_thresholds(payload)
}

export function coreSwitchThreshold(payload) {
  requireCore('switchThreshold')
  return govern_switch_threshold(payload)
}

export function coreResolveConfig(patch) {
  requireCore('resolveConfig')
  return govern_resolve_config(patch)
}

export function coreDefaultConfig() {
  requireCore('defaultConfig')
  return govern_default_config()
}

export function coreShadowableUnmanaged(payload) {
  requireCore('shadowableUnmanaged')
  return govern_shadowable_unmanaged(payload)
}

export function coreMarkGoverned(payload) {
  requireCore('markGoverned')
  return govern_mark_governed(payload)
}

export function coreShapeSketch(text) {
  requireCore('shapeSketch')
  return govern_shape_sketch(text)
}

export function coreLooksLikeDocument(text) {
  requireCore('looksLikeDocument')
  return govern_looks_like_document(text)
}

export function coreContentKind(text) {
  requireCore('contentKind')
  return govern_content_kind(text)
}

export function coreFoldNotice(payload) {
  requireCore('foldNotice')
  return govern_fold_notice(payload)
}

export function coreIsFoldedText(text) {
  requireCore('isFoldedText')
  return govern_is_folded_text(text)
}

/** 折叠正文：`{ text, kind?, budget }` → `{ body, mode }`（裁剪算法在 Rust 内核）。 */
export function coreFoldBody(payload) {
  return govern_fold_body(payload)
}

/** 压力比例（projectedTokens 优先）；缺字段返回 null。 */
export function corePressureRatio(pressure) {
  return govern_pressure_ratio(pressure ?? {})
}

/** 封顶窗口压力比例（诊断）。 */
export function coreCappedPressureRatio(pressure, resolvedConfig) {
  return govern_capped_pressure_ratio({ ...(pressure ?? {}), config: resolvedConfig })
}

/** 有效窗口：实际窗口封顶到 referenceWindow。 */
export function coreEffectiveWindow(window, resolvedConfig) {
  return govern_effective_window({ window: Number(window) || 0, config: resolvedConfig })
}

/** 某条 tool/result 是否计入未治理输出（受保护/豁免工具不计）。 */
export function coreIsUnmanaged(row, protectedTools = [], keepSmallTokens, ccrExemptTools = []) {
  const payload = { tokens: row?.tokens, tool: row?.tool ?? '', protectedTools, ccrExemptTools }
  if (keepSmallTokens !== undefined) payload.keepSmallTokens = keepSmallTokens
  else payload.keepSmallTokens = coreDefaultConfig().keepSmallTokens
  return govern_is_unmanaged(payload)
}

/** CCR 两级阈值：`{ base, threshold }`（`base` 也是摘录保留量的推导基准）。 */
export function coreCcrThresholds(window, resolvedConfig) {
  return govern_ccr_thresholds({ window: Number(window) || 0, config: resolvedConfig })
}

/** 无 tokenMeter 时的 chars→tokens 回退换算（向上取整）。 */
export function coreCharsToTokensCeil(chars) {
  return Number(govern_chars_to_tokens_ceil(BigInt(Math.trunc(Number(chars) || 0))))
}

/** 文档豁免判定：文档形态且在体积上限内时不折叠。 */
export function coreIsDocExempt(text, tokens, maxTokens) {
  return govern_is_doc_exempt({ text, tokens, maxTokens })
}

/** 低收益守卫：原文不超过 keepChars×2 时不值得折叠。 */
export function coreBelowFoldPayoff(textLen, keepChars) {
  return govern_below_fold_payoff({ textLen, keepChars })
}

/** 候选输出分类次序（内核唯一实现）：返回动作名。 */
export function coreClassify(facts, limits) {
  return govern_classify({ facts, limits })
}

/** 尾部保护区间（内核唯一实现）：返回 { start, end } 或 null。 */
export function coreTailProtection(kinds) {
  return govern_tail_protection({ kinds })
}

/** 保留最近 N 个配对调用（内核唯一实现）。 */
export function coreRecentCallIds(callIds, keepRecent) {
  return govern_recent_call_ids({ callIds, keepRecent })
}

/** 保留最近 N 项的切分点（内核唯一实现）：返回「较旧部分」长度。 */
export function coreOlderSplit(total, keepRecent) {
  return govern_older_split({ total, keepRecent })
}

/** 受保护工具名匹配（内核唯一实现，含 MCP 前缀 `server__name`）。 */
export function coreIsProtectedTool(name, protectedTools) {
  return govern_is_protected_tool({ name, protectedTools })
}

/** 治理豁免工具判定（内核唯一实现）：受保护工具 ∪ CCR 豁免工具。 */
export function coreIsExemptTool(name, protectedTools = [], ccrExemptTools = []) {
  return govern_is_exempt_tool({ name, protectedTools, ccrExemptTools })
}

/** 调用参数压缩（内核唯一实现）：返回压缩后的 JSON 文本，不值得压缩返回 null。 */
export function coreShrinkArguments(raw, headChars, keepSmallChars, retrieve) {
  return govern_shrink_arguments({ raw, headChars, keepSmallChars, retrieve })
}

/** 参数文本是否已含截断标记。 */
export function coreHasArgsMarker(raw) {
  return govern_has_args_marker(raw)
}

/** 增长余量（内核唯一实现）：返回 `{ growth, remaining }`。 */
export function coreGrowthStatus(unmanagedTokens, governedTokens, threshold) {
  return govern_growth_status({ unmanagedTokens, governedTokens, threshold })
}

/** 节省的 token 估算（内核唯一实现）：`max(1, ceil(savedChars / charsPerToken))`。 */
export function coreTokensSaved(savedChars, charsPerToken) {
  return govern_tokens_saved({ savedChars, charsPerToken })
}

/** 是否「内联图片」块（内核唯一实现）。 */
export function coreIsInlineImagePart(kind, hasAttachment, hasInlinePayload) {
  return govern_is_inline_image_part({ kind, hasAttachment, hasInlinePayload })
}

/** 参数压缩默认保留头部字符数（内核常量）。 */
export const ARGS_DEFAULT_HEAD_CHARS = govern_args_default_head_chars()
/** 参数压缩默认最小体量门槛（字符，内核常量）。 */
export const ARGS_DEFAULT_KEEP_SMALL_CHARS = govern_args_default_keep_small_chars()
/** 保留最近工具对数量默认值（内核常量）。 */
export const DEFAULT_KEEP_RECENT_TOOL_PAIRS = govern_keep_recent_tool_pairs()
