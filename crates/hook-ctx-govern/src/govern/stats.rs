//! 可治理体量统计与触发门槛判定（等价 govern.py 的 governable_* / should_compact）。

use super::store::*;
use super::summary::is_internal_checkpoint;
use crate::args::GovArgs;
use crate::excerpt::*;
use crate::text::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(clippy::excessive_nesting)]
pub fn has_trigger_marker(items: &[Value]) -> bool {
    for item in items {
        if item.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        if item.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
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
        if texts.iter().any(|t| t.contains(TRIGGER_MARKER)) {
            return true;
        }
    }
    false
}

pub fn protected_tool_names(value: &str) -> HashSet<String> {
    value
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

pub fn latest_output_mentions_protected(items: &[Value], protected: &HashSet<String>) -> bool {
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
                    return protected.contains(&name);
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
            if content.contains(SIDECAR_MARKER) {
                continue;
            }
            let n = char_len(&content);
            if min_chars > 0 && n <= min_chars {
                continue;
            }
            if doc_exempt_max_tokens > 0 && chars_to_tokens(n) <= doc_exempt_max_tokens {
                let cid = item.get("call_id").and_then(Value::as_str);
                let looks_doc = match (doc_cache.as_deref_mut(), cid) {
                    (Some(cache), Some(cid)) => match cache.get(cid) {
                        Some(v) => *v,
                        None => {
                            let v = looks_like_document(&content);
                            cache.insert(cid.to_string(), v);
                            v
                        }
                    },
                    _ => looks_like_document(&content),
                };
                if looks_doc {
                    continue;
                }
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
#[allow(clippy::too_many_arguments)]
// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(clippy::cognitive_complexity, clippy::too_many_lines)]
pub fn should_compact_with(
    items: &[Value],
    args: &GovArgs,
    transcript_path: &Path,
    total_chars: i64,
    discardable_chars: i64,
    output_count: i64,
    output_chars: i64,
) -> (Vec<String>, Option<String>) {
    let mut reasons: Vec<String> = Vec::new();
    let state = load_growth_state(&state_file_path(transcript_path, args));
    let cooldown_s = std::cmp::max(0, args.cooldown_after_compact);
    if cooldown_s > 0
        && !(args.emergency || args.preemptive || args.force || has_trigger_marker(items))
    {
        if let Some(st) = state.as_ref() {
            if let Some(updated) = st.get("updated_at").and_then(Value::as_f64) {
                if now_secs() - updated < cooldown_s as f64 {
                    return (Vec::new(), None);
                }
            }
        }
    }
    let mut pressure_hit = false;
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
    if let Some(ct) = args.context_tokens {
        if ct >= args.min_context_tokens && pressure_floor_ok {
            let last_tokens = state.as_ref().and_then(|s| s.get("last_context_tokens"));
            let last_tokens_i = last_tokens.and_then(Value::as_i64);
            let rearm_delta = std::cmp::max(1, args.min_context_tokens / 4);
            let rearmed = match last_tokens_i {
                None => true,
                Some(lt) => ct >= lt + rearm_delta,
            };
            if args.emergency {
                reasons.push(format!(
                    "context tokens {ct} >= {}（紧急兜底，无视重武装）",
                    args.min_context_tokens
                ));
                pressure_hit = true;
            } else if rearmed {
                pressure_hit = true;
            } else if args.preemptive {
                reasons.push(format!(
                    "窗口变小预压：context tokens {ct} >= {}（无视重武装，仅压一次）",
                    args.min_context_tokens
                ));
                pressure_hit = true;
            }
        }
    }
    let explicit = has_trigger_marker(items);
    if explicit {
        reasons.push("显式治理触发标记".to_string());
    }
    let mut bulk_hit = false;
    let output_tokens = chars_to_tokens(output_chars);
    if output_count >= args.max_tool_outputs && output_tokens >= args.min_tool_output_tokens {
        reasons.push(format!(
            "未治理 function_call_output {output_count} >= {} 且输出 {output_tokens} tokens >= {}",
            args.max_tool_outputs, args.min_tool_output_tokens
        ));
        bulk_hit = true;
    } else if output_count >= args.max_tool_outputs * 2
        && output_tokens >= args.min_tool_output_tokens / 2
    {
        reasons.push(format!(
            "未治理工具输出条数旁路 {output_count} >= {} 且输出 {output_tokens} tokens >= {}",
            args.max_tool_outputs * 2,
            args.min_tool_output_tokens / 2
        ));
        bulk_hit = true;
    }
    let mut growth_hit = false;
    if let Some(st) = state.as_ref() {
        let baseline = st
            .get("last_output_tokens")
            .and_then(Value::as_i64)
            .or_else(|| {
                st.get("last_output_chars")
                    .and_then(Value::as_i64)
                    .map(chars_to_tokens)
            });
        let growth_tokens = std::cmp::max(1, args.growth_tokens);
        if let Some(b) = baseline {
            if output_tokens - b >= growth_tokens {
                reasons.push(format!(
                    "未治理工具输出较上次治理增长 {} tokens >= {growth_tokens}",
                    output_tokens - b
                ));
                growth_hit = true;
            }
        }
    }
    let mid_ratio = args.ccr_mid_ratio;
    let mid_count = std::cmp::max(1, (args.max_tool_outputs as f64 * mid_ratio) as i64);
    let mid_tokens = std::cmp::max(1, (args.min_tool_output_tokens as f64 * mid_ratio) as i64);
    let mid_hit = output_count >= mid_count && output_tokens >= mid_tokens;
    let min_share = args.min_context_share;
    let share_hit = total_chars <= 0 || (output_chars as f64) >= (total_chars as f64) * min_share;
    let low_hit = mid_hit && share_hit;
    let other_pressure_hit = pressure_hit
        && (discardable_chars as f64)
            >= ((total_chars as f64 * min_share / 4.0) as i64).max(1) as f64;
    let full_hit = bulk_hit || growth_hit || explicit || args.emergency;
    if !(pressure_hit || full_hit || mid_hit || other_pressure_hit) {
        return (Vec::new(), None);
    }
    if full_hit {
        if !share_hit && !explicit && !args.emergency && !args.preemptive {
            return (
                vec![format!(
                    "全量档可压量 {output_tokens} tokens < 上下文 {:.0}%（{} tokens），等攒够再压",
                    min_share * 100.0,
                    chars_to_tokens((total_chars as f64 * min_share) as i64)
                )],
                None,
            );
        }
        if pressure_hit {
            let ct = args.context_tokens.unwrap_or(0);
            if bulk_hit || growth_hit || explicit || args.emergency {
                reasons.push(format!(
                    "context tokens {ct} >= 有效门槛 {effective_floor}（绝对 {}/窗口占比 {:.0}%；体量/增长命中全量档，token 压力同步存在）",
                    args.min_context_tokens,
                    ccr_window_share * 100.0
                ));
            } else {
                reasons.push(format!(
                    "context tokens {ct} >= 有效门槛 {effective_floor}（绝对 {}/窗口占比 {:.0}%；token 压力升级全量档）",
                    args.min_context_tokens,
                    ccr_window_share * 100.0
                ));
            }
        }
        return (reasons, Some("full".to_string()));
    }
    if !low_hit && !other_pressure_hit && !args.preemptive {
        let out = if mid_hit && !share_hit {
            vec![format!(
                "无损前移档可摘录量 {output_tokens} tokens < 上下文 {:.0}%（{} tokens），等攒够再压",
                min_share * 100.0,
                chars_to_tokens((total_chars as f64 * min_share) as i64)
            )]
        } else {
            Vec::new()
        };
        return (out, None);
    }
    if other_pressure_hit && !low_hit {
        let ct = args.context_tokens.unwrap_or(0);
        reasons.push(format!(
            "仅 token 压力命中（{ct} >= 有效门槛 {effective_floor}，绝对 {}/窗口占比 {:.0}%），可丢弃 developer 进度/reasoning {discardable_chars} chars 达上下文 {:.0}%，只清理可丢弃项",
            args.min_context_tokens,
            ccr_window_share * 100.0,
            min_share / 4.0 * 100.0
        ));
        return (reasons, Some("discard".to_string()));
    }
    if let Some(st) = state.as_ref() {
        if st.get("last_tier").and_then(Value::as_str) == Some("ccr")
            && !low_hit
            && !args.preemptive
        {
            return (Vec::new(), None);
        }
    }
    if mid_hit {
        reasons.push(format!(
            "无损前移档：未治理 {output_count} 条 / {output_tokens} tokens 达全量门槛的 {:.0}%",
            mid_ratio * 100.0
        ));
    }
    if pressure_hit && !low_hit {
        let ct = args.context_tokens.unwrap_or(0);
        reasons.push(format!(
            "仅 token 压力命中（{ct} >= 有效门槛 {effective_floor}，绝对 {}/窗口占比 {:.0}%），本轮走无损档，不删除条目",
            args.min_context_tokens,
            ccr_window_share * 100.0
        ));
    }
    (reasons, Some("ccr".to_string()))
}
