//! 调用对扫描、保护集与触发门槛判定。

use crate::args::GovArgs;
use crate::excerpt::*;
use crate::govern::stats::*;
use crate::govern::summary::is_internal_checkpoint;
use crate::text::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub struct Plan {
    pub keep_ids: HashSet<usize>,
    pub tail_start: Option<usize>,
    pub recent_tool_ids: HashSet<String>,
    pub protected_ids: HashSet<String>,
    pub excluded_ids: HashSet<String>,
    pub keep_small: i64,
    pub doc_ex: i64,
    pub doc_cache: HashMap<String, bool>,
    pub reasons: Vec<String>,
    pub tier: Option<String>,
    pub obs_nominal_chars: i64,
    pub obs_share: f64,
    pub obs_nominal_tokens: i64,
    pub obs_total_chars: i64,
    pub obs_total_tokens: i64,
}

// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(clippy::excessive_nesting, clippy::too_many_lines)]
pub fn scan(
    items: &[Value],
    args: &GovArgs,
    content_chars_before: i64,
    discardable_chars: i64,
    transcript_path: Option<&Path>,
) -> Result<Option<Plan>, String> {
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
        return Err(format!("末尾有未返回的工具调用：{}", pending.len()));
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
        return Ok(None);
    }

    Ok(Some(Plan {
        keep_ids,
        tail_start,
        recent_tool_ids,
        protected_ids,
        excluded_ids,
        keep_small,
        doc_ex,
        doc_cache,
        reasons,
        tier,
        obs_nominal_chars,
        obs_share,
        obs_nominal_tokens,
        obs_total_chars,
        obs_total_tokens,
    }))
}
