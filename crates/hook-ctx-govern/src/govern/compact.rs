//! 无损/全量压缩与写回（等价 govern.py 的 compact 相关部分）。

use super::stats::*;
use super::summary::*;
use super::ExitErr;
use crate::args::GovArgs;
use crate::excerpt::*;
use crate::text::*;
use at_core::pyjson;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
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
    let items = &original_items;
    let item_chars: Vec<i64> = items.iter().map(item_context_chars).collect();
    let content_chars_before: i64 = item_chars.iter().sum();
    let discardable_chars: i64 = items
        .iter()
        .zip(item_chars.iter())
        .filter(|(item, _)| {
            item.is_object()
                && (item.get("type").and_then(Value::as_str) == Some("reasoning")
                    || is_developer_progress(item))
        })
        .map(|(_, n)| *n)
        .sum();

    let mut pending: HashSet<String> = HashSet::new();
    let mut output_ids: HashSet<String> = HashSet::new();
    let mut call_order: Vec<String> = Vec::new();
    let mut call_names: HashMap<String, String> = HashMap::new();
    let mut keep_ids: HashSet<usize> = HashSet::new();
    let mut tail_start: Option<usize> = None;
    for (i, item) in items.iter().enumerate() {
        if !item.is_object() {
            continue;
        }
        let typ = item.get("type").and_then(Value::as_str).unwrap_or("");
        if typ == "function_call" {
            if let Some(cid) = item.get("call_id").and_then(Value::as_str) {
                pending.insert(cid.to_string());
                let mut name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if name.is_empty() {
                    if let Some(f) = item.get("function").and_then(Value::as_object) {
                        name = f
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                    }
                }
                call_order.push(cid.to_string());
                call_names.insert(cid.to_string(), name);
            }
        } else if typ == "function_call_output" {
            if let Some(cid) = item.get("call_id").and_then(Value::as_str) {
                pending.remove(cid);
                output_ids.insert(cid.to_string());
            }
        }
        let is_user = is_user_item(item);
        if is_user || is_assistant_conclusion(item) || is_internal_checkpoint(item) {
            keep_ids.insert(i);
        }
        if is_user {
            tail_start = Some(i);
        }
    }
    if !pending.is_empty() && !args.force {
        let n = pending.len();
        if let Some(Value::Array(arr)) = data.get_mut("items") {
            *arr = original_items;
        }
        return Ok((None, Some(format!("末尾有未返回的工具调用：{n}"))));
    }
    let paired_call_ids: Vec<String> = call_order
        .iter()
        .filter(|cid| output_ids.contains(*cid))
        .cloned()
        .collect();
    let keep_recent = std::cmp::max(0, args.keep_recent_tool_pairs) as usize;
    let recent_tool_ids: HashSet<String> = if keep_recent > 0 {
        let start = paired_call_ids.len().saturating_sub(keep_recent);
        paired_call_ids[start..].iter().cloned().collect()
    } else {
        HashSet::new()
    };
    let protected = protected_tool_names(&args.protected_tools);
    let protected_ids: HashSet<String> = call_names
        .iter()
        .filter(|(cid, name)| protected.contains(*name) && output_ids.contains(*cid))
        .map(|(cid, _)| cid.clone())
        .collect();
    let excluded_ids: HashSet<String> = recent_tool_ids.union(&protected_ids).cloned().collect();
    let keep_small = keep_small_chars(args.keep_small_tokens);
    let doc_ex = doc_exempt_max_tokens(args.doc_exempt_max_tokens);
    // stats 阶段把文档形态判定写入缓存，classify 阶段复用（避免同一输出重复 looks_like_document）。
    let mut doc_cache: HashMap<String, bool> = HashMap::new();
    let ((ex_count, ex_chars), (_, obs_nominal_chars)) = governable_stats_both(
        items,
        &excluded_ids,
        keep_small,
        doc_ex,
        Some(&mut doc_cache),
    );
    let (reasons, tier) = should_compact_with(
        items,
        args,
        transcript_path.unwrap_or_else(|| Path::new("transcript.json")),
        content_chars_before,
        discardable_chars,
        ex_count,
        ex_chars,
    );
    let obs_total_chars: i64 = content_chars_before;
    let obs_nominal_tokens = chars_to_tokens(obs_nominal_chars);
    let obs_total_tokens = chars_to_tokens(obs_total_chars);
    let obs_share = if obs_total_chars != 0 {
        obs_nominal_chars as f64 / obs_total_chars as f64
    } else {
        0.0
    };
    if !args.force && reasons.is_empty() {
        if let Some(Value::Array(arr)) = data.get_mut("items") {
            *arr = original_items;
        }
        return Ok((None, Some("未达到自动修剪门槛".to_string())));
    }
    let ccr_only = tier.as_deref() == Some("ccr");
    let discard_only = tier.as_deref() == Some("discard");

    let mut sidecar_ids: HashSet<String> = HashSet::new();
    let mut existing_sidecar_ids: HashSet<String> = HashSet::new();
    let mut small_ids: HashSet<String> = HashSet::new();
    let mut doc_exempt_ids: HashSet<String> = HashSet::new();
    let mut dup_target: HashMap<String, String> = HashMap::new();
    let mut obs_shape_counts: Vec<(String, i64)> = Vec::new();
    let mut seen_payloads: HashMap<String, String> = HashMap::new();
    let mut new_sidecars: Vec<String> = Vec::new();
    let mut sidecar_kinds: HashMap<String, ContentKind> = HashMap::new();
    if !discard_only && !args.no_sidecar && transcript_path.is_some() {
        for item in items {
            if item.get("type").and_then(Value::as_str) != Some("function_call_output") {
                continue;
            }
            let Some(call_id) = item.get("call_id").and_then(Value::as_str) else {
                continue;
            };
            if call_id.is_empty() || recent_tool_ids.contains(call_id) {
                continue;
            }
            let payload = output_payload_ref(item);
            let n = char_len(&payload);
            let doc_len_ok = doc_ex > 0 && chars_to_tokens(n) <= doc_ex;
            let has_sidecar_marker = payload.contains(SIDECAR_MARKER);
            let need_looks_doc = doc_len_ok
                || (n > keep_small && !has_sidecar_marker && n <= DOC_EXCERPT_MAX_CHARS as i64);
            let looks_doc = need_looks_doc
                && doc_cache
                    .get(call_id)
                    .copied()
                    .unwrap_or_else(|| looks_like_document(&payload));
            if doc_len_ok && looks_doc {
                doc_exempt_ids.insert(call_id.to_string());
            } else if n <= keep_small {
                small_ids.insert(call_id.to_string());
            } else if has_sidecar_marker {
                existing_sidecar_ids.insert(call_id.to_string());
            } else {
                let digest = sha1_hex(&payload);
                if let Some(first) = seen_payloads.get(&digest) {
                    dup_target.insert(call_id.to_string(), first.clone());
                } else {
                    seen_payloads.insert(digest, call_id.to_string());
                    sidecar_ids.insert(call_id.to_string());
                    let kind = content_kind_with_doc(&payload, looks_doc);
                    sidecar_kinds.insert(call_id.to_string(), kind);
                    let kind_name = match kind {
                        ContentKind::Document => "document",
                        ContentKind::Code => "code",
                        ContentKind::Log => "log",
                    };
                    if let Some(e) = obs_shape_counts.iter_mut().find(|(k, _)| k == kind_name) {
                        e.1 += 1;
                    } else {
                        obs_shape_counts.push((kind_name.to_string(), 1));
                    }
                }
            }
        }
    }
    let mut obs_action_counts: Vec<(String, i64)> = vec![
        ("sidecar".to_string(), sidecar_ids.len() as i64),
        ("dedup".to_string(), dup_target.len() as i64),
        ("small".to_string(), small_ids.len() as i64),
        ("doc_exempt".to_string(), doc_exempt_ids.len() as i64),
        ("args_shrunk".to_string(), 0),
    ];
    let mut retained_output_ids: HashSet<String> = sidecar_ids.clone();
    retained_output_ids.extend(existing_sidecar_ids.iter().cloned());
    retained_output_ids.extend(small_ids.iter().cloned());
    retained_output_ids.extend(doc_exempt_ids.iter().cloned());
    retained_output_ids.extend(dup_target.keys().cloned());

    let mut tail_protected = 0i64;
    if let Some(ts) = tail_start {
        let mut tail_end = items.len();
        for (idx, item) in items.iter().enumerate().skip(ts + 1) {
            let typ = item.get("type").and_then(Value::as_str).unwrap_or("");
            if typ == "function_call" || typ == "function_call_output" {
                tail_end = idx;
                break;
            }
        }
        for i in ts..tail_end {
            keep_ids.insert(i);
            tail_protected += 1;
        }
    }

    let mut kept: Vec<Value> = Vec::new();
    let mut pointer_by_call: HashMap<String, String> = HashMap::new();
    let mut deduped = 0i64;
    let mut removed_calls: Vec<String> = Vec::new();
    let mut removed_outputs: Vec<String> = Vec::new();
    let mut removed_other = 0i64;
    let mut sidecared = 0i64;
    let mut args_shrunk = 0i64;
    let total_before = items.len();
    // 增量累计 kept 的上下文体量：未修改项复用 item_chars，仅对改写项重新计量。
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

    let removed_calls_set: HashSet<String> = removed_calls.iter().cloned().collect();
    let removed_outputs_set: HashSet<String> = removed_outputs.iter().cloned().collect();
    if removed_calls_set != removed_outputs_set {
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
        return Err(ExitErr {
            code: 4,
            stderr: vec![
                "错误：function_call 与 function_call_output 的 call_id 不成对，拒绝写回"
                    .to_string(),
                format!("未配对 call: {only_calls:?}"),
                format!("未配对 output: {only_outputs:?}"),
            ],
        });
    }
    if !args.force
        && kept.len() >= total_before
        && sidecared == 0
        && deduped == 0
        && args_shrunk == 0
    {
        if let Some(Value::Array(arr)) = data.get_mut("items") {
            *arr = kept;
        }
        return Ok((None, Some("修剪未减少条目".to_string())));
    }

    let governable_after = if args.apply {
        governable_stats_both(&kept, &excluded_ids, keep_small, doc_ex, None)
            .0
             .1
    } else {
        0
    };
    let items_after = kept.len();
    if let Some(Value::Array(arr)) = data.get_mut("items") {
        *arr = kept;
    }
    Ok((
        Some(CompactResult {
            items_before: total_before,
            items_after,
            removed_calls: removed_calls.len(),
            removed_outputs: removed_outputs.len(),
            removed_other: removed_other as usize,
            sidecared: sidecared as usize,
            args_shrunk: args_shrunk as usize,
            deduped: deduped as usize,
            kept_small: small_ids.len(),
            doc_exempt: doc_exempt_ids.len(),
            protected_tail: tail_protected as usize,
            new_sidecars,
            reasons: if reasons.is_empty() {
                vec!["force".to_string()]
            } else {
                reasons
            },
            tier: tier.unwrap_or_else(|| "full".to_string()),
            governable_output_chars_after: governable_after,
            content_chars_before,
            content_chars_after,
            obs_share,
            obs_nominal_chars,
            obs_total_chars,
            obs_nominal_tokens,
            obs_total_tokens,
            obs_min_context_share: args.min_context_share,
            obs_shape_counts,
            obs_action_counts,
        }),
        None,
    ))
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
