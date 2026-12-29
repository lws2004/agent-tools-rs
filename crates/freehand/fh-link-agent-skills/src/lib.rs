//! link-agent-skills — 把 ~/.agents/skills 的技能同步为各 agent 用户级技能目录的相对软链。
//!
//! 替代已退役的 link-agent-skills.sh（ADR 0008），支持 freehand client：
//!   - 目标已有同名实体目录 → 跳过，绝不覆盖
//!   - 目标指向其它位置的软链 → 默认跳过，--force 才改
//!   - 每个 client 有各自默认排除表（freehand: lark-*）

pub mod autolink;

use at_core::pathutil;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const USAGE: &str = "用法: atools fh skills link [参数]

把 ~/.agents/skills 的技能同步为各 agent 用户级技能目录的相对软链。

参数:
  --client freehand      目标客户端（当前仅支持 freehand，默认 freehand）
  --dry-run              只报告，不改动
  --exclude 'lark-*'     追加排除模式（逗号分隔 glob，可多次）
  --only 'lark*'         只处理匹配的技能（逗号分隔 glob）
  --no-prune             不清理旧链接
  --force                目标指向别处时改指向本工具源（默认跳过）
  -h, --help             显示本帮助并退出 0

退出码:
  0  成功或显示帮助
  1  源目录不存在或创建目标目录失败
  2  参数错误或不支持的 client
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

/// 命令行选项（`--client` 默认 freehand，`--prune`/`--force` 默认关闭）。
struct Options {
    client: String,
    dry: bool,
    prune: bool,
    force: bool,
    extra_excludes: String,
    only: String,
}

/// 解析参数；返回 `Ok(None)` 表示已打印帮助并应退出 0。
fn parse_args(
    args: &[String],
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<Option<Options>, i32> {
    let mut opts = Options {
        client: "freehand".to_string(),
        dry: false,
        prune: true,
        force: false,
        extra_excludes: String::new(),
        only: String::new(),
    };
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--client" => {
                let Some(v) = args.get(i + 1) else {
                    let _ = writeln!(err, "--client 需要名称");
                    return Err(2);
                };
                opts.client = v.clone();
                i += 2;
            }
            "--dry-run" => {
                opts.dry = true;
                i += 1;
            }
            "--no-prune" => {
                opts.prune = false;
                i += 1;
            }
            "--force" => {
                opts.force = true;
                i += 1;
            }
            "--exclude" => {
                let Some(v) = args.get(i + 1) else {
                    let _ = writeln!(err, "--exclude 需要模式");
                    return Err(2);
                };
                if !opts.extra_excludes.is_empty() {
                    opts.extra_excludes.push(',');
                }
                opts.extra_excludes.push_str(v);
                i += 2;
            }
            "--only" => {
                let Some(v) = args.get(i + 1) else {
                    let _ = writeln!(err, "--only 需要模式");
                    return Err(2);
                };
                opts.only = v.clone();
                i += 2;
            }
            "-h" | "--help" => {
                let _ = write!(out, "{}", USAGE);
                return Ok(None);
            }
            other => {
                let _ = writeln!(err, "未知参数: {}", other);
                let _ = write!(err, "{}", USAGE);
                return Err(2);
            }
        }
    }
    Ok(Some(opts))
}

/// 源目录、目标目录、相对链接前缀与合并后的排除模式。
struct Paths {
    src: String,
    dst: String,
    rel_prefix: String,
    excludes: String,
}

fn resolve_paths(opts: &Options, err: &mut dyn Write) -> Result<Paths, i32> {
    let home = pathutil::home();
    let fh_home = std::env::var("FREEHAND_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{}/.freehand", home));
    if opts.client != "freehand" {
        let _ = writeln!(
            err,
            "不支持的 client: {} (supported: freehand)",
            opts.client
        );
        return Err(2);
    }
    let dst = format!("{}/skills", fh_home);
    let default_excludes = "lark-*";
    let excludes = if opts.extra_excludes.is_empty() {
        default_excludes.to_string()
    } else {
        format!("{},{}", default_excludes, opts.extra_excludes)
    };
    let src = format!("{}/.agents/skills", home);
    if !Path::new(&src).is_dir() {
        let _ = writeln!(err, "源目录不存在: {}", src);
        return Err(1);
    }
    if let Err(e) = std::fs::create_dir_all(&dst) {
        let _ = writeln!(err, "{}", e);
        return Err(1);
    }
    let rel_prefix = if dst.starts_with(&format!("{}/.", home)) && dst.ends_with("/skills") {
        "../../.agents/skills".to_string()
    } else {
        src.clone()
    };
    Ok(Paths {
        src,
        dst,
        rel_prefix,
        excludes,
    })
}

/// 单次同步的计数与待人工确认项。
#[derive(Default)]
struct Tally {
    added: usize,
    refreshed: usize,
    skipped: usize,
    pruned: usize,
    problems: Vec<String>,
}

