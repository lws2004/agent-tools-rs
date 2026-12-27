//! 脚本/heredoc/curl/小文件判定（原版 route.py 对应函数群，已退役）。

use crate::py_verdict::py_script_verdict;
use crate::ts_guard;
use at_core::{pathutil, re, shlex};
use fancy_regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;

pub const BOUND_MAX: i64 = 20000;
pub const SMALL_FILE_MAX_BYTES: u64 = 64 * 1024;

pub static BULK_OUTPUT: LazyLock<Regex> = LazyLock::new(|| {
    re::compile(
        r"(os\.walk|glob\s*\(|readdir|listdir|open\s*\(|requests\.|urllib|fetch\s*\(|subprocess|exec\s*\(|system\s*\()",
    )
});
static WRITE_MODE: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r#"['\"][wa][b+]{0,2}['\"]|mode\s*=\s*['\"][wa]"#));
static READ_OR_EXEC: LazyLock<Regex> = LazyLock::new(|| {
    re::compile(
        r"\.read\s*\(|read_text|read_bytes|readlines|listdir|os\.walk|glob\s*\(|requests\.|urllib|fetch\s*\(|subprocess|popen|system\s*\(",
    )
});
static TRAVERSAL_OR_EXEC: LazyLock<Regex> = LazyLock::new(|| {
    re::compile(r"listdir|os\.walk|glob\s*\(|requests\.|urllib|fetch\s*\(|subprocess|popen")
});
static READ_CALL_ANY: LazyLock<Regex> = LazyLock::new(|| re::compile(r"open\s*\(([^)]*)\)"));
static READ_WITH_SLICE: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"\.read\s*\(([^)]*)\)(\s*\[\s*:\s*(\d+)\s*\])?"));
static READ_ASSIGN: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"(\w+)\s*=\s*[^\n]*\.read\s*\(\s*\)"));
static LITERAL_VAR: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r#"(?m)^[ \t]*(\w+)\s*=\s*(['"])([^'"]+)\2\s*$"#));
static OPEN_READ: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"open\s*\(([^)]*)\)\s*\.read\s*\("));
static QUOTED_ARG: LazyLock<Regex> = LazyLock::new(|| re::compile(r#"^(['"])([^'"]+)\1$"#));
static HAS_WRITE: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r#"open\s*\([^)]*,\s*['\"][wa][b+]{0,2}['\"]"#));
static PRINT_CALL: LazyLock<Regex> = LazyLock::new(|| re::compile(r"(?s)print\s*\(([^)]*)\)"));
static READ_VAR_ASSIGN: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"(\w+)\s*=\s*[^\n]*\.read\s*\("));
static SMALL_FILE_DUMP: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"^(cat|bat|nl|tac)\b(?:\s+--[^\s]+)*\s+(.+?)\s*$"));
static SMALL_PATHS: LazyLock<Regex> = LazyLock::new(|| re::compile(r#""(.*?)"|'(.*?)'|(\S+)"#));
static CD_TARGET: LazyLock<Regex> = LazyLock::new(|| re::compile(r"^cd(?:\s+(.+))?$"));
static LEADING_CD: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r#"^\s*cd\s+("[^"]+"|'[^']+'|[^\s;&|]+)\s*(?:&&|;|\n|$)"#));
static HEREDOC_MARK: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r#"<<-?\s*['\"]?([A-Za-z_][\w-]*)['\"]?"#));
static SHELL_OWNER: LazyLock<Regex> = LazyLock::new(|| {
    re::compile(
        r"(?:^|[|;&(]\s*|\s)(?:sudo\s+)?(?:bash|sh|zsh|ksh|dash|fish|source|eval)\b[^|;&]*$",
    )
});
static INTERPRETER_OWNER: LazyLock<Regex> = LazyLock::new(|| {
    re::compile(
        r"(?:^|[|;&(]\s*|\s)(?:python[\d.]*|node|deno|bun|ruby|perl|php|lua|Rscript)\b[^|;&]*$",
    )
});
pub static INLINE_SCRIPT: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"^(python|python3|node|ruby|perl|deno|bun)\s+-([ce])\b"));
static BOUNDED_CHANNEL: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"^\s*(?:(?:fhctx|⟦CTX⟧)\s+exec\b|ap\s+sieve\s+run\b)"));
static CURL_WGET: LazyLock<Regex> = LazyLock::new(|| re::compile(r"(?i)(^|\s)(curl|wget)\s"));
static CURL_SILENT_FILE: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"\s(?:-[a-zA-Z]*s[a-zA-Z]*|--silent)\s"));
static WGET_QUIET_FILE: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"\s(?:-[a-zA-Z]*q|--quiet)\s"));
static FILE_OUTPUT: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"\s(?:-o|--output|-O|--output-document)\s|\s>>?\s"));
static VERBOSE: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"\s(?:-v|--verbose|--trace|--trace-ascii)\b"));

