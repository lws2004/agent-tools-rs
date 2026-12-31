//! wasm-bindgen 导出层：JSON 进、JSON 出，供 dsh 侧同步内嵌调用。
//!
//! 只做序列化与转发；判定语义全部在 `decide` / `selection` / `threshold`。

use crate::config::GovernConfig;
use crate::decide::{
    decide, mark_governed, unmanaged_scan_needed, DecideInput, GovernState, Pressure,
};
use crate::selection::{
    select_range, select_range_bounds, shadowable_unmanaged_tokens, Bounds, Node, SelectInput,
};
use crate::threshold::{
    ccr_excerpt_chars, growth_threshold, pressure_threshold, retain_budget, shadow_floor,
    switch_compact_threshold,
};
use serde_json::Value;
use wasm_bindgen::prelude::*;

fn parse<T: serde::de::DeserializeOwned>(value: &JsValue, what: &str) -> Result<T, JsError> {
    let text = js_sys::JSON::stringify(value)
        .map_err(|_| JsError::new(&format!("{what}: 无法序列化入参")))?
        .as_string()
        .ok_or_else(|| JsError::new(&format!("{what}: 入参不是 JSON 值")))?;
    serde_json::from_str(&text).map_err(|e| JsError::new(&format!("{what}: {e}")))
}

/// 取对象字段；缺失返回 undefined。
fn field(obj: &JsValue, key: &str) -> JsValue {
    js_sys::Reflect::get(obj, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

/// 字段存在且非 null。
fn present(obj: &JsValue, key: &str) -> bool {
    let v = field(obj, key);
    !v.is_undefined() && !v.is_null()
}

fn number(obj: &JsValue, key: &str) -> Option<f64> {
    field(obj, key).as_f64()
}

fn boolean(obj: &JsValue, key: &str) -> Option<bool> {
    field(obj, key).as_bool()
}

fn require_object<'a>(value: &'a JsValue, what: &str) -> Result<&'a JsValue, JsError> {
    if value.is_object() {
        Ok(value)
    } else {
        Err(JsError::new(&format!("{what}: 入参须为对象")))
    }
}

fn emit<T: serde::Serialize>(value: &T) -> Result<JsValue, JsError> {
    let text =
        serde_json::to_string(value).map_err(|e| JsError::new(&format!("序列化失败: {e}")))?;
    js_sys::JSON::parse(&text).map_err(|_| JsError::new("返回值无法转成 JS 值"))
}

/// 三条件判定：入参 `{ state, input }`，返回 Verdict（含更新后的 state）。
#[wasm_bindgen]
pub fn govern_decide(payload: JsValue) -> Result<JsValue, JsError> {
    let obj = require_object(&payload, "decide")?;
    let state: GovernState = if present(obj, "state") {
        parse(&field(obj, "state"), "state")?
    } else {
        GovernState::default()
    };
    let input: DecideInput = parse(&field(obj, "input"), "input")?;
    emit(&decide(&state, &input))
}

/// 预检：本轮是否需要扫描未治理输出。
#[wasm_bindgen]
pub fn govern_scan_needed(payload: JsValue) -> Result<JsValue, JsError> {
    let obj = require_object(&payload, "scanNeeded")?;
    let state: Option<GovernState> = if present(obj, "state") {
        Some(parse(&field(obj, "state"), "state")?)
    } else {
        None
    };
    let pressure: Option<Pressure> = if present(obj, "pressure") {
        Some(parse(&field(obj, "pressure"), "pressure")?)
    } else {
        None
    };
    let upper: Option<i64> = number(obj, "upperBoundTokens").map(|f| f as i64);
    let cfg: GovernConfig = if present(obj, "config") {
        parse(&field(obj, "config"), "config")?
    } else {
        GovernConfig::default()
    };
    let needed = unmanaged_scan_needed(state.as_ref(), pressure.as_ref(), upper, &cfg);
    Ok(JsValue::from_bool(needed))
}

