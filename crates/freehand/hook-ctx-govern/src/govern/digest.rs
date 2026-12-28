//! 全量摘要归档（digest）与只读验证（verify）。

use super::store::*;
use super::summary::*;
use super::Io;
use crate::args::GovArgs;
use crate::text::*;
use at_core::pyjson;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

pub fn do_digest(path: &Path, args: &GovArgs, io: &mut Io) -> i32 {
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
    let items = data
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let before_bytes = fs::metadata(path).map(|m| m.size()).unwrap_or(0);
    if !pending_tool_call_ids(items).is_empty() && !args.force {
        io.e("digest: 末尾有未返回工具调用，拒绝");
        return 4;
    }
    let before_len = items.len();
    let keep_recent = std::cmp::max(1, args.keep_recent_pairs) as usize;
    let keep_from = keep_from_index(items, keep_recent);
    let (keep, archived) = split_keep_archive(items, keep_from);
    if archived.is_empty() {
        io.o("digest: 无可归档条目");
        return 3;
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("transcript");
    let archive_path = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("digests")
        .join(format!("{stem}.{}.json", now_unix()));
    if args.apply {
        let _ = fs::create_dir_all(archive_path.parent().unwrap_or_else(|| Path::new(".")));
        let archive_obj = serde_json::json!({"items": archived});
        let _ = fs::write(&archive_path, pyjson::dumps(&archive_obj));
    }
    if let Some(items_mut) = data.get_mut("items").and_then(Value::as_array_mut) {
        *items_mut = keep.clone();
    }
    if args.apply {
        if transcript_signature(path) != signature {
            io.o("digest: 放弃写回：治理期间 transcript 已被追加");
            return 3;
        }
        let backup = match write_data(path, &data) {
            Ok(b) => b,
            Err(e) => {
                for m in e.stderr {
                    io.e(&m);
                }
                return e.code;
            }
        };
        save_growth_state(
            &state_file_path(path, args),
            0,
            args.context_tokens,
            None,
            Some("digest"),
            session_model_name(path).as_deref(),
        );
        io.o(&format!(
            "digest: items {} -> {} 归档 {}",
            before_len,
            keep.len(),
            archived.len()
        ));
        let rel = archive_path
            .strip_prefix(path.parent().unwrap_or_else(|| Path::new(".")))
            .unwrap_or(&archive_path);
        io.o(&format!("digest: 归档文件 {}", rel.display()));
        io.o(&format!("digest: 备份 {}", backup.display()));
    } else {
        io.o(&format!(
            "digest: dry-run items {} -> {} 归档 {}（未写回；加 --apply 生效）",
            before_len,
            keep.len(),
            archived.len()
        ));
        let _ = before_bytes;
    }
    0
}

/// 尚未返回的 function_call 的 call_id 集合。
fn pending_tool_call_ids(items: &[Value]) -> HashSet<String> {
    let mut pending: HashSet<String> = HashSet::new();
    for it in items {
        if !it.is_object() {
            continue;
        }
        let typ = it.get("type").and_then(Value::as_str).unwrap_or("");
        if typ == "function_call" {
            if let Some(cid) = it.get("call_id").and_then(Value::as_str) {
                pending.insert(cid.to_string());
            }
        } else if typ == "function_call_output" {
            if let Some(cid) = it.get("call_id").and_then(Value::as_str) {
                pending.remove(cid);
            }
        }
    }
    pending
}

/// 保留区起点：倒数第 keep_recent+1 个 user 消息的位置。
fn keep_from_index(items: &[Value], keep_recent: usize) -> usize {
    let user_positions: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, it)| is_user_item(it))
        .map(|(i, _)| i)
        .collect();
    if !user_positions.is_empty() {
        let idx = user_positions.len().saturating_sub(keep_recent + 1);
        user_positions[idx]
    } else {
        items.len().saturating_sub(keep_recent * 6)
    }
}

/// 分拆 keep / archive；内部检查点与 keep_from 之后一律保留。
fn split_keep_archive(items: &[Value], keep_from: usize) -> (Vec<Value>, Vec<Value>) {
    let mut keep: Vec<Value> = Vec::new();
    let mut archived: Vec<Value> = Vec::new();
    for (i, it) in items.iter().enumerate() {
        if !it.is_object() || is_internal_checkpoint(it) || i >= keep_from {
            keep.push(it.clone());
        } else {
            archived.push(it.clone());
        }
    }
    (keep, archived)
}

pub fn do_verify(path: &Path, section_title: Option<&str>, io: &mut Io) -> i32 {
    let data = match load_transcript(path) {
        Ok(d) => d,
        Err(e) => {
            for m in e.stderr {
                io.e(&m);
            }
            return e.code;
        }
    };
    let items = data
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let counts = count_types(items);
    io.o(&format!(
        "verify: items={} counts={}",
        items.len(),
        py_dict_repr(&counts)
    ));
    if let Some(title) = section_title {
        let marker = section_marker(title);
        let found = items
            .iter()
            .any(|i| i.is_object() && item_text(i).contains(&marker));
        io.o(&format!(
            "verify: section {marker} {}",
            if found { "已存在" } else { "未找到" }
        ));
        return if found { 0 } else { 4 };
    }
    0
}
