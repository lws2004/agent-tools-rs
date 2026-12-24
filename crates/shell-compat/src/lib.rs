//! shell_compat — grep-to-ugrep 与 find-to-bfs 共用的 shell 命令段解析工具。
//!
//! 与 ~/.agents/scripts/shell_compat.py 逐函数等价：引号感知元字符判定、段尾
//! 重定向剥离、命令段切分。两处兼容层与 ctx-route hook 共用这一份实现。

use at_core::re;
use fancy_regex::Regex;
use std::sync::LazyLock;

/// shell 会真正解释的元字符：命令替换、反引号、重定向、逻辑连接。
pub static SHELL_META: LazyLock<Regex> = LazyLock::new(|| re::compile(r"\$\(|`|>|<|&&|\|\|"));

/// 尾部重定向：判定时剥离，改写后原样拼回。
pub static TRAILING_REDIRECT: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"\s*(?:\d*>>?|&>>?)\s*(?:&\d|[^\s|;&]+)\s*$"));

/// 只影响 stderr 的重定向：不产生 stdout 输出，对「输出是否无界」无影响。
pub static STDERR_REDIRECT: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"(?:^|\s)(?:2>\s*/dev/null|2>&1|1>&2)(?=\s|$)"));

pub const META_LONG_FLAGS: &[&str] = &["--help", "--version"];

/// 原生 BSD find 不认 GNU 风格单横线 help/version → 透传。
pub const FIND_UNSUPPORTED_HELP_FLAGS: &[&str] = &["-help", "-version"];
/// BSD find 的 -f 语义与 GNU 不同 → 透传。
pub const FIND_SEMANTIC_DIFF_FLAGS: &[&str] = &["-f"];
/// 纯 GNU find 语法：原生 BSD find 报 unknown primary，bfs 支持 → 有意保留的增强。
pub const FIND_GNU_ONLY_FLAGS: &[&str] = &[
    "-printf",
    "-fprint",
    "-fprint0",
    "-fprintf",
    "-fls",
    "-regextype",
];
/// grep 侧 -V 是原生版本旗标 → 透传。
pub const GREP_UNSUPPORTED_HELP_FLAGS: &[&str] = &["-V"];

/// 各工具的取参数选项表：hook 与两个兼容层共用同一份。
pub const GREP_SHORT_WITH_ARG: &str = "ABCdDefm";
pub const GREP_UNSAFE_SHORT: &str = "PZJMSXOuzy";
pub const GREP_LONG_WITH_ARG: &[&str] = &[
    "--regexp",
    "--file",
    "--max-count",
    "--after-context",
    "--before-context",
    "--devices",
    "--directories",
    "--include",
    "--exclude",
    "--exclude-dir",
    "--exclude-from",
    "--label",
];
pub const FIND_SHORT_WITH_ARG: &str = "fHdDxs";
pub const FIND_LONG_WITH_ARG: &[&str] = &[
    "-name",
    "-iname",
    "-path",
    "-ipath",
    "-regex",
    "-iregex",
    "-type",
    "-maxdepth",
    "-mindepth",
    "-size",
    "-mtime",
    "-mmin",
    "-atime",
    "-amin",
    "-ctime",
    "-cmin",
    "-newer",
    "-printf",
    "-fprintf",
    "-perm",
    "-user",
    "-group",
    "-exec",
    "-execdir",
    "-ok",
    "-okdir",
    "-regextype",
    "-D",
];
/// BSD find 的前置选项（它们后面才是 path）。
pub const FIND_PRE_OPTIONS: &[&str] = &["-H", "-L", "-P", "-E", "-X", "-d", "-s", "-x"];

/// 段首允许的简单命令前缀：环境变量赋值、command、time（可叠加）。
pub const PREFIX: &str =
    r#"(?:(?:[A-Za-z_][A-Za-z0-9_]*=(?:'[^']*'|"[^"]*"|\S+)|command|time)\s+)*"#;