/// 选区边界：入参 SelectInput，返回 `{firstIdx, keepFromIdx}` 或 null。
#[wasm_bindgen]
pub fn govern_select_bounds(input: JsValue) -> Result<JsValue, JsError> {
    let parsed: SelectInput = parse(&input, "selectBounds")?;
    match select_range_bounds(&parsed) {
        Some(b) => emit(&b),
        None => emit(&Value::Null),
    }
}

/// 选区：同 select_bounds，再施加被遮蔽体量下限，返回 `{start, end}` 或 null。
#[wasm_bindgen]
pub fn govern_select_range(input: JsValue) -> Result<JsValue, JsError> {
    let parsed: SelectInput = parse(&input, "selectRange")?;
    match select_range(&parsed) {
        Some((start, end)) => emit(&serde_json::json!({ "start": start, "end": end })),
        None => emit(&Value::Null),
    }
}

/// 阈值与预算：一次拿全（避免多轮跨边界）。
#[wasm_bindgen]
pub fn govern_thresholds(payload: JsValue) -> Result<JsValue, JsError> {
    let obj = require_object(&payload, "thresholds")?;
    let cfg: GovernConfig = if present(obj, "config") {
        parse(&field(obj, "config"), "config")?
    } else {
        GovernConfig::default()
    };
    let window = number(obj, "window").unwrap_or(0.0) as i64;
    let surface = number(obj, "surfaceTokens").map(|f| f as i64);
    let value = serde_json::json!({
        "pressureThreshold": pressure_threshold(&cfg, window),
        "growthThreshold": growth_threshold(&cfg, window),
        "shadowFloor": shadow_floor(&cfg),
        "retainBudget": retain_budget(window, &cfg, surface),
        "ccrExcerptChars": ccr_excerpt_chars(&cfg, window),
    });
    emit(&value)
}

/// 模型切换压缩阈值：返回阈 token 数或 null。
#[wasm_bindgen]
pub fn govern_switch_threshold(payload: JsValue) -> Result<JsValue, JsError> {
    let obj = require_object(&payload, "switchThreshold")?;
    let cfg: GovernConfig = if present(obj, "config") {
        parse(&field(obj, "config"), "config")?
    } else {
        GovernConfig::default()
    };
    let target = number(obj, "targetWindow").unwrap_or(0.0) as i64;
    let surface = number(obj, "surfaceTokens").unwrap_or(0.0) as i64;
    let rearmed = boolean(obj, "rearmed").unwrap_or(true);
    match switch_compact_threshold(&cfg, target, surface, rearmed) {
        Some(t) => Ok(JsValue::from_f64(t as f64)),
        None => Ok(JsValue::NULL),
    }
}

/// 默认配置（权威默认值，供宿主做双源一致性校验）。
#[wasm_bindgen]
pub fn govern_default_config() -> Result<JsValue, JsError> {
    emit(&GovernConfig::default())
}

/// 选区内可压的未治理 token 之和；全部条目没有 seq 时返回 null（调用方回退全量）。
#[wasm_bindgen]
pub fn govern_shadowable_unmanaged(payload: JsValue) -> Result<JsValue, JsError> {
    let obj = require_object(&payload, "shadowableUnmanaged")?;
    let unmanaged: Vec<crate::decide::Unmanaged> = parse(&field(obj, "unmanaged"), "unmanaged")?;
    let bounds: Bounds = parse(&field(obj, "bounds"), "bounds")?;
    let nodes: Vec<Node> = parse(&field(obj, "nodes"), "nodes")?;
    let pairs: Vec<(Option<i64>, i64)> = unmanaged.iter().map(|u| (u.seq, u.tokens)).collect();
    match shadowable_unmanaged_tokens(&pairs, &bounds, &nodes) {
        Some(total) => emit(&serde_json::json!(total)),
        None => emit(&Value::Null),
    }
}

