//! fancy-regex 封装：支持 Python re 风格的 lookaround / 内联 flag。

use fancy_regex::Regex;

/// 编译正则；模式是编译期常量，失败即 panic（与 Python 模块加载时一致）。
pub fn compile(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap_or_else(|e| panic!("invalid regex {pattern:?}: {e}"))
}

pub fn is_match(re: &Regex, text: &str) -> bool {
    re.is_match(text).unwrap_or(false)
}

pub fn find<'t>(re: &Regex, text: &'t str) -> Option<fancy_regex::Match<'t>> {
    re.find(text).ok().flatten()
}

pub fn captures<'t>(re: &Regex, text: &'t str) -> Option<fancy_regex::Captures<'t>> {
    re.captures(text).ok().flatten()
}

pub fn find_iter_starts(re: &Regex, text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    while start <= text.len() {
        match re.find_from_pos(text, start) {
            Ok(Some(m)) => {
                out.push((m.start(), m.end()));
                // 与 Python re.finditer 一致：零宽匹配时前进一个字符，避免死循环。
                let next = if m.end() == m.start() {
                    next_char_boundary(text, m.end())
                } else {
                    m.end()
                };
                if next <= start {
                    break;
                }
                start = next;
            }
            _ => break,
        }
    }
    out
}

fn next_char_boundary(text: &str, pos: usize) -> usize {
    if pos >= text.len() {
        return text.len() + 1;
    }
    let mut p = pos + 1;
    while p < text.len() && !text.is_char_boundary(p) {
        p += 1;
    }
    p
}

pub fn replace_all(re: &Regex, text: &str, rep: &str) -> String {
    re.replace_all(text, rep).into_owned()
}

pub fn replace_first(re: &Regex, text: &str, rep: &str) -> String {
    re.replace(text, rep).into_owned()
}

/// 等价于 `re.split(pattern, text)`（按所有非重叠匹配切分，保留空串）。
pub fn split(re: &Regex, text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut last = 0usize;
    for m in re.find_iter(text).flatten() {
        out.push(text[last..m.start()].to_string());
        last = m.end();
    }
    out.push(text[last..].to_string());
    out
}

/// 收集所有非重叠 captures（等价 Python `re.finditer` / `re.findall` 的迭代部分）。
pub fn captures_iter<'t>(re: &Regex, text: &'t str) -> Vec<fancy_regex::Captures<'t>> {
    re.captures_iter(text).flatten().collect()
}
