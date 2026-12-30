/**
 * ctx-govern-host/ccr.js —— 大工具结果的无损内容回取（CCR 范式，宿主无关部分）。
 *
 * 大输出在裁剪前把原文落盘，消息上只留「短摘录 + snap_retrieve(handle)」，
 * 模型按需用 snap_retrieve 取回原文。落盘目录与取回工具定义由各宿主壳提供。
 * 本文件由 scripts/build-ctx-govern-wasm.sh 同步到宿主包 `lib/shared/`，勿手改。
 */
import { coreContentKind, coreFoldBody, coreFoldNotice, coreIsFoldedText, coreLooksLikeDocument, coreShapeSketch } from './core.js'
import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync, readdirSync, unlinkSync } from 'node:fs'
import { createHash, randomBytes } from 'node:crypto'
import { join, basename } from 'node:path'

/** 回取工具名（常驻工具面，沿用归档插件验证过的名字）。 */
export const RETRIEVE_TOOL_NAME = 'snap_retrieve'
/** 默认保留窗口：与归档插件一致，24h（覆盖模型注意到摘录→决定取回→再花一轮的时延）。 */
export const PERSIST_TTL_MS = 24 * 60 * 60 * 1000
const PERSIST_MAX_FILES = 2000
const PERSIST_CLEAN_EVERY = 25
/** 回取标记后缀：handle 被显式取回后落盘，跨进程/重启仍可识别回读结果。 */
const RETRIEVED_MARKER_SUFFIX = '.retrieved'
let persistWrites = 0

/** handle 是 6 随机字节的小写 hex，碰撞概率可忽略且比时钟短。 */
function persistName() {
  return randomBytes(6).toString('hex') + '.txt'
}

/** 已被 CCR 处理过的摘录，避免重复落盘与重复替换。 */
const CCR_MARKER = 'snap_retrieve('
export function isCCRPlaceholder(content) {
  return typeof content === 'string' && content.includes(CCR_MARKER)
}

/** 快速判断消息内容是否已是 CCR 摘录，避免为已折叠节点拼接全文。 */
export function isCCRContent(content) {
  // 折叠标记由内核定义（`[已折叠：` 与旧版 `[完整工具输出已保存：`），回取工具名另判。
  const folded = (s) => s.includes(CCR_MARKER) || coreIsFoldedText(s)
  if (typeof content === 'string') return folded(content)
  if (!Array.isArray(content)) return false
  for (const block of content) {
    if (block?.type === 'text' && typeof block.text === 'string' && folded(block.text)) return true
  }
  return false
}

/** 已落盘原文的 指纹→handle 映射：既识别回取结果，也让重复内容指回首次 handle。 */
const persistedFingerprints = new Map()
let fingerprintsDirLoaded = ''
/** 已被模型显式取回的 handle：这类结果要保留原文供当轮推理，不能再折成引用。 */
const retrievedHandles = new Set()
/** 回取标记的落盘路径。 */
function retrievedMarkerPath(handle, dir) {
  return join(dir, String(handle).toLowerCase() + RETRIEVED_MARKER_SUFFIX)
}

/** 标记 handle 已被显式取回：写盘保证重启后回读结果仍被豁免，内存 Set 仅作加速。 */
export function markRetrieved(handle, dir) {
  const key = String(handle ?? '').trim().toLowerCase()
  if (!/^[a-f0-9]{12}$/.test(key)) return
  retrievedHandles.add(key)
  try {
    mkdirSync(dir, { recursive: true })
    writeFileSync(retrievedMarkerPath(key, dir), String(Date.now()), 'utf8')
  } catch { /* 写标记失败不影响回取本身，内存 Set 仍兜住本进程 */ }
}

/**
 * 回取过的 handle 返回 true；用于区分「主动回取」与「重复产生」。
 * 内存 miss 时以落盘标记为准：重启、目录切换或缓存重建后仍不误折回读结果。
 */
export function wasRetrieved(handle, dir) {
  const key = typeof handle === 'string' ? handle.toLowerCase() : ''
  if (key.length === 0) return false
  if (retrievedHandles.has(key)) return true
  if (typeof dir !== 'string' || dir.length === 0) return false
  try {
    if (existsSync(retrievedMarkerPath(key, dir))) { retrievedHandles.add(key); return true }
  } catch { /* 标记不可读时退化为不识别，原文仍可无损取回 */ }
  return false
}

function fingerprint(text) {
  return createHash('sha1').update(String(text)).digest('hex')
}

/** 删除一个 handle 时同步清理两份缓存，避免返回指向已删文件的失效 handle。 */
function dropHandle(handle, dir) {
  for (const [fp, h] of persistedFingerprints) if (h === handle) persistedFingerprints.delete(fp)
  retrievedHandles.delete(handle)
  if (typeof dir === 'string' && dir.length > 0) {
    try { unlinkSync(retrievedMarkerPath(handle, dir)) } catch { /* 标记可能不存在 */ }
  }
}

/** 首次使用时从落盘目录重建指纹，进程重启后仍有效。 */
function ensureFingerprints(dir) {
  if (fingerprintsDirLoaded === dir) return
  fingerprintsDirLoaded = dir
  // 目录切换：旧目录指纹与取回记录都不再适用，清空避免跨目录误命中。
  persistedFingerprints.clear()
  retrievedHandles.clear()
  try {
    for (const name of readdirSync(dir)) {
      if (name.endsWith(RETRIEVED_MARKER_SUFFIX)) {
        retrievedHandles.add(basename(name, RETRIEVED_MARKER_SUFFIX))
        continue
      }
      if (!name.endsWith('.txt')) continue
      try { persistedFingerprints.set(fingerprint(readFileSync(join(dir, name), 'utf8')), basename(name, '.txt')) } catch { /* 单文件损坏跳过 */ }
    }
  } catch { /* 目录不可读时退化为不识别，不影响主流程 */ }
}

