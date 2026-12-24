//! hook-lang — Freehand on_session_start hook: 语言两层注入(system 锚点 + 近因)。
//!
//! 与 ~/.freehand/hooks/lang.py 行为等价：
//!   1) system 锚点: 写 prompt.md 的 language-anchor 区块，正文取 SSOT 语言纪律。
//!   2) 近因: 同一段短指令写 prompt.md 末尾与 AGENTS.md 末尾。
//!
//! 全部幂等：已含相同内容则不动。任何异常都不阻断会话(observational hook)。

use at_core::pathutil;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const HELP: &str = "用法: atools hook lang [--all | --check]

作为 Freehand on_session_start hook 时从 stdin 读 JSON 事件；
--all   给所有存量 session 补写两层(维护用)
--check 列出缺注入的 session(不改)
";

// ---- system 锚点层 ----
const ANCHOR_START: &str = "<!-- language-anchor:start -->";
const ANCHOR_END: &str = "<!-- language-anchor:end -->";
// 保持原文：已有 session 的 prompt.md 已含该区块，改文案会让所有会话重写一次、破坏 prompt cache。
const ANCHOR_HEADER: &str = "<!-- 本区块由 ~/.freehand/hooks/lang.py (on_session_start hook) 从 SSOT 的语言条目生成,请勿手改。 -->";

// ---- 近因 prompt 层 ----
const NEAR_MARK: &str = "[lang-near]";
const NEAR_HINT_FALLBACK: &str = "思考、回复与工具说明全程中文(含内部推理);代码、命令、路径、日志、专名、数字除外。读到英文工具输出后,下一步仍用中文。";
const NEAR_HINT_MARKER: &str = "<!-- near-hint:start -->";
const NEAR_HINT_END: &str = "<!-- near-hint:end -->";
const NEAR_BLOCK_START: &str = "<!-- lang-near:start -->";
const NEAR_BLOCK_END: &str = "<!-- lang-near:end -->";

const LANGUAGE_CLAUSE_START: &str = "<!-- language-clause:start -->";
const LANGUAGE_CLAUSE_END_PREFIX: &str = "<!-- language-clause:end";

fn home() -> String {
    pathutil::home()
}

fn ssot_path() -> PathBuf {
    PathBuf::from(home()).join(".agents/discipline/global-discipline.md")
}

fn sessions_dir() -> PathBuf {
    match std::env::var("FREEHAND_SESSIONS") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => PathBuf::from(home()).join(".freehand/sessions"),
    }
}

fn agents_path() -> PathBuf {
    match std::env::var("FREEHAND_AGENTS") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => PathBuf::from(home()).join(".freehand/AGENTS.md"),
    }
}

/// 从 SSOT 语言标记提取语言纪律正文（去标题行、标记行与空行，多行以空格连接）。
fn ssot_text() -> Result<String, String> {
    let path = ssot_path();
    std::fs::read_to_string(&path).map_err(|e| format!("读取 SSOT 失败 {}: {}", path.display(), e))
}

pub fn language_body() -> Result<String, String> {
    language_body_from(&ssot_text()?)
}

/// 从 SSOT 的 near-hint 标记读跨 agent 共享的近因指令;读不到用兜底。
pub fn read_near_hint() -> String {
    near_hint_from(&ssot_text().unwrap_or_default())
}

fn language_body_from(text: &str) -> Result<String, String> {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.trim() == LANGUAGE_CLAUSE_START)
        .ok_or_else(|| format!("SSOT 缺少语言标记: {}", LANGUAGE_CLAUSE_START))?;
    let mut body: Vec<&str> = Vec::new();
    let mut seen_heading = false;
    for line in &lines[start + 1..] {
        let s = line.trim();
        if s.starts_with(LANGUAGE_CLAUSE_END_PREFIX) {
            break;
        }
        if !seen_heading {
            if s.starts_with("## ") {
                seen_heading = true;
            }
            continue;
        }
        if s.starts_with("## ") || s.starts_with("<!-- group:") {
            break;
        }
        if !s.is_empty() {
            body.push(s);
        }
    }
    if body.is_empty() {
        return Err("SSOT 语言标记后没有正文".to_string());
    }
    Ok(body.join(" "))
}

/// 从已读入的 SSOT 文本提取 near-hint 标记内容;读不到用兜底。
fn near_hint_from(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = match lines.iter().position(|l| l.trim() == NEAR_HINT_MARKER) {
        Some(i) => i,
        None => return NEAR_HINT_FALLBACK.to_string(),
    };
    for line in &lines[start + 1..] {
        let s = line.trim();
        if s == NEAR_HINT_END {
            break;
        }
        if s.starts_with("<!--") || s.is_empty() {
            continue;
        }
        return s.to_string();
    }
    NEAR_HINT_FALLBACK.to_string()
}

