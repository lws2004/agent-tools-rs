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

pub fn rewrite(
    original_items: Vec<Value>,
    args: &GovArgs,
    transcript_path: Option<&Path>,
    plan: &Plan,
    classify: &Classification,
) -> Rewrite {
    let item_chars: Vec<i64> = original_items.iter().map(item_context_chars).collect();
    let mut rw = Rewriter::new(args, transcript_path, plan, classify, item_chars);
    for (index, item) in original_items.into_iter().enumerate() {
        rw.process(index, item);
    }
    rw.finish()
}

/// 逐条改写过程中的累计状态与只读上下文。
struct Rewriter<'a> {
    args: &'a GovArgs,
    transcript_path: Option<&'a Path>,
    plan: &'a Plan,
    classify: &'a Classification,
    item_chars: Vec<i64>,
    kept: Vec<Value>,
    pointer_by_call: HashMap<String, String>,
    deduped: i64,
    removed_calls: Vec<String>,
    removed_outputs: Vec<String>,
    removed_other: i64,
    sidecared: i64,
    args_shrunk: i64,
    new_sidecars: Vec<String>,
    content_chars_after: i64,
}

impl<'a> Rewriter<'a> {
    fn new(
        args: &'a GovArgs,
        transcript_path: Option<&'a Path>,
        plan: &'a Plan,
        classify: &'a Classification,
        item_chars: Vec<i64>,
    ) -> Self {
        Self {
            args,
            transcript_path,
            plan,
            classify,
            item_chars,
            kept: Vec::new(),
            pointer_by_call: HashMap::new(),
            deduped: 0,
            removed_calls: Vec::new(),
            removed_outputs: Vec::new(),
            removed_other: 0,
            sidecared: 0,
            args_shrunk: 0,
            new_sidecars: Vec::new(),
            content_chars_after: 0,
        }
    }

    fn finish(self) -> Rewrite {
        Rewrite {
            kept: self.kept,
            pointer_by_call: self.pointer_by_call,
            deduped: self.deduped,
            removed_calls: self.removed_calls,
            removed_outputs: self.removed_outputs,
            removed_other: self.removed_other,
            sidecared: self.sidecared,
            args_shrunk: self.args_shrunk,
            new_sidecars: self.new_sidecars,
            content_chars_after: self.content_chars_after,
        }
    }

    fn push_kept(&mut self, item: Value, chars: i64) {
        self.kept.push(item);
        self.content_chars_after += chars;
    }

    fn ccr_only(&self) -> bool {
        self.plan.tier.as_deref() == Some("ccr")
    }

    fn discard_only(&self) -> bool {
        self.plan.tier.as_deref() == Some("discard")
    }

    fn process(&mut self, index: usize, item: Value) {
        if !item.is_object() {
            let chars = self.item_chars[index];
            self.push_kept(item, chars);
            return;
        }
        if self.plan.keep_ids.contains(&index) {
            self.process_kept(index, item);
            return;
        }
        let typ = item.get("type").and_then(Value::as_str).unwrap_or("");
        let is_call = typ == "function_call";
        let is_output = typ == "function_call_output";
        let is_reasoning = typ == "reasoning";
        if (is_call || is_output) && self.is_recent_tool(&item) {
            let chars = self.item_chars[index];
            self.push_kept(item, chars);
            return;
        }
        if is_call {
            self.process_call(index, item);
            return;
        }
        if is_output {
            self.process_output(index, item);
            return;
        }
        if is_reasoning || is_developer_progress(&item) {
            if self.ccr_only() {
                let chars = self.item_chars[index];
                self.push_kept(item, chars);
            } else {
                self.removed_other += 1;
            }
            return;
        }
        let chars = self.item_chars[index];
        self.push_kept(item, chars);
    }

    fn is_recent_tool(&self, item: &Value) -> bool {
        item.get("call_id")
            .and_then(Value::as_str)
            .map(|cid| self.plan.recent_tool_ids.contains(cid))
            .unwrap_or(false)
    }