/// 治理后记水位：返回更新后的状态。
#[wasm_bindgen]
pub fn govern_mark_governed(payload: JsValue) -> Result<JsValue, JsError> {
    let obj = require_object(&payload, "markGoverned")?;
    let mut state: GovernState = if present(obj, "state") {
        parse(&field(obj, "state"), "state")?
    } else {
        GovernState::default()
    };
    let pressure: Option<Pressure> = if present(obj, "pressure") {
        Some(parse(&field(obj, "pressure"), "pressure")?)
    } else {
        None
    };
    let total = number(obj, "totalUnmanagedTokens").unwrap_or(0.0) as i64;
    let window = number(obj, "contextWindow").map(|f| f as i64);
    mark_governed(&mut state, pressure.as_ref(), total, window);
    emit(&state)
}

/// 解析配置：补默认值后返回权威配置（宿主不必在 JS 侧再做白名单合并）。
#[wasm_bindgen]
pub fn govern_resolve_config(patch: JsValue) -> Result<JsValue, JsError> {
    let value: Value = if patch.is_undefined() || patch.is_null() {
        Value::Null
    } else {
        parse(&patch, "config")?
    };
    emit(&GovernConfig::resolve(Some(&value)))
}

/// 结构草图：入参文本，返回草图字符串。
#[wasm_bindgen]
pub fn govern_shape_sketch(text: &str) -> String {
    crate::sketch::shape_sketch(text)
}

/// 文档判定：入参文本，返回是否按文档（规范正文）处理。
#[wasm_bindgen]
pub fn govern_looks_like_document(text: &str) -> bool {
    crate::sketch::looks_like_document(text)
}

/// 内容形态：`document` / `code` / `log`。
#[wasm_bindgen]
pub fn govern_content_kind(text: &str) -> String {
    match crate::sketch::content_kind(text) {
        crate::sketch::ContentKind::Document => "document",
        crate::sketch::ContentKind::Code => "code",
        crate::sketch::ContentKind::Log => "log",
    }
    .to_string()
}

/// 折叠通知文本：入参 `{ tokens, chars, mode, retrieve, duplicate, sketch?, text? }`。
///
/// `mode` 取 `head` / `headTail` / `skeleton`（缺省 `head`）。
/// `sketch` 缺省时按 `text` 现算（此时 `text` 必填）。
#[wasm_bindgen]
pub fn govern_fold_notice(payload: JsValue) -> Result<String, JsError> {
    let obj = require_object(&payload, "fold_notice")?;
    let mode = match field(obj, "mode").as_string().as_deref() {
        Some("headTail") => Some(crate::notice::FoldMode::HeadTail),
        Some("skeleton") => Some(crate::notice::FoldMode::Skeleton),
        Some("head") => Some(crate::notice::FoldMode::Head),
        _ => None,
    };
    let sketch = field(obj, "sketch").as_string();
    let text = field(obj, "text").as_string().unwrap_or_default();
    if sketch.is_none() && text.is_empty() && boolean(obj, "duplicate") != Some(true) {
        return Err(JsError::new("fold_notice: 缺 sketch 时必须给 text"));
    }
    let notice = crate::notice::FoldNotice {
        tokens: number(obj, "tokens").unwrap_or(0.0) as i64,
        chars: number(obj, "chars").unwrap_or(0.0) as i64,
        mode,
        retrieve: field(obj, "retrieve").as_string().unwrap_or_default(),
        duplicate: boolean(obj, "duplicate").unwrap_or(false),
        sketch,
    };
    Ok(notice.render(&text))
}

/// 文本是否已折叠（当前或旧版标记）。
#[wasm_bindgen]
pub fn govern_is_folded_text(text: &str) -> bool {
    crate::notice::is_folded_text(text)
}

