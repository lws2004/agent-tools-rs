//! Python `json.dumps(..., ensure_ascii=False)` 风格的序列化与长度计算。
//!
//! 通过 serde_json 官方 `Formatter` 扩展点覆盖 Python 默认分隔符（`, ` / `: `），
//! 字符串转义仍由 serde_json 默认整段写入实现，避免逐字符 Formatter 的额外开销。

use serde::Serialize;
use serde_json::ser::Formatter;
use serde_json::Value;
use std::io::{self, Write};

/// `dumps` 与 `char_len` 共享的 Python 分隔符样式。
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

/// 只统计字符数的 writer：serde_json 输出是合法 UTF-8，字符数等于非续字节
/// (`b & 0xC0 != 0x80`) 数量，无需逐块 `from_utf8` 或计算 `chars().count()`。
/// 长 ASCII 段按 8 字节字并行统计，跨块边界由调用方的整块合法性保证。
#[derive(Default)]
struct CharCounter {
    chars: i64,
}

impl Write for CharCounter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut i = 0;
        while i + 8 <= buf.len() {
            let chunk: [u8; 8] = match buf[i..i + 8].try_into() {
                Ok(v) => v,
                Err(_) => break,
            };
            let w = u64::from_ne_bytes(chunk);
            let cont = w & 0x8080_8080_8080_8080 & !(w << 1);
            self.chars += 8 - cont.count_ones() as i64;
            i += 8;
        }
        for &b in &buf[i..] {
            if b & 0xC0 != 0x80 {
                self.chars += 1;
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// 等价 `json.dumps(v, ensure_ascii=False)`（默认分隔符 `, ` 与 `: `）。
pub fn dumps(v: &Value) -> String {
    let mut buf = Vec::with_capacity(256);
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, FastPyFormatter);
    if v.serialize(&mut ser).is_ok() {
        String::from_utf8(buf).unwrap_or_default()
    } else {
        String::new()
    }
}

/// 等价 `len(json.dumps(v, ensure_ascii=False))`（字符数），不构造中间字符串。
pub fn char_len(v: &Value) -> i64 {
    let mut counter = CharCounter::default();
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
