//! 路径解析、transcript 读写/备份与治理状态文件（等价 govern.py 的路径/IO/状态部分）。

use super::{ExitErr, BACKUP_KEEP};
use crate::args::GovArgs;
use crate::excerpt::*;
use at_core::pathutil;
use at_core::pyjson;
use serde_json::{Map, Value};
use sha2::Digest;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn sessions_dir() -> PathBuf {
    pathutil::home_dir().join(".freehand/sessions")
}

// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(clippy::excessive_nesting)]
pub fn default_transcript() -> PathBuf {
    let dir = sessions_dir();
    let mut best: Option<(i64, i64, PathBuf)> = None;
    if let Ok(rd) = fs::read_dir(&dir) {
        for ent in rd.flatten() {
            let p = ent.path().join("transcript.json");
            if let Ok(md) = fs::metadata(&p) {
                if md.is_file() {
                    let key = (md.mtime(), md.mtime_nsec());
                    let better = match &best {
                        Some((m, n, _)) => key > (*m, *n),
                        None => true,
                    };
                    if better {
                        best = Some((key.0, key.1, p));
                    }
                }
            }
        }
    }
    match best {
        Some((_, _, p)) => p,
        None => dir.join("nonexistent-transcript.json"),
    }
}

pub fn resolve_abs(p: &Path) -> PathBuf {
    if let Ok(c) = fs::canonicalize(p) {
        return c;
    }
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(p)
    };
    // 对不存在的路径逐级规范化 .. 与 .
    let mut out = PathBuf::new();
    for comp in abs.components() {
        use std::path::Component;
        match comp {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    // 解析已存在的父级符号链接
    let mut probe = out.clone();
    let mut suffix = Vec::new();
    while !probe.exists() {
        if let Some(name) = probe.file_name() {
            suffix.push(name.to_os_string());
            if !probe.pop() {
                break;
            }
        } else {
            break;
        }
    }
    let mut base = fs::canonicalize(&probe).unwrap_or(probe);
    for name in suffix.into_iter().rev() {
        base.push(name);
    }
    base
}

pub fn expand_path(s: &str) -> PathBuf {
    PathBuf::from(pathutil::expanduser(s))
}

pub fn resolve_path(args: &GovArgs) -> PathBuf {
    match &args.transcript {
        Some(t) => resolve_abs(&expand_path(t)),
        None => resolve_abs(&default_transcript()),
    }
}

pub fn load_transcript(path: &Path) -> Result<Value, ExitErr> {
    let text = fs::read_to_string(path)
        .map_err(|e| ExitErr::new(4, &format!("读取 transcript 失败: {e}")))?;
    let data: Value = serde_json::from_str(&text)
        .map_err(|e| ExitErr::new(4, &format!("读取 transcript 失败: {e}")))?;
    let ok = data
        .as_object()
        .map(|o| o.get("items").map(|v| v.is_array()).unwrap_or(false))
        .unwrap_or(false);
    if !ok {
        return Err(ExitErr::new(4, "transcript 顶层必须是含 items 数组的对象"));
    }
    Ok(data)
}

pub fn transcript_signature(path: &Path) -> Option<(u64, i64)> {
    let md = fs::metadata(path).ok()?;
    Some((md.size(), md.mtime_nsec() + md.mtime() * 1_000_000_000))
}

pub fn prune_backups(backup_dir: &Path, keep: usize) {
    let rd = match fs::read_dir(backup_dir) {
        Ok(r) => r,
        Err(_) => return,
    };
    let mut backups: Vec<(i64, PathBuf)> = Vec::new();
    for ent in rd.flatten() {
        let name = ent.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("govern.") && name.ends_with(".json") {
            if let Ok(md) = ent.metadata() {
                backups.push((md.mtime_nsec() + md.mtime() * 1_000_000_000, ent.path()));
            }
        }
    }
    backups.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, p) in backups.into_iter().skip(keep) {
        let _ = fs::remove_file(p);
    }
}

pub fn write_data(path: &Path, data: &Value) -> Result<PathBuf, ExitErr> {
    let backup_dir = PathBuf::from("/tmp/context-guard");
    let _ = fs::create_dir_all(&backup_dir);
    let backup = backup_dir.join(format!("govern.{}.json", now_unix()));
    fs::copy(path, &backup).map_err(|e| ExitErr::new(4, &format!("备份失败: {e}")))?;
    prune_backups(&backup_dir, BACKUP_KEEP);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let text =
        serde_json::to_string(data).map_err(|e| ExitErr::new(4, &format!("序列化失败: {e}")))?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".transcript.")
        .suffix(".json")
        .tempfile_in(parent)
        .map_err(|e| ExitErr::new(4, &format!("写入失败: {e}")))?;
    tmp.write_all(text.as_bytes())
        .map_err(|e| ExitErr::new(4, &format!("写入失败: {e}")))?;
    tmp.persist(path)
        .map_err(|e| ExitErr::new(4, &format!("写入失败: {}", e.error)))?;
    sync_freehand_meta_sha(path, text.as_bytes());
    Ok(backup)
}

