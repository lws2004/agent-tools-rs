//! 摘要写入与检查点归档（等价 govern.py 的 summary 相关部分）。

use super::store::*;
use super::Io;
use crate::args::GovArgs;
use crate::excerpt::*;
use crate::text::*;
use serde_json::Value;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

pub fn is_json_checkpoint_text(text: &str) -> bool {
    let stripped = text.trim();
    if !stripped.starts_with('{') || stripped.contains(ARCHIVE_MARKER) {
        return false;
    }
    match serde_json::from_str::<Value>(stripped) {
        Ok(Value::Object(obj)) => obj
            .get("checkpoint")
            .map(|v| v.is_object())
            .unwrap_or(false),
        _ => false,
    }
}

pub fn summary_indices(data: &Value, title: &str) -> Vec<usize> {
    let marker = section_marker(title);
    let mut out = Vec::new();
    let items = data.get("items").and_then(Value::as_array);
    let Some(items) = items else {
        return out;
    };
    for (idx, item) in items.iter().enumerate() {
        if !item.is_object() {
            continue;
        }
        let text = item_text(item);
        let role_dev = item.get("role").and_then(Value::as_str) == Some("developer");
        if text.contains(&marker) || (role_dev && is_json_checkpoint_text(&text)) {
            out.push(idx);
        }
    }
    out
}

pub fn checkpoint_digest(text: &str, limit: usize) -> String {
    let fallback = |t: &str| -> String {
        let joined = t.split_whitespace().collect::<Vec<_>>().join(" ");
        joined.chars().take(limit).collect()
    };
    let data: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(_) => return fallback(text),
    };
    let Some(cp) = data
        .as_object()
        .and_then(|o| o.get("checkpoint"))
        .and_then(Value::as_object)
    else {
        return fallback(text);
    };
    let mut parts: Vec<String> = Vec::new();
    for key in ["goal", "decision", "unresolved_error"] {
        if let Some(Value::String(value)) = cp.get(key) {
            let v = value.trim();
            if !v.is_empty()
                && v.trim_end_matches('。') != "无"
                && v.trim_end_matches('。') != "无未关闭阻塞"
            {
                parts.push(format!("{key}: {v}"));
            }
        }
    }
    parts.join("；").chars().take(limit).collect()
}

pub fn condense_rows(body: Vec<String>, max_lines: usize) -> Vec<String> {
    if body.len() <= max_lines {
        return body;
    }
    let clean = |row: &str| -> String {
        let text = row.trim_start_matches(['-', ' ']).trim().to_string();
        if let Some(rest) = text.strip_prefix("（早期蒸馏）") {
            rest.to_string()
        } else {
            text
        }
    };
    let overflow = body.len() - max_lines + 1;
    let merged = body[..overflow]
        .iter()
        .map(|r| clean(r))
        .collect::<Vec<_>>()
        .join("；");
    let mut out = vec![format!(
        "- （早期蒸馏）{}",
        merged.chars().take(400).collect::<String>()
    )];
    out.extend(body[overflow..].iter().cloned());
    out
}

pub fn archive_checkpoints(data: &mut Value, removed_items: &[Value], max_lines: usize) -> i64 {
    let mut lines: Vec<String> = Vec::new();
    for item in removed_items {
        let digest = checkpoint_digest(&item_text(item), 260);
        if !digest.is_empty() {
            lines.push(format!("- {digest}"));
        }
    }
    if lines.is_empty() {
        return 0;
    }
    let existing_idx = data
        .get("items")
        .and_then(Value::as_array)
        .and_then(|items| {
            items.iter().position(|item| {
                item.get("role").and_then(Value::as_str) == Some("developer")
                    && item_text(item).contains(ARCHIVE_MARKER)
            })
        });
    let Some(items) = data.get_mut("items").and_then(Value::as_array_mut) else {
        return 0;
    };
    if let Some(idx) = existing_idx {
        let existing_text = item_text(&items[idx]);
        let rows_all = format!("{existing_text}\n{}", lines.join("\n"));
        let rows: Vec<String> = rows_all
            .lines()
            .filter(|r| !r.trim().is_empty())
            .map(|s| s.to_string())
            .collect();
        if rows.is_empty() {
            return 0;
        }
        let head = rows[0].clone();
        let body = rows[1..].to_vec();
        let condensed = condense_rows(body, max_lines);
        let mut new_text = head;
        if !condensed.is_empty() {
            new_text.push('\n');
            new_text.push_str(&condensed.join("\n"));
        }
        set_item_text(&mut items[idx], &new_text);
        return 1;
    }
    let lines = condense_rows(lines, max_lines);
    items.push(serde_json::json!({
        "type": "message",
        "role": "developer",
        "content": [{"type": "input_text", "text": format!("{ARCHIVE_MARKER}\n{}", lines.join("\n"))}]
    }));
    1
}

