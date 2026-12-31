//! post_turn 门槛判定与治理编排（digest / 窗口门槛 / compact 写回）。

use super::checkpoint::anchor::extract_anchor_from_items;
use super::checkpoint::build::{
    build_checkpoint_with_anchor, checkpoint_semantic_payload, latest_checkpoint_payload,
    maps_equal, summarize_checkpoint,
};
use super::event::*;
use crate::args::{Cmd, GovArgs, PostTurnArgs};
use crate::excerpt::*;
use crate::govern;
use crate::govern::summary::append_summary_to_data;
use crate::govern::write::{
    apply_merged_compact, compact_in_memory, record_governance_observation, report_compact,
};
use serde_json::{Map, Value};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const CHECKPOINT_TITLE: &str = "自动检查点";

/// 仅在启用 debug 日志时才求值消息，避免 post_turn 热路径无条件序列化 event/stats。
macro_rules! log_debug {
    ($path:expr, $($arg:tt)*) => {{
        if let Some(p) = ($path).as_ref() {
            let message = format!($($arg)*);
            if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(p) {
                use std::io::Write;
                let _ = writeln!(f, "{}", message.trim_end());
            }
        }
    }};
}

pub(super) fn run_gov(args: &GovArgs, debug_log: &Option<String>) -> (i32, String) {
    let mut io = govern::Io::new();
    let code = govern::run_govern(args, &mut io);
    let combined = format!("{}{}", io.out, io.err);
    log_debug!(debug_log, "{}", combined.trim());
    (code, io.out)
}

pub(super) struct GovBase {
    pub(super) transcript: PathBuf,
}

impl GovBase {
    pub(super) fn summary(&self, text: &str, apply: bool) -> GovArgs {
        let mut g = GovArgs::empty(Cmd::Summary);
        g.transcript = Some(self.transcript.to_string_lossy().into_owned());
        g.section_title = CHECKPOINT_TITLE.to_string();
        g.text = Some(text.to_string());
        g.append_only = true;
        g.max_sections = Some(3);
        g.apply = apply;
        g
    }
}

/// 仅在启用 debug 日志时才求值消息，避免 post_turn 热路径无条件序列化 event/stats。
macro_rules! log_debug {
    ($path:expr, $($arg:tt)*) => {{
        if let Some(p) = ($path).as_ref() {
            let message = format!($($arg)*);
            if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(p) {
                use std::io::Write;
                let _ = writeln!(f, "{}", message.trim_end());
            }
        }
    }};
}

pub(super) fn maybe_digest(
    args: &PostTurnArgs,
    dbg: &Option<String>,
    transcript: &Path,
    prev_state: &Value,
    cur_model: &str,
    model_switched: bool,
    context_tokens: Option<i64>,
) -> (bool, Option<Map<String, Value>>) {
    let digest_precond = args.digest
        && matches!(context_tokens, Some(ct) if ct as f64 >= args.digest_tokens as f64 * 0.5);
    if !digest_precond {
        return (false, None);
    }
    let ct = context_tokens.unwrap_or(0);
    let Ok(text) = fs::read_to_string(transcript) else {
        return (false, None);
    };
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return (false, None);
    };
    let items = data
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let share = digest_share(args, items);
    let high_and_stuck = ct >= args.digest_tokens && share < args.digest_min_share;
    let prev_ctx = prev_state
        .get("last_context_tokens")
        .and_then(Value::as_i64);
    let prev_tier = prev_state.get("last_tier").and_then(Value::as_str);
    let growth_tokens = args.growth_tokens.unwrap_or(14286);
    let grown = matches!(prev_ctx, Some(pc) if ct - pc >= growth_tokens);
    let need_growth = prev_tier == Some("digest");
    let switch_free =
        model_switched && (ct as f64) >= args.digest_tokens as f64 * 0.5 && (grown || !need_growth);
    if !(high_and_stuck || switch_free) {
        return (false, None);
    }
    log_debug!(
        &dbg,
        "{}",
        format!(
            "digest trigger: tokens={ct} share={:.2}% model_switched={}",
            share * 100.0,
            if model_switched { "True" } else { "False" }
        ),
    );
    run_digest(args, dbg, transcript, cur_model, ct, items);
    (false, None)
}