/// route.py 版本的 mask_quoted：引号内与转义字符替换为空格。
pub fn mask_quoted(command: &str) -> String {
    let mut out = String::new();
    let mut quote: Option<char> = None;
    let mut escape = false;
    for ch in command.chars() {
        if escape {
            out.push(' ');
            escape = false;
            continue;
        }
        if ch == '\\' && quote != Some('\u{27}') {
            out.push(' ');
            escape = true;
            continue;
        }
        if quote.is_some() {
            out.push(' ');
            if Some(ch) == quote {
                quote = None;
            }
            continue;
        }
        if ch == '\u{27}' || ch == '"' {
            out.push(ch);
            quote = Some(ch);
            continue;
        }
        out.push(ch);
    }
    out
}

/// 返回 [(owner, 正文)]; owner 是 `<<` 之前的片段, 正文为 heredoc 内容。
pub fn heredocs(command: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut owner: Option<String> = None;
    let mut delimiter = String::new();
    let mut body: Vec<String> = Vec::new();
    for line in command.split('\n') {
        if owner.is_none() {
            if let Some(caps) = re::captures(&HEREDOC_MARK, line) {
                let Some(m) = caps.get(0) else { continue };
                owner = Some(line[..m.start()].to_string());
                delimiter = caps
                    .get(1)
                    .map(|c| c.as_str().to_string())
                    .unwrap_or_default();
                body.clear();
            }
            continue;
        }
        if line.trim() == delimiter {
            out.push((owner.clone().unwrap_or_default(), body.join("\n")));
            owner = None;
            continue;
        }
        body.push(line.to_string());
    }
    if let Some(o) = owner {
        out.push((o, body.join("\n")));
    }
    out
}

/// 掩掉交给解释器(非 shell)的 heredoc 正文; shell 正文保留参与判定。
pub fn mask_heredocs(command: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut owner: Option<String> = None;
    let mut delimiter = String::new();
    let mut masked = false;
    for line in command.split('\n') {
        if owner.is_some() {
            out.push(if masked {
                String::new()
            } else {
                line.to_string()
            });
            if line.trim() == delimiter {
                owner = None;
            }
            continue;
        }
        out.push(line.to_string());
        if let Some(caps) = re::captures(&HEREDOC_MARK, line) {
            let Some(m) = caps.get(0) else { continue };
            let o = &line[..m.start()];
            delimiter = caps
                .get(1)
                .map(|c| c.as_str().to_string())
                .unwrap_or_default();
            masked = !re::is_match(&SHELL_OWNER, o);
            owner = Some(o.to_string());
        }
    }
    out.join("\n")
}

