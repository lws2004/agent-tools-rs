//! 无损/全量压缩与写回（等价 govern.py 的 compact 相关部分）。

pub mod classify;
pub mod plan;
pub mod rewrite;

use super::stats::*;
use super::ExitErr;
use crate::args::GovArgs;
use crate::excerpt::*;
use crate::text::*;
use at_core::pyjson;
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;
pub fn shrink_call_arguments(
    item: &mut Value,
    index: usize,
    transcript_path: Option<&Path>,
    args: &GovArgs,
    new_sidecars: &mut Vec<String>,
) -> bool {
    let raw = call_arguments(item);
    let limit = keep_small_chars(args.keep_small_tokens);
    if char_len(&raw) <= limit || raw.contains(ARGS_MARKER) {
        return false;
    }
    let head_chars = std::cmp::max(120, args.args_head_chars) as usize;
    let call_id = item_call_id(item).unwrap_or_default();
    let pointer = if args.apply {
        if let Some(tp) = transcript_path {
            let ptr = write_tool_sidecar(tp, index, &format!("{call_id}.args"), &raw);
            new_sidecars.push(
                tp.parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join(&ptr)
                    .to_string_lossy()
                    .into_owned(),
            );
            ptr
        } else {
            "tool_sidecars/（dry-run 未写盘）".to_string()
        }
    } else {
        "tool_sidecars/（dry-run 未写盘）".to_string()
    };
    let new_raw = match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(mut obj)) => {
            for (_k, v) in obj.iter_mut() {
                if let Value::String(s) = v {
                    if char_len(s) > head_chars as i64 {
                        let head: String = s.chars().take(head_chars).collect();
                        *v = Value::String(format!(
                            "{head}…{ARGS_MARKER}原 {} chars，完整参数见 {pointer}]",
                            char_len(s)
                        ));
                    }
                }
            }
            pyjson::dumps(&Value::Object(obj))
        }
        _ => {
            let head: String = raw.chars().take(head_chars).collect();
            format!(
                "{head}…{ARGS_MARKER}原 {} chars，完整参数见 {pointer}]",
                char_len(&raw)
            )
        }
    };
    if char_len(&new_raw) >= char_len(&raw) {
        return false;
    }
    if let Some(obj) = item.as_object_mut() {
        obj.insert("arguments".to_string(), Value::String(new_raw));
    }
    true
}

pub struct CompactResult {
    pub items_before: usize,
    pub items_after: usize,
    pub removed_calls: usize,
    pub removed_outputs: usize,
    pub removed_other: usize,
    pub sidecared: usize,
    pub args_shrunk: usize,
    pub deduped: usize,
    pub kept_small: usize,
    pub doc_exempt: usize,
    pub protected_tail: usize,
    pub new_sidecars: Vec<String>,
    pub reasons: Vec<String>,
    pub tier: String,
    pub governable_output_chars_after: i64,
    pub content_chars_before: i64,
    pub content_chars_after: i64,
    pub obs_share: f64,
    pub obs_nominal_chars: i64,
    pub obs_total_chars: i64,
    pub obs_nominal_tokens: i64,
    pub obs_total_tokens: i64,
    pub obs_min_context_share: f64,
    pub obs_shape_counts: Vec<(String, i64)>,
    pub obs_action_counts: Vec<(String, i64)>,
    pub obs_prefix_break_index: usize,
    pub obs_items_before: usize,
    pub compacted_data: Option<Value>,
}
pub fn compact_data(
    data: &mut Value,
    args: &GovArgs,
    transcript_path: Option<&Path>,
) -> Result<(Option<CompactResult>, Option<String>), ExitErr> {
    let original_items: Vec<Value> = match data.as_object_mut().and_then(|o| o.get_mut("items")) {
        Some(Value::Array(arr)) => std::mem::take(arr),
        _ => Vec::new(),
    };
    let item_chars: Vec<i64> = original_items.iter().map(item_context_chars).collect();
    let content_chars_before: i64 = item_chars.iter().sum();
    let discardable_chars = discardable_chars(&original_items, &item_chars);

    let mut plan = match plan::scan(
        &original_items,
        args,
        content_chars_before,
        discardable_chars,
        transcript_path,
    ) {
        Ok(Some(p)) => p,
        Ok(None) => return Ok((None, Some("未达到自动修剪门槛".to_string()))),
        Err(msg) => {
            restore_items(data, original_items);
            return Ok((None, Some(msg)));
        }
    };
    let mut doc_cache = std::mem::take(&mut plan.doc_cache);
    let classify = classify::classify(
        &original_items,
        args,
        transcript_path,
        &plan,
        &mut doc_cache,
    );
    let tail_protected = protect_tail(&mut plan, &original_items);
    let original_snapshot = original_items.clone();
    let rw = rewrite::rewrite(original_items, args, transcript_path, &plan, &classify);
    check_removed_pairing(&rw)?;
    if !args.force
        && rw.kept.len() >= item_chars.len()
        && rw.sidecared == 0
        && rw.deduped == 0
        && rw.args_shrunk == 0
    {
        restore_items(data, rw.kept);
        return Ok((None, Some("修剪未减少条目".to_string())));
    }
    let governable_after = if args.apply {
        governable_stats_both(
            &rw.kept,
            &plan.excluded_ids,
            plan.keep_small,
            plan.doc_ex,
            None,
        )
        .0
         .1
    } else {
        0
    };
    let items_after = rw.kept.len();
    let mut result = build_compact_result(
        &plan,
        &classify,
        &rw,
        item_chars.len(),
        items_after,
        tail_protected,
        governable_after,
        content_chars_before,
        args.min_context_share,
    );
    let first_changed = original_snapshot
        .iter()
        .zip(rw.kept.iter())
        .position(|(before, after)| before != after)
        .unwrap_or_else(|| rw.kept.len().min(original_snapshot.len()));
    result.obs_prefix_break_index = first_changed;
    result.obs_items_before = item_chars.len();
    result.compacted_data = Some(data.clone());
    restore_items(data, rw.kept);
    Ok((Some(result), None))
}

