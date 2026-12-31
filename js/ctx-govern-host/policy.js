/**
 * ctx-govern-host/policy.js —— 治理判定的宿主适配层（宿主无关部分）。
 *
 * 判定内核在 Rust 共享 crate `ctx-govern-core`（wasm，见 `core.js`）：阈值公式、三条件
 * 触发、重武装、选区边界与保留预算都由它实现。本模块只保留与宿主无关的折算：
 * 配置白名单合并、会话级状态容器、把会话事实折算成内核入参；tokenMeter 读数、
 * 落盘目录等宿主特有键由各宿主壳补。
 *
 * 本文件由 scripts/build-ctx-govern-wasm.sh 同步到宿主包 `lib/shared/`，勿手改。
 */
import {
  coreCappedPressureRatio,
  coreDecide,
  coreDefaultConfig,
  coreEffectiveWindow,
  coreIsUnmanaged,
  corePressureRatio,
  coreMarkGoverned,
  coreResolveConfig,
  coreScanNeeded,
  coreSelectBounds,
  coreSelectRange,
  coreShadowableUnmanaged,
  coreSwitchThreshold,
  coreThresholds,
} from './core.js'

/**
 * 默认门槛：判定相关键来自 Rust 共享内核（唯一实体）；宿主侧键（落盘目录、TTL、
 * 溢出恢复等）由宿主以 hostDefaults 传入并并入配置白名单。
 */
export function defaultConfig(hostDefaults = {}) {
  return Object.freeze({ ...coreDefaultConfig(), ...hostDefaults })
}

/**
 * 合并配置：只接受 内核默认键 ∪ hostDefaults 键，缺省回落默认。
 * 默认值来自内核（Rust DEFAULT），此处只做键白名单与宿主覆盖。
 */
export function resolveConfig(config = {}, hostDefaults = {}) {
  const defaults = defaultConfig(hostDefaults)
  const patch = {}
  if (config && typeof config === 'object') {
    for (const key of Object.keys(defaults)) {
      const v = config[key]
      if (v !== undefined && v !== null) patch[key] = v
    }
  }
  const resolved = coreResolveConfig(patch)
  for (const key of Object.keys(hostDefaults)) {
    resolved[key] = key in patch ? patch[key] : hostDefaults[key]
  }
  return resolved
}

/** 面向下一次请求的压力比例；缺字段返回 null。内核口径：projectedTokens 优先。 */
export function pressureRatio(pressure) {
  const r = corePressureRatio(pressure)
  return r === null || r === undefined ? null : r
}

/**
 * 模型切换压缩阈值：返回目标阈值 token；null=无需压缩。
 * 实际计算在内核 `govern_switch_threshold`（封顶窗口、重武装与开关都在那里判定）。
 */
export function switchCompactThreshold(switchTarget, targetWindow, surfaceTokens, config, currentWindow, rearmed = true) {
  if (!switchTarget) return null
  const cfg = resolveConfig(config)
  const threshold = coreSwitchThreshold({
    config: cfg,
    targetWindow: typeof targetWindow === 'number' ? targetWindow : 0,
    surfaceTokens: typeof surfaceTokens === 'number' ? surfaceTokens : -1,
    rearmed,
  })
  return threshold === null || threshold === undefined ? null : threshold
}

/** 封顶窗口压力比例（仅诊断）。 */
export function cappedPressureRatio(pressure, config) {
  if (pressureRatio(pressure) === null) return null
  const r = coreCappedPressureRatio(pressure, resolveConfig(config))
  return r === null || r === undefined ? null : r
}

/** 会话级治理状态容器：按 session id 保存（进程重启即清零）。 */
export function createState() {
  return new Map()
}

function stateOf(state, sid) {
  let s = state.get(sid)
  if (!s) {
    s = { governedPressure: 0, governedTokens: 0, governed: false, lastContextWindow: 0 }
    state.set(sid, s)
  }
  return s
}