fn atomic_write(p: &Path, text: &str, suffix: &str) {
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = p.with_file_name(format!("{}{}", name, suffix));
    if std::fs::write(&tmp, text).is_ok() {
        if std::fs::rename(&tmp, p).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn block(start_mark: &str, end_mark: &str, body_lines: &str) -> String {
    format!("{}\n{}\n{}", start_mark, body_lines, end_mark)
}

/// 近因指令的唯一文本来源: prompt.md 末尾与 AGENTS.md 末尾共用。
fn near_block_from(hint: &str) -> String {
    block(
        NEAR_BLOCK_START,
        NEAR_BLOCK_END,
        &format!("{} {}", NEAR_MARK, hint),
    )
}

/// 删掉所有 start...end 块与孤立标记行, 返回去尾空行的文本。
fn strip_block(text: &str, start_mark: &str, end_mark: &str) -> String {
    let mut out = String::new();
    let mut i = 0usize;
    loop {
        match text[i..].find(start_mark) {
            None => {
                out.push_str(&text[i..]);
                break;
            }
            Some(rel) => {
                let s = i + rel;
                out.push_str(&text[i..s]);
                match text[s + start_mark.len()..].find(end_mark) {
                    None => {
                        // 只有 start: 跳到该行行尾
                        i = match text[s..].find('\n') {
                            Some(nl) => s + nl + 1,
                            None => text.len(),
                        };
                    }
                    Some(rel_e) => {
                        let e = s + start_mark.len() + rel_e;
                        i = e + end_mark.len();
                    }
                }
            }
        }
    }
    let kept: Vec<&str> = out.lines().filter(|ln| ln.trim() != end_mark).collect();
    kept.join("\n").trim_end_matches('\n').to_string()
}

fn block_ok(text: &str, blk: &str, start_mark: &str, end_mark: &str) -> bool {
    text.contains(blk)
        && text.matches(start_mark).count() == 1
        && text.matches(end_mark).count() == 1
}

fn rstrip_newlines(s: &str) -> &str {
    s.trim_end_matches('\n')
}

fn lstrip_newlines(s: &str) -> &str {
    s.trim_start_matches('\n')
}

// ---- system 锚点层实现 ----
fn patch_anchor(sid: &str, body: &str, check_only: bool) -> String {
    let p = sessions_dir().join(sid).join("prompt.md");
    if !p.is_file() {
        return "skip(无 prompt.md)".to_string();
    }
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(_) => return "skip(无 prompt.md)".to_string(),
    };
    let blk = block(
        ANCHOR_START,
        ANCHOR_END,
        &format!("{}\n{}", ANCHOR_HEADER, body),
    );
    if block_ok(&text, &blk, ANCHOR_START, ANCHOR_END) {
        return "ok(锚点已一致)".to_string();
    }
    if check_only {
        return "MISS(system 锚点)".to_string();
    }
    let base = strip_block(&text, ANCHOR_START, ANCHOR_END);
    let new = match base.find(NEAR_BLOCK_START) {
        Some(k) => {
            let head = rstrip_newlines(&base[..k]);
            let tail = lstrip_newlines(&base[k..]);
            let mut s = String::new();
            if !head.is_empty() {
                s.push_str(head);
                s.push_str("\n\n");
            }
            s.push_str(&blk);
            s.push_str("\n\n");
            s.push_str(tail);
            s.push('\n');
            s
        }
        None => {
            let mut s = String::new();
            if !base.trim().is_empty() {
                s.push_str(rstrip_newlines(&base));
                s.push_str("\n\n");
            }
            s.push_str(&blk);
            s.push('\n');
            s
        }
    };
    atomic_write(&p, &new, ".lang-tmp");
    "anchor-updated".to_string()
}

// ---- 近因 prompt 层实现 ----
fn patch_near_prompt(sid: &str, blk: &str, check_only: bool) -> String {
    let p = sessions_dir().join(sid).join("prompt.md");
    if !p.is_file() {
        return "skip(无 prompt.md)".to_string();
    }
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(_) => return "skip(无 prompt.md)".to_string(),
    };
    if block_ok(&text, blk, NEAR_BLOCK_START, NEAR_BLOCK_END) {
        return "ok(近因已注入)".to_string();
    }
    if check_only {
        return "MISS(近因 prompt)".to_string();
    }
    let base = strip_block(&text, NEAR_BLOCK_START, NEAR_BLOCK_END);
    let mut new = String::new();
    if !base.trim().is_empty() {
        new.push_str(rstrip_newlines(&base));
        new.push_str("\n\n");
    }
    new.push_str(blk);
    new.push('\n');
    atomic_write(&p, &new, ".near-tmp");
    "near-prompt-updated".to_string()
}