pub fn prune_old_checkpoints(data: &mut Value, title: &str, max_sections: Option<i64>) -> i64 {
    let Some(max_sections) = max_sections else {
        return 0;
    };
    if max_sections < 0 {
        return 0;
    }
    let max_sections = max_sections as usize;
    let indices = summary_indices(data, title);
    if indices.len() <= max_sections {
        return 0;
    }
    let marker = section_marker(title);
    let mut removed = 0i64;
    let mut removed_items: Vec<Value> = Vec::new();
    let to_remove: Vec<usize> = indices[..indices.len() - max_sections]
        .iter()
        .rev()
        .cloned()
        .collect();
    let Some(items) = data.get_mut("items").and_then(Value::as_array_mut) else {
        return 0;
    };
    // 按索引从大到小删除
    let mut sorted_desc = to_remove;
    sorted_desc.sort_unstable_by(|a, b| b.cmp(a));
    for idx in sorted_desc {
        if idx >= items.len() {
            continue;
        }
        let text = item_text(&items[idx]).trim().to_string();
        let count = text.matches(&marker).count();
        if (count == 1 && text.starts_with(&marker)) || is_json_checkpoint_text(&text) {
            removed_items.push(items.remove(idx));
            removed += 1;
        }
    }
    if !removed_items.is_empty() {
        removed_items.reverse();
        archive_checkpoints(data, &removed_items, 12);
    }
    removed
}

pub fn set_item_text(item: &mut Value, text: &str) {
    let Some(obj) = item.as_object_mut() else {
        return;
    };
    let new_content = match obj.get("content") {
        Some(Value::Array(arr)) => Value::Array(rewrite_content_array(arr, text)),
        _ => Value::String(text.to_string()),
    };
    obj.insert("content".to_string(), new_content);
}