/**
 * 某条 tool/result 是否计入「未治理输出」：
 * 正文非空、非受保护工具、且 token 超过小输出豁免。判定是宿主事实过滤，不含阈值公式。
 */
export function isUnmanaged(r, protectedTools = [], keepSmallTokens = coreDefaultConfig().keepSmallTokens, ccrExemptTools = []) {
  if (!r || typeof r.tokens !== 'number' || r.tokens <= 0) return false
  return coreIsUnmanaged(r, protectedTools, keepSmallTokens, ccrExemptTools)
}

/** 比例门槛用的有效窗口：实际窗口封顶到 referenceWindow（大窗口下门槛不线性放大）。 */
export function effectiveWindow(window, cfg) {
  return coreEffectiveWindow(Number(window) || 0, resolveConfig(cfg ?? {}))
}

/** 增长解锁门槛（token），判定与状态命令同口径。 */
export function growthThresholdFor(config, window) {
  return coreThresholds({ config: resolveConfig(config), window }).growthThreshold
}

/** 条件①压力门槛（token）：max(绝对下限, 真实窗口 × 比例)。 */
export function pressureThresholdFor(config, window) {
  return coreThresholds({ config: resolveConfig(config), window }).pressureThreshold
}

/** 选区 token 下限：摘要固定开销 / 最小削减比例，与绝对下限取大。 */
export function shadowFloor(config) {
  return coreThresholds({ config: resolveConfig(config), window: 0 }).shadowFloor
}

/** 保留 token 预算：窗口比例，并按当前 surface 用量封顶。 */
export function retainBudget(contextWindow, config, surfaceTokens) {
  return coreThresholds({
    config: resolveConfig(config),
    window: typeof contextWindow === 'number' && contextWindow > 0 ? contextWindow : 0,
    surfaceTokens: typeof surfaceTokens === 'number' ? surfaceTokens : undefined,
  }).retainBudget
}

/** CCR 摘录保留量（字符）：0 配置时按 c2 体量阈值自适应。 */
export function ccrExcerptCharsFor(config, window) {
  return coreThresholds({ config: resolveConfig(config), window }).ccrExcerptChars
}

/**
 * 三条件触发判定。状态按 sid 存在 `state` 里（Map），内核是纯函数、返回更新后的状态。
 * 返回值形状与改造前一致（shouldCompact / reason / conditions / rearmed / blocked）。
 */
export function decide({
  state,
  sid,
  pressure,
  unmanaged = [],
  totalUnmanagedTokens = 0,
  openToolCalls = false,
  config,
  ccrFolded = 0,
  shadowableTokens = null,
  surfaceTokens = null,
}) {
  const cfg = resolveConfig(config)
  const current = stateOf(state, sid)
  const verdict = coreDecide(current, {
    pressure: pressure ?? null,
    unmanaged: unmanaged.map((r) => ({ tokens: typeof r?.tokens === 'number' ? r.tokens : 0 })),
    totalUnmanagedTokens,
    openToolCalls,
    ccrFolded,
    shadowableTokens: typeof shadowableTokens === 'number' ? shadowableTokens : null,
    surfaceTokens: typeof surfaceTokens === 'number' ? surfaceTokens : null,
    config: cfg,
  })
  // 内核返回更新后的状态（缩窗水位、重武装）；写回宿主容器保持引用语义。
  if (verdict?.state) Object.assign(current, verdict.state)
  return {
    shouldCompact: Boolean(verdict.shouldCompact),
    reason: verdict.reason,
    conditions: verdict.conditions,
    rearmed: verdict.rearmed,
    blocked: verdict.blocked ?? null,
  }
}

/** 预检：本轮是否需要扫描/逐条计价未治理输出。 */
export function unmanagedScanNeeded({ state, sid, pressure, upperBoundTokens, config }) {
  const current = typeof state?.get === 'function' ? state.get(sid) : undefined
  return coreScanNeeded({
    state: current ?? null,
    pressure: pressure ?? null,
    upperBoundTokens: typeof upperBoundTokens === 'number' ? upperBoundTokens : null,
    config: resolveConfig(config),
  })
}