/// 折叠正文：入参 `{ text, kind?, budget }`，返回 `{ body, mode }`。
///
/// `kind` 缺省时按文本现判；`mode` 是 `head | headTail | skeleton`，供宿主写进通知。
#[wasm_bindgen]
pub fn govern_fold_body(payload: JsValue) -> Result<JsValue, JsError> {
    let obj = require_object(&payload, "fold_body")?;
    let text = field(obj, "text").as_string().unwrap_or_default();
    let kind = match field(obj, "kind").as_string().as_deref() {
        Some("document") => crate::sketch::ContentKind::Document,
        Some("code") => crate::sketch::ContentKind::Code,
        Some("log") => crate::sketch::ContentKind::Log,
        _ => crate::sketch::content_kind(&text),
    };
    let budget = number(obj, "budget").unwrap_or(1200.0) as i64;
    let (body, mode) = crate::excerpt::fold_body(&text, kind, budget);
    let mode_key = match mode {
        crate::notice::FoldMode::Head => "head",
        crate::notice::FoldMode::HeadTail => "headTail",
        crate::notice::FoldMode::Skeleton => "skeleton",
    };
    emit(&serde_json::json!({ "body": body, "mode": mode_key }))
}

/// 面向下一次请求的压力比例：入参 `{ pressureTokens?, projectedTokens?, contextWindow }`。
/// 缺字段或窗口非法返回 null；取 projectedTokens 优先。
#[wasm_bindgen]
pub fn govern_pressure_ratio(payload: JsValue) -> Result<JsValue, JsError> {
    let obj = require_object(&payload, "pressure_ratio")?;
    let window = number(obj, "contextWindow");
    let projected = number(obj, "projectedTokens").filter(|v| *v >= 0.0);
    let pressure = number(obj, "pressureTokens");
    let numerator = projected.or(pressure);
    let out = match (numerator, window) {
        (Some(p), Some(w)) if w > 0.0 => serde_json::Value::from(p / w),
        _ => serde_json::Value::Null,
    };
    emit(&out)
}

/// 封顶窗口压力比例（诊断用）：分子同上，分母是 min(窗口, referenceWindow)。
/// 入参 `{ pressureTokens?, projectedTokens?, contextWindow, config? }`。
#[wasm_bindgen]
pub fn govern_capped_pressure_ratio(payload: JsValue) -> Result<JsValue, JsError> {
    let obj = require_object(&payload, "capped_pressure_ratio")?;
    let cfg = parse::<GovernConfig>(&field(obj, "config"), "capped_pressure_ratio.config")?;
    let window = number(obj, "contextWindow").unwrap_or(0.0);
    let eff = crate::threshold::effective_window(window.max(0.0) as i64, &cfg) as f64;
    if eff <= 0.0 {
        return emit(&serde_json::Value::Null);
    }
    let projected = number(obj, "projectedTokens").filter(|v| *v >= 0.0);
    let numerator = projected.or(number(obj, "pressureTokens"));
    let out = match numerator {
        Some(p) => serde_json::Value::from(p / eff),
        None => serde_json::Value::Null,
    };
    emit(&out)
}

/// 有效窗口：实际窗口封顶到 referenceWindow（大窗口下比例门槛不线性放大）。
/// 入参 `{ window, config }`，返回数值（i64 走 JSON 避免 JS BigInt 转换）。
#[wasm_bindgen]
pub fn govern_effective_window(payload: JsValue) -> Result<JsValue, JsError> {
    let obj = require_object(&payload, "effective_window")?;
    let cfg = parse::<GovernConfig>(&field(obj, "config"), "effective_window.config")?;
    let window = number(obj, "window").unwrap_or(0.0).max(0.0) as i64;
    emit(&serde_json::Value::from(
        crate::threshold::effective_window(window, &cfg),
    ))
}

/// 某条未治理输出是否计入：正文 token 数超出小输出豁免、且非受保护/豁免工具。
///
/// 入参 `{ tokens, tool?, keepSmallTokens?, protectedTools?, ccrExemptTools? }`，返回 bool。
#[wasm_bindgen]
pub fn govern_is_unmanaged(payload: JsValue) -> Result<bool, JsError> {
    let obj = require_object(&payload, "is_unmanaged")?;
    let tokens = number(obj, "tokens").unwrap_or(0.0) as i64;
    let keep_small = number(obj, "keepSmallTokens").unwrap_or(0.0) as i64;
    let tool = field(obj, "tool").as_string().unwrap_or_default();
    let protected = string_list(&field(obj, "protectedTools"));
    let exempt = string_list(&field(obj, "ccrExemptTools"));
    Ok(crate::classify::is_unmanaged(
        tokens, &tool, &protected, &exempt, keep_small,
    ))
}