pub fn segments(command: &str) -> Vec<String> {
    let text = mask_heredocs(command);
    let chars: Vec<char> = text.chars().collect();
    let mut parts: Vec<String> = Vec::new();
    let mut buf = String::new();
    let mut quote: Option<char> = None;
    let mut escape = false;
    let mut i = 0usize;
    let n = chars.len();
    while i < n {
        let ch = chars[i];
        if escape {
            buf.push(ch);
            escape = false;
            i += 1;
            continue;
        }
        if ch == '\\' && quote != Some('\u{27}') {
            buf.push(ch);
            escape = true;
            i += 1;
            continue;
        }
        if quote.is_some() {
            buf.push(ch);
            if Some(ch) == quote {
                quote = None;
            }
            i += 1;
            continue;
        }
        if ch == '\u{27}' || ch == '"' {
            quote = Some(ch);
            buf.push(ch);
            i += 1;
            continue;
        }
        if (ch == '&' && i + 1 < n && chars[i + 1] == '&')
            || (ch == '|' && i + 1 < n && chars[i + 1] == '|')
        {
            parts.push(std::mem::take(&mut buf));
            i += 2;
            continue;
        }
        if ch == ';' || ch == '\n' {
            parts.push(std::mem::take(&mut buf));
            i += 1;
            continue;
        }
        buf.push(ch);
        i += 1;
    }
    parts.push(buf);
    parts
        .into_iter()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

pub fn shell_tokens(segment: &str) -> Option<Vec<String>> {
    shlex::split(segment).ok()
}

fn set_output(target: &str, file_output: &mut bool, to_stdout: &mut bool) {
    if target.is_empty() || target == "-" || target == "/dev/stdout" || target == "/dev/stderr" {
        *to_stdout = true;
    } else {
        *file_output = true;
    }
}

/// 按 argv 语义解析 curl/wget 旗标：返回 (quiet, verbose, file_output, to_stdout)。
// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(clippy::excessive_nesting)]
fn curl_wget_flags(tokens: &[String], start: usize, is_curl: bool) -> (bool, bool, bool, bool) {
    let mut quiet = false;
    let mut verbose = false;
    let mut to_stdout = false;
    let mut file_output = false;
    let mut i = start + 1;
    let n = tokens.len();
    while i < n {
        let tok = &tokens[i];
        if tok == "--" {
            break;
        }
        if matches!(tok.as_str(), ">" | ">>" | "1>" | "1>>") {
            let target = if i + 1 < n {
                tokens[i + 1].as_str()
            } else {
                ""
            };
            set_output(target, &mut file_output, &mut to_stdout);
            i += 2;
            continue;
        }
        if tok.starts_with("--") {
            let (name, sep, val) = match tok.find('=') {
                Some(idx) => (&tok[..idx], true, &tok[idx + 1..]),
                None => (tok.as_str(), false, ""),
            };
            if name == "--silent" || name == "--quiet" {
                quiet = true;
            } else if name == "--verbose" || name == "--trace" || name == "--trace-ascii" {
                verbose = true;
            } else if name == "--output" || name == "--output-document" {
                if sep {
                    set_output(val, &mut file_output, &mut to_stdout);
                } else {
                    let target = if i + 1 < n {
                        tokens[i + 1].as_str()
                    } else {
                        ""
                    };
                    set_output(target, &mut file_output, &mut to_stdout);
                    i += 1;
                }
            } else if name == "--remote-name" {
                file_output = true;
            }
            i += 1;
            continue;
        }
        if tok.starts_with('-') && tok.chars().count() > 1 {
            let cluster: Vec<char> = tok[1..].chars().collect();
            let mut consumed = 0usize;
            for (j, ch) in cluster.iter().enumerate() {
                if *ch == 's' || *ch == 'q' {
                    quiet = true;
                } else if *ch == 'v' {
                    verbose = true;
                } else if *ch == 'o' {
                    let rest: String = cluster[j + 1..].iter().collect();
                    if !rest.is_empty() {
                        set_output(&rest, &mut file_output, &mut to_stdout);
                    } else {
                        let target = if i + 1 < n {
                            tokens[i + 1].as_str()
                        } else {
                            ""
                        };
                        set_output(target, &mut file_output, &mut to_stdout);
                        consumed = 1;
                    }
                    break;
                } else if *ch == 'O' {
                    if is_curl {
                        file_output = true;
                    } else {
                        let rest: String = cluster[j + 1..].iter().collect();
                        if !rest.is_empty() {
                            set_output(&rest, &mut file_output, &mut to_stdout);
                        } else {
                            let target = if i + 1 < n {
                                tokens[i + 1].as_str()
                            } else {
                                ""
                            };
                            set_output(target, &mut file_output, &mut to_stdout);
                            consumed = 1;
                        }
                    }
                    break;
                }
            }
            i += 1 + consumed;
            continue;
        }
        i += 1;
    }
    (quiet, verbose, file_output, to_stdout)
}

pub fn is_safe_curl_wget(segment: &str) -> bool {
    let tokens = shell_tokens(segment);
    let tokens = match tokens {
        Some(t) if !t.is_empty() => t,
        _ => {
            return re::is_match(&FILE_OUTPUT, segment)
                && (re::is_match(&CURL_SILENT_FILE, segment)
                    || re::is_match(&WGET_QUIET_FILE, segment))
                && !re::is_match(&VERBOSE, segment)
        }
    };
    let mut start: Option<usize> = None;
    for (idx, tok) in tokens.iter().enumerate() {
        let base = pathutil::basename(tok);
        if base == "curl" || base == "wget" {
            start = Some(idx);
            break;
        }
    }
    let start = match start {
        Some(s) => s,
        None => return true,
    };
    let is_curl = pathutil::basename(&tokens[start]) == "curl";
    let (quiet, verbose, file_output, to_stdout) = curl_wget_flags(&tokens, start, is_curl);
    quiet && file_output && !to_stdout && !verbose
}

/// 脚本只写文件(不读、不抓网、不起子进程)时输出有界, 与 `cat > file` 同类。
fn is_write_only(body: &str) -> bool {
    let opens = re::captures_iter(&READ_CALL_ANY, body);
    if opens.is_empty() {
        return false;
    }
    let all_write = opens.iter().all(|caps| {
        caps.get(1)
            .map(|m| re::is_match(&WRITE_MODE, m.as_str()))
            .unwrap_or(false)
    });
    if !all_write {
        return false;
    }
    !re::is_match(&READ_OR_EXEC, body)
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

/// 只读文件且输出被切片/限长(<=BOUND_MAX)时, 输出有界。
// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(clippy::excessive_nesting)]
fn is_bounded_read(body: &str) -> bool {
    if re::is_match(&TRAVERSAL_OR_EXEC, body) {
        return false;
    }
    let mut bounded = 0i64;
    let mut unbounded = 0i64;
    for caps in re::captures_iter(&READ_WITH_SLICE, body) {
        let arg = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
        let limit = caps.get(3).map(|m| m.as_str());
        let ok = match limit {
            Some(l) => l.parse::<i64>().map(|v| v <= BOUND_MAX).unwrap_or(false),
            None => is_digits(arg) && arg.parse::<i64>().map(|v| v <= BOUND_MAX).unwrap_or(false),
        };
        if ok {
            bounded += 1;
        } else {
            unbounded += 1;
        }
    }
    if unbounded == 1 {
        if let Some(assign) = re::captures(&READ_ASSIGN, body) {
            if let Some(name) = assign.get(1).map(|m| m.as_str()) {
                let esc = regex::escape(name);
                let sliced = re::compile(&format!(r"\b{}\s*\[\s*:\s*(\d+)\s*\]", esc));
                let bare = re::compile(&format!(r"print\s*\(\s*{}\s*\)", esc));
                if let Some(sc) = re::captures(&sliced, body) {
                    let limit_ok = sc
                        .get(1)
                        .and_then(|m| m.as_str().parse::<i64>().ok())
                        .map(|v| v <= BOUND_MAX)
                        .unwrap_or(false);
                    if limit_ok && !re::is_match(&bare, body) {
                        unbounded = 0;
                        bounded += 1;
                    }
                }
            }
        }
    }
    bounded > 0 && unbounded == 0
}

/// 读字面量小文件后写回的补丁脚本：有写操作、无遍历/子进程/网络、print 不裸打读出变量。
fn is_small_patch(body: &str, cwd: Option<&str>) -> bool {
    if re::is_match(&TRAVERSAL_OR_EXEC, body) {
        return false;
    }
    let has_write = re::is_match(&HAS_WRITE, body) || body.contains(".write(");
    if !has_write {
        return false;
    }
    let mut literal_vars: HashMap<String, String> = HashMap::new();
    for caps in re::captures_iter(&LITERAL_VAR, body) {
        if let (Some(name), Some(val)) = (caps.get(1), caps.get(3)) {
            literal_vars.insert(name.as_str().to_string(), val.as_str().to_string());
        }
    }
    let reads = re::captures_iter(&OPEN_READ, body);
    if reads.is_empty() {
        return false;
    }
    for caps in &reads {
        let args = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let arg = args.split(',').next().unwrap_or("").trim();
        let raw: Option<String> = match re::captures(&QUOTED_ARG, arg) {
            Some(qc) => qc.get(2).map(|m| m.as_str().to_string()),
            None => literal_vars.get(arg).cloned(),
        };
        let raw = match raw {
            Some(r) => r,
            None => return false,
        };
        let mut path = pathutil::expanduser(&raw);
        if !pathutil::isabs(&path) {
            let base = match cwd {
                Some(c) => c.to_string(),
                None => std::env::current_dir()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| ".".to_string()),
            };
            path = pathutil::join(&base, &path);
        }
        let p = std::path::Path::new(&path);
        if !p.is_file() {
            return false;
        }
        match std::fs::metadata(p) {
            Ok(m) if m.len() <= SMALL_FILE_MAX_BYTES => {}
            _ => return false,
        }
    }
    let mut read_vars: Vec<String> = Vec::new();
    for caps in re::captures_iter(&READ_VAR_ASSIGN, body) {
        if let Some(name) = caps.get(1) {
            read_vars.push(name.as_str().to_string());
        }
    }
    for caps in re::captures_iter(&PRINT_CALL, body) {
        let args = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        for v in &read_vars {
            let esc = regex::escape(v);
            let has_word = re::is_match(&re::compile(&format!(r"\b{}\b", esc)), args);
            let has_slice = re::is_match(
                &re::compile(&format!(r"\b{}\s*\[\s*(?:\d+\s*)?:\s*(?:\d+)?\s*\]", esc)),
                args,
            );
            if has_word && !has_slice {
                return false;
            }
        }
    }
    true
}

/// 解析简单 `cd <dir>` 段；返回规范化的绝对目录，无法解析时返回 None。
pub fn cd_target_for(segment: &str, cwd: Option<&str>) -> Option<String> {
    let caps = re::captures(&CD_TARGET, segment.trim())?;
    let arg = caps
        .get(1)
        .map(|m| m.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if arg.is_empty() || arg == "-" {
        return None;
    }
    let arg = arg.trim_matches(|c| c == '"' || c == '\u{27}');
    if arg.chars().any(|ch| "*?[]$&;|".contains(ch)) {
        return None;
    }
    let mut arg = arg.to_string();
    if arg.starts_with('~') || arg.starts_with('$') {
        arg = pathutil::expandvars(&pathutil::expanduser(&arg));
    }
    if !pathutil::isabs(&arg) {
        let base = match cwd {
            Some(c) => c.to_string(),
            None => std::env::current_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| ".".to_string()),
        };
        arg = pathutil::join(&base, &arg);
    }
    Some(pathutil::normpath(&arg))
}

pub fn leading_cwd(command: &str) -> Option<String> {
    let caps = re::captures(&LEADING_CD, command)?;
    let arg = caps.get(1)?.as_str();
    cd_target_for(&format!("cd {}", arg), None)
}

/// 单文件才算有界 dump；多文件是显式无界读取，不能靠单文件大小放行。
pub fn is_small_file_dump(segment: &str, cwd: Option<&str>) -> bool {
    let caps = match re::captures(&SMALL_FILE_DUMP, segment) {
        Some(c) => c,
        None => return false,
    };
    let group2 = caps.get(2).map(|m| m.as_str()).unwrap_or("").trim();
    let mut paths: Vec<String> = Vec::new();
    for c in re::captures_iter(&SMALL_PATHS, group2) {
        let g = c
            .get(1)
            .or_else(|| c.get(2))
            .or_else(|| c.get(3))
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        paths.push(g);
    }
    if paths.len() != 1 {
        return false;
    }
    let mut total: u64 = 0;
    for raw_path in &paths {
        if raw_path.is_empty()
            || raw_path.starts_with('-')
            || raw_path.chars().any(|ch| "*?[]&;|".contains(ch))
        {
            return false;
        }
        let mut rp = raw_path.clone();
        if rp.contains('~') || rp.contains('$') {
            rp = pathutil::expandvars(&pathutil::expanduser(&rp));
        }
        let mut path = std::path::PathBuf::from(&rp);
        if !path.is_absolute() {
            let base = match cwd {
                Some(c) => c.to_string(),
                None => std::env::current_dir()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| ".".to_string()),
            };
            path = std::path::Path::new(&base).join(&rp);
        }
        if !path.exists() {
            // 不存在的路径：cat 只会输出一行报错，视作有界输出
            continue;
        }
        if !path.is_file() {
            // 目录 / 设备 / FIFO：不能当小文件放行
            return false;
        }
        match std::fs::metadata(&path) {
            Ok(m) => total += m.len(),
            Err(_) => return false,
        }
    }
    total <= SMALL_FILE_MAX_BYTES
}

