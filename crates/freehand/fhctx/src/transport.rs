//! MCP 传输通道：配置发现、Unix socket 直连、CLI 回退、输出截断落盘与 Python 风格签名序列化。

use super::*;
/// 展开 `freehand/mcp.py` 的 `${NAME}` 约定（未设置则空串）。
pub(super) fn expand_env(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(value.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
            if let Some(close) = value[i + 2..].find('}') {
                let name = &value[i + 2..i + 2 + close];
                let valid = name
                    .as_bytes()
                    .first()
                    .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
                    && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
                if valid {
                    out.push_str(&env::var(name).unwrap_or_default());
                    i += 2 + close + 1;
                    continue;
                }
            }
        }
        let ch = value[i..].chars().next().unwrap_or('$');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// 与 `freehand/mcp.py:_socket_path` 等价的 socket 路径派生。
pub(super) fn persistent_socket_path(hub: &str, spec: &Value) -> Option<PathBuf> {
    let env = spec.get("env").and_then(Value::as_object)?;
    let mut sorted: Vec<(&String, &Value)> = env.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let expanded: serde_json::Map<String, Value> = sorted
        .into_iter()
        .map(|(k, v)| {
            let val = match v {
                Value::String(s) => Value::String(expand_env(s)),
                other => other.clone(),
            };
            (k.clone(), val)
        })
        .collect();
    // `freehand/mcp.py` 用 Python `json.dumps(..., sort_keys=True)`：键按字典序、分隔符 `", "` /":: "`。
    let mut sig_obj = serde_json::Map::new();
    sig_obj.insert(
        "args".into(),
        spec.get("args").cloned().unwrap_or(Value::Null),
    );
    sig_obj.insert(
        "command".into(),
        spec.get("command").cloned().unwrap_or(Value::Null),
    );
    sig_obj.insert(
        "cwd".into(),
        spec.get("cwd").cloned().unwrap_or(Value::Null),
    );
    sig_obj.insert("env".into(), Value::Object(expanded));
    let mut sig_text = String::new();
    append_py_json(&Value::Object(sig_obj), &mut sig_text);
    let sig = sha2::Sha256::digest(sig_text.as_bytes());
    let sig: String = sig.iter().take(6).map(|b| format!("{b:02x}")).collect();
    let short: String = hub
        .chars()
        .take(20)
        .map(|c| {
            if c.is_ascii_alphanumeric() || "_.-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let root = at_core::pathutil::home_dir().join(".freehand/mcp");
    let path = root.join(format!("{short}-{sig}.sock"));
    if path.as_os_str().len() > 96 {
        let uid = libc_getuid();
        return Some(env::temp_dir().join(format!("fh-mcp-{uid}-{sig}.sock")));
    }
    Some(path)
}

/// 无 unsafe 获取 uid（macOS/Linux 均可用 `id -u` 仅在超长路径分支触发）。
pub(super) fn libc_getuid() -> u32 {
    Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

/// 会话级 ACP 绑定会覆盖全局配置；存在有效绑定时走 `freehand mcp call` 回退。
pub(super) fn acp_bound(session: &str, hub: &str) -> Option<bool> {
    let dir = Path::new(session);
    let marker = dir.join(".state/acp-mcp.json");
    let raw = fs::read_to_string(&marker).ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    let names = v.get("names")?.as_array()?;
    let socket = v.get("socket")?.as_str()?;
    if socket.is_empty() || !dir.join("config.json").is_file() {
        return None;
    }
    Some(names.iter().any(|n| n.as_str() == Some(hub)))
}

pub(super) fn direct_socket(hub: &str) -> Option<PathBuf> {
    let session = env::var("FREEHAND_SESSION").unwrap_or_default();
    if !session.is_empty() && acp_bound(&session, hub).unwrap_or(false) {
        return None;
    }
    let cfg = env::var_os("FREEHAND_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| at_core::pathutil::home_dir().join(".freehand/config.json"));
    let text = fs::read_to_string(cfg).ok()?;
    let all: Value = serde_json::from_str(&text).ok()?;
    let spec = all.get("mcp_servers")?.get(hub)?;
    if spec.get("persistent") != Some(&json!(true)) || spec.get("url").is_some() {
        return None;
    }
    let path = persistent_socket_path(hub, spec)?;
    if path.exists() {
        Some(path)
    } else {
        None
    }
}

pub(super) fn direct_call(socket: &Path, tool: &str, args: &str) -> Option<Result<String, i32>> {
    let payload = json!({"op": "call", "tool": tool, "arguments": serde_json::from_str::<Value>(args).ok()?, "timeout": 600});
    let line = format!("{}\n", payload);
    let mut stream = UnixStream::connect(socket).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(600)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    if stream.write_all(line.as_bytes()).is_err()
        || stream.shutdown(std::net::Shutdown::Write).is_err()
    {
        return None;
    }
    let mut reader = BufReader::new(stream);
    let mut response = String::new();
    if reader.read_to_string(&mut response).is_err() {
        return None;
    }
    let data: Value = serde_json::from_str(response.trim()).ok()?;
    if let Some(err) = data.get("error") {
        let msg = err.to_string();
        call_fail(&msg);
        return Some(Err(2));
    }
    let result = data.get("result")?;
    let parts: Vec<String> = result
        .get("content")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .map(|t| t.to_string())
                .collect()
        })
        .unwrap_or_default();
    let text = parts.join("\n");
    let fallback = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(if fallback {
        call_fail(&text);
        Err(2)
    } else {
        Ok(text)
    })
}

pub(super) fn mcp_call(hub: &str, tool: &str, args: &str) -> Result<String, i32> {
    // 直连常驻桥的 Unix socket，省掉 magpie/Python CLI 两层转发（~65ms → ~4ms）。
    if let Some(socket) = direct_socket(hub) {
        if let Some(res) = direct_call(&socket, tool, args) {
            return res;
        }
    }
    let out = Command::new("freehand")
        .args(["mcp", "call", hub, tool, args])
        .output()
        .map_err(|e| {
            eprintln!("fhctx: 无法调用 freehand mcp: {e}");
            call_fail("");
            2
        })?;
    let raw = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr);
    let combined = if out.status.success() && raw.trim().is_empty() {
        stderr.into_owned()
    } else {
        raw
    };
    if !out.status.success() {
        call_fail(&combined);
        return Err(2);
    }
    let lower = combined.to_lowercase();
    if [
        "no mcp server",
        "unknown tool",
        "connection refused",
        "not provided",
        "did not start",
        "persistent server",
        "server not start",
    ]
    .iter()
    .any(|h| lower.contains(h))
    {
        fallback_hint();
    }
    Ok(combined)
}

pub(super) fn max_bytes() -> usize {
    env::var("FH_CTX_MAX_BYTES")
        .or_else(|_| env::var("FHCTX_MAX_BYTES"))
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(40000)
}

pub(super) fn spill_filter(text: &str, cap: usize, tool: &str) -> String {
    let raw_len = text.len();
    if raw_len <= cap {
        let mut out = text.to_string();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        return out;
    }
    let mut head_end = 6000.min(text.len());
    while !text.is_char_boundary(head_end) {
        head_end += 1;
    }
    let head = &text[..head_end];
    let tail = if raw_len > 8000 {
        let mut start = text.len() - 2000;
        while !text.is_char_boundary(start) {
            start += 1;
        }
        &text[start..]
    } else {
        ""
    };
    let omitted = raw_len.saturating_sub(head.len() + tail.len());
    let dir = PathBuf::from("/tmp/fhctx-spill");
    let _ = fs::create_dir_all(&dir);
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let spill = dir.join(format!("{tool}-{ms}.txt"));
    let _ = fs::write(&spill, text);
    let mut lines = vec![
        format!(
            "[fhctx] Output was {raw_len} bytes (limit {cap}); {omitted} bytes omitted from the middle."
        ),
        format!("Full output saved to {}.", spill.display()),
        "Use `fhctx file {spill} \"extract only the relevant facts\"`; if repeated queries are needed, copy it into the worktree and run `fhctx index PATH`.".to_string(),
        String::new(),
        "--- head ---".to_string(),
        head.to_string(),
    ];
    if !tail.is_empty() {
        lines.push(String::new());
        lines.push("--- tail ---".to_string());
        lines.push(tail.to_string());
    }
    lines.join("\n") + "\n"
}

pub(super) fn call(hub: &str, tool: &str, args: &str) -> i32 {
    let raw = match mcp_call(hub, tool, args) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let output = spill_filter(&raw, max_bytes(), tool);
    if tool == "ctx_batch" && output.lines().any(|l| l.trim() == "No hits.") {
        println!("{output}");
        eprintln!("fhctx: No hits 表示查询词未命中；若要自由摘要请改用 fhctx exec 或 fhctx file。");
    } else {
        print!("{output}");
    }
    let _ = io::stdout().flush();
    0
}

pub(super) fn ctx_info() -> (String, String, String) {
    let home = at_core::pathutil::home_dir();
    let cache = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".cache"))
        .join("fhctx/context-mode-info.json");
    let src1 = home.join(".config/magpie/library.json");
    let src2 = env::var_os("FREEHAND_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".freehand/config.json"));
    let stale = !cache.is_file()
        || metadata_mtime(&src1) > metadata_mtime(&cache)
        || metadata_mtime(&src2) > metadata_mtime(&cache);
    if stale {
        let wrapper = home.join(".freehand/skills/context-mode/scripts/wrapper");
        if let Ok(out) = Command::new(wrapper).arg("info").output() {
            if out.status.success() {
                let _ = fs::create_dir_all(cache.parent().unwrap_or_else(|| Path::new(".")));
                let _ = fs::write(&cache, &out.stdout);
            } else {
                let _ = fs::remove_file(&cache);
            }
        } else {
            let _ = fs::remove_file(&cache);
        }
    }
    let text = fs::read_to_string(&cache).unwrap_or_default();
    let val: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let get = |k: &str| val.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let hub = get("hubServer");
    let prefix = get("toolPrefix");
    let backend = get("backend");
    (
        if hub.is_empty() {
            "context-mode".into()
        } else {
            hub
        },
        prefix,
        if backend.is_empty() {
            "context-mode".into()
        } else {
            backend
        },
    )
}

/// 与 Python `json.dumps(obj, sort_keys=True, ensure_ascii=False)` 等价的序列化（用于 socket 签名）。
pub(super) fn append_py_json(v: &Value, out: &mut String) {
    use std::fmt::Write;
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            let _ = write!(out, "{n}");
        }
        Value::String(s) => {
            out.push('"');
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    '\u{08}' => out.push_str("\\b"),
                    '\u{0c}' => out.push_str("\\f"),
                    c if (c as u32) < 0x20 => {
                        let _ = write!(out, "\\u{:04x}", c as u32);
                    }
                    c => out.push(c),
                }
            }
            out.push('"');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                append_py_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                append_py_json(&Value::String((*k).clone()), out);
                out.push_str(": ");
                append_py_json(&map[*k], out);
            }
            out.push('}');
        }
    }
}