/// 可治理体量占全部 item 字符的占比。
fn digest_share(args: &PostTurnArgs, items: &[Value]) -> f64 {
    let keep_small = args.keep_small_tokens.unwrap_or(228);
    let (_, och) = govern::governable_output_stats(
        items,
        &Default::default(),
        tokens_to_chars(keep_small),
        args.doc_exempt_max_tokens.max(0),
    );
    let (_, ach) =
        govern::governable_args_stats(items, &Default::default(), tokens_to_chars(keep_small));
    let total: i64 = items.iter().map(item_context_chars).sum();
    if total != 0 {
        (och + ach) as f64 / total as f64
    } else {
        0.0
    }
}

/// 执行 digest：抽取锚点、生成语义摘要并调用 gov。
fn run_digest(
    args: &PostTurnArgs,
    dbg: &Option<String>,
    transcript: &Path,
    cur_model: &str,
    ct: i64,
    items: &[Value],
) {
    let anchor = extract_anchor_from_items(items);
    let semantic = summarize_checkpoint(&anchor, cur_model, args.semantic_timeout);
    let mut g = GovArgs::empty(Cmd::Digest);
    g.transcript = Some(transcript.to_string_lossy().into_owned());
    g.context_tokens = Some(ct);
    g.keep_recent_pairs = args.digest_keep_pairs;
    if let Some(sem) = semantic.as_ref() {
        if let Some(d) = sem.get("decision").and_then(Value::as_str) {
            g.summary_text = Some(d.to_string());
        }
    }
    g.apply = args.apply;
    let (rc, _out) = run_gov(&g, dbg);
    log_debug!(
        &dbg,
        "{}",
        format!("digest: {}", if rc == 0 { "ok" } else { "skip" }),
    );
}

pub(super) struct Thresholds {
    pub emergency: bool,
    pub preemptive: bool,
    pub min_tokens: i64,
    pub window: i64,
}

pub(super) fn log_thresholds(
    args: &PostTurnArgs,
    dbg: &Option<String>,
    event: &Value,
    session_window: Option<i64>,
    context_tokens: Option<i64>,
    prev_state: &Value,
    digest_done: bool,
) -> Thresholds {
    let min_tokens = resolve_min_tokens_with(args, event, session_window);
    let window = extract_context_window_with(event, session_window).unwrap_or(0);
    let emergency = window > 0
        && matches!(context_tokens, Some(ct) if ct as f64 >= window as f64 * args.emergency_ratio);
    let prev_window = prev_state
        .get("last_context_window")
        .and_then(Value::as_i64);
    let window_shrunk = window > 0 && matches!(prev_window, Some(pw) if pw > 0 && window < pw);
    let preemptive =
        window_shrunk && matches!(context_tokens, Some(ct) if ct >= min_tokens) && !digest_done;
    if preemptive {
        log_debug!(
            &dbg,
            "{}",
            format!(
                "window shrunk {} -> {window}; preemptive compact",
                prev_window.unwrap_or(0)
            ),
        );
    }
    if emergency {
        log_debug!(
            &dbg,
            "{}",
            format!(
                "emergency: {}/{} >= {:.0}%",
                context_tokens.unwrap_or(0),
                window,
                args.emergency_ratio * 100.0
            ),
        );
    }
    let window_tokens = window;
    let window_share = args.ccr_window_share;
    let window_floor = if window_tokens > 0 && window_share > 0.0 {
        (window_tokens as f64 * window_share) as i64
    } else {
        0
    };
    let effective_min_tokens = std::cmp::max(min_tokens, window_floor);
    log_debug!(
    &dbg,
    "{}",
    format!(
        "min-context-tokens={effective_min_tokens} (absolute={min_tokens}, window_floor={window_floor}, window_share={:.0}%)",
        window_share * 100.0
    ),
);
    log_debug!(
        &dbg,
        "{}",
        format!(
        "scaled: outputs={} min_tokens={} growth_tokens={} sidecar_tokens={} keep_small_tokens={}",
        args.max_tool_outputs.unwrap_or(0),
        args.min_tool_output_tokens.unwrap_or(0),
        args.growth_tokens.unwrap_or(0),
        args.sidecar_min_tokens.unwrap_or(0),
        args.keep_small_tokens.unwrap_or(0)
    ),
    );
    log_debug!(
        &dbg,
        "{}",
        format!(
            "window={window} emergency={} preemptive={}",
            if emergency { "True" } else { "False" },
            if preemptive { "True" } else { "False" }
        ),
    );

    Thresholds {
        emergency,
        preemptive,
        min_tokens,
        window,
    }
}

