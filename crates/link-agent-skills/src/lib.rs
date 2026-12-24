//! link-agent-skills — 把 ~/.agents/skills 的技能同步为各 agent 用户级技能目录的相对软链。
//!
//! 与 ~/.agents/scripts/link-agent-skills.sh 行为等价（freehand client）：
//!   - 目标已有同名实体目录 → 跳过，绝不覆盖
//!   - 目标指向其它位置的软链 → 默认跳过，--force 才改
//!   - 每个 client 有各自默认排除表（freehand: lark-*）

use at_core::pathutil;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const USAGE: &str = "  把 ~/.agents/skills 的技能同步为各 agent 用户级技能目录的相对软链。

  用法:
    link-agent-skills.sh                    默认同步 freehand
    link-agent-skills.sh --client freehand  指定目标客户端(当前仅支持 freehand)
    link-agent-skills.sh --dry-run          只报告, 不改动
    link-agent-skills.sh --exclude 'lark-*' 追加排除模式(逗号分隔 glob, 可多次)
    link-agent-skills.sh --only 'lark*'     只处理匹配的技能(逗号分隔 glob)
    link-agent-skills.sh --no-prune         不清理旧链接
    link-agent-skills.sh --force            目标指向别处时改指向本脚本源(默认跳过)
";

pub fn run(args: &[String]) -> i32 {
    let mut out = std::io::stdout();
    let mut err = std::io::stderr();
    run_with(args, &mut out, &mut err)
}

fn matches(name: &str, comma_list: &str) -> bool {
    for raw in comma_list.split(',') {
        let pat = raw.trim();
        if pat.is_empty() {
            continue;
        }
        if let Ok(p) = glob::Pattern::new(pat) {
            if p.matches(name) {
                return true;
            }
        }
    }
    false
}

fn symlink_force(target: &Path, link_value: &str) -> std::io::Result<()> {
    if std::fs::symlink_metadata(target).is_ok() {
        let _ = std::fs::remove_file(target);
    }
    std::os::unix::fs::symlink(link_value, target)
}

fn sorted_dir_entries(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.flatten() {
            out.push(entry.path());
        }
    }
    out.sort();
    out
}