    /// 天然保留条目：user 消息做 context 修剪；修剪后出现触发标记的整条丢弃。
    fn process_kept(&mut self, index: usize, mut item: Value) {
        if is_user_item(&item) {
            let changed = trim_user_context(&mut item);
            if has_trigger_marker(std::slice::from_ref(&item)) {
                return;
            }
            let chars = if changed {
                item_context_chars(&item)
            } else {
                self.item_chars[index]
            };
            self.push_kept(item, chars);
            return;
        }
        let chars = self.item_chars[index];
        self.push_kept(item, chars);
    }

    fn process_call(&mut self, index: usize, mut item: Value) {
        let call_id = item_call_id(&item).unwrap_or_default();
        if self.plan.protected_ids.contains(&call_id) {
            let chars = self.item_chars[index];
            self.push_kept(item, chars);
            return;
        }
        if self.classify.retained_output_ids.contains(&call_id) || self.ccr_only() {
            let mut modified = false;
            let shrink_ok = !self.discard_only()
                && shrink_call_arguments(
                    &mut item,
                    index,
                    self.transcript_path,
                    self.args,
                    &mut self.new_sidecars,
                );
            if shrink_ok {
                self.args_shrunk += 1;
                modified = true;
            }
            let chars = if modified {
                item_context_chars(&item)
            } else {
                self.item_chars[index]
            };
            self.push_kept(item, chars);
            return;
        }
        if self.discard_only() {
            let chars = self.item_chars[index];
            self.push_kept(item, chars);
            return;
        }
        self.removed_calls.push(call_id);
    }

    fn process_output(&mut self, index: usize, mut item: Value) {
        let call_id = item
            .get("call_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if self.plan.protected_ids.contains(&call_id)
            || self.classify.existing_sidecar_ids.contains(&call_id)
        {
            let chars = self.item_chars[index];
            self.push_kept(item, chars);
            return;
        }
        if let Some(first) = self.classify.dup_target.get(&call_id).cloned() {
            let pointer = self
                .pointer_by_call
                .get(&first)
                .cloned()
                .unwrap_or_default();
            let mut modified = false;
            if self.args.apply && !pointer.is_empty() {
                set_output_payload(
                    &mut item,
                    &format!("[与 {first} 的输出完全相同：{pointer}；如需原文请按指针回读]"),
                );
                self.deduped += 1;
                modified = true;
            }
            let chars = if modified {
                item_context_chars(&item)
            } else {
                self.item_chars[index]
            };
            self.push_kept(item, chars);
            return;
        }
        if self.classify.sidecar_ids.contains(&call_id) {
            self.sidecar_output(index, item, call_id);
            return;
        }
        if self.classify.small_ids.contains(&call_id)
            || self.classify.doc_exempt_ids.contains(&call_id)
            || self.ccr_only()
            || self.discard_only()
        {
            let chars = self.item_chars[index];
            self.push_kept(item, chars);
            return;
        }
        self.removed_outputs.push(call_id);
    }

    /// sidecar 摘录：写指针、按 kind 截断原输出并替换 payload。
    fn sidecar_output(&mut self, index: usize, mut item: Value, call_id: String) {
        let payload = output_payload_ref(&item);
        let pointer = if self.args.apply {
            let ptr = write_tool_sidecar(
                self.transcript_path
                    .unwrap_or_else(|| Path::new("transcript.json")),
                index,
                &call_id,
                &payload,
            );
            if let Some(tp) = self.transcript_path {
                self.new_sidecars.push(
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
        self.pointer_by_call
            .insert(call_id.clone(), pointer.clone());
        let keep_tokens = std::cmp::max(
            self.args.keep_min_tokens,
            (self.args.min_tool_output_tokens as f64 * self.args.keep_ratio_of_threshold) as i64,
        );
        let keep_chars = tokens_to_chars(keep_tokens);
        let kind = self
            .classify
            .sidecar_kinds
            .get(&call_id)
            .copied()
            .unwrap_or(ContentKind::Log);
        let new_payload = excerpt_with_pointer_kind(&payload, keep_chars, &pointer, kind);
        set_output_payload(&mut item, &new_payload);
        self.content_chars_after += item_context_chars(&item);
        self.kept.push(item);
        self.sidecared += 1;
    }
}
