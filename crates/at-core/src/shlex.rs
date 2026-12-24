//! Python `shlex.split(posix=True, comments=False)` 的等价实现。
//!
//! 兼容层与 ctx-route 都用 shlex 解析命令段；行为按 CPython shlex.read_token 状态机移植
//! （引号/转义/空引号/未闭合引号报错），由差分测试对拍。

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShlexError {
    NoClosingQuotation,
    NoEscapedCharacter,
}

impl std::fmt::Display for ShlexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShlexError::NoClosingQuotation => write!(f, "No closing quotation"),
            ShlexError::NoEscapedCharacter => write!(f, "No escaped character"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Escaped {
    Word,
    Double,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Ws,
    Word,
    Single,
    Double,
    Esc(Escaped),
}

fn is_ws(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\r' | '\n')
}

/// 等价于 `shlex.split(s, posix=True, comments=False)`。
pub fn split(s: &str) -> Result<Vec<String>, ShlexError> {
    let chars: Vec<char> = s.chars().collect();
    let n = chars.len();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < n {
        while i < n && is_ws(chars[i]) {
            i += 1;
        }
        if i >= n {
            break;
        }
        let mut token = String::new();
        let mut quoted = false;
        let mut mode = Mode::Ws;
        loop {
            let ch = if i < n { Some(chars[i]) } else { None };
            match mode {
                Mode::Ws => match ch {
                    None => break,
                    Some(c) if is_ws(c) => {
                        i += 1;
                    }
                    Some('\\') => {
                        mode = Mode::Esc(Escaped::Word);
                        i += 1;
                    }
                    Some('\'') => {
                        mode = Mode::Single;
                        i += 1;
                    }
                    Some('"') => {
                        mode = Mode::Double;
                        i += 1;
                    }
                    Some(c) => {
                        token.push(c);
                        mode = Mode::Word;
                        i += 1;
                    }
                },
                Mode::Single => {
                    quoted = true;
                    match ch {
                        None => return Err(ShlexError::NoClosingQuotation),
                        Some('\'') => {
                            mode = Mode::Word;
                            i += 1;
                        }
                        Some(c) => {
                            token.push(c);
                            i += 1;
                        }
                    }
                }
                Mode::Double => {
                    quoted = true;
                    match ch {
                        None => return Err(ShlexError::NoClosingQuotation),
                        Some('"') => {
                            mode = Mode::Word;
                            i += 1;
                        }
                        Some('\\') => {
                            mode = Mode::Esc(Escaped::Double);
                            i += 1;
                        }
                        Some(c) => {
                            token.push(c);
                            i += 1;
                        }
                    }
                }
                Mode::Esc(esc) => match ch {
                    None => return Err(ShlexError::NoEscapedCharacter),
                    Some(c) => {
                        let in_quotes = matches!(esc, Escaped::Double);
                        let quote_char = match esc {
                            Escaped::Double => '"',
                            Escaped::Word => '\0',
                        };
                        // CPython: 引号内只有引号本身与转义符可被转义，其余保留反斜杠。
                        if in_quotes && c != '\\' && c != quote_char {
                            token.push('\\');
                        }
                        token.push(c);
                        mode = match esc {
                            Escaped::Word => Mode::Word,
                            Escaped::Double => Mode::Double,
                        };
                        i += 1;
                    }
                },
                Mode::Word => match ch {
                    None => break,
                    Some(c) if is_ws(c) => break,
                    Some('\'') => {
                        mode = Mode::Single;
                        i += 1;
                    }
                    Some('"') => {
                        mode = Mode::Double;
                        i += 1;
                    }
                    Some('\\') => {
                        mode = Mode::Esc(Escaped::Word);
                        i += 1;
                    }
                    Some(c) => {
                        token.push(c);
                        i += 1;
                    }
                },
            }
        }
        if !token.is_empty() || quoted {
            out.push(token);
        }
    }
    Ok(out)
}

/// 等价于 `shlex.quote`：安全字符原样返回，否则单引号包裹并转义单引号。
pub fn quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    let unsafe_char = s
        .chars()
        .any(|c| !(c.is_ascii_alphanumeric() || c == '_' || "@%+=:,./-".contains(c)));
    if !unsafe_char {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_quotes_and_escapes() {
        assert_eq!(
            split("a 'b c' \"d\\\"e\"").unwrap(),
            vec!["a", "b c", "d\"e"]
        );
        assert_eq!(split("a\\ b ''").unwrap(), vec!["a b", ""]);
        assert_eq!(split("echo \"a\\nb\"").unwrap(), vec!["echo", "a\\nb"]);
    }

    #[test]
    fn split_unclosed_quote_errors() {
        assert_eq!(split("'abc"), Err(ShlexError::NoClosingQuotation));
        assert_eq!(split("abc\\"), Err(ShlexError::NoEscapedCharacter));
    }

    #[test]
    fn quote_roundtrip() {
        for s in ["", "a b", "'quoted'", "a\"b", "a\\b"] {
            assert_eq!(split(&quote(s)).unwrap(), vec![s]);
        }
    }
}
