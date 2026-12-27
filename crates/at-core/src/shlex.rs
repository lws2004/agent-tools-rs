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
    let mut lx = Lexer {
        chars: &chars,
        i: 0,
        token: String::new(),
        quoted: false,
    };
    let mut out: Vec<String> = Vec::new();
    while lx.i < lx.chars.len() {
        lx.skip_ws();
        if lx.i >= lx.chars.len() {
            break;
        }
        lx.token.clear();
        lx.quoted = false;
        let mut mode = Mode::Ws;
        while lx.step(&mut mode)? {}
        if !lx.token.is_empty() || lx.quoted {
            out.push(std::mem::take(&mut lx.token));
        }
    }
    Ok(out)
}

/// CPython `shlex.read_token` 状态机的游标与当前 token 缓冲。
struct Lexer<'a> {
    chars: &'a [char],
    i: usize,
    token: String,
    quoted: bool,
}

impl Lexer<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.i).copied()
    }

    fn advance(&mut self) {
        self.i += 1;
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(c) if is_ws(c)) {
            self.advance();
        }
    }

    /// 按当前 mode 消费一个字符；返回 false 表示当前 token 结束。
    fn step(&mut self, mode: &mut Mode) -> Result<bool, ShlexError> {
        match *mode {
            Mode::Ws => Ok(self.step_ws(mode)),
            Mode::Single => self.step_single(mode),
            Mode::Double => self.step_double(mode),
            Mode::Esc(esc) => self.step_esc(esc, mode),
            Mode::Word => Ok(self.step_word(mode)),
        }
    }

    fn step_ws(&mut self, mode: &mut Mode) -> bool {
        match self.peek() {
            None => false,
            Some(c) if is_ws(c) => {
                self.advance();
                true
            }
            Some('\\') => {
                *mode = Mode::Esc(Escaped::Word);
                self.advance();
                true
            }
            Some('\'') => {
                *mode = Mode::Single;
                self.advance();
                true
            }
            Some('"') => {
                *mode = Mode::Double;
                self.advance();
                true
            }
            Some(c) => {
                self.token.push(c);
                *mode = Mode::Word;
                self.advance();
                true
            }
        }
    }

    fn step_single(&mut self, mode: &mut Mode) -> Result<bool, ShlexError> {
        self.quoted = true;
        match self.peek() {
            None => Err(ShlexError::NoClosingQuotation),
            Some('\'') => {
                *mode = Mode::Word;
                self.advance();
                Ok(true)
            }
            Some(c) => {
                self.token.push(c);
                self.advance();
                Ok(true)
            }
        }
    }

    fn step_double(&mut self, mode: &mut Mode) -> Result<bool, ShlexError> {
        self.quoted = true;
        match self.peek() {
            None => Err(ShlexError::NoClosingQuotation),
            Some('"') => {
                *mode = Mode::Word;
                self.advance();
                Ok(true)
            }
            Some('\\') => {
                *mode = Mode::Esc(Escaped::Double);
                self.advance();
                Ok(true)
            }
            Some(c) => {
                self.token.push(c);
                self.advance();
                Ok(true)
            }
        }
    }

    fn step_esc(&mut self, esc: Escaped, mode: &mut Mode) -> Result<bool, ShlexError> {
        let Some(c) = self.peek() else {
            return Err(ShlexError::NoEscapedCharacter);
        };
        let in_quotes = matches!(esc, Escaped::Double);
        let quote_char = match esc {
            Escaped::Double => '"',
            Escaped::Word => '\0',
        };
        // CPython: 引号内只有引号本身与转义符可被转义，其余保留反斜杠。
        if in_quotes && c != '\\' && c != quote_char {
            self.token.push('\\');
        }
        self.token.push(c);
        *mode = match esc {
            Escaped::Word => Mode::Word,
            Escaped::Double => Mode::Double,
        };
        self.advance();
        Ok(true)
    }

    fn step_word(&mut self, mode: &mut Mode) -> bool {
        match self.peek() {
            None => false,
            Some(c) if is_ws(c) => false,
            Some('\'') => {
                *mode = Mode::Single;
                self.advance();
                true
            }
            Some('"') => {
                *mode = Mode::Double;
                self.advance();
                true
            }
            Some('\\') => {
                *mode = Mode::Esc(Escaped::Word);
                self.advance();
                true
            }
            Some(c) => {
                self.token.push(c);
                self.advance();
                true
            }
        }
    }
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
