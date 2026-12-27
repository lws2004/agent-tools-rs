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
// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(clippy::excessive_nesting)]
pub fn classify(
    items: &[Value],
    args: &GovArgs,
    transcript_path: Option<&Path>,
    plan: &Plan,
    doc_cache: &mut HashMap<String, bool>,
) -> Classification {
    let recent_tool_ids = &plan.recent_tool_ids;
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