/** 治理成功后记录水位。 */
export function markGoverned(state, sid, pressure, totalUnmanagedTokens = 0, contextWindow) {
  const current = stateOf(state, sid)
  const updated = coreMarkGoverned({
    state: current,
    pressure: pressure ?? null,
    totalUnmanagedTokens,
    contextWindow: typeof contextWindow === 'number' ? contextWindow : null,
  })
  if (updated) Object.assign(current, updated)
  return current
}

/** 把节点的 seq 对折成布尔数组（内核按位取配对平衡与系统头）。 */
function balanceFlags(nodes, pairingBalanced) {
  return nodes.map((node) => Boolean(pairingBalanced(node.seq)))
}

/** 保护区 seq 列表：取 protectedRange.seqs。 */
function protectedSeqs(protectedRange) {
  return Array.isArray(protectedRange?.seqs) ? protectedRange.seqs : []
}

/**
 * 选区边界 `{firstIdx, keepFromIdx}`（无 `idx` 后缀的旧调用方保持原名）。
 * 边界规则由调用方给出的两个谓词折算成数组后交给内核计算。
 */
export function selectRangeBounds({ nodes, retainTokens, isSystemHead, pairingBalanced, startAfterSeq, maxShadowRatio = 1, protectedRange = null }) {
  if (!Array.isArray(nodes) || nodes.length === 0) return null
  const bounds = coreSelectBounds({
    nodes: nodes.map((n) => ({ seq: n.seq, tokens: typeof n.tokens === 'number' ? n.tokens : 0 })),
    retainTokens,
    systemHead: Boolean(isSystemHead?.(nodes[0].seq)),
    pairingBalanced: balanceFlags(nodes, pairingBalanced),
    startAfterSeq: typeof startAfterSeq === 'number' ? startAfterSeq : null,
    maxShadowRatio: maxShadowRatio > 0 ? maxShadowRatio : 1,
    protectedSeq: protectedSeqs(protectedRange),
  })
  if (!bounds) return null
  return { firstIdx: bounds.firstIdx, keepFromIdx: bounds.keepFromIdx }
}

/** 选区内可压的未治理 token 之和；全部条目没有 seq 时返回 null。 */
export function shadowableUnmanagedTokens(unmanaged, bounds, nodes) {
  if (!bounds || !Array.isArray(unmanaged) || !Array.isArray(nodes)) return null
  return coreShadowableUnmanaged({
    unmanaged: unmanaged.map((r) => ({
      tokens: typeof r?.tokens === 'number' ? r.tokens : 0,
      seq: typeof r?.seq === 'number' ? r.seq : null,
    })),
    bounds: { firstIdx: bounds.firstIdx, keepFromIdx: bounds.keepFromIdx },
    nodes: nodes.map((n) => ({ seq: n.seq, tokens: typeof n.tokens === 'number' ? n.tokens : 0 })),
  })
}

/** 压缩选区 `{start, end}`；null 表示无合法选区。 */
export function selectRange({ nodes, retainTokens, isSystemHead, pairingBalanced, startAfterSeq, minShadowTokens = 0, maxShadowRatio = 1, protectedRange = null }) {
  if (!Array.isArray(nodes) || nodes.length === 0) return null
  const range = coreSelectRange({
    nodes: nodes.map((n) => ({ seq: n.seq, tokens: typeof n.tokens === 'number' ? n.tokens : 0 })),
    retainTokens,
    systemHead: Boolean(isSystemHead?.(nodes[0].seq)),
    pairingBalanced: balanceFlags(nodes, pairingBalanced),
    startAfterSeq: typeof startAfterSeq === 'number' ? startAfterSeq : null,
    minShadowTokens,
    maxShadowRatio: maxShadowRatio > 0 ? maxShadowRatio : 1,
    protectedSeq: protectedSeqs(protectedRange),
  })
  if (!range) return null
  return { start: range.start, end: range.end }
}
