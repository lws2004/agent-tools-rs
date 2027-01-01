//! recall：走 `ov find -o json`，裁剪为 score + uri (+ 摘要) 清单。

use serde_json::Value;
use std::process::Command;
use std::time::Instant;

const USAGE: &str = "用法: ovm recall \"<query>\" [-n 8] [-u viking://…] [-L 0,1,2] [--min-score 0.35] [-a] [--json]";

struct RecallArgs {
    n: String,
    uri: String,
    level: String,
    min_score: String,
    abstract_: bool,
    as_json: bool,
    query: String,
}

fn parse_args(args: &[String]) -> Result<Option<RecallArgs>, i32> {
    let mut n = "8".to_string();
    let mut uri = String::new();
    let mut level = String::new();
    let mut min_score = String::new();
    let mut abstract_ = false;
    let mut as_json = false;
    let mut rest: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "-n" | "--limit" => {
                i += 1;
                n = args.get(i).cloned().unwrap_or_default();
            }
            "-u" | "--uri" => {
                i += 1;
                uri = args.get(i).cloned().unwrap_or_default();
            }
            "-L" | "--level" => {
                i += 1;
                level = args.get(i).cloned().unwrap_or_default();
            }
            "--min-score" | "-t" => {
                i += 1;
                min_score = args.get(i).cloned().unwrap_or_default();
            }
            "-a" | "--abstract" => abstract_ = true,
            "--json" => as_json = true,
            "-h" | "--help" => {
                eprintln!("{}", USAGE);
                return Ok(None);
            }
            _ => rest.push(args[i].clone()),
        }
        i += 1;
    }
    let query = rest.join(" ").trim().to_string();
    if query.is_empty() {
        eprintln!("缺少查询词。{}", USAGE);
        return Err(2);
    }
    Ok(Some(RecallArgs {
        n,
        uri,
        level,
        min_score,
        abstract_,
        as_json,
        query,
    }))
}

fn build_ov_args(o: &RecallArgs) -> Vec<String> {
    let mut v = vec![
        "find".to_string(),
        o.query.clone(),
        "-n".to_string(),
        o.n.clone(),
        "-o".to_string(),
        "json".to_string(),
    ];
    if !o.uri.is_empty() {
        v.push("-u".to_string());
        v.push(o.uri.clone());
    }
    if !o.level.is_empty() {
        v.push("-L".to_string());
        v.push(o.level.clone());
    }
    if !o.min_score.is_empty() {
        v.push("-t".to_string());
        v.push(o.min_score.clone());
    }
    v
}

pub fn run(args: &[String]) -> i32 {
    let o = match parse_args(args) {
        Ok(Some(o)) => o,
        Ok(None) => return 0,
        Err(code) => return code,
    };
    let ov_args = build_ov_args(&o);
    let t0 = Instant::now();
    let out = match Command::new(crate::ovbin::resolve())
        .args(&ov_args)
        .output()
    {
        Ok(o) => o,
        Err(e) => {
            eprintln!("[ov-recall] ov CLI 调用失败: {}", e);
            eprintln!(
                "[ov-recall] 运行 atools doctor 查看依赖修复提示，或运行 ovm check 确认服务在跑。"
            );
            return 1;
        }
    };
    let ms = t0.elapsed().as_millis();
    let raw = String::from_utf8_lossy(&out.stdout);
    let Some(brace) = raw.find('{') else {
        eprintln!(
            "[ov-recall] 未在输出中找到 JSON。原始输出前 300 字:\n{}",
            &raw[..raw.len().min(300)]
        );
        return 1;
    };
    let data: Value = match serde_json::from_str(&raw[brace..]) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[ov-recall] JSON 解析失败: {}", e);
            return 1;
        }
    };
    let items = collect_items(&data);
    if o.as_json {
        print_json(&o.query, ms, &items);
    } else {
        print_text(&o.query, ms, &items, o.abstract_);
    }
    0
}

/// 汇总各结果桶并按 score 降序。
fn collect_items(data: &Value) -> Vec<Value> {
    let mut items: Vec<Value> = Vec::new();
    if let Some(result) = data.get("result").and_then(|v| v.as_object()) {
        for v in result.values() {
            if let Some(arr) = v.as_array() {
                items.extend(arr.iter().cloned());
            }
        }
    }
    items.sort_by(|a, b| {
        let sa = a.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let sb = b.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
        sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
    });
    items
}

fn print_json(query: &str, ms: u128, items: &[Value]) {
    let hits: Vec<Value> = items
        .iter()
        .map(|it| {
            let score = it.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
            serde_json::json!({
                "score": (score * 10000.0).round() / 10000.0,
                "uri": it.get("uri"),
                "level": it.get("level"),
                "context_type": it.get("context_type"),
            })
        })
        .collect();
    crate::print_json_indent1(&serde_json::json!({
        "query": query,
        "ms": ms,
        "count": items.len(),
        "hits": hits,
    }));
}

fn print_text(query: &str, ms: u128, items: &[Value], abstract_: bool) {
    let short_uri = |u: &str| u.replace("viking://user/default/", "");
    let one_line = |s: Option<&str>, n: usize| -> String {
        let t = s
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        t.chars().take(n).collect()
    };
    let mut lines: Vec<String> = Vec::new();
    if items.is_empty() {
        lines.push(format!(
            "(无命中: {} / {}ms) 可降低 --min-score 或换措辞",
            query, ms
        ));
    }
    for it in items {
        let score = it.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let uri = short_uri(it.get("uri").and_then(|v| v.as_str()).unwrap_or(""));
        let lv = match it.get("level") {
            Some(v) => match v.as_i64() {
                Some(x) => format!(" (L{})", x),
                None => format!(" ({})", v),
            },
            None => String::new(),
        };
        lines.push(format!("[{:.3}] {}{}", score, uri, lv));
        if abstract_ {
            let ab = it
                .get("abstract")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| it.get("abstract").map(|v| v.to_string()));
            lines.push(format!("        {}", one_line(ab.as_deref(), 160)));
        }
    }
    let body = lines.join("\n");
    println!("{}", body);
    println!("-- {} 条 / {}ms / {} 字节", items.len(), ms, body.len());
}