pub(super) struct CompactCtx<'a> {
    pub args: &'a PostTurnArgs,
    pub event: &'a Value,
    pub dbg: &'a Option<String>,
    pub transcript: &'a Path,
    pub state_path: &'a Path,
    pub cur_model: &'a str,
    pub base: &'a GovBase,
    pub context_tokens: Option<i64>,
    pub thresholds: Thresholds,
}

/// 将 post_turn 参数与动态门槛折算为 compact 的具体参数。
fn compact_args_from_ctx(ctx: &CompactCtx<'_>) -> GovArgs {
    let CompactCtx {
        args,
        transcript,
        context_tokens,
        thresholds:
            Thresholds {
                emergency,
                preemptive,
                min_tokens,
                window,
            },
        ..
    } = ctx;
    let mut compact_args = GovArgs::empty(Cmd::Compact);
    compact_args.transcript = Some(transcript.to_string_lossy().into_owned());
    compact_args.min_context_tokens = *min_tokens;
    compact_args.max_tool_outputs = args.max_tool_outputs.unwrap_or(20);
    compact_args.min_tool_output_tokens = args.min_tool_output_tokens.unwrap_or(9362);
    compact_args.keep_recent_tool_pairs = args.keep_recent_tool_pairs;
    compact_args.growth_tokens = args.growth_tokens.unwrap_or(14286);
    compact_args.sidecar_min_tokens = args.sidecar_min_tokens.unwrap_or(571);
    compact_args.keep_small_tokens = args.keep_small_tokens.unwrap_or(228);
    compact_args.doc_exempt_max_tokens = args.doc_exempt_max_tokens;
    compact_args.keep_min_tokens = args.keep_min_tokens;
    compact_args.keep_ratio_of_threshold = args.keep_ratio_of_threshold;
    compact_args.protected_tools = args.protected_tools.clone();
    compact_args.ccr_exempt_tools = args.ccr_exempt_tools.clone();
    compact_args.min_reduction_ratio = args.min_reduction_ratio;
    compact_args.min_context_share = args.min_context_share;
    compact_args.ccr_mid_ratio = args.ccr_mid_ratio;
    compact_args.ccr_window_share = args.ccr_window_share;
    compact_args.context_tokens = *context_tokens;
    compact_args.emergency = *emergency;
    compact_args.preemptive = *preemptive;
    compact_args.window_tokens = if *window > 0 { Some(*window) } else { None };
    compact_args.apply = args.apply;
    compact_args
}

/// 收益与缓存前缀成本守卫；返回是否低于写回阈值。
fn below_compact_threshold(
    result: &govern::compact::CompactResult,
    args: &GovArgs,
) -> (bool, f64, f64) {
    let reduction = if result.content_chars_before != 0 {
        1.0 - (result.content_chars_after as f64 / result.content_chars_before as f64)
    } else {
        0.0
    };
    let mut min_reduction = args.min_reduction_ratio;
    if result.tier == "discard" {
        min_reduction = f64::min(min_reduction, args.min_context_share / 4.0);
    }
    let prefix_ratio = if result.obs_items_before > 0 {
        result.obs_prefix_break_index as f64 / result.obs_items_before as f64
    } else {
        0.0
    };
    let prefix_cost_guard =
        !args.force && !args.emergency && prefix_ratio < 0.5 && reduction < min_reduction * 2.0;
    let below = !args.force && !args.emergency && (reduction < min_reduction || prefix_cost_guard);
    (below, reduction, min_reduction)
}