/// 一次 run 的只读配置。
struct LinkCtx<'a> {
    src: &'a str,
    dst: &'a str,
    rel_prefix: &'a str,
    excludes: &'a str,
    only: &'a str,
    dry: bool,
    force: bool,
}

/// 处理一个源技能目录：建链、改写、或跳过。
fn link_one(dir: &Path, lc: &LinkCtx, out: &mut dyn Write, tally: &mut Tally) {
    if !dir.join("SKILL.md").is_file() {
        return;
    }
    let Some(name) = dir.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return;
    };
    if !lc.only.is_empty() && !matches(&name, lc.only) {
        return;
    }
    if matches(&name, lc.excludes) {
        return;
    }
    let target = Path::new(lc.dst).join(&name);
    let link_value = format!("{}/{}", lc.rel_prefix, name);
    if let Ok(m) = std::fs::symlink_metadata(&target) {
        if m.file_type().is_symlink() {
            let cur = std::fs::read_link(&target)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            if cur == link_value {
                if lc.dry {
                    let _ = writeln!(out, "保持  {}", name);
                }
                return;
            }
            if !lc.force {
                let _ = writeln!(out, "跳过  {} (已有软链指向 {})", name, cur);
                tally
                    .problems
                    .push(format!("{}: 软链指向别处 {}", name, cur));
                tally.skipped += 1;
                return;
            }
            if !lc.dry {
                let _ = symlink_force(&target, &link_value);
            }
            let _ = writeln!(out, "改写  {} -> {}", name, link_value);
            tally.refreshed += 1;
            return;
        }
        let _ = writeln!(
            out,
            "跳过  {} (已有实体目录/文件, 保留 agent 自身技能)",
            name
        );
        tally.skipped += 1;
        return;
    }
    if !lc.dry {
        let _ = symlink_force(&target, &link_value);
    }
    let _ = writeln!(out, "链接  {} -> {}", name, link_value);
    tally.added += 1;
}

/// 清理指向源目录但源已删除、被排除或不在 `--only` 范围内的旧软链。
fn prune_links(lc: &LinkCtx, out: &mut dyn Write, tally: &mut Tally) {
    for l in sorted_dir_entries(Path::new(lc.dst)) {
        let Ok(meta) = std::fs::symlink_metadata(&l) else {
            continue;
        };
        if !meta.file_type().is_symlink() {
            continue;
        }
        let Some(name) = l.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let cur = std::fs::read_link(&l)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let prefix_rel = format!("{}/", lc.rel_prefix);
        let prefix_src = format!("{}/", lc.src);
        if !cur.starts_with(&prefix_rel) && !cur.starts_with(&prefix_src) {
            continue;
        }
        let src_has = Path::new(lc.src).join(&name).join("SKILL.md").is_file();
        if !src_has || matches(&name, lc.excludes) {
            if !lc.dry {
                let _ = std::fs::remove_file(&l);
            }
            let _ = writeln!(out, "清理  {}", name);
            tally.pruned += 1;
            continue;
        }
        if !lc.only.is_empty() && !matches(&name, lc.only) {
            if !lc.dry {
                let _ = std::fs::remove_file(&l);
            }
            let _ = writeln!(out, "清理  {} (不在 --only 范围)", name);
            tally.pruned += 1;
        }
    }
}

fn print_summary(out: &mut dyn Write, opts: &Options, paths: &Paths, tally: &Tally) {
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "client={}  源 {} -> 目标 {}",
        opts.client, paths.src, paths.dst
    );
    let suffix = if opts.dry {
        " (dry-run, 未改动)"
    } else {
        ""
    };
    let _ = writeln!(
        out,
        "新增 {}, 改写 {}, 跳过 {}, 清理 {}{}",
        tally.added, tally.refreshed, tally.skipped, tally.pruned, suffix
    );
    if !tally.problems.is_empty() {
        let _ = writeln!(out, "待人工确认:");
        for p in &tally.problems {
            let _ = writeln!(out, "  - {}", p);
        }
    }
}

pub fn run_with(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let opts = match parse_args(args, out, err) {
        Ok(Some(o)) => o,
        Ok(None) => return 0,
        Err(code) => return code,
    };
    let paths = match resolve_paths(&opts, err) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let lc = LinkCtx {
        src: &paths.src,
        dst: &paths.dst,
        rel_prefix: &paths.rel_prefix,
        excludes: &paths.excludes,
        only: &opts.only,
        dry: opts.dry,
        force: opts.force,
    };
    let mut tally = Tally::default();
    for d in sorted_dir_entries(Path::new(&paths.src)) {
        link_one(&d, &lc, out, &mut tally);
    }
    if opts.prune {
        prune_links(&lc, out, &mut tally);
    }
    print_summary(out, &opts, &paths, &tally);
    0
}
