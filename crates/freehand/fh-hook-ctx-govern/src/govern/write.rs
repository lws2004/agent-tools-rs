//! compact 写回与治理观测记录（do_compact / governance-observations）。

use super::compact::{compact_data, CompactResult};
use super::store::*;
use super::Io;
use crate::args::GovArgs;
use at_core::pyjson;
use serde_json::{Map, Value};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

pub fn pairs_to_map(pairs: &[(String, i64)]) -> Value {
    let mut map = Map::new();
    for (k, v) in pairs {
        map.insert(k.clone(), Value::from(*v));
    }
    Value::Object(map)
}

pub fn round6(x: f64) -> f64 {
    (x * 1_000_000.0).round_ties_even() / 1_000_000.0
}

pub fn record_governance_observation(
    path: &Path,
    args: &GovArgs,
    result: &CompactResult,
    reduction: f64,
    threshold: f64,
    decision: &str,
) {
    let obs_path = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("governance-observations.jsonl");
    let session = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    let mut rec = Map::new();
    rec.insert("ts".to_string(), Value::from(now_secs()));
    rec.insert("session".to_string(), Value::from(session));
    rec.insert("tier".to_string(), Value::from(result.tier.clone()));
    rec.insert(
        "reasons".to_string(),
        Value::Array(
            result
                .reasons
                .iter()
                .map(|r| Value::String(r.clone()))
                .collect(),
        ),
    );
    rec.insert(
        "nominal_chars".to_string(),
        Value::from(result.obs_nominal_chars),
    );
    rec.insert(
        "total_chars".to_string(),
        Value::from(result.obs_total_chars),
    );
    rec.insert(
        "nominal_tokens".to_string(),
        Value::from(result.obs_nominal_tokens),
    );
    rec.insert(
        "total_tokens".to_string(),
        Value::from(result.obs_total_tokens),
    );
    rec.insert(
        "nominal_share".to_string(),
        Value::from(round6(result.obs_share)),
    );
    rec.insert(
        "min_context_share".to_string(),
        Value::from(result.obs_min_context_share),
    );
    rec.insert(
        "shape_counts".to_string(),
        pairs_to_map(&result.obs_shape_counts),
    );
    rec.insert(
        "action_counts".to_string(),
        pairs_to_map(&result.obs_action_counts),
    );
    rec.insert(
        "realized_reduction".to_string(),
        Value::from(round6(reduction)),
    );
    rec.insert(
        "min_reduction_ratio".to_string(),
        Value::from(round6(threshold)),
    );
    rec.insert(
        "base_min_reduction_ratio".to_string(),
        Value::from(round6(args.min_reduction_ratio)),
    );
    rec.insert(
        "prefix_break_index".to_string(),
        Value::from(result.obs_prefix_break_index as i64),
    );
    rec.insert(
        "items_before".to_string(),
        Value::from(result.obs_items_before as i64),
    );
    rec.insert("apply".to_string(), Value::from(args.apply));
    rec.insert("decision".to_string(), Value::from(decision));
    let line = format!("{}\n", pyjson::dumps(&Value::Object(rec)));
    if let Ok(mut f) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&obs_path)
    {
        use std::io::Write;
        let _ = f.write_all(line.as_bytes());
    }
}

/// 在内存里执行压缩并返回结果，供 post_turn 与检查点合并为一次落盘。
pub fn compact_in_memory(
    path: &Path,
    args: &GovArgs,
    io: &mut Io,
) -> (Option<super::compact::CompactResult>, Option<String>, Value) {
    let mut data = match load_transcript(path) {
        Ok(d) => d,
        Err(e) => {
            for m in e.stderr {
                io.e(&m);
            }
            return (None, Some(format!("load failed: {}", e.code)), Value::Null);
        }
    };
    let (result, skip) = match super::compact::compact_data(&mut data, args, Some(path)) {
        Ok(v) => v,
        Err(e) => {
            for m in e.stderr {
                io.e(&m);
            }
            return (
                None,
                Some(format!("compact failed: {}", e.code)),
                Value::Null,
            );
        }
    };
    (result, skip, data)
}

/// 将内存中的压缩结果与检查点合并为一次落盘（保持原有并发签名、观测与回读）。
pub fn apply_merged_compact(
    path: &Path,
    args: &GovArgs,
    data: &Value,
    result: &super::compact::CompactResult,
    signature: Option<(u64, i64)>,
    before_bytes: u64,
    io: &mut Io,
) -> i32 {
    apply_compact(path, args, data, result, signature, before_bytes, io)
}

