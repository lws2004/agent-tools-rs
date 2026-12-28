//! pre_bash hook：顺手内联 Python 脚本默认改道 bun。
//!
//! 事件: stdin JSON {"command": "..."}。退出码 0 放行，2 拦截并在 stderr 给出改道方向。
//! 替代已退役的 runtime-choice.py（ADR 0007/0008）；不提供 `FH_ALLOW_PYTHON_INLINE=1` 逃逸开关
//! （前缀与宿主 env 均不豁免），需要 Python 时走 `uv run python` 或改用 bun。

use regex::Regex;
use serde_json::Value;
use std::io::Read;

const REASON: &str = "顺手内联 Python 脚本默认走 bun 跑 .ts（bun -e '<代码>'），\
本条未命中数据处理/科学计算/二进制解析或 uv 例外，按纪律改道；\
确需 Python 时用 uv run python。";

/// 需要 Python 生态或二进制能力的特征：出现即放行。
fn py_only_re() -> Regex {
    Regex::new(
        r##"(?i)\b(?:numpy|pandas|scipy|torch|sklearn|matplotlib|PIL|cv2|struct|zlib|gzip|sqlite3|pickle|marshal|hashlib|cryptography|sympy|pydantic|httpx|requests|asyncio|unittest|pytest|doctest|venv|site|sysconfig|importlib|ctypes)\b|['"]rb['"]|['"]wb['"]|\bbytes\b|\bmemoryview\b|\barray\.array\b"##,
    )
    .unwrap_or_else(|e| panic!("invalid regex: {e}"))
}

fn py_prefix_re() -> Regex {
    Regex::new(r"^(?:[A-Za-z_][A-Za-z0-9_]*=\S+\s+)*(?:[^\s=]*/)?python3?(?:\.\d+)?\s+")
        .unwrap_or_else(|e| panic!("invalid regex: {e}"))
}

fn heredoc_re() -> Regex {
    Regex::new(r#"<<-?\s*['"]?([A-Za-z_][A-Za-z0-9_]*)['"]?"#)
        .unwrap_or_else(|e| panic!("invalid regex: {e}"))
}

fn uv_re() -> Regex {
    Regex::new(r"\buv\s+(?:run|python)\b|\buvx\b").unwrap_or_else(|e| panic!("invalid regex: {e}"))
}

/// 按 shell 管道/分号切段，忽略引号内的分隔符（等价 Python segments）。
fn segments(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut quote = '\0';
    let mut esc = false;
    for ch in command.chars() {
        if esc {
            buf.push(ch);
            esc = false;
            continue;
        }
        if ch == '\\' && quote != '\'' {
            buf.push(ch);
            esc = true;
            continue;
        }
        if quote != '\0' {
            buf.push(ch);
            if ch == quote {
                quote = '\0';
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = ch;
            buf.push(ch);
            continue;
        }
        if ch == ';' || ch == '|' || (ch == '&' && buf.ends_with('&')) {
            let s = buf.trim().to_string();
            if !s.is_empty() {
                out.push(s);
            }
            buf.clear();
            if ch == '&' {
                buf.push('&');
            }
            continue;
        }
        buf.push(ch);
    }
    let s = buf.trim().to_string();
    if !s.is_empty() {
        out.push(s);
    }
    out
}

fn heredoc_body(text: &str, marker: &str) -> String {
    let mut body = Vec::new();
    for line in text.lines().skip(1) {
        if line.trim() == marker {
            break;
        }
        body.push(line);
    }
    body.join("\n")
}

/// 返回内联脚本正文；非内联形态返回 None。
fn inline_body(seg: &str) -> Option<String> {
    let s = seg.trim();
    if uv_re().is_match(s) {
        return None;
    }
    let m = py_prefix_re().find(s)?;
    let interp = &s[..m.end()];
    // 显式指向特定解释器（如 uv tool 的 python3.15）说明依赖该环境，不拦。
    if interp.contains('/') {
        return None;
    }
    let rest = &s[m.end()..];
    let parts = at_core::shlex::split(rest).ok()?;
    let first = parts.first()?;
    if first == "-c" {
        return Some(parts[1..].join(" "));
    }
    if first == "-" && parts.len() > 1 {
        if let Some(h) = heredoc_re().captures(&rest[1..]) {
            return Some(heredoc_body(&rest[1..], h.get(1)?.as_str()));
        }
    }
    if let Some(h) = heredoc_re().captures(rest) {
        return Some(heredoc_body(rest, h.get(1)?.as_str()));
    }
    None
}

/// 判定命令是否应被拦截；返回改道理由或 None。
pub fn reason_for(command: &str) -> Option<&'static str> {
    let py_only = py_only_re();
    for seg in segments(command) {
        let body = match inline_body(&seg) {
            Some(b) => b,
            None => continue,
        };
        if py_only.is_match(&body) {
            continue;
        }
        return Some(REASON);
    }
    None
}

pub const HELP: &str = "用法: atools hook runtime-choice

Freehand pre_bash hook：从 stdin 读 JSON 事件，按命令形态判断是否拦顺手内联 Python 脚本。
  -h, --help  打印本帮助并返回 0
退出码:
  0  放行或帮助
  2  拦截（stderr 为模型可见改道建议）
";

pub fn run(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        print!("{HELP}");
        return 0;
    }
    let mut raw = String::new();
    if std::io::stdin().read_to_string(&mut raw).is_err() {
        return 0;
    }
    let event: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return 0,
    };
    let command = match event.get("command").and_then(Value::as_str) {
        Some(c) if !c.trim().is_empty() => c,
        _ => return 0,
    };
    match verdict(command) {
        Some(reason) => {
            eprintln!("{reason}");
            2
        }
        None => 0,
    }
}

/// hook 判定：给定命令返回模型可见的改道理由；合并入口（atools hook pre-bash）与 `run()` 共用。
pub fn verdict(command: &str) -> Option<&'static str> {
    if command.trim().is_empty() {
        return None;
    }
    reason_for(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_env_opt_out_escape() {
        // 逃逸开关已移除：前缀与宿主 env 都不再豁免。
        assert!(reason_for("FH_ALLOW_PYTHON_INLINE=1 python3 -c 'print(1)'").is_some());
        assert!(reason_for("python3 -c \"import numpy; print(1)\"").is_none());
    }

    #[test]
    fn pure_inline_is_blocked() {
        assert!(reason_for("python3 -c 'print(1+1)'").is_some());
        assert!(reason_for(
            "~/.local/share/uv/tools/freehand-ai/bin/python -c 'import freehand.cli'"
        )
        .is_none());
        assert!(reason_for("python3 - <<'PY'\nprint(1+1)\nPY").is_some());
        assert!(reason_for("jq -n '1+1'").is_none());
    }

    #[test]
    fn segments_ignore_quoted_separators() {
        assert_eq!(
            segments("echo 'a;b'; python3 -c 'print(1)'"),
            vec!["echo 'a;b'", "python3 -c 'print(1)'"]
        );
    }
}