/// 保留非文本 part；首个文本 part 改写为 `text`，其余文本 part 丢弃；无文本 part 时插到最前。
fn rewrite_content_array(arr: &[Value], text: &str) -> Vec<Value> {
    const TEXT_TYPES: [&str; 3] = ["text", "input_text", "output_text"];
    let mut kept: Vec<Value> = Vec::new();
    let mut first_written = false;
    for part in arr {
        let ptype = part
            .as_object()
            .and_then(|p| p.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if !TEXT_TYPES.contains(&ptype) {
            kept.push(part.clone());
            continue;
        }
        if first_written {
            continue;
        }
        let mut np = part.clone();
        if let Some(po) = np.as_object_mut() {
            po.insert("text".to_string(), Value::String(text.to_string()));
        }
        kept.push(np);
        first_written = true;
    }
    if !first_written {
        kept.insert(0, serde_json::json!({"type": "text", "text": text}));
    }
    kept
}

pub fn replace_section(text: &str, title: &str, body: &str) -> String {
    let marker = section_marker(title);
    let Some(start) = text.find(&marker) else {
        return format!("{text}\n\n{marker}\n{body}\n");
    };
    let next_heading = text[start + marker.len()..]
        .find("\n## ")
        .map(|p| start + marker.len() + p);
    let end = next_heading.unwrap_or(text.len());
    let prefix = text[..start].trim_end();
    let suffix = &text[end..];
    format!("{prefix}\n\n{marker}\n{body}\n{suffix}")
}

pub fn find_summary_target(data: &Value, title: &str) -> (usize, &'static str) {
    let marker = section_marker(title);
    let items = data.get("items").and_then(Value::as_array);
    let Some(items) = items else {
        return (0, "new");
    };
    for idx in (0..items.len()).rev() {
        let item = &items[idx];
        if item.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        let role = item.get("role").and_then(Value::as_str);
        if !matches!(role, None | Some("assistant") | Some("developer")) {
            continue;
        }
        if item_text(item).contains(&marker) {
            return (idx, "existing");
        }
    }
    for idx in (0..items.len()).rev() {
        let item = &items[idx];
        if item.get("type").and_then(Value::as_str) != Some("message") {
            continue;
        }
        let role = item.get("role").and_then(Value::as_str);
        if !matches!(role, None | Some("assistant") | Some("developer")) {
            continue;
        }
        if item_text(item).contains("## ") {
            return (idx, "append");
        }
    }
    (items.len(), "new")
}

pub fn make_summary_item(title: &str, body: &str) -> Value {
    if normalize_title(title) == "自动检查点" {
        serde_json::json!({
            "type": "message",
            "role": "developer",
            "content": [{"type": "input_text", "text": body}]
        })
    } else {
        serde_json::json!({
            "type": "message",
            "role": "assistant",
            "content": body
        })
    }
}

pub fn is_internal_checkpoint(item: &Value) -> bool {
    if item.get("role").and_then(Value::as_str) != Some("developer") {
        return false;
    }
    let text = item_text(item);
    text.contains("## 自动检查点") || text.contains(ARCHIVE_MARKER)
}

/// (idx, state, new_text, skip)
pub fn plan_summary(
    data: &Value,
    args: &GovArgs,
    body: &str,
) -> (usize, &'static str, Option<String>, Option<String>) {
    let items_len = data
        .get("items")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0);
    if args.append_only {
        let marker_text = if body.trim_start().starts_with('{') {
            String::new()
        } else {
            section_marker(&args.section_title)
        };
        let text = if marker_text.is_empty() {
            format!("\n\n{body}\n")
        } else {
            format!("\n\n{marker_text}\n{body}\n")
        };
        return (items_len, "append", Some(text), None);
    }
    let (idx, state) = find_summary_target(data, &args.section_title);
    let marker = section_marker(&args.section_title);
    if state == "existing" && !args.replace {
        return (
            idx,
            state,
            None,
            Some("同名摘要章节已存在；未加 --replace，跳过写入".to_string()),
        );
    }
    let text = if state == "new" {
        format!("\n\n{marker}\n{body}\n")
    } else {
        let old = data
            .get("items")
            .and_then(Value::as_array)
            .and_then(|items| items.get(idx))
            .map(item_text)
            .unwrap_or_default();
        if args.replace {
            replace_section(&old, &args.section_title, body)
        } else {
            format!("{old}\n\n{marker}\n{body}\n")
        }
    };
    (idx, state, Some(text), None)
}

pub fn staged_summary_body(items: &[Value], body: &str) -> String {
    if body.trim_start().starts_with('{') {
        return body.to_string();
    }
    let markers = ["## 自动检查点", "## 阶段摘要"];
    let mut found: Vec<String> = Vec::new();
    for item in items {
        if !item.is_object() {
            continue;
        }
        let text = item_text(item);
        let mut positions: Vec<usize> = Vec::new();
        for marker in markers {
            let mut start = 0usize;
            while let Some(pos) = text[start..].find(marker) {
                let idx = start + pos;
                positions.push(idx);
                start = idx + marker.len();
            }
        }
        positions.sort_unstable();
        for idx in positions {
            let line_end = text[idx..].find('\n').map(|p| idx + p);
            let starts_after_marker = match line_end {
                Some(le) => le + 1,
                None => text.len(),
            };
            let end = text[starts_after_marker..]
                .find("\n## ")
                .map(|p| starts_after_marker + p)
                .unwrap_or(text.len());
            let chunk = text[starts_after_marker..end].trim();
            if !chunk.is_empty() && !chunk.contains("## 历史检查点合并") {
                found.push(chunk.to_string());
            }
        }
    }
    if found.is_empty() {
        return body.to_string();
    }
    let mut lines: Vec<String> = vec![
        body.to_string(),
        String::new(),
        "## 历史检查点合并".to_string(),
    ];
    let start = found.len().saturating_sub(3);
    for (i, chunk) in found[start..].iter().enumerate() {
        lines.push(format!(
            "{}: {}",
            i + 1,
            chunk.chars().take(600).collect::<String>()
        ));
    }
    lines.join("\n")
}

