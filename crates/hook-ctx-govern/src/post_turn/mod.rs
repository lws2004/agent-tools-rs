//! post_turn hook 流程（等价 post_turn.py）：读事件、判定门槛、调用治理、写检查点。

mod checkpoint;
mod event;

use checkpoint::*;
use event::*;

use crate::args::{Cmd, GovArgs, PostTurnArgs};
use crate::excerpt::*;
use crate::govern;
use serde_json::{json, Map, Value};
use std::fs;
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

fn run_gov(args: &GovArgs, debug_log: &Option<String>) -> (i32, String) {
    let mut io = govern::Io::new();
    let code = govern::run_govern(args, &mut io);
    let combined = format!("{}{}", io.out, io.err);
    log_debug!(debug_log, "{}", combined.trim());
    (code, io.out)
}

struct GovBase {
    transcript: PathBuf,
}

impl GovBase {
    fn summary(&self, text: &str, apply: bool) -> GovArgs {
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

fn main_flow(args: &mut PostTurnArgs, event: &Value) -> i32 {
    let dbg = args.debug_log.clone();
    let status = event.get("status").and_then(Value::as_str).unwrap_or("");
    log_debug!(&dbg, "event={}", pyjson_compact(event));
    if status != "replied" && status != "done" {
        log_debug!(
            &dbg,
            "{}",
            format!(
                "skip status={}",
                if status.is_empty() { "None" } else { status }
            ),
        );
        return 0;
    }
    let sid = match event.get("session").and_then(Value::as_str) {
        Some(s) if !s.is_empty() && !s.contains('/') && !s.contains("..") => s.to_string(),
        other => {
            let repr = match other {
                Some(s) => format!("'{}'", s),
                None => "None".to_string(),
            };
            log_debug!(&dbg, "invalid session={repr}");
            return 0;
        }
    };
    let root = sessions_root();
    let transcript = root.join(&sid).join("transcript.json");
    if !transcript.is_file() {
        log_debug!(
            &dbg,
            "{}",
            format!("missing transcript={}", transcript.display()),
        );
        return 0;
    }
    let session_dir = transcript
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let session_cfg = read_session_config(&session_dir);
    let mut context_tokens = args
        .context_tokens
        .or_else(|| extract_context_tokens(event));
    if context_tokens.is_none() {
        context_tokens = extract_journal_tokens(&root.join(&sid), 262144);
    }
    resolve_scaled_thresholds_with(args, event, session_cfg.window);
    let mut digest_done = false;
    let mut digest_semantic: Option<Map<String, Value>> = None;

    let state_path = session_dir.join(".context-govern-state.json");
    let prev_state: Value = fs::read_to_string(&state_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}));
    let cur_model = session_model_from(&session_cfg);
    let prev_model = prev_state.get("last_model").and_then(Value::as_str);
    let model_switched = !cur_model.is_empty() && matches!(prev_model, Some(pm) if pm != cur_model);

    let digest_precond = args.digest
        && matches!(context_tokens, Some(ct) if ct as f64 >= args.digest_tokens as f64 * 0.5);
    if digest_precond {
        let ct = context_tokens.unwrap_or(0);
        if let Ok(text) = fs::read_to_string(&transcript) {
            if let Ok(data) = serde_json::from_str::<Value>(&text) {
                let items = data
                    .get("items")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let keep_small = args.keep_small_tokens.unwrap_or(228);
                let (_, och) = govern::governable_output_stats(
                    items,
                    &Default::default(),
                    tokens_to_chars(keep_small),
                    args.doc_exempt_max_tokens.max(0),
                );
                let (_, ach) = govern::governable_args_stats(
                    items,
                    &Default::default(),
                    tokens_to_chars(keep_small),
                );
                let total: i64 = items.iter().map(item_context_chars).sum();
                let share = if total != 0 {
                    (och + ach) as f64 / total as f64
                } else {
                    0.0
                };
                let high_and_stuck = ct >= args.digest_tokens && share < args.digest_min_share;
                let prev_ctx = prev_state
                    .get("last_context_tokens")
                    .and_then(Value::as_i64);
                let prev_tier = prev_state.get("last_tier").and_then(Value::as_str);
                let growth_tokens = args.growth_tokens.unwrap_or(14286);
                let grown = matches!(prev_ctx, Some(pc) if ct - pc >= growth_tokens);
                let need_growth = prev_tier == Some("digest");
                let switch_free = model_switched
                    && (ct as f64) >= args.digest_tokens as f64 * 0.5
                    && (grown || !need_growth);
                if high_and_stuck || switch_free {
                    log_debug!(
                        &dbg,
                        "{}",
                        format!(
                            "digest trigger: tokens={ct} share={:.2}% model_switched={}",
                            share * 100.0,
                            if model_switched { "True" } else { "False" }
                        ),
                    );
                    let anchor = extract_anchor_from_items(items);
                    let semantic = summarize_checkpoint(&anchor, &cur_model, args.semantic_timeout);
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
                    let (rc, _out) = run_gov(&g, &dbg);
                    log_debug!(
                        &dbg,
                        "{}",
                        format!("digest: {}", if rc == 0 { "ok" } else { "skip" }),
                    );
                    if rc == 0 && args.apply {
                        digest_semantic = semantic;
                        digest_done = true;
                    }
                }
            }
        }
    }
    let min_tokens = resolve_min_tokens_with(args, event, session_cfg.window);
    let window = extract_context_window_with(event, session_cfg.window).unwrap_or(0);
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

