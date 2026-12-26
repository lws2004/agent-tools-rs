//! fts：多 token 服务端 grep 并发执行，top-n 片段读取并发执行。

use at_core::re::{captures_iter, compile};
use serde_json::Value;
use std::collections::HashSet;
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

fn grep_files(tok: &str, include_events: bool) -> HashSet<String> {
    let roots: &[&str] = if include_events { ROOTS } else { &ROOTS[..1] };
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
    let out = match Command::new("ov").args(&args).output() {
        Ok(o) => format!(
            "{}\n{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
        Err(_) => return HashSet::new(),
    };
    for line in out.lines().rev() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        if let Ok(j) = serde_json::from_str::<Value>(line) {
            if j.get("ok").and_then(|v| v.as_bool()) == Some(true) {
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
    }
    HashSet::new()
}

fn snippet_for(uri: &str, toks: &[String]) -> String {
    let out = match Command::new("ov").args(["read", uri]).output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        _ => return String::new(),
    };
    let chars: Vec<char> = out.chars().collect();
    let low: Vec<char> = out.to_lowercase().chars().collect();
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

fn parallel_map<T: Send + 'static, R: Send + 'static>(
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
    let sets = parallel_map(tokens.clone(), move |t| grep_files(t, include_events));
    let mut hits: std::collections::BTreeMap<String, HashSet<String>> = Default::default();
    for (tok, uris) in tokens.iter().zip(sets) {
        for uri in uris {
            hits.entry(uri).or_default().insert(tok.clone());
        }
    }
    let mut out: Vec<Value> = hits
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
        snippet_for(item["uri"].as_str().unwrap_or(""), &snippet_tokens)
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
