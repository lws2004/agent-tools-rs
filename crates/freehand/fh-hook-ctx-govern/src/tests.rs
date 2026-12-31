//! 核心纯函数与端到端行为单测（与 Python 版对拍之外的本地回归）。

use crate::args::{parse_gov, parse_post_turn, Cmd, GovArgs};
use crate::excerpt::*;
use crate::govern::stats::is_developer_progress;
use crate::govern::*;
use crate::text::*;
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;

fn unique_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "ctx-govern-test-{tag}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn token_rounding_matches_python_round_ties_even() {
    assert_eq!(tokens_to_chars(1), 4); // round(3.5) = 4
    assert_eq!(tokens_to_chars(3), 10); // round(10.5) = 10
    assert_eq!(tokens_to_chars(114), 399);
    assert_eq!(chars_to_tokens(32768), 9362);
    assert_eq!(chars_to_tokens(0), 0);
}

#[test]
fn document_detection_and_log_guard() {
    let doc = "---\nname: x\ndescription: y\n---\n# Title\n\npara one\n\n## A\n\n## B\n";
    assert!(looks_like_document(doc));
    assert!(is_doc_exempt_output(doc, 6857));
    assert!(!is_doc_exempt_output(doc, 1));
    let log = "FAIL: 0 | WARN: 0\n总览\n";
    assert!(!log_like_output(log));
    let failed = "FAIL test_x\nbody\n";
    assert!(log_like_output(failed));
    assert!(!looks_like_document(failed));
    let code = "import os\nfrom pathlib import Path\n# a\n# b\n## no\n";
    assert!(!looks_like_document(code));
    assert_eq!(content_kind(code), ContentKind::Code);
}

#[test]
fn shape_sketch_detects_json_code_and_tests() {
    assert_eq!(
        shape_sketch("{\"a\": 1, \"b\": 2}"),
        "1 行 / JSON 对象键: a, b"
    );
    assert_eq!(shape_sketch("[1, 2, 3]"), "1 行 / JSON 数组 3 项");
    let code = "import os\nimport sys\ndef f():\n    pass\n";
    assert_eq!(shape_sketch(code), "5 行 / 代码/import 2 / 声明 1");
    let tests = "PASS a\nPASS b\nFAIL c\n";
    let sketch = shape_sketch(tests);
    assert!(sketch.contains("测试 PASS 2 / FAIL 1"), "sketch={sketch}");
}

#[test]
fn excerpt_keeps_tail_and_respects_saving_ratio() {
    let text = (0..300)
        .map(|i| format!("line {i}: payload text"))
        .collect::<Vec<_>>()
        .join("\n");
    let out = excerpt_with_pointer(&text, 300, "tool_sidecars/x.txt");
    assert!(out.contains("中间省略"), "{out}");
    assert!(out.contains("tool_sidecars/x.txt"));
    assert!(out.contains("300 行"), "sketch should be present");
    assert!(out.len() < text.len());
    let tiny = "small\ntext\n";
    assert_eq!(excerpt_with_pointer(tiny, 300, "ptr"), tiny);
}

#[test]
fn image_parts_use_placeholder_not_base64() {
    let img = json!({
        "type": "message",
        "role": "user",
        "content": [
            {"type": "input_image", "image": "A".repeat(50000)},
            {"type": "input_text", "text": "hi"}
        ]
    });
    let chars = item_context_chars(&img);
    assert!(
        chars < 3000,
        "image placeholder should cap chars, got {chars}"
    );
}