/// CCR 两级阈值：入参 `{ window, config }`，返回 `{ base, threshold }`。
///
/// `base` = max(minUnmanagedTokens, floor(有效窗口 × unmanagedWindowRatio))；
/// `threshold` = max(1, floor(base × ccrMidRatio))。
#[wasm_bindgen]
pub fn govern_ccr_thresholds(payload: JsValue) -> Result<JsValue, JsError> {
    let obj = require_object(&payload, "ccr_thresholds")?;
    let cfg = parse::<GovernConfig>(&field(obj, "config"), "ccr_thresholds.config")?;
    let window = number(obj, "window").unwrap_or(0.0).max(0.0) as i64;
    let base = crate::threshold::unmanaged_tokens_threshold(&cfg, window);
    let mid = if cfg.ccr_mid_ratio > 0.0 {
        cfg.ccr_mid_ratio
    } else {
        GovernConfig::default().ccr_mid_ratio
    };
    let threshold = ((base as f64 * mid).floor() as i64).max(1);
    emit(&serde_json::json!({ "base": base, "threshold": threshold }))
}

/// chars → tokens 的宿主回退换算（无 tokenMeter 时用；向上取整与宿主计价一致）。
#[wasm_bindgen]
pub fn govern_chars_to_tokens_ceil(chars: i64) -> i64 {
    if chars <= 0 {
        return 0;
    }
    let per = crate::config::CHARS_PER_TOKEN;
    ((chars as f64) / per).ceil() as i64
}

/// 文档豁免判定：入参 `{ text, tokens, maxTokens }`（`tokens` 由宿主计价）。
#[wasm_bindgen]
pub fn govern_is_doc_exempt(payload: JsValue) -> Result<bool, JsError> {
    let obj = require_object(&payload, "govern_is_doc_exempt")?;
    let text = field(obj, "text").as_string().unwrap_or_default();
    let tokens = number(obj, "tokens").unwrap_or(0.0) as i64;
    let max_tokens = number(obj, "maxTokens").unwrap_or(0.0) as i64;
    Ok(crate::excerpt::is_doc_exempt(&text, tokens, max_tokens))
}

/// 低收益守卫：入参 `{ textLen, keepChars }`，返回是否不值得折叠。
#[wasm_bindgen]
pub fn govern_below_fold_payoff(payload: JsValue) -> Result<bool, JsError> {
    let obj = require_object(&payload, "govern_below_fold_payoff")?;
    let text_len = number(obj, "textLen").unwrap_or(0.0) as i64;
    let keep_chars = number(obj, "keepChars").unwrap_or(0.0) as i64;
    Ok(crate::excerpt::below_fold_payoff(text_len, keep_chars))
}

/// 候选输出分类：入参 `{ facts, limits }`，返回动作名
/// （`already-folded` / `keep-small` / `keep-low-payoff` / `keep-document` / `dedupe` / `fold`）。
#[wasm_bindgen]
pub fn govern_classify(payload: JsValue) -> Result<String, JsError> {
    let obj = require_object(&payload, "govern_classify")?;
    let facts: crate::classify::CandidateFacts = parse(&field(obj, "facts"), "facts")?;
    let limits: crate::classify::CandidateLimits = parse(&field(obj, "limits"), "limits")?;
    let action = crate::classify::classify(&facts, &limits);
    let name = match action {
        crate::classify::Action::AlreadyFolded => "already-folded",
        crate::classify::Action::NotCandidate => "not-candidate",
        crate::classify::Action::KeepSmall => "keep-small",
        crate::classify::Action::KeepLowPayoff => "keep-low-payoff",
        crate::classify::Action::KeepDocument => "keep-document",
        crate::classify::Action::Dedupe => "dedupe",
        crate::classify::Action::Fold => "fold",
    };
    Ok(name.to_string())
}