pub fn lang_of(interpreter: &str) -> Option<&'static str> {
    let name = interpreter.trim().to_lowercase();
    match name.as_str() {
        "python" | "python3" | "python2" => Some("python"),
        "node" | "bun" | "deno" => Some("javascript"),
        "bash" | "sh" | "zsh" | "fish" | "ksh" | "dash" => Some("bash"),
        _ => None,
    }
}

/// 剥掉 shell 包裹内联代码的首尾单/双引号；双引号内还原 `\"` `\\` `\$` `\``。
pub fn unquote_shell_wrapper(body: &str) -> String {
    let b = body.trim();
    let chars: Vec<char> = b.chars().collect();
    if chars.len() < 2
        || chars[0] != chars[chars.len() - 1]
        || (chars[0] != '\u{27}' && chars[0] != '"')
    {
        return b.to_string();
    }
    let inner: String = chars[1..chars.len() - 1].iter().collect();
    if chars[0] == '\u{27}' {
        return inner;
    }
    let mut out = String::with_capacity(inner.len());
    let mut esc = false;
    for ch in inner.chars() {
        if esc {
            if matches!(ch, '"' | '\\' | '$' | '`') {
                out.push(ch);
            } else {
                out.push('\\');
                out.push(ch);
            }
            esc = false;
        } else if ch == '\\' {
            esc = true;
        } else {
            out.push(ch);
        }
    }
    if esc {
        out.push('\\');
    }
    out
}