// ---- AGENTS 层:全局 AGENTS.md 末尾(进首条 user 消息的 <user_instructions>) ----
fn patch_agents(blk: &str, check_only: bool) -> String {
    let p = agents_path();
    if !p.is_file() {
        if check_only {
            return "MISS(AGENTS 近因)".to_string();
        }
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        atomic_write(&p, &format!("{}\n", blk), ".agents-tmp");
        return "agents-created".to_string();
    }
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(_) => return "skip(无 AGENTS)".to_string(),
    };
    if block_ok(&text, blk, NEAR_BLOCK_START, NEAR_BLOCK_END) {
        return "ok(AGENTS 近因已一致)".to_string();
    }
    if check_only {
        return "MISS(AGENTS 近因)".to_string();
    }
    let base = strip_block(&text, NEAR_BLOCK_START, NEAR_BLOCK_END);
    let mut new = String::new();
    if !base.trim().is_empty() {
        new.push_str(rstrip_newlines(&base));
        new.push_str("\n\n");
    }
    new.push_str(blk);
    new.push('\n');
    atomic_write(&p, &new, ".agents-tmp");
    "agents-near-updated".to_string()
}

fn patch_session(sid: &str, body: &str, near: &str, check_only: bool) -> [String; 2] {
    [
        patch_anchor(sid, body, check_only),
        patch_near_prompt(sid, near, check_only),
    ]
}

pub fn run(args: &[String]) -> i32 {
    let mut out = std::io::stdout();
    let mut err = std::io::stderr();
    run_with(args, &mut out, &mut err)
}

pub fn run_with(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    if args
        .first()
        .map(|a| a == "-h" || a == "--help")
        .unwrap_or(false)
    {
        let _ = write!(out, "{}", HELP);
        return 0;
    }
    let ssot = match ssot_text() {
        Ok(t) => t,
        Err(e) => {
            // hook 模式不阻断会话；维护模式给出错误。
            if args
                .first()
                .map(|a| a == "--all" || a == "--check")
                .unwrap_or(false)
            {
                let _ = writeln!(err, "{}", e);
                return 1;
            }
            return 0;
        }
    };
    let body = match language_body_from(&ssot) {
        Ok(b) => b,
        Err(e) => {
            if args
                .first()
                .map(|a| a == "--all" || a == "--check")
                .unwrap_or(false)
            {
                let _ = writeln!(err, "{}", e);
                return 1;
            }
            return 0;
        }
    };
    if let Some(flag) = args.first() {
        if flag == "--all" || flag == "--check" {
            let check_only = flag == "--check";
            let sessions = sessions_dir();
            if !sessions.is_dir() {
                let _ = writeln!(out, "sessions 目录不存在: {}", sessions.display());
                return 1;
            }
            let mut dirs: Vec<PathBuf> = Vec::new();
            if let Ok(rd) = std::fs::read_dir(&sessions) {
                for entry in rd.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        dirs.push(path);
                    }
                }
            }
            dirs.sort();
            let near_blk = near_block_from(&near_hint_from(&ssot));
            let agents_res = patch_agents(&near_blk, check_only);
            let miss_g = usize::from(agents_res.starts_with("MISS")) * dirs.len();
            let (mut miss_a, mut miss_n) = (0usize, 0usize);
            for d in &dirs {
                let sid = match d.file_name() {
                    Some(n) => n.to_string_lossy().into_owned(),
                    None => continue,
                };
                let [ra, rn] = patch_session(&sid, &body, &near_blk, check_only);
                if ra.starts_with("MISS") {
                    miss_a += 1;
                }
                if rn.starts_with("MISS") {
                    miss_n += 1;
                }
            }
            if check_only {
                let _ = writeln!(
                    out,
                    "缺 system 锚点: {} | 缺近因 prompt: {} | 缺近因 AGENTS: {}",
                    miss_a, miss_n, miss_g
                );
                return if miss_a + miss_n + miss_g > 0 { 1 } else { 0 };
            }
            let _ = writeln!(out, "已扫描全部 session(维护入口:锚点+两处近因幂等写入)");
            return 0;
        }
    }
    // hook 模式：stdin 读 JSON
    let mut raw = String::new();
    if std::io::Read::read_to_string(&mut std::io::stdin(), &mut raw).is_err() {
        return 0;
    }
    let ev: serde_json::Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return 0,
    };
    let sid = match ev.get("session").and_then(|v| v.as_str()) {
        Some(s) if pathutil::valid_session_id(s) => s,
        _ => return 0,
    };
    let near_blk = near_block_from(&near_hint_from(&ssot));
    patch_session(sid, &body, &near_blk, false);
    0
}