/// 尾部保护区间：入参 `{ kinds }`（`"user" | "tool" | "other"`），返回 `{ start, end }` 或 null。
#[wasm_bindgen]
pub fn govern_tail_protection(payload: JsValue) -> Result<JsValue, JsError> {
    let obj = require_object(&payload, "govern_tail_protection")?;
    let arr = js_sys::Array::from(&field(obj, "kinds"));
    let mut kinds: Vec<crate::selection::EntryKind> = Vec::new();
    for v in arr.iter() {
        let k = match v.as_string().as_deref() {
            Some("user") => crate::selection::EntryKind::User,
            Some("tool") => crate::selection::EntryKind::Tool,
            _ => crate::selection::EntryKind::Other,
        };
        kinds.push(k);
    }
    match crate::selection::tail_protection(&kinds) {
        Some((start, end)) => emit(&serde_json::json!({ "start": start, "end": end })),
        None => Ok(JsValue::NULL),
    }
}

/// 保留最近 N 个配对调用：入参 `{ callIds, keepRecent }`，返回应保留的 callId 数组。
#[wasm_bindgen]
pub fn govern_recent_call_ids(payload: JsValue) -> Result<JsValue, JsError> {
    let obj = require_object(&payload, "govern_recent_call_ids")?;
    let arr = js_sys::Array::from(&field(obj, "callIds"));
    let mut ids: Vec<String> = Vec::new();
    for v in arr.iter() {
        if let Some(s) = v.as_string() {
            ids.push(s);
        }
    }
    let keep = number(obj, "keepRecent").unwrap_or(0.0) as i64;
    emit(&crate::selection::recent_call_ids(&ids, keep))
}

/// 保留最近 N 项的切分点：入参 `{ total, keepRecent }`，返回较旧部分长度。
#[wasm_bindgen]
pub fn govern_older_split(payload: JsValue) -> Result<u32, JsError> {
    let obj = require_object(&payload, "govern_older_split")?;
    let total = number(obj, "total").unwrap_or(0.0).max(0.0) as usize;
    let keep = number(obj, "keepRecent").unwrap_or(0.0) as i64;
    Ok(crate::selection::older_split(total, keep) as u32)
}

/// 受保护工具名匹配：入参 `{ name, protectedTools }`（含 MCP 前缀 `server__name`）。
#[wasm_bindgen]
pub fn govern_is_protected_tool(payload: JsValue) -> Result<bool, JsError> {
    let obj = require_object(&payload, "govern_is_protected_tool")?;
    let name = field(obj, "name").as_string().unwrap_or_default();
    let protected = string_list(&field(obj, "protectedTools"));
    Ok(crate::classify::is_protected_tool(&name, &protected))
}

/// 治理豁免工具判定（唯一实现）：入参 `{ name, protectedTools, ccrExemptTools }`。
#[wasm_bindgen]
pub fn govern_is_exempt_tool(payload: JsValue) -> Result<bool, JsError> {
    let obj = require_object(&payload, "govern_is_exempt_tool")?;
    let name = field(obj, "name").as_string().unwrap_or_default();
    let protected = string_list(&field(obj, "protectedTools"));
    let exempt = string_list(&field(obj, "ccrExemptTools"));
    Ok(crate::classify::is_exempt_tool(&name, &protected, &exempt))
}

/// JS 字符串数组 → Vec<String>（缺失/非数组为空）。
fn string_list(value: &JsValue) -> Vec<String> {
    let arr = js_sys::Array::from(value);
    let mut out: Vec<String> = Vec::new();
    for v in arr.iter() {
        if let Some(s) = v.as_string() {
            out.push(s);
        }
    }
    out
}

