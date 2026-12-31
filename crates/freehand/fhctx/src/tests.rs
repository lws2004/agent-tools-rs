//! fhctx 签名与直连通道单测。

use serde_json::Value;
use sha2::Digest;
use std::env;
use std::fs;
use std::io::{Read, Write};

#[cfg(test)]
mod sig_tests {
    use super::*;
    use crate::transport::append_py_json;

    #[test]
    fn py_json_matches_python_defaults() {
        let v: Value = serde_json::from_str(r#"{"b":2,"a":[1,"中文"]}"#).unwrap();
        assert_eq!(py_json(&v), r#"{"a": [1, "中文"], "b": 2}"#);
    }

    fn py_json(v: &Value) -> String {
        let mut s = String::new();
        append_py_json(v, &mut s);
        s
    }
}

#[cfg(test)]
mod direct_tests {
    use super::*;
    use crate::transport::{append_py_json, direct_call, expand_env};

    #[test]
    fn python_json_signature_matches_freehand() {
        // freehand/mcp.py 的签名载荷：sort_keys=True + 默认 ", "/": " 分隔符
        let spec: Value = serde_json::from_str(
            r#"{"command":"/Users/lanws/.bun/bin/bun","args":["/Users/lanws/.freehand/context-mode/bridge.mjs"],"env":{"CONTEXT_MODE_DATA_DIR":"/Users/lanws/.context-mode/freehand","CTX_BRIDGE_TOOLS":"full"},"persistent":true}"#,
        )
        .unwrap();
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
        let mut expanded = serde_json::Map::new();
        for (k, v) in spec["env"].as_object().unwrap() {
            expanded.insert(k.clone(), v.clone());
        }
        sig_obj.insert("env".into(), Value::Object(expanded));
        let mut text = String::new();
        append_py_json(&Value::Object(sig_obj), &mut text);
        let sig: String = sha2::Sha256::digest(text.as_bytes())
            .iter()
            .take(6)
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(sig, "042ff1781c87");
    }

    #[test]
    fn expand_env_handles_braces() {
        assert_eq!(
            expand_env("a/${HOME}/b/${UNSET_XYZ}"),
            format!("a/{}/b/", env::var("HOME").unwrap_or_default())
        );
    }

    #[test]
    fn direct_call_reports_error_result() {
        let dir = env::temp_dir().join(format!("fhctx-direct-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let sock = dir.join("t.sock");
        let _ = fs::remove_file(&sock);
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let t = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            assert!(String::from_utf8_lossy(&buf[..n]).contains("\"op\":\"call\""));
            stream
                .write_all(
                    br#"{"result":{"content":[{"type":"text","text":"ERR no"}],"isError":true}}"#,
                )
                .unwrap();
        });
        let res = direct_call(&sock, "ctx_execute", r#"{"language":"shell"}"#);
        assert!(matches!(res, Some(Err(2))));
        t.join().unwrap();
        let _ = fs::remove_file(&sock);
        let _ = fs::remove_dir(&dir);
    }
}

#[cfg(test)]
mod auto_tests {
    use crate::commands::strip_cmd_header;

    #[test]
    fn strip_cmd_header_drops_only_leading_dollar_line() {
        assert_eq!(
            strip_cmd_header("$ echo hi\nline1\nline2\n"),
            "line1\nline2\n"
        );
        assert_eq!(strip_cmd_header("line1\nline2\n"), "line1\nline2\n");
        assert_eq!(strip_cmd_header("$ no-newline"), "$ no-newline");
    }
}
