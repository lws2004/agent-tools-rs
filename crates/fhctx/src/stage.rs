//! 调用者 cwd 上下文辅助与外部文件路径暂存。

use super::*;
pub(super) fn caller_pwd() -> String {
    env::var("FHCTX_CALLER_PWD").unwrap_or_else(|_| {
        env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| env::var("HOME").unwrap_or_default())
    })
}

/// 等价 bash `printf 'cd %q && ' "$pwd"`：用单引号转义，保留可移植性。
pub(super) fn shell_cd_prefix(pwd: &str) -> String {
    format!("cd {} && ", at_core::shlex::quote(pwd))
}

pub(super) fn with_cwd(prefix: &str, code: &str) -> String {
    format!("{prefix}{code}")
}

pub(super) fn read_stdin_code() -> String {
    let mut buf = Vec::new();
    if io::stdin().read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let s = String::from_utf8_lossy(&buf).into_owned();
    s.trim_end_matches('\n').to_string()
}

pub(super) fn with_bridged_cwd(args: &str, cwd: &str) -> String {
    let mut v: Value = match serde_json::from_str(args) {
        Ok(v) => v,
        Err(_) => return args.to_string(),
    };
    if let Some(obj) = v.as_object_mut() {
        obj.insert("_cwd".to_string(), json!(cwd));
    }
    serde_json::to_string(&v).unwrap_or_else(|_| args.to_string())
}

pub(super) fn metadata_mtime(p: &Path) -> u64 {
    fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(clippy::excessive_nesting)]
pub(super) fn stage_external_file(path: &str) -> String {
    if !path.starts_with('/') || path.starts_with("/Users/lanws/") {
        return path.to_string();
    }
    let src = PathBuf::from(path);
    if !src.is_file() {
        return path.to_string();
    }
    let session = env::var("FREEHAND_SESSION").unwrap_or_default();
    let workspace = env::var("FHCTX_STAGE_DIR").unwrap_or_else(|_| {
        let s = Path::new(&session);
        if !session.is_empty()
            && s.parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                == Some("sessions")
        {
            at_core::pathutil::home_dir()
                .join(".freehand/workspaces")
                .join(s.file_name().unwrap_or_default())
                .to_string_lossy()
                .into_owned()
        } else {
            session
        }
    });
    let workspace = if workspace.is_empty() {
        env::var("PWD")
            .ok()
            .or_else(|| {
                env::current_dir()
                    .ok()
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| {
                at_core::pathutil::home_dir()
                    .join(".freehand/sessions")
                    .to_string_lossy()
                    .into_owned()
            })
    } else {
        workspace
    };
    let root = PathBuf::from(workspace).join(".fhctx-external");
    if let Ok(entries) = fs::read_dir(&root) {
        let cutoff = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64() - 24.0 * 60.0 * 60.0)
            .unwrap_or(0.0);
        for e in entries.flatten() {
            if let Ok(meta) = e.metadata() {
                if meta.is_file() {
                    if let Ok(t) = meta.modified() {
                        let secs = t
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_secs_f64())
                            .unwrap_or(0.0);
                        if secs < cutoff {
                            let _ = fs::remove_file(e.path());
                        }
                    }
                }
            }
        }
    }
    if fs::create_dir_all(&root).is_err() {
        return path.to_string();
    }
    let abs = src.canonicalize().unwrap_or(src.clone());
    let mut hasher = Sha256::new();
    hasher.update(abs.to_string_lossy().as_bytes());
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        .chars()
        .take(16)
        .collect();
    let name = src.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let target = root.join(format!("{digest}-{name}"));
    if fs::copy(&src, &target).is_err() {
        return path.to_string();
    }
    target.to_string_lossy().into_owned()
}