/// 在已加载的 transcript 数据上追加检查点，供 post_turn 与压缩写回合并为一次落盘。
pub fn append_summary_to_data(
    data: &mut Value,
    args: &GovArgs,
    body_in: &str,
    io: &mut Io,
) -> i32 {
    let mut body = body_in.to_string();
    if normalize_title(&args.section_title) == "自动检查点" {
        let items = data
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        body = staged_summary_body(&items, &body);
    }
    let (idx, state, new_text, skip) = plan_summary(data, args, &body);
    if let Some(skip) = skip {
        io.o(&format!("summary: {skip}"));
        return 0;
    }
    let Some(new_text) = new_text else {
        return 0;
    };
    io.o(&format!(
        "summary: target index={idx} state={state} section={}",
        section_marker(&args.section_title)
    ));
    io.o(&format!("summary: body chars={}", char_len(&body)));
    if !args.apply {
        io.o("dry-run：未写回；加 --apply 生效");
        return 0;
    }
    if state == "new" || state == "append" {
        let item = make_summary_item(&args.section_title, &new_text);
        if let Some(items) = data.get_mut("items").and_then(Value::as_array_mut) {
            items.push(item);
        }
    } else if let Some(items) = data.get_mut("items").and_then(Value::as_array_mut) {
        if let Some(item) = items.get_mut(idx) {
            set_item_text(item, &new_text);
        }
    }
    if state == "append" {
        let pruned = prune_old_checkpoints(data, &args.section_title, args.max_sections);
        if pruned > 0 {
            io.o(&format!("summary: 已清理旧检查点 {pruned} 个"));
        }
    }
    0
}

pub fn do_summary(path: &Path, args: &GovArgs, body_in: &str, io: &mut Io) -> i32 {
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
    let mut body = body_in.to_string();
    if normalize_title(&args.section_title) == "自动检查点" {
        let items = data
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        body = staged_summary_body(&items, &body);
    }
    let (idx, state, new_text, skip) = plan_summary(&data, args, &body);
    if let Some(skip) = skip {
        io.o(&format!("summary: {skip}"));
        return 0;
    }
    let Some(new_text) = new_text else {
        return 0;
    };
    io.o(&format!(
        "summary: target index={idx} state={state} section={}",
        section_marker(&args.section_title)
    ));
    io.o(&format!("summary: body chars={}", char_len(&body)));
    if !args.apply {
        io.o("dry-run：未写回；加 --apply 生效");
        return 0;
    }
    if state == "new" || state == "append" {
        let item = make_summary_item(&args.section_title, &new_text);
        if let Some(items) = data.get_mut("items").and_then(Value::as_array_mut) {
            items.push(item);
        }
    } else if let Some(items) = data.get_mut("items").and_then(Value::as_array_mut) {
        if let Some(item) = items.get_mut(idx) {
            set_item_text(item, &new_text);
        }
    }
    if state == "append" {
        let pruned = prune_old_checkpoints(&mut data, &args.section_title, args.max_sections);
        if pruned > 0 {
            io.o(&format!("summary: 已清理旧检查点 {pruned} 个"));
        }
    }
    if transcript_signature(path) != signature {
        io.o("summary: 放弃写回：治理期间 transcript 已被追加（检测到排队/插入消息）");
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
    let after_bytes = fs::metadata(path).map(|m| m.size()).unwrap_or(0);
    let check = match load_transcript(path) {
        Ok(d) => d,
        Err(e) => {
            for m in e.stderr {
                io.e(&m);
            }
            return e.code;
        }
    };
    let (target_idx, target_state) = find_summary_target(&check, &args.section_title);
    if target_state == "existing" {
        io.o(&format!("summary: 已回读确认 index={target_idx}"));
    } else {
        let found = check
            .get("items")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .any(|it| it.is_object() && item_text(it).trim() == new_text.trim())
            })
            .unwrap_or(false);
        if found {
            io.o("summary: 已回读确认（无标题检查点，按内容核对）");
        } else {
            io.e("错误：写入后回读未找到摘要章节");
            return 4;
        }
    }
    io.o(&format!("备份: {}", backup.display()));
    io.o(&format!("文件字节: {before_bytes} -> {after_bytes}"));
    0
}

pub fn count_types(items: &[Value]) -> Vec<(String, i64)> {
    let mut counts: Vec<(String, i64)> = Vec::new();
    for item in items {
        let typ = item
            .as_object()
            .and_then(|o| o.get("type"))
            .map(py_str)
            .unwrap_or_else(|| "None".to_string());
        if let Some(entry) = counts.iter_mut().find(|(k, _)| *k == typ) {
            entry.1 += 1;
        } else {
            counts.push((typ, 1));
        }
    }
    counts
}

pub fn py_dict_repr(counts: &[(String, i64)]) -> String {
    let parts: Vec<String> = counts.iter().map(|(k, v)| format!("'{k}': {v}")).collect();
    format!("{{{}}}", parts.join(", "))
}
