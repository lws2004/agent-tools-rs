//! fts：多 token 服务端 grep 并发执行，top-n 片段读取并发执行。

use at_core::re::{captures_iter, compile};
use serde_json::Value;
use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;

const ROOTS: &[&str] = &[
    "viking://user/default/memories",
    "viking://user/default/peers",
    "viking://resources",
];
const USAGE: &str = "用法: ovm fts \"<query>\" [-n 5] [--json] [--no-events]";

fn parse_args(args: &[String]) -> (String, usize, bool, bool) {
    let mut n = 5usize;
    let mut as_json = false;
    let mut no_events = false;
    let mut rest: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if (a == "-n" || a == "--limit") && i + 1 < args.len() {
            n = args[i + 1].parse().unwrap_or(5);
            i += 2;
            continue;
        }
        match a {
            "--json" => as_json = true,
            "--no-events" => no_events = true,
            "-h" | "--help" => {
                println!(
                    "字面/标识符查询，走本机 OpenViking 原生服务端 grep。\n{}",
                    USAGE
                );
                std::process::exit(0);
            }
            _ => rest.push(args[i].clone()),
        }
        i += 1;
    }
    (rest.join(" ").trim().to_string(), n, as_json, !no_events)
}

fn cjk_grams(q: &str, cap: usize) -> Vec<String> {
    let mut grams: Vec<String> = Vec::new();
    let re = compile(r"[\u4e00-\u9fff]{2,}");
    for caps in captures_iter(&re, q) {
        let seg = caps.get(0).map(|m| m.as_str()).unwrap_or("");
        let chars: Vec<char> = seg.chars().collect();
        for w in chars.windows(2) {
            let g: String = w.iter().collect();
            if !grams.contains(&g) {
                grams.push(g);
                if grams.len() >= cap {
                    return grams;
                }
            }
        }
    }
    grams
}

pub fn extract_tokens(q: &str) -> (Vec<String>, String) {
    let mut seen: Vec<String> = Vec::new();
    let re = compile(r"[A-Za-z0-9_][A-Za-z0-9_.\-/]{2,}");
    for caps in captures_iter(&re, q) {
        let tok = caps.get(0).map(|m| m.as_str()).unwrap_or("");
        let t = tok.trim_matches(|c| c == '.' || c == ',' || c == '/');
        if t.len() >= 3 && !seen.iter().any(|x| x == t) {
            seen.push(t.to_string());
        }
    }
    let cjk = if seen.len() < 2 {
        cjk_grams(q, 6)
    } else {
        Vec::new()
    };
    let mut toks = seen.clone();
    toks.extend(cjk.iter().cloned());
    if toks.is_empty() {
        let s: String = q.chars().filter(|c| !c.is_whitespace()).collect();
        let chars: Vec<char> = s.chars().collect();
        for w in chars.windows(2).take(8) {
            toks.push(w.iter().collect());
        }
    }
    let mode = if !seen.is_empty() && !cjk.is_empty() {
        "mixed"
    } else if !seen.is_empty() {
        "ascii"
    } else {
        "bigram"
    };
    (toks, mode.to_string())
}