/// 等价 `_ast_clears_wrapped`：原 body 带首尾引号时剥引号后用 AST 判定。
/// 仅适用于 Python 内联脚本；JS/Bash 的引号 body 不能拿 Python AST 翻案。
pub fn ast_clears_wrapped(body: &str, cwd: Option<&str>, language: Option<&str>) -> bool {
    if !matches!(language, None | Some("python")) {
        return false;
    }
    let b = body.trim();
    let chars: Vec<char> = b.chars().collect();
    if !(chars.len() >= 2
        && chars[0] == chars[chars.len() - 1]
        && (chars[0] == '\u{27}' || chars[0] == '"'))
    {
        return false;
    }
    let inner: String = chars[1..chars.len() - 1].iter().collect();
    let (handled, risk) = py_script_verdict(&inner, cwd);
    handled && risk.is_none()
}

pub fn script_risk(body: &str, cwd: Option<&str>, language: Option<&str>) -> Option<String> {
    if body.trim().is_empty() {
        return None;
    }
    if language.is_none() || language == Some("python") {
        let (handled, py_risk) = py_script_verdict(body, cwd);
        if handled {
            return py_risk;
        }
    }
    let m = re::find(&BULK_OUTPUT, body);
    let token = match m {
        None => {
            if let Some(lang) = language {
                // Python 侧引号 body 由 py_verdict/正则判定覆盖；ts_guard 只补 JS 等，
                // 需先剥 shell 引号，否则整段被解析成字面量、检测形同虚设。
                if lang == "python" {
                    return ts_guard::analyze(body, lang);
                }
                let code = unquote_shell_wrapper(body);
                return ts_guard::analyze(&code, lang);
            }
            return None;
        }
        Some(m) => body[m.start()..m.end()].trim().to_string(),
    };
    if is_write_only(body) || is_bounded_read(body) || is_small_patch(body, cwd) {
        return None;
    }
    if matches!(token.as_str(), "os.walk" | "glob(" | "readdir" | "listdir") {
        return Some("目录遍历".to_string());
    }
    if token.starts_with("open") {
        return Some("文件读取".to_string());
    }
    let fetch_token = concat!("fetc", "h(");
    if matches!(token.as_str(), "requests." | "urllib") || token == fetch_token {
        return Some("网络响应体".to_string());
    }
    Some("子进程输出".to_string())
}