/// 可丢弃 item（reasoning 与 developer 进度）的字符总量。
fn discardable_chars(items: &[Value], item_chars: &[i64]) -> i64 {
    items
        .iter()
        .zip(item_chars.iter())
        .filter(|(item, _)| {
            item.is_object()
                && (item.get("type").and_then(Value::as_str) == Some("reasoning")
                    || is_developer_progress(item))
        })
        .map(|(_, n)| *n)
        .sum()
}

/// 把 items 数组写回 transcript data。
fn restore_items(data: &mut Value, items: Vec<Value>) {
    if let Some(Value::Array(arr)) = data.get_mut("items") {
        *arr = items;
    }
}

/// 保护尾部：tail_start 之后到首个 function_call(_output) 之前的条目一律 keep。
fn protect_tail(plan: &mut plan::Plan, items: &[Value]) -> i64 {
    let Some(ts) = plan.tail_start else {
        return 0;
    };
    let mut tail_end = items.len();
    for (idx, item) in items.iter().enumerate().skip(ts + 1) {
        let typ = item.get("type").and_then(Value::as_str).unwrap_or("");
        if typ == "function_call" || typ == "function_call_output" {
            tail_end = idx;
            break;
        }
    }
    let mut protected = 0i64;
    for i in ts..tail_end {
        plan.keep_ids.insert(i);
        protected += 1;
    }
    protected
}

/// 校验删除的 function_call 与 function_call_output 的 call_id 成对。
fn check_removed_pairing(rw: &rewrite::Rewrite) -> Result<(), ExitErr> {
    let removed_calls_set: HashSet<String> = rw.removed_calls.iter().cloned().collect();
    let removed_outputs_set: HashSet<String> = rw.removed_outputs.iter().cloned().collect();
    if removed_calls_set == removed_outputs_set {
        return Ok(());
    }
    let mut only_calls: Vec<String> = removed_calls_set
        .difference(&removed_outputs_set)
        .cloned()
        .collect();
    only_calls.sort();
    let mut only_outputs: Vec<String> = removed_outputs_set
        .difference(&removed_calls_set)
        .cloned()
        .collect();
    only_outputs.sort();
    Err(ExitErr {
        code: 4,
        stderr: vec![
            "错误：function_call 与 function_call_output 的 call_id 不成对，拒绝写回".to_string(),
            format!("未配对 call: {only_calls:?}"),
            format!("未配对 output: {only_outputs:?}"),
        ],
    })
}

/// 组装 CompactResult 统计。
#[allow(clippy::too_many_arguments)]
fn build_compact_result(
    plan: &plan::Plan,
    classify: &classify::Classification,
    rw: &rewrite::Rewrite,
    items_before: usize,
    items_after: usize,
    tail_protected: i64,
    governable_after: i64,
    content_chars_before: i64,
    min_context_share: f64,
) -> CompactResult {
    CompactResult {
        items_before,
        items_after,
        removed_calls: rw.removed_calls.len(),
        removed_outputs: rw.removed_outputs.len(),
        removed_other: rw.removed_other as usize,
        sidecared: rw.sidecared as usize,
        args_shrunk: rw.args_shrunk as usize,
        deduped: rw.deduped as usize,
        kept_small: classify.small_ids.len(),
        doc_exempt: classify.doc_exempt_ids.len(),
        protected_tail: tail_protected as usize,
        new_sidecars: rw.new_sidecars.clone(),
        reasons: if plan.reasons.is_empty() {
            vec!["force".to_string()]
        } else {
            plan.reasons.clone()
        },
        tier: plan.tier.clone().unwrap_or_else(|| "full".to_string()),
        governable_output_chars_after: governable_after,
        content_chars_before,
        content_chars_after: rw.content_chars_after,
        obs_share: plan.obs_share,
        obs_nominal_chars: plan.obs_nominal_chars,
        obs_total_chars: plan.obs_total_chars,
        obs_nominal_tokens: plan.obs_nominal_tokens,
        obs_total_tokens: plan.obs_total_tokens,
        obs_min_context_share: min_context_share,
        obs_shape_counts: classify.obs_shape_counts.clone(),
        obs_action_counts: classify.obs_action_counts.clone(),
        obs_prefix_break_index: 0,
        obs_items_before: items_before,
        compacted_data: None,
    }
}

pub fn sha1_hex(text: &str) -> String {
    use sha1::{Digest, Sha1};
    let mut hasher = Sha1::new();
    hasher.update(text.as_bytes());
    let result = hasher.finalize();
    let mut out = String::with_capacity(40);
    for b in result.iter() {
        out.push_str(&format!("{:02x}", b));
    }
    out
}