pub fn escape_regex(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if r"\^$.|?*+()[]{}".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// 一次 grep 拿齐所有 token 的命中行（--strict 与本地磁盘同源）。
/// 返回 (uri, 命中行内容小写, 是否触顶)；触顶时回退到逐 token -l。
fn grep_matches(
    tokens: &[String],
    include_events: bool,
) -> (Vec<String>, Vec<(String, String)>, bool) {
    let roots: &[&str] = if include_events { ROOTS } else { &ROOTS[..1] };
    let pattern = tokens
        .iter()
        .map(|t| escape_regex(t))
        .collect::<Vec<_>>()
        .join("|");
    let mut args = vec![
        "grep".to_string(),
        "--strict".to_string(),
        "-i".to_string(),
        "-o".to_string(),
        "json".to_string(),
        "-n".to_string(),
        "1024".to_string(),
    ];
    for r in roots {
        args.push("-u".to_string());
        args.push((*r).to_string());
    }
    if !include_events {
        args.push("-x".to_string());
        args.push("viking://user/default/memories/events".to_string());
    }
    args.push(pattern);
    let out = match Command::new(crate::ovbin::resolve()).args(&args).output() {
        Ok(o) => format!(
            "{}\n{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
        Err(_) => return (Vec::new(), Vec::new(), false),
    };
    for line in out.lines().rev() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        if let Ok(j) = serde_json::from_str::<Value>(line) {
            if j.get("ok").and_then(|v| v.as_bool()) != Some(true) {
                continue;
            }
            let res = j.get("result");
            if let Some(matches) = res
                .and_then(|v| v.get("matches"))
                .and_then(|v| v.as_array())
            {
                let hit_limit = res
                    .and_then(|v| v.get("limit_reached"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let rows = matches
                    .iter()
                    .filter_map(|m| {
                        let uri = m.get("uri")?.as_str()?.to_string();
                        let content = m.get("content")?.as_str().unwrap_or("").to_lowercase();
                        Some((uri, content))
                    })
                    .collect();
                return (Vec::new(), rows, hit_limit);
            }
            if let Some(files) = res.and_then(|v| v.get("files")).and_then(|v| v.as_array()) {
                let order: Vec<String> = files
                    .iter()
                    .filter_map(|u| u.as_str().map(String::from))
                    .collect();
                return (order, Vec::new(), false);
            }
        }
    }
    (Vec::new(), Vec::new(), false)
}

fn grep_file_sets(tokens: &[String], include_events: bool) -> Vec<HashSet<String>> {
    let roots: &[&str] = if include_events { ROOTS } else { &ROOTS[..1] };
    let args_for = move |tok: &str| {
        let mut args = vec![
            "grep".to_string(),
            "--strict".to_string(),
            "-l".to_string(),
            "-i".to_string(),
            "-o".to_string(),
            "json".to_string(),
            "-n".to_string(),
            "1024".to_string(),
        ];
        for r in roots {
            args.push("-u".to_string());
            args.push((*r).to_string());
        }
        if !include_events {
            args.push("-x".to_string());
            args.push("viking://user/default/memories/events".to_string());
        }
        args.push(tok.to_string());
        args
    };
    parallel_map(tokens.to_vec(), move |t| {
        let out = match Command::new(crate::ovbin::resolve())
            .args(args_for(t))
            .output()
        {
            Ok(o) => format!(
                "{}\n{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
            Err(_) => return HashSet::new(),
        };
        for line in out.lines().rev() {
            if let Ok(j) = serde_json::from_str::<Value>(line.trim()) {
                if let Some(files) = j
                    .get("result")
                    .and_then(|v| v.get("files"))
                    .and_then(|v| v.as_array())
                {
                    return files
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect();
                }
            }
        }
        HashSet::new()
    })
}

/// 磁盘文件即服务端 `ov grep --strict` 读的同一份；去掉 MEMORY_FIELDS 尾注与尾空行后与 ov read 等价。
fn disk_content(uri: &str) -> Option<String> {
    let home = std::env::var("HOME").ok()?;
    let rel = uri.strip_prefix("viking://")?;
    let p = PathBuf::from(home)
        .join(".openviking/data/viking/default")
        .join(rel);
    if !p.is_file() {
        return None;
    }
    let raw = std::fs::read_to_string(&p).ok()?;
    Some(
        raw.split("\n<!-- MEMORY_FIELDS")
            .next()
            .unwrap_or(&raw)
            .trim_end_matches('\n')
            .to_string(),
    )
}

fn read_content(uri: &str) -> String {
    if let Some(body) = disk_content(uri) {
        return body;
    }
    match Command::new(crate::ovbin::resolve())
        .args(["read", uri])
        .output()
    {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        _ => String::new(),
    }
}

fn snippet_from(content: &str, toks: &[String]) -> String {
    let chars: Vec<char> = content.chars().collect();
    let low: Vec<char> = content.to_lowercase().chars().collect();
    let mut first: Option<(usize, usize)> = None;
    for tok in toks {
        let needle: Vec<char> = tok.to_lowercase().chars().collect();
        if needle.is_empty() {
            continue;
        }
        for j in 0..=low.len().saturating_sub(needle.len()) {
            if low[j..j + needle.len()] == needle[..] {
                if first.map(|f| j < f.0).unwrap_or(true) {
                    first = Some((j, needle.len()));
                }
                break;
            }
        }
    }
    let (i0, length) = match first {
        Some(v) => v,
        None => return String::new(),
    };
    let start = i0.saturating_sub(60);
    let end = (i0 + length + 140).min(chars.len());
    chars[start..end]
        .iter()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn parallel_map<T: Send + 'static, R: Send + 'static>(
    items: Vec<T>,
    f: impl Fn(&T) -> R + Send + Sync + 'static,
) -> Vec<R> {
    let max_workers = items.len().clamp(1, 8);
    let queue = Arc::new(Mutex::new(
        items.into_iter().enumerate().collect::<Vec<_>>(),
    ));
    let results = Arc::new(Mutex::new(Vec::<(usize, R)>::new()));
    let f = Arc::new(f);
    let mut handles = Vec::new();
    for _ in 0..max_workers {
        let q = Arc::clone(&queue);
        let r = Arc::clone(&results);
        let f = Arc::clone(&f);
        handles.push(thread::spawn(move || loop {
            let item = {
                let mut guard = q.lock().unwrap_or_else(|e| e.into_inner());
                guard.pop()
            };
            let (idx, val) = match item {
                Some(v) => v,
                None => break,
            };
            let out = f(&val);
            r.lock().unwrap_or_else(|e| e.into_inner()).push((idx, out));
        }));
    }
    for h in handles {
        let _ = h.join();
    }
    let mut pairs = match Arc::try_unwrap(results) {
        Ok(m) => m.into_inner().unwrap_or_default(),
        Err(arc) => arc
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect(),
    };
    pairs.sort_by_key(|(i, _)| *i);
    pairs.into_iter().map(|(_, r)| r).collect()
}

// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(clippy::too_many_lines)]
pub fn run(args: &[String]) -> i32 {
    let (q, n, as_json, include_events) = parse_args(args);
    if q.is_empty() {
        eprintln!("缺少查询词。{}", USAGE);
        return 2;
    }
    let (tokens, mode) = extract_tokens(&q);
    if tokens.is_empty() {
        eprintln!("没有可用的检索 token（至少 3 个 ASCII 字符或 2 个中文字）。");
        return 2;
    }
    if tokens.len() == 1 {
        // 单 token 沿用 -l 顺序，并按文件顺序对齐既有契约。
        // 按内容模式 matches 的顺序（与旧版 -l 逐 token 查询一致，稳定且含首次命中行）。
        let (_names, matches, _limit) = grep_matches(&tokens, include_events);
        let mut order: Vec<String> = Vec::new();
        for (uri, _) in matches {
            if !order.contains(&uri) {
                order.push(uri);
            }
        }
        let mut hits: std::collections::HashMap<String, HashSet<String>> = Default::default();
        for uri in &order {
            hits.insert(uri.clone(), std::iter::once(tokens[0].clone()).collect());
        }
        let mut hits_vec: Vec<(String, HashSet<String>)> = hits.into_iter().collect();
        hits_vec.sort_by(|a, b| a.0.cmp(&b.0));
        let mut out: Vec<Value> = hits_vec
            .into_iter()
            .map(|(uri, matched)| {
                serde_json::json!({
                    "uri": uri,
                    "tokens_hit": matched.len(),
                    "tokens_total": tokens.len(),
                    "snippet": "",
                })
            })
            .collect();
        out.truncate(n);
        let snippet_tokens = tokens.clone();
        let snippets = parallel_map(out.clone(), move |item| {
            snippet_from(
                &read_content(item["uri"].as_str().unwrap_or("")),
                &snippet_tokens,
            )
        });
        for (item, snip) in out.iter_mut().zip(snippets) {
            item["snippet"] = Value::String(snip);
        }
        if as_json {
            crate::print_json_indent1(&serde_json::json!({
                "query": q, "mode": mode, "tokens": tokens, "events": include_events, "results": out,
            }));
        } else {
            println!(
                "fts[{}] tokens={:?} events={} hits={}",
                mode,
                tokens,
                if include_events { "in" } else { "excluded" },
                out.len()
            );
            for (i, item) in out.iter().enumerate() {
                println!(
                    "{}. [1/1 tok] {}   {}",
                    i + 1,
                    item["uri"].as_str().unwrap_or(""),
                    item["snippet"].as_str().unwrap_or("")
                );
            }
        }
        return 0;
    };
    let (file_order, matches, hit_limit) =
        (Vec::<String>::new(), Vec::<(String, String)>::new(), false);
    let _ = (file_order, matches, hit_limit);
    let (file_order, matches, hit_limit) = grep_matches(&tokens, include_events);
    let mut hits: std::collections::HashMap<String, HashSet<String>> = Default::default();
    if hit_limit {
        // 命中行触顶时按逐 token -l 兜底，保证计数与全集完整。
        for (tok, uris) in tokens.iter().zip(grep_file_sets(&tokens, include_events)) {
            for uri in uris {
                hits.entry(uri).or_default().insert(tok.clone());
            }
        }
    } else {
        let low_tokens: Vec<String> = tokens.iter().map(|t| t.to_lowercase()).collect();
        for (uri, line) in matches {
            let entry = hits.entry(uri).or_default();
            for tok in tokens.iter().zip(low_tokens.iter()) {
                if line.contains(tok.1) {
                    entry.insert(tok.0.clone());
                }
            }
        }
    }
    let mut hits_vec: Vec<(String, HashSet<String>)> = hits.into_iter().collect();
    if !file_order.is_empty() {
        let pos: std::collections::HashMap<&str, usize> = file_order
            .iter()
            .enumerate()
            .map(|(i, u)| (u.as_str(), i))
            .collect();
        hits_vec.sort_by_key(|(u, _)| *pos.get(u.as_str()).unwrap_or(&usize::MAX));
    } else {
        hits_vec.sort_by(|a, b| a.0.cmp(&b.0));
    }
    let mut out: Vec<Value> = hits_vec
        .into_iter()
        .map(|(uri, matched)| {
            serde_json::json!({
                "uri": uri,
                "tokens_hit": matched.len(),
                "tokens_total": tokens.len(),
                "snippet": "",
            })
        })
        .collect();
    out.sort_by(|a, b| {
        let ha = a["tokens_hit"].as_u64().unwrap_or(0);
        let hb = b["tokens_hit"].as_u64().unwrap_or(0);
        hb.cmp(&ha)
            .then_with(|| a["uri"].as_str().cmp(&b["uri"].as_str()))
    });
    out.truncate(n);
    let snippet_tokens = tokens.clone();
    let snippets = parallel_map(out.clone(), move |item| {
        snippet_from(
            &read_content(item["uri"].as_str().unwrap_or("")),
            &snippet_tokens,
        )
    });
    for (item, snip) in out.iter_mut().zip(snippets) {
        item["snippet"] = Value::String(snip);
    }
    if as_json {
        crate::print_json_indent1(&serde_json::json!({
            "query": q,
            "mode": mode,
            "tokens": tokens,
            "events": include_events,
            "results": out,
        }));
    } else {
        println!(
            "fts[{}] tokens={:?} events={} hits={}",
            mode,
            tokens,
            if include_events { "in" } else { "excluded" },
            out.len()
        );
        for (k, x) in out.iter().enumerate() {
            let hit = x["tokens_hit"].as_u64().unwrap_or(0);
            let tot = x["tokens_total"].as_u64().unwrap_or(0);
            println!(
                "{}. [{}/{} tok] {}",
                k + 1,
                hit,
                tot,
                x["uri"].as_str().unwrap_or("")
            );
            let snip = x["snippet"].as_str().unwrap_or("");
            if !snip.is_empty() {
                println!("   {}", snip.chars().take(200).collect::<String>());
            }
        }
    }
    0
}
