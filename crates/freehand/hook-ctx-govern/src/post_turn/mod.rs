//! post_turn hook 流程（等价 post_turn.py）：读事件、判定门槛、调用治理、写检查点。

mod checkpoint;
mod event;
mod flow;

use crate::args::PostTurnArgs;
use checkpoint::*;
use event::*;
use flow::{log_thresholds, maybe_digest, run_compact, run_gov, CompactCtx, GovBase};
use serde_json::{json, Value};

/// 仅在启用 debug 日志时才求值消息，避免 post_turn 热路径无条件序列化 event/stats。
macro_rules! log_debug {
    ($path:expr, $($arg:tt)*) => {{
        if let Some(p) = ($path).as_ref() {
            let message = format!($($arg)*);
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
                use std::io::Write;
                let _ = writeln!(f, "{}", message.trim_end());
            }
        }
    }};
}

use std::fs;
use std::path::Path;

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
            )
        );
        return 0;
    }
    let Some(sid) = valid_session(event, &dbg) else {
        return 0;
    };
    let root = sessions_root();
    let transcript = root.join(&sid).join("transcript.json");
    if !transcript.is_file() {
        log_debug!(
            &dbg,
            "{}",
            format!("missing transcript={}", transcript.display())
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
    let state_path = session_dir.join(".context-govern-state.json");
    let prev_state = read_state(&state_path);
    let cur_model = session_model_from(&session_cfg);
    let prev_model = prev_state.get("last_model").and_then(Value::as_str);
    let model_switched = !cur_model.is_empty() && matches!(prev_model, Some(pm) if pm != cur_model);

    let (digest_done, digest_semantic) = maybe_digest(
        args,
        &dbg,
        &transcript,
        &prev_state,
        &cur_model,
        model_switched,
        context_tokens,
    );
    let thresholds = log_thresholds(
        args,
        &dbg,
        event,
        session_cfg.window,
        context_tokens,
        &prev_state,
        digest_done,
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
    run_compact(CompactCtx {
        args,
        event,
        dbg: &dbg,
        transcript: &transcript,
        state_path: &state_path,
        cur_model: &cur_model,
        base: &base,
        context_tokens,
        thresholds,
    })
}

/// 校验 session id；非法时记 debug 并返回 None。
fn valid_session(event: &Value, dbg: &Option<String>) -> Option<String> {
    match event.get("session").and_then(Value::as_str) {
        Some(s) if !s.is_empty() && !s.contains('/') && !s.contains("..") => Some(s.to_string()),
        other => {
            let repr = match other {
                Some(s) => format!("'{}'", s),
                None => "None".to_string(),
            };
            log_debug!(&dbg, "invalid session={repr}");
            None
        }
    }
}

/// 读状态文件，缺失或解析失败按空对象处理。
fn read_state(path: &Path) -> Value {
    fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}))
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
