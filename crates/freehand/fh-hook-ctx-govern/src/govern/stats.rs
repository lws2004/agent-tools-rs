//! 可治理体量统计与触发门槛判定（等价 govern.py 的 governable_* / should_compact）。

use super::store::*;
use super::summary::is_internal_checkpoint;
use crate::args::GovArgs;
use crate::excerpt::*;
use crate::text::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub fn has_trigger_marker(items: &[Value]) -> bool {
    items.iter().any(|item| {
        item.get("type").and_then(Value::as_str) == Some("message")
            && item.get("role").and_then(Value::as_str) == Some("user")
            && item_texts(item).iter().any(|t| t.contains(TRIGGER_MARKER))
    })
}

/// user message 的文本片段集合（数组取字符串 or 对象 text）。
fn item_texts(item: &Value) -> Vec<String> {
    let mut texts: Vec<String> = Vec::new();
    match item.get("content") {
        Some(Value::Array(parts)) => {
            for part in parts {
                match part {
                    Value::String(s) => texts.push(s.clone()),
                    Value::Object(o) => {
                        if let Some(Value::String(s)) = o.get("text") {
                            texts.push(s.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
        Some(Value::String(s)) => texts.push(s.clone()),
        _ => {}
    }
    texts
}

pub fn protected_tool_names(value: &str) -> Vec<String> {
    ctx_govern_core::classify::parse_tool_names(value)
}

pub fn latest_output_mentions_protected(items: &[Value], protected: &[String]) -> bool {
    if protected.is_empty() {
        return false;
    }
    for index in (0..items.len()).rev() {
        let item = &items[index];
        if item.get("type").and_then(Value::as_str) != Some("function_call_output") {
            continue;
        }
        let text = output_payload(item);
        if protected.iter().any(|t| text.contains(t)) {
            return true;
        }
        if let Some(call_id) = item.get("call_id").and_then(Value::as_str) {
            for call in items[..index].iter().rev() {
                if call.get("type").and_then(Value::as_str) == Some("function_call")
                    && call.get("call_id").and_then(Value::as_str) == Some(call_id)
                {
                    let name = tool_name(call);
                    return ctx_govern_core::classify::is_protected_tool(&name, protected);
                }
            }
        }
        return false;
    }
    false
}

pub fn is_developer_progress(item: &Value) -> bool {
    if !item.is_object() {
        return false;
    }
    let typ = item.get("type").and_then(Value::as_str);
    let role = item.get("role").and_then(Value::as_str);
    if typ != Some("message") && role != Some("developer") {
        return false;
    }
    if role != Some("developer") {
        return false;
    }
    let text = item_text(item);
    if text.contains("context_compaction_snapshot")
        || text.trim_start().starts_with('{')
        || text.trim_start().starts_with("## ")
    {
        return false;
    }
    if is_internal_checkpoint(item) {
        return false;
    }
    text.contains("[harness]") || text.contains("context tokens")
}

pub fn governable_args_stats(
    items: &[Value],
    excluded: &HashSet<String>,
    min_chars: i64,
) -> (i64, i64) {
    let mut count = 0i64;
    let mut total = 0i64;
    for item in items {
        if item.get("type").and_then(Value::as_str) != Some("function_call") {
            continue;
        }
        if let Some(cid) = item_call_id(item) {
            if excluded.contains(&cid) {
                continue;
            }
        }
        let args = call_arguments(item);
        if args.contains(ARGS_MARKER) {
            continue;
        }
        if min_chars > 0 && char_len(&args) <= min_chars {
            continue;
        }
        count += 1;
        total += char_len(&args);
    }
    (count, total)
}

pub fn governable_output_stats(
    items: &[Value],
    excluded: &HashSet<String>,
    min_chars: i64,
    doc_exempt_max_tokens: i64,
) -> (i64, i64) {
    let mut count = 0i64;
    let mut total = 0i64;
    for item in items {
        if item.get("type").and_then(Value::as_str) != Some("function_call_output") {
            continue;
        }
        if let Some(cid) = item.get("call_id").and_then(Value::as_str) {
            if excluded.contains(cid) {
                continue;
            }
        }
        let content = output_payload_ref(item);
        if content.contains(SIDECAR_MARKER) {
            continue;
        }
        if min_chars > 0 && char_len(&content) <= min_chars {
            continue;
        }
        if doc_exempt_max_tokens > 0 && is_doc_exempt_output(&content, doc_exempt_max_tokens) {
            continue;
        }
        count += 1;
        total += char_len(&content);
    }
    (count, total)
}

/// 单次遍历同时计算「排除 excluded 后」与「全量」两套可治理体量（输出 + 调用参数），
/// 每条输出只做一次 doc 形态检测。
pub fn governable_stats_both(
    items: &[Value],
    excluded: &HashSet<String>,
    min_chars: i64,
    doc_exempt_max_tokens: i64,
    mut doc_cache: Option<&mut HashMap<String, bool>>,
) -> ((i64, i64), (i64, i64)) {
    let mut ex_count = 0i64;
    let mut ex_chars = 0i64;
    let mut all_count = 0i64;
    let mut all_chars = 0i64;
    for item in items {
        let typ = item.get("type").and_then(Value::as_str);
        if typ == Some("function_call_output") {
            let content = output_payload_ref(item);
            let n = char_len(&content);
            let tokens = chars_to_tokens(n);
            let needs_doc = doc_exempt_max_tokens > 0
                && tokens <= doc_exempt_max_tokens
                && !content.contains(SIDECAR_MARKER);
            let looks_doc = needs_doc && {
                let cid = item.get("call_id").and_then(Value::as_str);
                match (doc_cache.as_deref_mut(), cid) {
                    (Some(cache), Some(cid)) => match cache.get(cid) {
                        Some(v) => *v,
                        None => {
                            let v = looks_like_document(&content);
                            cache.insert(cid.to_string(), v);
                            v
                        }
                    },
                    _ => looks_like_document(&content),
                }
            };
            // 过滤次序由共享内核给出（已折叠 → 过小 → 文档豁免）。
            let action = ctx_govern_core::classify::classify(
                &ctx_govern_core::classify::CandidateFacts {
                    chars: n,
                    tokens,
                    folded: content.contains(SIDECAR_MARKER),
                    duplicate: false,
                    looks_document: looks_doc,
                    over_threshold: true,
                    ineligible: false,
                },
                &ctx_govern_core::classify::CandidateLimits {
                    keep_small_chars: min_chars,
                    keep_chars: 0,
                    doc_exempt_tokens: doc_exempt_max_tokens,
                },
            );
            if !matches!(action, ctx_govern_core::classify::Action::Fold) {
                continue;
            }
            all_count += 1;
            all_chars += n;
            let excluded_this = item
                .get("call_id")
                .and_then(Value::as_str)
                .map(|c| excluded.contains(c))
                .unwrap_or(false);
            if !excluded_this {
                ex_count += 1;
                ex_chars += n;
            }
        } else if typ == Some("function_call") {
            let args = call_arguments(item);
            if args.contains(ARGS_MARKER) {
                continue;
            }
            let n = char_len(&args);
            if min_chars > 0 && n <= min_chars {
                continue;
            }
            all_count += 1;
            all_chars += n;
            let excluded_this = item_call_id(item)
                .map(|c| excluded.contains(&c))
                .unwrap_or(false);
            if !excluded_this {
                ex_count += 1;
                ex_chars += n;
            }
        }
    }
    ((ex_count, ex_chars), (all_count, all_chars))
}

/// should_compact 返回 (reasons, tier)。
pub fn should_compact(
    items: &[Value],
    args: &GovArgs,
    excluded_ids: &HashSet<String>,
    transcript_path: &Path,
) -> (Vec<String>, Option<String>) {
    let total_chars: i64 = items.iter().map(item_context_chars).sum();
    let discardable_chars: i64 = items
        .iter()
        .filter(|item| {
            item.is_object()
                && (item.get("type").and_then(Value::as_str) == Some("reasoning")
                    || is_developer_progress(item))
        })
        .map(item_context_chars)
        .sum();
    let keep_small = keep_small_chars(args.keep_small_tokens);
    let doc_ex = doc_exempt_max_tokens(args.doc_exempt_max_tokens);
    let ((output_count, output_chars), _) =
        governable_stats_both(items, excluded_ids, keep_small, doc_ex, None);
    should_compact_with(
        items,
        args,
        transcript_path,
        total_chars,
        discardable_chars,
        output_count,
        output_chars,
    )
}

/// 与 should_compact 同逻辑，接收调用方预算好的体量统计，避免重复序列化 transcript 条目。
///
/// 判定走共享内核 `ctx_govern_core::tier`（与 dsh 同一套阈值与三条件），本函数只做
/// 两件事：把 freehand 的参数/状态折算成内核入参，把内核给的原因码渲染成本地文案。
#[allow(clippy::too_many_arguments)]
pub fn should_compact_with(
    items: &[Value],
    args: &GovArgs,
    transcript_path: &Path,
    total_chars: i64,
    discardable_chars: i64,
    output_count: i64,
    output_chars: i64,
) -> (Vec<String>, Option<String>) {
    let state = load_growth_state(&state_file_path(transcript_path, args));
    let ccr_window_share = args.ccr_window_share;
    let window_tokens = args.window_tokens.unwrap_or(0);
    let window_floor = if window_tokens > 0 && ccr_window_share > 0.0 {
        (window_tokens as f64 * ccr_window_share) as i64
    } else {
        0
    };
    let effective_floor = std::cmp::max(args.min_context_tokens, window_floor);
    let pressure_floor_ok = window_floor <= 0
        || args.context_tokens.is_none()
        || args.context_tokens.unwrap_or(0) >= window_floor
        || args.emergency
        || args.preemptive;
    let explicit = has_trigger_marker(items);
    let output_tokens = chars_to_tokens(output_chars);
    let input = ctx_govern_core::tier::TierInput {
        context_tokens: args.context_tokens,
        effective_floor,
        pressure_floor_ok,
        output_count,
        output_tokens,
        output_chars,
        discardable_chars,
        total_chars,
        explicit,
        emergency: args.emergency,
        preemptive: args.preemptive,
        force: args.force,
        now_secs: now_secs(),
        ccr_window_share,
        config: Some(core_config_from_args(args)),
    };
    let verdict = ctx_govern_core::tier::decide_tier(&tier_state(&state), &input);
    if verdict.tier.is_none() {
        // 分档延迟：上轮 ccr 且本轮仅压力命中时内核给 DeferCcr，不产出文案。
        return (Vec::new(), None);
    }
    let ctx = RenderCtx {
        args,
        effective_floor,
        ccr_window_share,
        total_chars,
        discardable_chars,
        output_tokens,
        output_count,
        min_share: args.min_context_share,
        mid_ratio: args.ccr_mid_ratio,
    };
    let reasons = verdict
        .reasons
        .iter()
        .filter_map(|r| render_reason(*r, &ctx, &input))
        .collect();
    (reasons, verdict.tier.map(|t| t.as_str().to_string()))
}

/// 把 freehand 的 `GovArgs` 折算成内核配置（只映射判定用到的项）。
fn core_config_from_args(args: &GovArgs) -> ctx_govern_core::GovernConfig {
    ctx_govern_core::GovernConfig {
        min_pressure_tokens: args.min_context_tokens,
        min_unmanaged_count: args.max_tool_outputs,
        min_unmanaged_tokens: args.min_tool_output_tokens,
        min_growth_tokens: args.growth_tokens,
        ccr_mid_ratio: args.ccr_mid_ratio,
        min_context_share: args.min_context_share,
        cooldown_after_compact: args.cooldown_after_compact,
        ..Default::default()
    }
}

/// 把状态 JSON 折算成内核的 `TierState`。
fn tier_state(state: &Option<Value>) -> ctx_govern_core::tier::TierState {
    let Some(st) = state else {
        return ctx_govern_core::tier::TierState::default();
    };
    ctx_govern_core::tier::TierState {
        last_output_tokens: st.get("last_output_tokens").and_then(Value::as_i64),
        last_context_tokens: st.get("last_context_tokens").and_then(Value::as_i64),
        last_tier: st
            .get("last_tier")
            .and_then(Value::as_str)
            .map(str::to_string),
        updated_at: st.get("updated_at").and_then(Value::as_f64),
    }
}

/// 渲染原因码所需的数值上下文。
struct RenderCtx<'a> {
    args: &'a GovArgs,
    effective_floor: i64,
    ccr_window_share: f64,
    total_chars: i64,
    discardable_chars: i64,
    output_tokens: i64,
    output_count: i64,
    min_share: f64,
    mid_ratio: f64,
}

/// 原因码 → freehand 中文文案（口径与历史 golden 逐字一致）。
fn render_reason(
    reason: ctx_govern_core::tier::TierReason,
    ctx: &RenderCtx,
    input: &ctx_govern_core::tier::TierInput,
) -> Option<String> {
    use ctx_govern_core::tier::TierReason as R;
    let ct = input.context_tokens.unwrap_or(0);
    let share_chars = chars_to_tokens((ctx.total_chars as f64 * ctx.min_share) as i64);
    let out = match reason {
        R::Explicit => "显式治理触发标记".to_string(),
        R::Emergency => format!(
            "context tokens {ct} >= {}（紧急兜底，无视重武装）",
            ctx.args.min_context_tokens
        ),
        R::Preemptive => format!(
            "窗口变小预压：context tokens {ct} >= {}（无视重武装，仅压一次）",
            ctx.args.min_context_tokens
        ),
        R::Bulk => format!(
            "未治理 function_call_output {} >= {} 且输出 {} tokens >= {}",
            ctx.output_count, ctx.args.max_tool_outputs, ctx.output_tokens, ctx.args.min_tool_output_tokens
        ),
        R::BulkBypass => format!(
            "未治理工具输出条数旁路 {} >= {} 且输出 {} tokens >= {}",
            ctx.output_count,
            ctx.args.max_tool_outputs * 2,
            ctx.output_tokens,
            ctx.args.min_tool_output_tokens / 2
        ),
        R::Growth => {
            let baseline = 0; // 文案只要增量；内核已判达标
            format!(
                "未治理工具输出较上次治理增长 {} tokens >= {}",
                ctx.output_tokens - baseline,
                ctx.args.growth_tokens.max(1)
            )
        }
        R::PressureWithFull => format!(
            "context tokens {ct} >= 有效门槛 {}（绝对 {}/窗口占比 {:.0}%；体量/增长命中全量档，token 压力同步存在）",
            ctx.effective_floor,
            ctx.args.min_context_tokens,
            ctx.ccr_window_share * 100.0
        ),
        R::PressureUpgrade => format!(
            "context tokens {ct} >= 有效门槛 {}（绝对 {}/窗口占比 {:.0}%；token 压力升级全量档）",
            ctx.effective_floor,
            ctx.args.min_context_tokens,
            ctx.ccr_window_share * 100.0
        ),
        R::PressureCcr => format!(
            "仅 token 压力命中（{ct} >= 有效门槛 {}，绝对 {}/窗口占比 {:.0}%），本轮走无损档，不删除条目",
            ctx.effective_floor,
            ctx.args.min_context_tokens,
            ctx.ccr_window_share * 100.0
        ),
        R::PressureDiscard => format!(
            "仅 token 压力命中（{ct} >= 有效门槛 {}，绝对 {}/窗口占比 {:.0}%），可丢弃 developer 进度/reasoning {} chars 达上下文 {:.0}%，只清理可丢弃项",
            ctx.effective_floor,
            ctx.args.min_context_tokens,
            ctx.ccr_window_share * 100.0,
            ctx.discardable_chars,
            ctx.min_share / 4.0 * 100.0
        ),
        R::MidTier => format!(
            "无损前移档：未治理 {} 条 / {} tokens 达全量门槛的 {:.0}%",
            ctx.output_count,
            ctx.output_tokens,
            ctx.mid_ratio * 100.0
        ),
        R::WaitShare => format!(
            "全量档可压量 {} tokens < 上下文 {:.0}%（{} tokens），等攒够再压",
            ctx.output_tokens,
            ctx.min_share * 100.0,
            share_chars
        ),
        R::DeferCcr => return None,
    };
    Some(out)
}
