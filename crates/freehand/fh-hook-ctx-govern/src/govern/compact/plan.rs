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
    pub smart_recent_ids: HashSet<String>,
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

pub fn scan(
    items: &[Value],
    args: &GovArgs,
    content_chars_before: i64,
    discardable_chars: i64,
    transcript_path: Option<&Path>,
) -> Result<Option<Plan>, String> {
    let ix = scan_items(items);
    if !ix.pending.is_empty() && !args.force {
        return Err(format!("末尾有未返回的工具调用：{}", ix.pending.len()));
    }
    let paired_call_ids: Vec<String> = ix
        .call_order
        .iter()
        .filter(|cid| ix.output_ids.contains(*cid))
        .cloned()
        .collect();
    let recent_tool_ids: HashSet<String> =
        ctx_govern_core::selection::recent_call_ids(&paired_call_ids, args.keep_recent_tool_pairs)
            .into_iter()
            .collect();
    let keep_recent = args.keep_recent_tool_pairs.max(0) as usize;
    // 动态保留：固定最近 N 对之外，再保留字符量大的近期输出对（避免刚产生的大日志立刻被折叠）。
    let mut smart_recent_ids = recent_tool_ids.clone();
    let smart_cap = std::cmp::max(keep_recent, 8);
    if paired_call_ids.len() > smart_cap {
        let mut sized: Vec<(i64, usize, String)> = Vec::new();
        for (pos, cid) in paired_call_ids.iter().enumerate() {
            if smart_recent_ids.contains(cid) {
                continue;
            }
            let mut chars = 0i64;
            for item in items {
                if item.get("call_id").and_then(Value::as_str) == Some(cid.as_str())
                    && item.get("type").and_then(Value::as_str) == Some("function_call_output")
                {
                    chars = item_context_chars(item);
                }
            }
            if chars > args.keep_small_tokens * 4 {
                sized.push((chars, pos, cid.clone()));
            }
        }
        sized.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
        for (_, _, cid) in sized.into_iter().take(3) {
            smart_recent_ids.insert(cid);
        }
    }
    // 受保护工具与 CCR 豁免工具都不计入未治理体量、也不折叠（与 pi ccrExemptTools 同口径）。
    let mut protected = protected_tool_names(&args.protected_tools);
    protected.extend(protected_tool_names(&args.ccr_exempt_tools));
    let protected_ids: HashSet<String> = ix
        .call_names
        .iter()
        .filter(|(cid, name)| {
            ctx_govern_core::classify::is_protected_tool(name, &protected)
                && ix.output_ids.contains(*cid)
        })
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
        keep_ids: ix.keep_ids,
        tail_start: ix.tail_start,
        recent_tool_ids,
        smart_recent_ids,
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

/// 首轮扫描得到的状态：未返回调用、已返回调用、调用名与天然 keep 的条目。
#[derive(Default)]
struct CallIndex {
    pending: HashSet<String>,
    output_ids: HashSet<String>,
    call_order: Vec<String>,
    call_names: HashMap<String, String>,
    keep_ids: HashSet<usize>,
    tail_start: Option<usize>,
}

/// 一轮遍历收集 function_call / output 配对信息与 user/结论/检查点位置。
fn scan_items(items: &[Value]) -> CallIndex {
    let mut ix = CallIndex::default();
    for (i, item) in items.iter().enumerate() {
        if !item.is_object() {
            continue;
        }
        let typ = item.get("type").and_then(Value::as_str).unwrap_or("");
        if typ == "function_call" {
            if let Some(cid) = item.get("call_id").and_then(Value::as_str) {
                ix.pending.insert(cid.to_string());
                ix.call_order.push(cid.to_string());
                ix.call_names
                    .insert(cid.to_string(), call_display_name(item));
            }
        } else if typ == "function_call_output" {
            if let Some(cid) = item.get("call_id").and_then(Value::as_str) {
                ix.pending.remove(cid);
                ix.output_ids.insert(cid.to_string());
            }
        }
        let is_user = is_user_item(item);
        if is_user || is_assistant_conclusion(item) || is_internal_checkpoint(item) {
            ix.keep_ids.insert(i);
        }
        if is_user {
            ix.tail_start = Some(i);
        }
    }
    ix
}

/// function_call 的显示名：优先顶层 `name`，回退 `function.name`。
fn call_display_name(item: &Value) -> String {
    let name = item
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if !name.is_empty() {
        return name;
    }
    item.get("function")
        .and_then(Value::as_object)
        .and_then(|f| f.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}