pub fn run_with(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let mut client = "freehand".to_string();
    let mut dry = false;
    let mut prune = true;
    let mut force = false;
    let mut extra_excludes = String::new();
    let mut only = String::new();

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--client" => {
                if i + 1 >= args.len() {
                    let _ = writeln!(err, "--client 需要名称");
                    return 2;
                }
                client = args[i + 1].clone();
                i += 2;
            }
            "--dry-run" => {
                dry = true;
                i += 1;
            }
            "--no-prune" => {
                prune = false;
                i += 1;
            }
            "--force" => {
                force = true;
                i += 1;
            }
            "--exclude" => {
                if i + 1 >= args.len() {
                    let _ = writeln!(err, "--exclude 需要模式");
                    return 2;
                }
                if !extra_excludes.is_empty() {
                    extra_excludes.push(',');
                }
                extra_excludes.push_str(&args[i + 1]);
                i += 2;
            }
            "--only" => {
                if i + 1 >= args.len() {
                    let _ = writeln!(err, "--only 需要模式");
                    return 2;
                }
                only = args[i + 1].clone();
                i += 2;
            }
            "-h" | "--help" => {
                let _ = write!(out, "{}", USAGE);
                return 0;
            }
            other => {
                let _ = writeln!(err, "未知参数: {}", other);
                let _ = write!(err, "{}", USAGE);
                return 2;
            }
        }
    }

    let home = pathutil::home();
    let fh_home = std::env::var("FREEHAND_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{}/.freehand", home));
    let dst = if client == "freehand" {
        format!("{}/skills", fh_home)
    } else {
        let _ = writeln!(err, "不支持的 client: {} (supported: freehand)", client);
        return 2;
    };
    let default_excludes = if client == "freehand" { "lark-*" } else { "" };
    let excludes = if extra_excludes.is_empty() {
        default_excludes.to_string()
    } else {
        format!("{},{}", default_excludes, extra_excludes)
    };
    let src = format!("{}/.agents/skills", home);
    if !Path::new(&src).is_dir() {
        let _ = writeln!(err, "源目录不存在: {}", src);
        return 1;
    }
    if let Err(e) = std::fs::create_dir_all(&dst) {
        let _ = writeln!(err, "{}", e);
        return 1;
    }

    let rel_prefix = if dst.starts_with(&format!("{}/.", home)) && dst.ends_with("/skills") {
        "../../.agents/skills".to_string()
    } else {
        src.clone()
    };

    let mut added = 0usize;
    let mut refreshed = 0usize;
    let mut skipped = 0usize;
    let mut pruned = 0usize;
    let mut problems: Vec<String> = Vec::new();

    for d in sorted_dir_entries(Path::new(&src)) {
        if !d.join("SKILL.md").is_file() {
            continue;
        }
        let name = match d.file_name() {
            Some(n) => n.to_string_lossy().into_owned(),
            None => continue,
        };
        if !only.is_empty() && !matches(&name, &only) {
            continue;
        }
        if matches(&name, &excludes) {
            continue;
        }
        let target = Path::new(&dst).join(&name);
        let link_value = format!("{}/{}", rel_prefix, name);
        let meta = std::fs::symlink_metadata(&target);
        if let Ok(m) = &meta {
            if m.file_type().is_symlink() {
                let cur = std::fs::read_link(&target)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if cur == link_value {
                    if dry {
                        let _ = writeln!(out, "保持  {}", name);
                    }
                    continue;
                }
                if !force {
                    let _ = writeln!(out, "跳过  {} (已有软链指向 {})", name, cur);
                    problems.push(format!("{}: 软链指向别处 {}", name, cur));
                    skipped += 1;
                    continue;
                }
                if !dry {
                    let _ = symlink_force(&target, &link_value);
                }
                let _ = writeln!(out, "改写  {} -> {}", name, link_value);
                refreshed += 1;
                continue;
            }
            let _ = writeln!(
                out,
                "跳过  {} (已有实体目录/文件, 保留 agent 自身技能)",
                name
            );
            skipped += 1;
            continue;
        }
        if !dry {
            let _ = symlink_force(&target, &link_value);
        }
        let _ = writeln!(out, "链接  {} -> {}", name, link_value);
        added += 1;
    }

    if prune {
        for l in sorted_dir_entries(Path::new(&dst)) {
            let meta = match std::fs::symlink_metadata(&l) {
                Ok(m) => m,
                Err(_) => continue,
            };
            if !meta.file_type().is_symlink() {
                continue;
            }
            let name = match l.file_name() {
                Some(n) => n.to_string_lossy().into_owned(),
                None => continue,
            };
            let cur = std::fs::read_link(&l)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let prefix_rel = format!("{}/", rel_prefix);
            let prefix_src = format!("{}/", src);
            if !cur.starts_with(&prefix_rel) && !cur.starts_with(&prefix_src) {
                continue;
            }
            let src_has = Path::new(&src).join(&name).join("SKILL.md").is_file();
            if !src_has || matches(&name, &excludes) {
                if !dry {
                    let _ = std::fs::remove_file(&l);
                }
                let _ = writeln!(out, "清理  {}", name);
                pruned += 1;
                continue;
            }
            if !only.is_empty() && !matches(&name, &only) {
                if !dry {
                    let _ = std::fs::remove_file(&l);
                }
                let _ = writeln!(out, "清理  {} (不在 --only 范围)", name);
                pruned += 1;
            }
        }
    }

    let _ = writeln!(out);
    let _ = writeln!(out, "client={}  源 {} -> 目标 {}", client, src, dst);
    let suffix = if dry { " (dry-run, 未改动)" } else { "" };
    let _ = writeln!(
        out,
        "新增 {}, 改写 {}, 跳过 {}, 清理 {}{}",
        added, refreshed, skipped, pruned, suffix
    );
    if !problems.is_empty() {
        let _ = writeln!(out, "待人工确认:");
        for p in &problems {
            let _ = writeln!(out, "  - {}", p);
        }
    }
    0
}
