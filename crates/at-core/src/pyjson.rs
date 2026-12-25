//! Python `json.dumps(..., ensure_ascii=False)` 风格的序列化与长度计算。
//!
//! 复用 serde-json-fmt（基于 serde_json）提供的分隔符配置与转义实现，避免手写 JSON 序列化器。

use serde::Serialize;
use serde_json::ser::Formatter;
use serde_json::Value;
use serde_json_fmt::JsonFormat;
use std::io::{self, Write};
use std::sync::LazyLock;

/// Python json.dumps 默认分隔符（`, ` 与 `: `），非 ASCII 原样输出。
static PY_FORMAT: LazyLock<JsonFormat> = LazyLock::new(|| {
    JsonFormat::new()
        .comma(", ")
        .unwrap_or_else(|e| panic!("invalid comma separator: {e}"))
        .colon(": ")
        .unwrap_or_else(|e| panic!("invalid colon separator: {e}"))
});

/// 等价 `json.dumps(v, ensure_ascii=False)`（默认分隔符 `, ` 与 `: `）。
pub fn dumps(v: &Value) -> String {
    PY_FORMAT.format_to_string(v).unwrap_or_default()
}

/// `dumps` 与 `char_len` 共享的 Python 分隔符样式说明：
/// serde-json-fmt 的 Formatter 对 `write_string_fragment` 逐字符写入，
/// 长字符串下比 serde_json 默认的整段写入慢约 3x（见 ADR 0004 实测）；
/// 因此 dumps 用 serde-json-fmt，char_len（热路径）用 serde_json 官方 Formatter 扩展点
/// 仅覆盖分隔符，字符串转义仍由 serde_json 默认实现完成。
struct FastPyFormatter;

impl Formatter for FastPyFormatter {
    fn begin_array_value<W>(&mut self, writer: &mut W, first: bool) -> io::Result<()>
    where
        W: ?Sized + Write,
    {
        if first {
            Ok(())
        } else {
            writer.write_all(b", ")
        }
    }

    fn begin_object_key<W>(&mut self, writer: &mut W, first: bool) -> io::Result<()>
    where
        W: ?Sized + Write,
    {
        if first {
            Ok(())
        } else {
            writer.write_all(b", ")
        }
    }

    fn begin_object_value<W>(&mut self, writer: &mut W) -> io::Result<()>
    where
        W: ?Sized + Write,
    {
        writer.write_all(b": ")
    }
}

/// 只统计字符数的 writer：serde_json 以完整 UTF-8 片段写入，遇到跨块编码时按前缀增量解析。
struct CharCounter {
    chars: i64,
    pending: Vec<u8>,
}

impl CharCounter {
    fn count_pending(&mut self) {
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(s) => {
                    self.chars += s.chars().count() as i64;
                    self.pending.clear();
                    return;
                }
                Err(e) => {
                    let valid = e.valid_up_to();
                    if valid > 0 {
                        if let Ok(s) = std::str::from_utf8(&self.pending[..valid]) {
                            self.chars += s.chars().count() as i64;
                        }
                        self.pending.drain(..valid);
                    }
                    if self.pending.is_empty() {
                        return;
                    }
                    // 非法序列不是合法 JSON 序列化器的产物；保守按 1 字符跳过避免死循环。
                    self.chars += 1;
                    self.pending.drain(..1);
                }
            }
        }
    }
}

impl Write for CharCounter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.pending.is_empty() {
            if let Ok(s) = std::str::from_utf8(buf) {
                self.chars += s.chars().count() as i64;
                return Ok(buf.len());
            }
        }
        self.pending.extend_from_slice(buf);
        self.count_pending();
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.pending.is_empty() {
            self.count_pending();
        }
        Ok(())
    }
}

/// 等价 `len(json.dumps(v, ensure_ascii=False))`（字符数），不构造中间字符串。
pub fn char_len(v: &Value) -> i64 {
    let mut counter = CharCounter {
        chars: 0,
        pending: Vec::new(),
    };
    let mut ser = serde_json::Serializer::with_formatter(&mut counter, FastPyFormatter);
    if v.serialize(&mut ser).is_ok() {
        let _ = counter.flush();
    }
    counter.chars
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dumps_matches_python_default_spacing_and_escapes() {
        let v = json!({
            "b": [1, 2, {"x": true, "y": null}],
            "a": "中文 \"引号\" \\ 换行\n制表\t控制\u{1}",
            "empty": []
        });
        let out = dumps(&v);
        assert_eq!(
            out,
            r#"{"b": [1, 2, {"x": true, "y": null}], "a": "中文 \"引号\" \\ 换行\n制表\t控制\u0001", "empty": []}"#
        );
    }

    #[test]
    fn char_len_matches_dumps_len_in_chars() {
        let samples = vec![
            json!(null),
            json!(true),
            json!(123456789012345i64),
            json!("plain"),
            json!("中文😀 \"quote\" \\ \n\u{1}"),
            json!([1, "two", {"三": [4, 5]}]),
            json!({"k1": "v1", "k2": [true, false, null]}),
        ];
        for v in samples {
            assert_eq!(char_len(&v), dumps(&v).chars().count() as i64, "v={v}");
        }
    }
}