/// 生成并按需写入检查点，再合并落盘一次。
#[allow(clippy::too_many_arguments)]
fn write_compact_checkpoint(
    ctx: &CompactCtx<'_>,
    compact_args: &GovArgs,
    compact_stdout: &str,
    result: &govern::compact::CompactResult,
    data: &mut Value,
    signature: Option<(u64, i64)>,
    before_bytes: u64,
    io: &mut govern::Io,
) -> i32 {
    let CompactCtx {
        args,
        event,
        dbg,
        transcript,
        state_path,
        cur_model,
        base,
        context_tokens,
        ..
    } = ctx;
    let empty: Vec<Value> = Vec::new();
    let anchor = extract_anchor_from_items(
        data.get("items")
            .and_then(Value::as_array)
            .unwrap_or(&empty),
    );
    let mut compacted_tokens = fs::read_to_string(state_path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("last_context_tokens").and_then(Value::as_i64));
    if !matches!(compacted_tokens, Some(n) if n > 0) {
        compacted_tokens = *context_tokens;
    }
    let mut semantic: Option<Map<String, Value>> = None;
    let tier = extract_compact_tier(compact_stdout);
    if args.semantic_checkpoint && tier == "full" {
        semantic = summarize_checkpoint(&anchor, cur_model, args.semantic_timeout);
        log_debug!(
            dbg,
            "semantic checkpoint: {}",
            if semantic.is_some() { "ok" } else { "fallback" }
        );
    }
    let checkpoint_text = build_checkpoint_with_anchor(
        &anchor,
        event,
        compacted_tokens,
        &extract_compact_reason(compact_stdout),
        compact_stdout,
        semantic.as_ref(),
    );
    if let Some(prev) = latest_checkpoint_payload(transcript) {
        if maps_equal(&prev, &checkpoint_semantic_payload(&checkpoint_text)) {
            log_debug!(dbg, "checkpoint skipped: no semantic change");
            return apply_merged_compact(
                transcript,
                compact_args,
                data,
                result,
                signature,
                before_bytes,
                io,
            );
        }
    }
    let cp_args = base.summary(&checkpoint_text, true);
    append_summary_to_data(data, &cp_args, &checkpoint_text, io);
    apply_merged_compact(
        transcript,
        compact_args,
        data,
        result,
        signature,
        before_bytes,
        io,
    )
}

pub(super) fn run_compact(ctx: CompactCtx<'_>) -> i32 {
    let dbg = &ctx.dbg;
    let transcript = ctx.transcript;
    let compact_args = compact_args_from_ctx(&ctx);
    if ctx.context_tokens.is_none() {
        log_debug!(dbg, "context token 不可用；仅按工具输出门槛触发");
    }
    let mut io = govern::Io::new();
    let signature = govern::store::transcript_signature(transcript);
    let before_bytes = fs::metadata(transcript).map(|m| m.size()).unwrap_or(0);
    let (result, skip, mut data) = compact_in_memory(transcript, &compact_args, &mut io);
    let Some(result) = result else {
        log_debug!(dbg, "{}", io.out.trim());
        return 0;
    };
    let compact_stdout = io.out.clone();
    if compact_stdout.contains("无需修剪") || !skip.is_none() {
        return 0;
    }
    report_compact(&result, &compact_args, &mut io);
    let (below, reduction, min_reduction) = below_compact_threshold(&result, &compact_args);
    record_governance_observation(
        transcript,
        &compact_args,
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
        return 0;
    }
    if !compact_args.apply {
        return 0;
    }
    record_governance_observation(
        transcript,
        &compact_args,
        &result,
        reduction,
        min_reduction,
        "applied",
    );
    write_compact_checkpoint(
        &ctx,
        &compact_args,
        &compact_stdout,
        &result,
        &mut data,
        signature,
        before_bytes,
        &mut io,
    )
}