/// 交给解释器执行的 heredoc 正文; 仅写文件的 heredoc(tee/cat >)不算。
pub fn heredoc_body(command: &str) -> Option<String> {
    let bodies: Vec<String> = heredocs(command)
        .into_iter()
        .filter(|(owner, _)| {
            !re::is_match(&BOUNDED_CHANNEL, owner) && re::is_match(&INTERPRETER_OWNER, owner)
        })
        .map(|(_, body)| body)
        .collect();
    if bodies.is_empty() {
        None
    } else {
        Some(bodies.join("\n"))
    }
}

/// 段首 egrep/fgrep（含命令前缀）→ 组 2 为命令名，用于按 grep 同族判定安全性。
static EGREP_HEAD: LazyLock<Regex> = LazyLock::new(|| {
    re::compile(&format!(
        r"^(\s*{})(?:/[^\s|;&]*/)?(egrep|fgrep)(?=\s|$)",
        shell_compat::PREFIX
    ))
});

/// egrep/fgrep 已不在改写范围（交回系统原生命令）：按把首词换成 grep 后的同族安全性判定，
/// 使安全段与 grep 一样放行、不安全段（如 -P）仍拦截，避免同语义命令区别对待。
fn egrep_as_grep(segment: &str) -> Option<String> {
    let caps = re::captures(&EGREP_HEAD, segment)?;
    let cmd = caps.get(2)?;
    let mut out = String::with_capacity(segment.len());
    out.push_str(&segment[..cmd.start()]);
    out.push_str("grep");
    out.push_str(&segment[cmd.end()..]);
    Some(out)
}