pub fn has_meta_option(
    tokens: &[String],
    long_with_arg: &[&str],
    short_with_arg: &str,
    unsafe_short: &str,
) -> bool {
    let mut i = 1usize;
    while i < tokens.len() {
        let tok = &tokens[i];
        if tok == "--" {
            return false;
        }
        if tok.starts_with("--") {
            let name = tok.split('=').next().unwrap_or(tok);
            if META_LONG_FLAGS.contains(&name) {
                return true;
            }
            if long_with_arg.contains(&name) {
                i += 1;
            }
        } else if tok.starts_with('-')
            && tok != "-"
            && (long_with_arg.contains(&tok.as_str())
                || short_flag_state(tok, short_with_arg, unsafe_short) == ShortFlagState::Arg)
        {
            i += 1;
        }
        i += 1;
    }
    false
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShortFlagState {
    Ok,
    Arg,
    Unsafe,
}

/// 扫描短选项簇：Ok / Arg（需下一个 token 作参数）/ Unsafe。
pub fn short_flag_state(token: &str, short_with_arg: &str, unsafe_short: &str) -> ShortFlagState {
    let chars: Vec<char> = token.chars().collect();
    let mut i = 1usize;
    while i < chars.len() {
        let ch = chars[i];
        if unsafe_short.contains(ch) {
            return ShortFlagState::Unsafe;
        }
        if short_with_arg.contains(ch) {
            return if i == chars.len() - 1 {
                ShortFlagState::Arg
            } else {
                ShortFlagState::Ok
            };
        }
        i += 1;
    }
    ShortFlagState::Ok
}

/// tokens[0] == 'find'；是否给了 path 参数（BSD find 语法要求）。
pub fn find_has_path(tokens: &[String]) -> bool {
    let mut i = 1usize;
    while i < tokens.len() {
        let tok = &tokens[i];
        if tok == "-f" {
            return i + 1 < tokens.len();
        }
        if FIND_PRE_OPTIONS.contains(&tok.as_str()) {
            i += 1;
            continue;
        }
        if tok.starts_with('-') {
            return false;
        }
        return true;
    }
    false
}

/// 选项位置是否有本工具不支持的 `--` 长选项。
pub fn has_unknown_long_option(
    tokens: &[String],
    long_with_arg: &[&str],
    allowed_meta: &[&str],
) -> bool {
    let mut i = 1usize;
    while i < tokens.len() {
        let tok = &tokens[i];
        if tok == "--" {
            return false;
        }
        if tok.starts_with("--") {
            let name = tok.split('=').next().unwrap_or(tok);
            if allowed_meta.contains(&name) || long_with_arg.contains(&name) {
                return false;
            }
            return true;
        } else if tok.starts_with('-') && tok != "-" && long_with_arg.contains(&tok.as_str()) {
            i += 1;
        }
        i += 1;
    }
    false
}

/// 去掉只处理 stderr 的重定向，保留其余文本参与判定。
pub fn strip_stderr_redirects(segment: &str) -> String {
    re::replace_all(&STDERR_REDIRECT, segment, " ")
}

/// 把引号内与转义后的字符替换为空格，只留下 shell 会真正解释的文本。
pub fn strip_quoted(segment: &str) -> String {
    let chars: Vec<char> = segment.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut quote: Option<char> = None;
    let mut i = 0usize;
    let n = chars.len();
    while i < n {
        let ch = chars[i];
        if quote == Some('\'') {
            out.push(' ');
            if ch == '\'' {
                quote = None;
            }
        } else if quote == Some('"') {
            if ch == '$' || ch == '(' || ch == ')' || ch == '`' {
                out.push(ch);
            } else {
                out.push(' ');
            }
            if ch == '\\' && i + 1 < n {
                out.push(' ');
                i += 2;
                continue;
            }
            if ch == '"' {
                quote = None;
            }
        } else if ch == '\\' {
            out.push(' ');
            if i + 1 < n {
                out.push(' ');
                i += 2;
                continue;
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
            out.push(' ');
        } else {
            out.push(ch);
        }
        i += 1;
    }
    out.into_iter().collect()
}

/// 原命令段里引号外是否真的含 shell 元字符（重定向/命令替换/逻辑连接）。
pub fn unquoted_shell_meta(segment: &str) -> bool {
    re::is_match(&SHELL_META, &strip_quoted(segment))
}

/// 同 unquoted_shell_meta，但先忽略只影响 stderr 的重定向。
pub fn has_unquoted_meta(segment: &str) -> bool {
    unquoted_shell_meta(&strip_stderr_redirects(segment))
}

/// 剥掉段尾的重定向后缀，返回用于判定的命令本体。
pub fn strip_trailing_redirect(text: &str) -> String {
    let mut core = text.to_string();
    loop {
        let masked = strip_quoted(&core);
        match re::find(&TRAILING_REDIRECT, &masked) {
            Some(m) => {
                let char_idx = masked[..m.start()].chars().count();
                core = core.chars().take(char_idx).collect();
            }
            None => return core,
        }
    }
}

/// 按 shell 命令分隔符 (| || ; && &) 分段，返回 [(段, 后继分隔符)]。
pub fn split_segments(command: &str) -> Vec<(String, String)> {
    let chars: Vec<char> = command.chars().collect();
    let mut segments: Vec<(String, String)> = Vec::new();
    let mut cur: Vec<char> = Vec::new();
    let mut quote: Option<char> = None;
    let mut i = 0usize;
    let n = chars.len();
    while i < n {
        let ch = chars[i];
        if quote.is_some() {
            cur.push(ch);
            if ch == '\\' && i + 1 < n {
                i += 1;
                cur.push(chars[i]);
            } else if Some(ch) == quote {
                quote = None;
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
            cur.push(ch);
        } else if ch == '\\' && i + 1 < n {
            cur.push(ch);
            i += 1;
            cur.push(chars[i]);
        } else if ch == '$' && i + 1 < n && chars[i + 1] == '(' {
            let mut depth = 1;
            cur.push(ch);
            i += 1;
            cur.push(chars[i]);
            while i + 1 < n && depth > 0 {
                i += 1;
                let c = chars[i];
                cur.push(c);
                if c == '(' {
                    depth += 1;
                } else if c == ')' {
                    depth -= 1;
                }
            }
        } else if ch == '|' || ch == ';' || ch == '&' {
            if ch == '&' && i + 1 < n && chars[i + 1] == '>' {
                cur.push(ch);
                i += 1;
                continue;
            }
            if ch == '&' && cur.last() == Some(&'>') {
                cur.push(ch);
                i += 1;
                continue;
            }
            let mut sep = ch.to_string();
            if i + 1 < n && chars[i + 1] == ch {
                sep.push(ch);
                i += 1;
            }
            segments.push((cur.iter().collect(), sep));
            cur = Vec::new();
        } else {
            cur.push(ch);
        }
        i += 1;
    }
    segments.push((cur.iter().collect(), String::new()));
    segments
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_has_path_cases() {
        assert!(!find_has_path(&["find", "-name", "x"].map(String::from)));
        assert!(find_has_path(
            &["find", ".", "-name", "x"].map(String::from)
        ));
        assert!(find_has_path(&["find", "-f", "."].map(String::from)));
    }

    #[test]
    fn split_segments_respects_quotes() {
        let segs = split_segments("echo 'a && b' && find . -name x");
        assert_eq!(segs.len(), 2);
        assert!(segs[0].0.contains("'a && b'"));
        assert!(segs[1].0.starts_with(" find"));
    }

    #[test]
    fn unquoted_meta_only_outside_quotes() {
        assert!(!unquoted_shell_meta("echo 'a > b'"));
        assert!(unquoted_shell_meta("echo a > b"));
    }
}