/// 调用参数压缩：入参 `{ raw, headChars, keepSmallChars, retrieve }`。
/// 返回压缩后的 JSON 文本；不值得压缩（未超过小输出门槛 / 已含标记 / 非 JSON / 没变短）返回 null。
#[wasm_bindgen]
pub fn govern_shrink_arguments(payload: JsValue) -> Result<JsValue, JsError> {
    let obj = require_object(&payload, "govern_shrink_arguments")?;
    let raw = field(obj, "raw").as_string().unwrap_or_default();
    let head_chars = number(obj, "headChars").unwrap_or(300.0) as i64;
    let keep_small = number(obj, "keepSmallChars").unwrap_or(0.0) as i64;
    let retrieve = field(obj, "retrieve").as_string().unwrap_or_default();
    match crate::args::shrink_arguments(&raw, head_chars, keep_small, &retrieve) {
        Some(text) => Ok(JsValue::from_str(&text)),
        None => Ok(JsValue::NULL),
    }
}

/// 参数文本是否已含截断标记。
#[wasm_bindgen]
pub fn govern_has_args_marker(raw: &str) -> bool {
    crate::args::has_args_marker(raw)
}

/// 增长余量：入参 `{ unmanagedTokens, governedTokens, threshold }`，
/// 返回 `{ growth, remaining }`（状态展示与判定同口径）。
#[wasm_bindgen]
pub fn govern_growth_status(payload: JsValue) -> Result<JsValue, JsError> {
    let obj = require_object(&payload, "govern_growth_status")?;
    let unmanaged = number(obj, "unmanagedTokens").unwrap_or(0.0) as i64;
    let governed = number(obj, "governedTokens").unwrap_or(0.0) as i64;
    let threshold = number(obj, "threshold").unwrap_or(0.0) as i64;
    let (growth, remaining) = crate::threshold::growth_status(unmanaged, governed, threshold);
    emit(&serde_json::json!({ "growth": growth, "remaining": remaining }))
}

/// 节省的 token 估算：入参 `{ savedChars, charsPerToken }`。
#[wasm_bindgen]
pub fn govern_tokens_saved(payload: JsValue) -> Result<u32, JsError> {
    let obj = require_object(&payload, "govern_tokens_saved")?;
    let saved = number(obj, "savedChars").unwrap_or(0.0) as i64;
    let cpt = number(obj, "charsPerToken").unwrap_or(crate::config::CHARS_PER_TOKEN);
    Ok(crate::threshold::tokens_saved(saved, cpt) as u32)
}

/// 是否「内联图片」块：入参 `{ kind, hasAttachment, hasInlinePayload }`。
#[wasm_bindgen]
pub fn govern_is_inline_image_part(payload: JsValue) -> Result<bool, JsError> {
    let obj = require_object(&payload, "govern_is_inline_image_part")?;
    let kind = field(obj, "kind").as_string().unwrap_or_default();
    let has_attachment = boolean(obj, "hasAttachment").unwrap_or(false);
    let has_payload = boolean(obj, "hasInlinePayload").unwrap_or(false);
    Ok(crate::content::is_inline_image_part(
        &kind,
        has_attachment,
        has_payload,
    ))
}

/// 块的 `type` 是否属于图片类型。
#[wasm_bindgen]
pub fn govern_is_image_part_type(kind: &str) -> bool {
    crate::content::is_image_part_type(kind)
}

/// 参数压缩默认保留头部字符数。
#[wasm_bindgen]
pub fn govern_args_default_head_chars() -> i32 {
    crate::args::DEFAULT_HEAD_CHARS as i32
}

/// 参数压缩默认最小体量门槛（字符）。
#[wasm_bindgen]
pub fn govern_args_default_keep_small_chars() -> i32 {
    crate::args::DEFAULT_KEEP_SMALL_CHARS as i32
}

/// 保留最近工具对数量默认值。
#[wasm_bindgen]
pub fn govern_keep_recent_tool_pairs() -> i32 {
    crate::config::KEEP_RECENT_TOOL_PAIRS as i32
}
