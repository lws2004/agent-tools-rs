//! on_session_start 自动投影入口（原 fh-hook-skill-autolink，并入 link-agent-skills）：自动同步 ~/.agents/skills 新技能。
//!
//! 复用 link-agent-skills（SSOT）；快速路径：源技能集合与目标软链集合都不变则跳过。
//! 用集合签名而非 mtime（秒级粒度在同秒增删时会漏）。幂等、静默、异常不阻断会话。

use at_core::pathutil;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

fn home() -> PathBuf {
    PathBuf::from(pathutil::home())
}

fn src_dir() -> PathBuf {
    home().join(".agents/skills")
}

fn dst_dir() -> PathBuf {
    home().join(".freehand/skills")
}

fn state_path() -> PathBuf {
    home().join(".freehand/state/skill-autolink.sig")
}

fn log_path() -> PathBuf {
    home().join(".freehand/logs/skill-autolink.log")
}

fn sig() -> Result<String, String> {
    let src = src_dir();
    let dst = dst_dir();
    let mut src_names: Vec<String> = Vec::new();
    let rd = std::fs::read_dir(&src).map_err(|e| format!("{}: {}", src.display(), e))?;
    for entry in rd.flatten() {
        let p = entry.path();
        if p.join("SKILL.md").is_file() {
            src_names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    src_names.sort();
    let mut dst_names: Vec<String> = Vec::new();
    let rd = std::fs::read_dir(&dst).map_err(|e| format!("{}: {}", dst.display(), e))?;
    for entry in rd.flatten() {
        let p = entry.path();
        if std::fs::symlink_metadata(&p)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            dst_names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    dst_names.sort();
    let joined = format!("{}\u{0}{}", src_names.join("\n"), dst_names.join("\n"));
    let digest = Sha256::digest(joined.as_bytes());
    Ok(digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>())
}

fn append_log(line: &str) {
    let p = log_path();
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&p)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

pub const HELP: &str = "用法: atools hook skill-autolink

投影 ~/.agents/skills 到 ~/.freehand/skills（幂等、静默）；从 stdin 读 JSON 事件。

退出码:
  0  成功（异常亦不阻断会话）
";

pub fn run(args: &[String]) -> i32 {
    if args
        .first()
        .is_some_and(|a| a == "-h" || a == "--help" || a == "help")
    {
        print!("{HELP}");
        return 0;
    }
    if let Some(other) = args.first() {
        eprintln!("atools hook skill-autolink: unknown argument {other:?} (try --help)");
        return 2;
    }
    let cur = match sig() {
        Ok(s) => s,
        Err(e) => {
            append_log(&format!("--- error --- {}\n", e));
            return 0;
        }
    };
    let last = std::fs::read_to_string(state_path())
        .ok()
        .map(|s| s.trim().to_string());
    if last.as_deref() == Some(cur.as_str()) {
        return 0;
    }
    let mut out_buf: Vec<u8> = Vec::new();
    let mut err_buf: Vec<u8> = Vec::new();
    let args: Vec<String> = vec!["--client".to_string(), "freehand".to_string()];
    let _ = crate::run_with(&args, &mut out_buf, &mut err_buf);
    if let Ok(new_sig) = sig() {
        if let Some(parent) = state_path().parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(state_path(), new_sig);
    }
    append_log(&format!(
        "--- sync ---\n{}{}\n",
        String::from_utf8_lossy(&out_buf),
        String::from_utf8_lossy(&err_buf)
    ));
    0
}