    let base = GovBase {
        transcript: transcript.clone(),
    };
    if digest_done {
        let cp_text = build_checkpoint(
            &transcript,
            event,
            context_tokens,
            "digest 全量摘要",
            "digest: 旧区已归档",
            digest_semantic.as_ref(),
        );
        if args.apply {
            let g = base.summary(&cp_text, true);
            let _ = run_gov(&g, &dbg);
        }
        return 0;
    }
    let mut compact_args = GovArgs::empty(Cmd::Compact);
    compact_args.transcript = Some(transcript.to_string_lossy().into_owned());
    compact_args.min_context_tokens = min_tokens;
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
    compact_args.min_reduction_ratio = args.min_reduction_ratio;
    compact_args.min_context_share = args.min_context_share;
    compact_args.ccr_mid_ratio = args.ccr_mid_ratio;
    compact_args.ccr_window_share = args.ccr_window_share;
    compact_args.context_tokens = context_tokens;
    compact_args.emergency = emergency;
    compact_args.preemptive = preemptive;
    compact_args.window_tokens = if window > 0 { Some(window) } else { None };
    compact_args.apply = args.apply;
    if context_tokens.is_none() {
        log_debug!(&dbg, "context token 不可用；仅按工具输出门槛触发");
    }
    let (compact_rc, compact_stdout) = run_gov(&compact_args, &dbg);
    if compact_rc != 0 || compact_stdout.contains("无需修剪") {
        return 0;
    }
    let compact_reason = extract_compact_reason(&compact_stdout);
    let mut compacted_tokens = fs::read_to_string(&state_path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("last_context_tokens").and_then(Value::as_i64));
    if !matches!(compacted_tokens, Some(n) if n > 0) {
        compacted_tokens = context_tokens;
    }
    let mut semantic: Option<Map<String, Value>> = None;
    let tier = extract_compact_tier(&compact_stdout);
    if args.semantic_checkpoint && tier == "full" {
        let anchor = extract_anchor_with_recent(&transcript);
        semantic = summarize_checkpoint(&anchor, &cur_model, args.semantic_timeout);
        log_debug!(
            &dbg,
            "{}",
            format!(
                "semantic checkpoint: {}",
                if semantic.is_some() { "ok" } else { "fallback" }
            ),
        );
    }
    let checkpoint_text = build_checkpoint(
        &transcript,
        event,
        compacted_tokens,
        &compact_reason,
        &compact_stdout,
        semantic.as_ref(),
    );
    if let Some(prev) = latest_checkpoint_payload(&transcript) {
        if maps_equal(&prev, &checkpoint_semantic_payload(&checkpoint_text)) {
            log_debug!(&dbg, "checkpoint skipped: no semantic change");
            return 0;
        }
    }
    if args.apply {
        let g = base.summary(&checkpoint_text, true);
        let (rc, _) = run_gov(&g, &dbg);
        if rc != 0 {
            log_debug!(&dbg, "checkpoint summary failed");
        }
    } else {
        let g = base.summary(&checkpoint_text, false);
        let _ = run_gov(&g, &dbg);
    }
    0
}
fn pyjson_compact(v: &Value) -> String {
    at_core::pyjson::dumps(v)
}

pub fn run(args: &PostTurnArgs) -> i32 {
    let event = read_event();
    run_event(args.clone(), &event)
}

/// hook 判定：给定已解析事件执行 post_turn 治理流程（合并入口与 `run()` 共用）。
pub fn run_event(mut args: PostTurnArgs, event: &Value) -> i32 {
    main_flow(&mut args, event)
}
