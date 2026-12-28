//! POSIX 路径工具：与 Python os.path / pathlib 常用语义等价（expanduser/expandvars/normpath/join）。

use std::env;
use std::path::PathBuf;

pub fn home() -> String {
    env::var("HOME").unwrap_or_else(|_| "/".to_string())
}

pub fn home_dir() -> PathBuf {
    std::path::PathBuf::from(home())
}

/// 等价于 `os.path.expanduser`。
pub fn expanduser(s: &str) -> String {
    if !s.starts_with('~') {
        return s.to_string();
    }
    let rest = &s[1..];
    let h = home();
    if rest.is_empty() || rest.starts_with('/') {
        return format!("{}{}", h, rest);
    }
    let (user, tail) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if user == env::var("USER").unwrap_or_default() {
        format!("{}{}", h, tail)
    } else {
        s.to_string()
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// 等价于 `os.path.expandvars`（POSIX 语义：`$name` / `${name}`，未定义保留原样）。
pub fn expandvars(s: &str) -> String {
    if !s.contains('$') {
        return s.to_string();
    }
    let mut chars: Vec<char> = s.chars().collect();
    let mut i = 0usize;
    loop {
        // 从 i 起找下一个 `$`
        let mut p = i;
        while p < chars.len() && chars[p] != '$' {
            p += 1;
        }
        if p >= chars.len() {
            break;
        }
        if p + 1 >= chars.len() {
            break;
        }
        let (name, end): (String, usize) = if chars[p + 1] == '{' {
            // ${...}
            let mut j = p + 2;
            while j < chars.len() && chars[j] != '}' {
                j += 1;
            }
            if j >= chars.len() {
                break;
            }
            (chars[p + 2..j].iter().collect(), j + 1)
        } else {
            let mut j = p + 1;
            while j < chars.len() && is_word_char(chars[j]) {
                j += 1;
            }
            if j == p + 1 {
                // `$` 后不是变量名：不匹配，继续从下一个字符找
                i = p + 1;
                continue;
            }
            (chars[p + 1..j].iter().collect(), j)
        };
        match env::var(&name) {
            Ok(val) => {
                let val_chars: Vec<char> = val.chars().collect();
                let tail: Vec<char> = chars[end..].to_vec();
                chars.truncate(p);
                let new_len = chars.len() + val_chars.len();
                chars.extend(val_chars);
                chars.extend(tail);
                i = new_len;
            }
            Err(_) => {
                i = end;
            }
        }
    }
    chars.into_iter().collect()
}

/// 等价于 `posixpath.normpath`。
pub fn normpath(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let mut initial_slashes = if path.starts_with('/') { 1 } else { 0 };
    if initial_slashes == 1 && path.starts_with("//") && !path.starts_with("///") {
        initial_slashes = 2;
    }
    let mut new_comps: Vec<&str> = Vec::new();
    for comp in path.split('/') {
        if comp.is_empty() || comp == "." {
            continue;
        }
        if comp != ".."
            || (initial_slashes == 0 && new_comps.is_empty())
            || (!new_comps.is_empty() && new_comps.last().is_some_and(|last| *last == ".."))
        {
            new_comps.push(comp);
        } else if !new_comps.is_empty() {
            new_comps.pop();
        }
    }
    let mut out = new_comps.join("/");
    if initial_slashes > 0 {
        out = format!("{}{}", "/".repeat(initial_slashes), out);
    }
    if out.is_empty() {
        ".".to_string()
    } else {
        out
    }
}

/// 等价于 `posixpath.join`（base 与 rest）。
pub fn join(base: &str, rest: &str) -> String {
    if rest.starts_with('/') {
        return rest.to_string();
    }
    if base.is_empty() || base.ends_with('/') {
        format!("{}{}", base, rest)
    } else {
        format!("{}/{}", base, rest)
    }
}

pub fn isabs(s: &str) -> bool {
    s.starts_with('/')
}

/// 等价于 `posixpath.abspath`：非绝对路径按 cwd 拼接后 normpath。
pub fn abspath(path: &str, cwd: Option<&str>) -> String {
    let joined = if path.starts_with('/') {
        path.to_string()
    } else {
        let base = match cwd {
            Some(c) => c.to_string(),
            None => env::current_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| ".".to_string()),
        };
        join(&base, path)
    };
    normpath(&joined)
}

/// 等价于 `posixpath.basename`。
pub fn basename(path: &str) -> String {
    match path.rfind('/') {
        Some(i) => path[i + 1..].to_string(),
        None => path.to_string(),
    }
}

/// 等价于 `posixpath.dirname`。
pub fn dirname(path: &str) -> String {
    let i = match path.rfind('/') {
        Some(i) => i + 1,
        None => 0,
    };
    let head = &path[..i];
    if !head.is_empty() && head != "/".repeat(head.len()) {
        head.trim_end_matches('/').to_string()
    } else {
        head.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expanduser_handles_tilde_and_current_user() {
        let h = home();
        assert_eq!(expanduser("~"), h);
        assert_eq!(expanduser("~/a/b"), format!("{}/a/b", h));
        assert_eq!(expanduser("~/"), format!("{}/", h));
        assert_eq!(expanduser("/abs/path"), "/abs/path");
        assert_eq!(
            expanduser("~nonexistent_user_xyz/a"),
            "~nonexistent_user_xyz/a"
        );
    }

    #[test]
    fn normpath_and_dirname_match_posixpath() {
        assert_eq!(normpath("a//b/../c/"), "a/c");
        assert_eq!(normpath("/a/../../b"), "/b");
        assert_eq!(normpath(""), ".");
        assert_eq!(dirname("/a/b/c"), "/a/b");
        assert_eq!(dirname("/a"), "/");
        assert_eq!(dirname("a"), "");
        assert_eq!(basename("/a/b/c"), "c");
    }

    #[test]
    fn expandvars_handles_braces_and_undefined() {
        let key = "ATOOLS_TEST_VAR";
        std::env::set_var(key, "expanded");
        assert_eq!(
            expandvars(&format!("x=${{{key}}}/$ATOOLS_TEST_VAR")),
            "x=expanded/expanded"
        );
        assert_eq!(
            expandvars("$ATOOLS_UNDEFINED_XYZ/a"),
            "$ATOOLS_UNDEFINED_XYZ/a"
        );
        std::env::remove_var(key);
    }
}

/// 校验 Freehand session id 可作单一路径分量（防路径穿越）。
pub fn valid_session_id(sid: &str) -> bool {
    !sid.is_empty()
        && sid != "."
        && sid != ".."
        && !sid.contains('/')
        && !sid.contains('\\')
        && !sid.contains('\0')
}

#[cfg(test)]
mod session_tests {
    use super::valid_session_id;

    #[test]
    fn accepts_normal_ids_and_rejects_traversal() {
        assert!(valid_session_id("20261225-002205-ecff5d"));
        for bad in ["", ".", "..", "../other", "a/b", "a\\b", "a\0b"] {
            assert!(!valid_session_id(bad), "should reject {bad:?}");
        }
    }
}