/// 同步 Freehand 的 meta.json.transcript_sha 为治理后 transcript 的 sha256。
/// Freehand 通过「磁盘 sha != 内存 sha」判定外部编辑；post_turn hook 是自有进程，
/// 写回后不更新 meta 会被误报成「You edited the context」并置 edited_pending。
pub fn sync_freehand_meta_sha(transcript_path: &Path, written: &[u8]) {
    let Some(session_dir) = transcript_path.parent() else {
        return;
    };
    let meta_path = session_dir.join(".state").join("meta.json");
    let Ok(text) = fs::read_to_string(&meta_path) else {
        return;
    };
    let Ok(mut meta) = serde_json::from_str::<Value>(&text) else {
        return;
    };
    let Some(obj) = meta.as_object_mut() else {
        return;
    };
    let digest = sha2::Sha256::digest(written)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let _ = obj.insert("transcript_sha".to_string(), Value::from(digest));
    let tmp = meta_path.with_extension("json.govern-tmp");
    if fs::write(&tmp, pyjson::dumps(&meta)).is_ok() {
        let _ = fs::rename(&tmp, &meta_path);
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

pub fn read_body(args: &GovArgs) -> Result<String, ExitErr> {
    if let Some(file) = &args.file {
        let text = fs::read_to_string(expand_path(file))
            .map_err(|e| ExitErr::new(4, &format!("读取摘要文件失败: {e}")))?;
        return Ok(text.trim().to_string());
    }
    let text = args.text.clone().unwrap_or_default();
    if text == "-" {
        let mut buf = String::new();
        let _ = std::io::stdin().read_to_string(&mut buf);
        return Ok(buf.trim().to_string());
    }
    Ok(text.trim().to_string())
}

pub fn normalize_title(title: &str) -> String {
    let t = title.trim().trim_start_matches('#').trim();
    if t.is_empty() {
        "阶段摘要".to_string()
    } else {
        t.to_string()
    }
}

pub fn section_marker(title: &str) -> String {
    format!("## {}", normalize_title(title))
}

pub fn state_file_path(path: &Path, args: &GovArgs) -> PathBuf {
    if let Some(sf) = &args.state_file {
        return resolve_abs(&expand_path(sf));
    }
    path.parent()
        .unwrap_or_else(|| Path::new("."))
        .join(".context-govern-state.json")
}

pub fn load_growth_state(state_path: &Path) -> Option<Value> {
    let text = fs::read_to_string(state_path).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    if v.is_object() {
        Some(v)
    } else {
        None
    }
}

pub fn session_model_name(transcript_path: &Path) -> Option<String> {
    let cfg_path = transcript_path.parent()?.join("config.json");
    let text = fs::read_to_string(cfg_path).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let model = v.get("model")?.as_str()?.trim();
    if model.is_empty() {
        None
    } else {
        Some(model.to_string())
    }
}

pub fn save_growth_state(
    state_path: &Path,
    chars: i64,
    context_tokens: Option<i64>,
    window_tokens: Option<i64>,
    tier: Option<&str>,
    model: Option<&str>,
) {
    let mut state: Map<String, Value> = load_growth_state(state_path)
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    state.insert("last_output_chars".to_string(), Value::from(chars));
    state.insert(
        "last_output_tokens".to_string(),
        Value::from(chars_to_tokens(chars)),
    );
    state.insert("updated_at".to_string(), Value::from(now_secs()));
    if let Some(t) = tier {
        if !t.is_empty() {
            state.insert("last_tier".to_string(), Value::from(t));
        }
    }
    if let Some(ct) = context_tokens {
        state.insert("last_context_tokens".to_string(), Value::from(ct));
    }
    if let Some(wt) = window_tokens {
        if wt > 0 {
            state.insert("last_context_window".to_string(), Value::from(wt));
        }
    }
    if let Some(m) = model {
        if !m.trim().is_empty() {
            state.insert("last_model".to_string(), Value::from(m.trim()));
        }
    }
    let text = pyjson::dumps(&Value::Object(state));
    let _ = at_core::tmpfile::atomic_write(state_path, text.as_bytes());
}