/** 命中已落盘原文时返回其首次 handle，否则 undefined；用于去重与二次折叠识别。 */
export function retrievedHandle(text, dir) {
  const target = String(dir ?? '').trim()
  if (!target) return undefined
  ensureFingerprints(target)
  const value = String(text ?? '')
  if (!value) return undefined
  return persistedFingerprints.get(fingerprint(value))
}

/** 过期清理 + 数量封顶（housekeeping 永不抛错，失败不影响主流程）。 */
function prunePersistDir(dir, ttlMs) {
  persistWrites += 1
  if (persistWrites % PERSIST_CLEAN_EVERY !== 0) return
  try {
    const now = Date.now()
    const stamped = readdirSync(dir)
      .filter((n) => n.endsWith('.txt'))
      .map((n) => { try { return { n, t: statSync(join(dir, n)).mtimeMs } } catch { return undefined } })
      .filter(Boolean)
      .sort((a, b) => a.t - b.t)
    const survivors = []
    for (const entry of stamped) {
      if (ttlMs > 0 && now - entry.t > ttlMs) {
        try { unlinkSync(join(dir, entry.n)); dropHandle(basename(entry.n, '.txt'), dir) } catch { /* already gone */ }
      } else survivors.push(entry)
    }
    if (survivors.length <= PERSIST_MAX_FILES) return
    for (const entry of survivors.slice(0, survivors.length - PERSIST_MAX_FILES)) {
      try { unlinkSync(join(dir, entry.n)); dropHandle(basename(entry.n, '.txt'), dir) } catch { /* already gone */ }
    }
  } catch { /* housekeeping must never fail the shape pass */ }
}

/**
 * 落盘原文，返回 12 位 hex handle；失败返回 undefined（调用方应放弃 CCR，不替换）。
 */
export function persistFullText(text, dir, ttlMs = PERSIST_TTL_MS) {
  const target = String(dir ?? '').trim()
  if (!target) return undefined
  try {
    mkdirSync(target, { recursive: true })
    const file = join(target, persistName())
    writeFileSync(file, String(text ?? ''), 'utf8')
    persistedFingerprints.set(fingerprint(String(text ?? '')), basename(file, '.txt'))
    prunePersistDir(target, ttlMs)
    return basename(file, '.txt') // handle = 文件名去掉 .txt
  } catch {
    return undefined
  }
}

/** 把 message.content（string 或 parts）里的文本拼出来。 */
export function collectText(content) {
  if (typeof content === 'string') return content
  if (!Array.isArray(content)) return ''
  const parts = []
  for (const block of content) {
    if (!block || typeof block !== 'object') continue
    if (block.type === 'text' && typeof block.text === 'string') parts.push(block.text)
    else if (block.type === 'tool-result' && Array.isArray(block.content)) parts.push(collectText(block.content))
  }
  return parts.filter(Boolean).join('\n')
}

/** 结构草图：由 Rust 共享内核给出（阈值/形态词表与 freehand 同源）。 */
export function shapeSketch(text) {
  return coreShapeSketch(String(text ?? ''))
}

/** 文档判定：由 Rust 共享内核给出（与 freehand 同一套判据）。 */
export function looksLikeDocument(text) {
  return coreLooksLikeDocument(String(text ?? ''))
}

/** 生成内容感知摘录：裁剪形态由内核决定（文档骨架 / 头尾 / 头部），此处只拼通知与正文。 */
export function ccrExcerpt(fullText, handle, originalTokens, maxChars = 1200) {
  const full = String(fullText ?? '')
  const kind = coreContentKind(full)
  // 最小预算（200 字符）由内核 fold_body 统一 clamp，宿主不再自行兜底。
  const { body, mode } = coreFoldBody({ text: full, kind, budget: maxChars })
  const notice = coreFoldNotice({
    tokens: originalTokens,
    chars: full.length,
    mode,
    retrieve: `直接用 ${RETRIEVE_TOOL_NAME}("${handle}") 取回完整原文`,
    sketch: shapeSketch(full),
  })
  return notice + '\n' + body
}

/** 重复内容/回取结果的短引用折叠：原文未变，仍可按首次 handle 无损取回。 */
export function ccrReference(handle, originalTokens, chars) {
  return coreFoldNotice({
    tokens: originalTokens,
    chars,
    duplicate: true,
    retrieve: `需要完整原文用 ${RETRIEVE_TOOL_NAME}("${handle}") 取回`,
  })
}

/** 按 handle 取回落盘原文；过期/未知 handle 返回可读原因文本（不抛错）。 */
export function retrieveHandle(handle, dir, ttlMs = PERSIST_TTL_MS) {
  const target = String(dir ?? '').trim()
  const key = String(handle ?? '').trim().toLowerCase()
  if (!target) return `${RETRIEVE_TOOL_NAME}: 未配置落盘目录`
  if (!/^[a-f0-9]{12}$/.test(key)) return `${RETRIEVE_TOOL_NAME}: 无效 handle`
  try {
    const file = join(target, key + '.txt')
    const s = statSync(file)
    if (ttlMs > 0 && Date.now() - s.mtimeMs > ttlMs) return `${RETRIEVE_TOOL_NAME}: 已过期`
    markRetrieved(key, target)
    return readFileSync(file, 'utf8')
  } catch {
    return `${RETRIEVE_TOOL_NAME}: 未找到该 handle`
  }
}