pub fn do_compact(path: &Path, args: &GovArgs, standalone: bool, io: &mut Io) -> i32 {
    let signature = transcript_signature(path);
    let mut data = match load_transcript(path) {
        Ok(d) => d,
        Err(e) => {
            for m in e.stderr {
                io.e(&m);
            }
            return e.code;
        }
    };
    let before_bytes = fs::metadata(path).map(|m| m.size()).unwrap_or(0);
    let (result, skip) = match compact_data(&mut data, args, Some(path)) {
        Ok(v) => v,
        Err(e) => {
            for m in e.stderr {
                io.e(&m);
            }
            return e.code;
        }
    };
    let Some(result) = result else {
        io.o(&format!("compact: 无需修剪：{}", skip.unwrap_or_default()));
        if standalone && !args.force {
            return 3;
        }
        return 0;
    };
    report_compact(&result, args, io);
    let chars_before = result.content_chars_before;
    let chars_after = result.content_chars_after;
    let reduction = if chars_before != 0 {
        1.0 - (chars_after as f64 / chars_before as f64)
    } else {
        0.0
    };
    io.o(&format!("compact: 内容收益={:.1}%", reduction * 100.0));
    let mut min_reduction = args.min_reduction_ratio;
    if result.tier == "discard" {
        min_reduction = f64::min(min_reduction, args.min_context_share / 4.0);
    }
    let below = !args.force && !args.emergency && reduction < min_reduction;
    record_governance_observation(
        path,
        args,
        &result,
        reduction,
        min_reduction,
        if below {
            "below_threshold"
        } else {
            "would_apply"
        },
    );
    if below {
        for sidecar in &result.new_sidecars {
            let _ = fs::remove_file(sidecar);
        }
        io.o(&format!(
            "compact: 无需修剪：内容收益 {:.1}% < 门槛 {:.0}%",
            reduction * 100.0,
            min_reduction * 100.0
        ));
        return if standalone { 3 } else { 0 };
    }
    if !args.apply {
        io.o("dry-run：未写回；加 --apply 生效");
        return 0;
    }
    record_governance_observation(path, args, &result, reduction, min_reduction, "applied");
    apply_compact(path, args, &data, &result, signature, before_bytes, io)
}

/// 打印压缩结果的固定摘要行。
pub fn report_compact(result: &CompactResult, args: &GovArgs, io: &mut Io) {
    io.o(&format!("compact: 原因: {}", result.reasons.join(", ")));
    io.o(&format!("compact: 档位: {}", result.tier));
    io.o(&format!(
        "compact: items: {} -> {}",
        result.items_before, result.items_after
    ));
    io.o(&format!(
        "compact: 移除: function_call={} function_call_output={} 其他={}",
        result.removed_calls, result.removed_outputs, result.removed_other
    ));
    io.o(&format!(
        "compact: 保留最近工具对={}",
        std::cmp::max(0, args.keep_recent_tool_pairs)
    ));
    io.o(&format!(
        "compact: sidecar 摘录={} 参数压缩={} 去重={} 小输出保留={} 文档豁免={}",
        result.sidecared, result.args_shrunk, result.deduped, result.kept_small, result.doc_exempt
    ));
    io.o(&format!("compact: 尾部原文保护={}", result.protected_tail));
}

/// 写回 transcript、更新 growth state 并回读确认。
fn apply_compact(
    path: &Path,
    args: &GovArgs,
    data: &Value,
    result: &CompactResult,
    signature: Option<(u64, i64)>,
    before_bytes: u64,
    io: &mut Io,
) -> i32 {
    if transcript_signature(path) != signature {
        for sidecar in &result.new_sidecars {
            let _ = fs::remove_file(sidecar);
        }
        io.o("compact: 放弃写回：治理期间 transcript 已被追加（检测到排队/插入消息）");
        return 3;
    }
    let backup = match write_data(path, data) {
        Ok(b) => b,
        Err(e) => {
            for m in e.stderr {
                io.e(&m);
            }
            return e.code;
        }
    };
    let after_bytes = fs::metadata(path).map(|m| m.size()).unwrap_or(0);
    let compressed_tokens = match args.context_tokens {
        Some(ct) if result.content_chars_before > 0 => std::cmp::max(
            1,
            (ct as f64 * result.content_chars_after as f64 / result.content_chars_before as f64)
                as i64,
        ),
        other => other.unwrap_or(0),
    };
    let save_ctx = if args.context_tokens.is_some() {
        Some(compressed_tokens)
    } else {
        None
    };
    save_growth_state(
        &state_file_path(path, args),
        result.governable_output_chars_after,
        save_ctx,
        args.window_tokens,
        Some(&result.tier),
        session_model_name(path).as_deref(),
    );
    let check = match load_transcript(path) {
        Ok(d) => d,
        Err(e) => {
            for m in e.stderr {
                io.e(&m);
            }
            return e.code;
        }
    };
    let n = check
        .get("items")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0);
    io.o(&format!("compact: 已回读确认 items={n}"));
    io.o(&format!("备份: {}", backup.display()));
    io.o(&format!("文件字节: {before_bytes} -> {after_bytes}"));
    0
}