#[test]
fn sidecar_filename_sanitizes_call_id() {
    let dir = unique_dir("sidecar");
    let transcript = dir.join("transcript.json");
    let pointer = write_tool_sidecar(&transcript, 3, "a/b c*d", "payload");
    assert_eq!(pointer, "tool_sidecars/transcript.00003.a_b_c_d.txt");
    assert_eq!(fs::read_to_string(dir.join(&pointer)).unwrap(), "payload");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn summary_append_only_and_prune_old_checkpoints() {
    let dir = unique_dir("summary");
    let transcript = dir.join("transcript.json");
    let items: Vec<Value> = (0..4)
        .map(|i| {
            json!({
                "type": "message",
                "role": "developer",
                "content": [{"type": "input_text", "text": format!("## 自动检查点\n{{\"checkpoint\":{{\"goal\":\"g{i}\",\"decision\":\"d{i}\"}}}}")}]
            })
        })
        .collect();
    fs::write(&transcript, json!({ "items": items }).to_string()).unwrap();
    let mut args = GovArgs::empty(Cmd::Summary);
    args.transcript = Some(transcript.to_string_lossy().into_owned());
    args.section_title = "自动检查点".to_string();
    args.text = Some("{\"checkpoint\":{\"goal\":\"g9\"}}".to_string());
    args.append_only = true;
    args.max_sections = Some(3);
    args.apply = true;
    let mut io = Io::new();
    let rc = run_govern(&args, &mut io);
    assert_eq!(rc, 0, "{}", io.err);
    let data: Value = serde_json::from_str(&fs::read_to_string(&transcript).unwrap()).unwrap();
    let items = data["items"].as_array().unwrap();
    let texts: Vec<String> = items.iter().map(item_text).collect();
    assert!(texts.iter().any(|t| t.contains("## 历史摘要（tier-2）")));
    assert!(texts.iter().any(|t| t.contains("g9")));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn compact_full_tier_dedups_and_shrinks_args() {
    let dir = unique_dir("compact");
    let transcript = dir.join("transcript.json");
    let big = (0..300)
        .map(|i| format!("line {i}: payload error"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut items: Vec<Value> = vec![json!({"type":"message","role":"user","content":"测试"})];
    for i in 0..24 {
        let cid = format!("c{i}");
        let args = if i % 2 == 0 {
            json!({"command": "x".repeat(600)}).to_string()
        } else {
            "{}".to_string()
        };
        items.push(json!({"type":"function_call","call_id":cid,"name":"bash","arguments":args}));
        if i == 1 || i == 5 {
            items.push(json!({"type":"function_call_output","call_id":cid,"output":big}));
        } else {
            items.push(json!({"type":"function_call_output","call_id":cid,"output":format!("out {i}\n") + &big}));
        }
    }
    fs::write(&transcript, json!({ "items": items }).to_string()).unwrap();
    let mut args = GovArgs::empty(Cmd::Compact);
    args.transcript = Some(transcript.to_string_lossy().into_owned());
    args.force = true;
    args.apply = true;
    args.keep_recent_tool_pairs = 1;
    let mut io = Io::new();
    let rc = do_compact(&transcript, &args, true, &mut io);
    assert_eq!(rc, 0, "stdout={} stderr={}", io.out, io.err);
    assert!(io.out.contains("档位: full"), "{}", io.out);
    let data: Value = serde_json::from_str(&fs::read_to_string(&transcript).unwrap()).unwrap();
    let items = data["items"].as_array().unwrap();
    // 配对完整：function_call 与 function_call_output 的 call_id 集合一致
    let calls: Vec<&str> = items
        .iter()
        .filter(|i| i["type"] == "function_call")
        .filter_map(|i| i["call_id"].as_str())
        .collect();
    let outs: Vec<&str> = items
        .iter()
        .filter(|i| i["type"] == "function_call_output")
        .filter_map(|i| i["call_id"].as_str())
        .collect();
    assert_eq!(calls, outs);
    assert!(items
        .iter()
        .any(|i| ctx_govern_core::notice::is_folded_text(&item_text(i))
            || ctx_govern_core::notice::is_folded_text(&output_payload(i))));
    // 去重：c5 与 c1 相同输出之一被替换为指针
    let deduped = items.iter().filter(|i| {
        i["type"] == "function_call_output" && output_payload(i).contains("的输出完全相同")
    });
    assert!(deduped.count() >= 1);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn ccr_exempt_tools_skip_ctx_search_fold() {
    // 与 pi ccrExemptTools 同口径：ctx_search 的大回读结果不计未治理、不折叠；bash 大输出仍折。
    let big = (0..800)
        .map(|i| format!("line {i}: payload ok=true"))
        .collect::<Vec<_>>()
        .join("\n");
    let run = |tool: &str| -> (String, usize) {
        let dir = unique_dir("exempt");
        let transcript = dir.join("transcript.json");
        let mut items: Vec<Value> = vec![json!({"type":"message","role":"user","content":"x"})];
        for i in 0..10 {
            let cid = format!("c{i}");
            let name = if i == 0 { tool } else { "bash" };
            let out = if i == 0 {
                big.clone()
            } else {
                "small\n".to_string()
            };
            items.push(json!({"type":"function_call","call_id":cid,"name":name,"arguments":"{}"}));
            items.push(json!({"type":"function_call_output","call_id":cid,"output":out}));
        }
        fs::write(&transcript, json!({ "items": items }).to_string()).unwrap();
        let mut args = GovArgs::empty(Cmd::Compact);
        args.transcript = Some(transcript.to_string_lossy().into_owned());
        args.force = true;
        args.apply = true;
        args.keep_recent_tool_pairs = 1;
        let mut io = Io::new();
        let rc = do_compact(&transcript, &args, true, &mut io);
        assert_eq!(rc, 0, "stdout={} stderr={}", io.out, io.err);
        let data: Value = serde_json::from_str(&fs::read_to_string(&transcript).unwrap()).unwrap();
        let n = data["items"].as_array().map(|a| a.len()).unwrap_or(0);
        let _ = fs::remove_dir_all(dir);
        (io.out.clone(), n)
    };
    let (out_search, n_search) = run("ctx_search");
    assert!(out_search.contains("内容收益=0.0%"), "{}", out_search);
    assert_eq!(n_search, 21, "{}", out_search);
    let (out_bash, n_bash) = run("bash");
    assert!(!out_bash.contains("内容收益=0.0%"), "{}", out_bash);
    assert!(n_bash < 21, "{}", out_bash);
    // 默认豁免名单来自内核；post_turn 可覆盖
    assert!(GovArgs::empty(Cmd::Compact)
        .ccr_exempt_tools
        .contains("ctx_search"));
    let (p, _) = parse_post_turn(&["--ccr-exempt-tools".to_string(), "x".to_string()]).unwrap();
    assert_eq!(p.ccr_exempt_tools, "x");
}

#[test]
fn args_parsing_contracts() {
    let (a, help) = parse_gov(&["compact".to_string(), "--force".to_string()]).unwrap();
    assert!(!help);
    assert!(a.force);
    assert_eq!(a.min_context_tokens, 30000);

    let (_, help) = parse_gov(&["summary".to_string(), "-h".to_string()]).unwrap();
    assert!(help);

    assert!(parse_gov(&["summary".to_string()]).is_err());
    assert!(parse_gov(&[
        "compact".to_string(),
        "--context-tokens".to_string(),
        "-1".to_string()
    ])
    .is_err());
    assert!(parse_gov(&["bogus".to_string()]).is_err());

    let err = match parse_post_turn(&["--emergency-ratio".to_string(), "2".to_string()]) {
        Err(e) => e,
        Ok(_) => panic!("expected error"),
    };
    assert!(err.contains("--emergency-ratio"));
    let (p, help) = parse_post_turn(&["--apply".to_string(), "--no-digest".to_string()]).unwrap();
    assert!(!help && p.apply && !p.digest);
}

fn compact_args(state: &std::path::Path) -> GovArgs {
    let mut a = GovArgs::empty(Cmd::Compact);
    a.min_context_tokens = 1;
    a.ccr_mid_ratio = 0.5;
    a.cooldown_after_compact = 0;
    a.state_file = Some(state.to_string_lossy().into_owned());
    a
}

fn outputs_items(n: usize, text: &str) -> Vec<Value> {
    let mut items = vec![json!({"type":"user_message","content":"x"})];
    for i in 0..n {
        items.push(json!({"type":"function_call","call_id":format!("k{i}"),"name":"bash","arguments":"{}"}));
        items.push(json!({"type":"function_call_output","call_id":format!("k{i}"),"output": text}));
    }
    items
}

#[test]
fn threshold_chars_and_sketches() {
    // 字符↔token 换算唯一常数
    assert_eq!(chars_to_tokens(32768), 9362);
    assert_eq!(tokens_to_chars(9362), 32767);

    // 摘录草图断言
    let big = (0..400)
        .map(|i| format!("line {i}: payload text") + if i == 3 { " ERROR boom" } else { "" })
        .collect::<Vec<_>>()
        .join("\n");
    let ex = excerpt_with_pointer(&big, 600, "tool_sidecars/x.txt");
    assert!(ex.contains("400 行") && ex.contains("1 行报错/警告") && ex.contains("9100 chars"));
    assert!(ex.contains("中间省略") && ex.contains("line 399"));
    assert!(shape_sketch("[{\"a\":1},{\"a\":2}]").contains("JSON 数组 2 项"));
    assert!(shape_sketch("PASS a\nPASS b\nFAIL 0").contains("PASS 2"));
    assert_eq!(
        shape_sketch("PASS a\nPASS b\nFAIL 0")
            .matches("FAIL")
            .count(),
        1
    );
}

#[test]
fn threshold_bulk_bypass_and_tier_gates() {
    let dir = unique_dir("edges-b");
    let state = dir.join("state.json");
    let transcript = dir.join("transcript.json");
    let excluded = std::collections::HashSet::new();

    // 条数旁路
    let a = compact_args(&state);
    let items = outputs_items(40, &("row padded\n".repeat(74)));
    let (reasons, tier) = should_compact(&items, &a, &excluded, &transcript);
    assert!(
        reasons.iter().any(|r| r.contains("条数旁路")) && tier.as_deref() == Some("full"),
        "reasons={reasons:?} tier={tier:?}"
    );
    let edge = outputs_items(39, &("row padded\n".repeat(74)));
    let (r39, t39) = should_compact(&edge, &a, &excluded, &transcript);
    assert!(t39.as_deref() != Some("full") && !r39.iter().any(|r| r.contains("条数旁路")));

    // 无损前移档
    let mid = outputs_items(12, &("row\n".repeat(600)));
    let (reasons, tier) = should_compact(&mid, &a, &excluded, &transcript);
    assert!(tier.as_deref() == Some("ccr") && reasons.iter().any(|r| r.contains("无损前移档")));

    // 分档延迟：上轮 ccr 且本轮仅压力命中
    fs::write(
        &state,
        r#"{"last_output_chars":0,"last_context_tokens":100,"last_tier":"ccr"}"#,
    )
    .unwrap();
    let mut a2 = compact_args(&state);
    a2.context_tokens = Some(1000);
    a2.min_context_tokens = 1000;
    let tiny = outputs_items(1, "z");
    let (reasons, tier) = should_compact(&tiny, &a2, &excluded, &transcript);
    assert!(
        tier.is_none() && reasons.is_empty(),
        "tier={tier:?} reasons={reasons:?}"
    );

    // 窗口变小预压无视重武装
    a2.context_tokens = Some(100);
    a2.min_context_tokens = 100;
    a2.preemptive = true;
    fs::write(
        &state,
        r#"{"last_output_chars":0,"last_context_tokens":100,"last_tier":"ccr"}"#,
    )
    .unwrap();
    let (reasons, tier) = should_compact(&tiny, &a2, &excluded, &transcript);
    assert!(tier.as_deref() == Some("ccr") && reasons.iter().any(|r| r.contains("窗口变小预压")));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn threshold_pressure_floor_and_small_outputs() {
    let dir = unique_dir("edges-c");
    let state = dir.join("state.json");
    let transcript = dir.join("transcript.json");
    let excluded = std::collections::HashSet::new();

    // 大窗口仅 token 压力不因小占比触发
    let mut pressure: Vec<Value> = vec![json!({"type":"user_message","content":"x"})];
    for i in 0..30 {
        pressure.push(json!({"type":"message","role":"developer",
            "content":[{"type":"input_text","text":format!("[harness] progress {i} ") + &"p".repeat(2000)}]}));
    }
    let mut a3 = compact_args(&state);
    fs::write(
        &state,
        r#"{"last_output_chars":0,"last_tier":"discard","last_context_tokens":0}"#,
    )
    .unwrap();
    a3.window_tokens = Some(960000);
    a3.ccr_window_share = 0.08;
    a3.min_context_tokens = 30000;
    a3.min_context_share = 0.05;
    a3.context_tokens = Some(30000);
    let (reasons, tier) = should_compact(&pressure, &a3, &excluded, &transcript);
    assert!(
        tier.is_none() && reasons.is_empty(),
        "30K: {reasons:?} {tier:?}"
    );
    a3.context_tokens = Some(40000);
    let (reasons, tier) = should_compact(&pressure, &a3, &excluded, &transcript);
    assert!(
        tier.is_none() && reasons.is_empty(),
        "40K: {reasons:?} {tier:?}"
    );
    a3.context_tokens = Some(80000);
    let (reasons, tier) = should_compact(&pressure, &a3, &excluded, &transcript);
    assert!(
        tier.as_deref() == Some("discard") && reasons.iter().any(|r| r.contains("token 压力命中"))
    );
    a3.context_tokens = Some(30000);
    a3.emergency = true;
    let (reasons, tier) = should_compact(&pressure, &a3, &excluded, &transcript);
    assert!(tier.as_deref() == Some("full") && reasons.iter().any(|r| r.contains("紧急兜底")));
    a3.emergency = false;
    a3.preemptive = true;
    let (_, tier) = should_compact(&pressure, &a3, &excluded, &transcript);
    assert!(matches!(
        tier.as_deref(),
        Some("ccr") | Some("discard") | Some("full")
    ));
    a3.preemptive = false;
    a3.window_tokens = None;
    a3.ccr_window_share = 0.0;

    // 小输出不计入可治理统计
    let small_only = outputs_items(60, &"z".repeat(300));
    let (cnt, chars) = governable_output_stats(&small_only, &excluded, 800, 0);
    assert_eq!((cnt, chars), (0, 0));
    assert!(should_compact(&small_only, &a3, &excluded, &transcript)
        .0
        .is_empty());
    let mut mixed = small_only.clone();
    for i in 0..3 {
        mixed.push(json!({"type":"function_call","call_id":format!("bg{i}"),"name":"bash","arguments":"{}"}));
    }
    for i in 0..3 {
        mixed.push(json!({"type":"function_call_output","call_id":format!("bg{i}"),"output":"r".repeat(12000)}));
    }
    let (cnt, chars) = governable_output_stats(&mixed, &excluded, 800, 0);
    assert_eq!((cnt, chars), (3, 36000));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn threshold_pressure_only_needs_volume() {
    let dir = unique_dir("edges-d");
    let state = dir.join("state.json");
    let transcript = dir.join("transcript.json");
    let excluded = std::collections::HashSet::new();

    // 仅 token 压力且可摘录量不足不触发；够才走无损档；预压可越过
    let mut a4 = compact_args(&state);
    a4.min_context_tokens = 30000;
    a4.context_tokens = Some(76000);
    fs::remove_file(&state).ok();
    let tiny_big = outputs_items(6, &"r".repeat(2300));
    let (r0, t0) = should_compact(&tiny_big, &a4, &excluded, &transcript);
    assert!(t0.is_none() && r0.is_empty(), "{r0:?} {t0:?}");
    let enough = outputs_items(10, &"r".repeat(2300));
    let (_, t1) = should_compact(&enough, &a4, &excluded, &transcript);
    assert_eq!(t1.as_deref(), Some("ccr"));
    a4.preemptive = true;
    fs::write(&state, r#"{"last_context_tokens":76000,"last_tier":"ccr"}"#).unwrap();
    let (r2, t2) = should_compact(&tiny_big, &a4, &excluded, &transcript);
    assert!(t2.as_deref() == Some("ccr") && r2.iter().any(|r| r.contains("预压")));
    a4.preemptive = false;
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn threshold_min_share_and_progress_snapshot() {
    let dir = unique_dir("edges-e");
    let state = dir.join("state.json");
    let transcript = dir.join("transcript.json");
    let excluded = std::collections::HashSet::new();

    fs::write(&state, r#"{"last_context_tokens":76000,"last_tier":"ccr"}"#).unwrap();
    // 相对上下文体量的最小收益
    let mut a5 = compact_args(&state);
    a5.min_context_share = 0.08;
    let mut big_ctx = vec![json!({"type":"user_message","content":"x".repeat(400000)})];
    for i in 0..12 {
        big_ctx.push(json!({"type":"function_call","call_id":format!("bg{i}"),"name":"bash","arguments":"{}"}));
        big_ctx.push(json!({"type":"function_call_output","call_id":format!("bg{i}"),"output":"r".repeat(2000)}));
    }
    let (_, t3) = should_compact(&big_ctx, &a5, &excluded, &transcript);
    assert!(t3.is_none());
    let small_ctx = outputs_items(12, &"r".repeat(2000));
    let (_, t4) = should_compact(&small_ctx, &a5, &excluded, &transcript);
    assert_eq!(t4.as_deref(), Some("ccr"));

    // 检查点快照不算可删进度
    let snap = json!({"type":"message","role":"developer","content":[{"type":"input_text","text":"{\"checkpoint\":{\"kind\":\"context_compaction_snapshot\",\"goal\":\"x\",\"governance\":{\"reason\":\"context tokens 62243 >= 30000\"}}}"}]});
    assert!(!is_developer_progress(&snap));
    let prog = json!({"type":"message","role":"developer","content":[{"type":"input_text","text":"[harness] context tokens 50000 step 1"}]});
    assert!(is_developer_progress(&prog));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn write_data_syncs_freehand_meta_sha() {
    let dir = unique_dir("meta-sha");
    let transcript = dir.join("transcript.json");
    let state_dir = dir.join(".state");
    fs::create_dir_all(&state_dir).unwrap();
    let meta_path = state_dir.join("meta.json");
    let old_data = json!({"items": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "old"}]}]});
    let old_text = at_core::pyjson::dumps(&old_data);
    fs::write(&transcript, &old_text).unwrap();
    fs::write(
        &meta_path,
        at_core::pyjson::dumps(&json!({"transcript_sha": "stale", "turn": 3})),
    )
    .unwrap();
    let new_data = json!({"items": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "new"}]}]});
    let _backup = crate::govern::store::write_data(&transcript, &new_data)
        .ok()
        .expect("write_data failed");
    let written = fs::read(&transcript).unwrap();
    let digest = <sha2::Sha256 as sha2::Digest>::digest(&written)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let meta: Value = serde_json::from_str(&fs::read_to_string(&meta_path).unwrap()).unwrap();
    assert_eq!(meta["transcript_sha"], digest);
    assert_eq!(meta["turn"], 3);
    assert_eq!(meta["transcript_edit_pending"], Value::Null);
    let _ = fs::remove_dir_all(&dir);
}
