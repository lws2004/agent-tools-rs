//! 逐条改写：保留/截断/去重/sidecar 摘录。

use super::super::compact::shrink_call_arguments;
use super::classify::Classification;
use super::plan::Plan;
use crate::args::GovArgs;
use crate::excerpt::*;
use crate::govern::stats::*;
use crate::text::*;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

pub struct Rewrite {
    pub kept: Vec<Value>,
    pub pointer_by_call: HashMap<String, String>,
    pub deduped: i64,
    pub removed_calls: Vec<String>,
    pub removed_outputs: Vec<String>,
    pub removed_other: i64,
    pub sidecared: i64,
    pub args_shrunk: i64,
    pub new_sidecars: Vec<String>,
    pub content_chars_after: i64,
}

#[allow(unused_variables)]
// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(
    clippy::cognitive_complexity,
    clippy::excessive_nesting,
    clippy::too_many_lines
)]
pub fn rewrite(
    original_items: Vec<Value>,
    args: &GovArgs,
    transcript_path: Option<&Path>,
    plan: &Plan,
    classify: &Classification,
) -> Rewrite {
    let item_chars: Vec<i64> = original_items.iter().map(item_context_chars).collect();
    let recent_tool_ids = &plan.recent_tool_ids;
    let protected_ids = &plan.protected_ids;
    let ccr_only = plan.tier.as_deref() == Some("ccr");
    let discard_only = plan.tier.as_deref() == Some("discard");
    let mut obs_action_counts = classify.obs_action_counts.clone();
    let sidecar_ids = &classify.sidecar_ids;
    let existing_sidecar_ids = &classify.existing_sidecar_ids;
    let small_ids = &classify.small_ids;
    let doc_exempt_ids = &classify.doc_exempt_ids;
    let dup_target = &classify.dup_target;
    let retained_output_ids = &classify.retained_output_ids;
    let sidecar_kinds = &classify.sidecar_kinds;
    let keep_ids = plan.keep_ids.clone();
    let items = &original_items;
    let mut kept: Vec<Value> = Vec::new();
    let mut pointer_by_call: HashMap<String, String> = HashMap::new();
    let mut deduped = 0i64;
    let mut removed_calls: Vec<String> = Vec::new();
    let mut removed_outputs: Vec<String> = Vec::new();
    let mut removed_other = 0i64;
    let mut sidecared = 0i64;
    let mut args_shrunk = 0i64;
    let mut new_sidecars: Vec<String> = Vec::new();
    let mut content_chars_after = 0i64;
    for (index, mut item) in original_items.into_iter().enumerate() {
        if !item.is_object() {
            kept.push(item);
            content_chars_after += item_chars[index];
            continue;
        }
        if keep_ids.contains(&index) {
            if is_user_item(&item) {
                let changed = trim_user_context(&mut item);
                if has_trigger_marker(std::slice::from_ref(&item)) {
                    continue;
                }
                content_chars_after += if changed {
                    item_context_chars(&item)
                } else {
                    item_chars[index]
                };
            } else {
                content_chars_after += item_chars[index];
            }
            kept.push(item);
            continue;
        }
        let typ = item.get("type").and_then(Value::as_str).unwrap_or("");
        let is_call = typ == "function_call";
        let is_output = typ == "function_call_output";
        let is_reasoning = typ == "reasoning";
        if is_call || is_output {
            if let Some(cid) = item.get("call_id").and_then(Value::as_str) {
                if recent_tool_ids.contains(cid) {
                    kept.push(item);
                    content_chars_after += item_chars[index];
                    continue;
                }
            }
        }
        if is_call {
            let call_id = item_call_id(&item).unwrap_or_default();
            if protected_ids.contains(&call_id) {
                kept.push(item);
                content_chars_after += item_chars[index];
                continue;
            }
            if retained_output_ids.contains(&call_id) || ccr_only {
                let mut modified = false;
                if !discard_only
                    && shrink_call_arguments(
                        &mut item,
                        index,
                        transcript_path,
                        args,
                        &mut new_sidecars,
                    )
                {
                    args_shrunk += 1;
                    modified = true;
                    if let Some(e) = obs_action_counts
                        .iter_mut()
                        .find(|(k, _)| k == "args_shrunk")
                    {
                        e.1 += 1;
                    }
                }
                content_chars_after += if modified {
                    item_context_chars(&item)
                } else {
                    item_chars[index]
                };
                kept.push(item);
                continue;
            }
            if discard_only {
                kept.push(item);
                content_chars_after += item_chars[index];
                continue;
            }
            removed_calls.push(call_id);
            continue;
        }
        if is_output {
            let call_id = item
                .get("call_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if protected_ids.contains(&call_id) {
                kept.push(item);
                content_chars_after += item_chars[index];
                continue;
            }
            if existing_sidecar_ids.contains(&call_id) {
                kept.push(item);
                content_chars_after += item_chars[index];
                continue;
            }
            if let Some(first) = dup_target.get(&call_id) {
                let pointer = pointer_by_call.get(first).cloned().unwrap_or_default();
                let mut modified = false;
                if args.apply && !pointer.is_empty() {
                    set_output_payload(
                        &mut item,
                        &format!("[与 {first} 的输出完全相同：{pointer}；如需原文请按指针回读]"),
                    );
                    deduped += 1;
                    modified = true;
                }
                content_chars_after += if modified {
                    item_context_chars(&item)
                } else {
                    item_chars[index]
                };
                kept.push(item);
                continue;
            }
            if sidecar_ids.contains(&call_id) {
                let payload = output_payload_ref(&item);
                let pointer = if args.apply {
                    let ptr = write_tool_sidecar(
                        transcript_path.unwrap_or_else(|| Path::new("transcript.json")),
                        index,
                        &call_id,
                        &payload,
                    );
                    if let Some(tp) = transcript_path {
                        new_sidecars.push(
                            tp.parent()
                                .unwrap_or_else(|| Path::new("."))
                                .join(&ptr)
                                .to_string_lossy()
                                .into_owned(),
                        );
                    }
                    ptr
                } else {
                    "tool_sidecars/（dry-run 未写盘）".to_string()
                };
                pointer_by_call.insert(call_id.clone(), pointer.clone());
                let keep_tokens = std::cmp::max(
                    args.keep_min_tokens,
                    (args.min_tool_output_tokens as f64 * args.keep_ratio_of_threshold) as i64,
                );
                let keep_chars = tokens_to_chars(keep_tokens);
                let kind = sidecar_kinds
                    .get(&call_id)
                    .copied()
                    .unwrap_or(ContentKind::Log);
                let new_payload = excerpt_with_pointer_kind(&payload, keep_chars, &pointer, kind);
                set_output_payload(&mut item, &new_payload);
                content_chars_after += item_context_chars(&item);
                kept.push(item);
                sidecared += 1;
                continue;
            }
            if small_ids.contains(&call_id) || doc_exempt_ids.contains(&call_id) {
                kept.push(item);
                content_chars_after += item_chars[index];
                continue;
            }
            if ccr_only || discard_only {
                kept.push(item);
                content_chars_after += item_chars[index];
                continue;
            }
            removed_outputs.push(call_id);
            continue;
        }
        if is_reasoning || is_developer_progress(&item) {
            if ccr_only {
                kept.push(item);
                content_chars_after += item_chars[index];
                continue;
            }
            removed_other += 1;
            continue;
        }
        kept.push(item);
        content_chars_after += item_chars[index];
    }

    Rewrite {
        kept,
        pointer_by_call,
        deduped,
        removed_calls,
        removed_outputs,
        removed_other,
        sidecared,
        args_shrunk,
        new_sidecars,
        content_chars_after,
    }
}