/// grep 段是否安全（可由兼容层改写为 ugrep，或 egrep/fgrep 等价于安全 grep）；否则按遗留工具拦截。
pub fn safe_grep_segment(segment: &str) -> bool {
    let candidate = shell_compat::strip_stderr_redirects(segment);
    if grep_to_ugrep::rewrite_command(&candidate) != candidate && !candidate.trim().is_empty() {
        return true;
    }
    match egrep_as_grep(&candidate) {
        Some(norm) => grep_to_ugrep::rewrite_command(&norm) != norm && !norm.trim().is_empty(),
        None => false,
    }
}

/// find 段是否可由兼容层安全改写为 bfs；否则按遗留工具拦截。
pub fn safe_find_segment(segment: &str) -> bool {
    let rewritten = find_to_bfs::rewrite_command(segment);
    rewritten != segment && !rewritten.trim().is_empty()
}

static LEGACY_EGREP: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"^\s*(?:/[^\s|;&]*/)?(egrep|fgrep)\b"));

/// grep 段未能被兼容层改写时，按真实原因给出可操作提示。
pub fn grep_block_reason(segment: &str) -> String {
    if re::is_match(&LEGACY_EGREP, segment) {
        return "egrep/fgrep 已废弃且不在兼容层改写范围；改用 grep -E/-F（走 ugrep 改写）或 ugrep -E/-F 并收窄输出；不可用再用 ⟦CTX⟧ exec".to_string();
    }
    if meta_outside_quotes(segment) {
        return "grep 段含重定向/命令替换/子 shell，兼容层不自动改写；把输出交给 head 或去掉重定向后再试，或直接用 ugrep 并收窄输出；不可用再用 ⟦CTX⟧ exec".to_string();
    }
    "grep 含不兼容 flag/绝对路径，兼容层不自动改写；请改用 ugrep（原生兼容 PCRE/ERE/BRE）并收窄输出；不可用再用 ⟦CTX⟧ exec".to_string()
}

pub fn find_block_reason(segment: &str) -> String {
    if meta_outside_quotes(segment) {
        return "find 段含重定向/命令替换/子 shell，兼容层不自动改写；把命令拆开或去掉重定向后再试，或直接用 bfs 并收窄输出；不可用再用 ⟦CTX⟧ exec".to_string();
    }
    "find 含不受支持的破坏性动作组合（如 -delete 与 -exec）/绝对路径/未知选项，兼容层不自动改写；请改用 bfs 并收窄输出；不可用再用 ⟦CTX⟧ exec".to_string()
}

/// 引号外是否真的存在 shell 元字符（先忽略只影响 stderr 的重定向）。
pub fn meta_outside_quotes(segment: &str) -> bool {
    shell_compat::has_unquoted_meta(segment)
}

pub fn curl_wget_match(segment: &str) -> bool {
    re::is_match(&CURL_WGET, &mask_quoted(segment))
}
