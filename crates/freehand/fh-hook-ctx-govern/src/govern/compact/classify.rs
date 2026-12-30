//! 输出分类与 sidecar 分流计划。

use super::super::compact::sha1_hex;
use super::plan::Plan;
use crate::args::GovArgs;
use crate::excerpt::*;
use crate::text::output_payload_ref;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub struct Classification {
    pub sidecar_ids: HashSet<String>,
    pub existing_sidecar_ids: HashSet<String>,
    pub small_ids: HashSet<String>,
    pub doc_exempt_ids: HashSet<String>,
    pub dup_target: HashMap<String, String>,
    pub obs_shape_counts: Vec<(String, i64)>,
    pub obs_action_counts: Vec<(String, i64)>,
    pub retained_output_ids: HashSet<String>,
    pub sidecar_kinds: HashMap<String, ContentKind>,
}

#[allow(unused_variables)]
pub fn classify(
    items: &[Value],
    args: &GovArgs,
    transcript_path: Option<&Path>,
    plan: &Plan,
    doc_cache: &mut HashMap<String, bool>,
) -> Classification {
    let recent_tool_ids = &plan.smart_recent_ids;
    let keep_small = plan.keep_small;
    let doc_ex = plan.doc_ex;
    let discard_only = plan.tier.as_deref() == Some("discard");
    let mut sidecar_ids: HashSet<String> = HashSet::new();
    let mut existing_sidecar_ids: HashSet<String> = HashSet::new();
    let mut small_ids: HashSet<String> = HashSet::new();
    let mut doc_exempt_ids: HashSet<String> = HashSet::new();
    let mut dup_target: HashMap<String, String> = HashMap::new();
    let mut obs_shape_counts: Vec<(String, i64)> = Vec::new();
    let mut seen_payloads: HashMap<String, String> = HashMap::new();
    let mut sidecar_kinds: HashMap<String, ContentKind> = HashMap::new();
    if !discard_only && !args.no_sidecar && transcript_path.is_some() {
        for item in items {
            let Some((call_id, kind)) =
                classify_output_item(item, recent_tool_ids, keep_small, doc_ex, doc_cache)
            else {
                continue;
            };
            match kind {
                OutputKind::DocExempt => {
                    doc_exempt_ids.insert(call_id);
                }
                OutputKind::Small => {
                    small_ids.insert(call_id);
                }
                OutputKind::ExistingSidecar => {
                    existing_sidecar_ids.insert(call_id);
                }
                OutputKind::Candidate { digest, kind } => {
                    if let Some(first) = seen_payloads.get(&digest) {
                        dup_target.insert(call_id, first.clone());
                        continue;
                    }
                    seen_payloads.insert(digest, call_id.clone());
                    sidecar_ids.insert(call_id.clone());
                    sidecar_kinds.insert(call_id, kind);
                    bump_shape_count(&mut obs_shape_counts, kind);
                }
            }
        }
    }
    let obs_action_counts: Vec<(String, i64)> = vec![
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
    Classification {
        sidecar_ids,
        existing_sidecar_ids,
        small_ids,
        doc_exempt_ids,
        dup_target,
        obs_shape_counts,
        obs_action_counts,
        retained_output_ids,
        sidecar_kinds,
    }
}

/// 单条 function_call_output 的分类结果。
enum OutputKind {
    DocExempt,
    Small,
    ExistingSidecar,
    Candidate { digest: String, kind: ContentKind },
}

/// 判定单条 item 的输出类别；非 output、call_id 为空或属最近工具时返回 None。
fn classify_output_item(
    item: &Value,
    recent_tool_ids: &HashSet<String>,
    keep_small: i64,
    doc_ex: i64,
    doc_cache: &mut HashMap<String, bool>,
) -> Option<(String, OutputKind)> {
    if item.get("type").and_then(Value::as_str) != Some("function_call_output") {
        return None;
    }
    let call_id = item.get("call_id").and_then(Value::as_str)?;
    if call_id.is_empty() || recent_tool_ids.contains(call_id) {
        return None;
    }
    let payload = output_payload_ref(item);
    let n = char_len(&payload);
    let tokens = chars_to_tokens(n);
    let has_sidecar_marker = payload.contains(SIDECAR_MARKER);
    let need_looks_doc =
        (doc_ex > 0 && tokens <= doc_ex) || (n > keep_small && !has_sidecar_marker);
    let looks_doc = need_looks_doc
        && doc_cache
            .get(call_id)
            .copied()
            .unwrap_or_else(|| looks_like_document(&payload));
    // 分类次序由共享内核给出（已折叠 → 过小 → 低收益 → 文档豁免 → 去重 → 折叠）。
    let facts = ctx_govern_core::classify::CandidateFacts {
        chars: n,
        tokens,
        folded: has_sidecar_marker,
        duplicate: false,
        looks_document: looks_doc,
        over_threshold: true,
        ineligible: false,
    };
    let limits = ctx_govern_core::classify::CandidateLimits {
        keep_small_chars: keep_small,
        // freehand 在 classify 阶段不做低收益守卫（留到 rewrite 才有 keep_chars），
        // 传 0 表示不触发该档；rewrite 的 worth_folding 仍按原文比例判。
        keep_chars: 0,
        doc_exempt_tokens: doc_ex,
    };
    match ctx_govern_core::classify::classify(&facts, &limits) {
        ctx_govern_core::classify::Action::AlreadyFolded => {
            return Some((call_id.to_string(), OutputKind::ExistingSidecar))
        }
        ctx_govern_core::classify::Action::KeepSmall => {
            return Some((call_id.to_string(), OutputKind::Small))
        }
        ctx_govern_core::classify::Action::KeepDocument => {
            return Some((call_id.to_string(), OutputKind::DocExempt))
        }
        _ => {}
    }
    let digest = sha1_hex(&payload);
    let kind = content_kind_with_doc(&payload, looks_doc);
    Some((call_id.to_string(), OutputKind::Candidate { digest, kind }))
}

/// 按内容类型累加形状统计。
fn bump_shape_count(counts: &mut Vec<(String, i64)>, kind: ContentKind) {
    let kind_name = match kind {
        ContentKind::Document => "document",
        ContentKind::Code => "code",
        ContentKind::Log => "log",
    };
    if let Some(e) = counts.iter_mut().find(|(k, _)| k == kind_name) {
        e.1 += 1;
    } else {
        counts.push((kind_name.to_string(), 1));
    }
}
