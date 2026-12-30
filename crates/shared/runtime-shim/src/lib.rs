//! runtime-shim — bun / native 运行时 shim 的统一管理端。
//!
//! 与 `~/.agents/skills/bun-shim/scripts/{bun-shim,native-shim}.sh` 行为等价，
//! 保持 `# bun-shim:` / `# native-shim:` 标记和生成格式兼容，不触碰已生成产物。
//!
//! 用法: `atools runtime <bun|native> <add|remove|list|check> [args...]`

use at_core::pathutil;
use chrono::Local;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub const HELP: &str = "用法: atools runtime <bun|native> <add|remove|list|check> [args...]

管理 PATH 前置的运行时 shim（零改源码，删除 shim 即回滚）：

  add <name> <entry>   建立 shim（bun: 入口 JS；native: 原生可执行二进制）
  remove <name>        删除本工具生成的 shim（非本工具生成则拒绝）
  list                 列出当前 shim 目录内本工具生成的 shim
  check                检查 PATH 顺序能否遮蔽 ~/.bun/bin

环境变量:
  BUN_SHIM_DIR / NATIVE_SHIM_DIR   shim 目录（默认 $HOME/.local/bin）

退出码:
  0  成功
  1  参数/校验错误或非本工具生成的 shim
  2  子命令或类型错误
";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bun,
    Native,
}

impl Kind {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "bun" => Some(Self::Bun),
            "native" => Some(Self::Native),
            _ => None,
        }
    }

    fn mark(self) -> &'static str {
        match self {
            Self::Bun => "bun-shim",
            Self::Native => "native-shim",
        }
    }

    fn dir_env(self) -> &'static str {
        match self {
            Self::Bun => "BUN_SHIM_DIR",
            Self::Native => "NATIVE_SHIM_DIR",
        }
    }

    fn empty_list_msg(self, dir: &str) -> String {
        match self {
            Self::Bun => format!("(无 shim 位于 {dir})"),
            Self::Native => format!("(无 native shim 位于 {dir})"),
        }
    }

    /// add / remove 的归属判定：对齐原脚本（bun 用行首锚定，native 用子串匹配）。
    fn owns_line(self, line: &str) -> bool {
        match self {
            Self::Bun => line.starts_with("# bun-shim:"),
            Self::Native => line.contains("native-shim"),
        }
    }

    /// list 的归属判定：对齐原脚本的 `^# <MARK>:`。
    fn lists_line(self, line: &str) -> bool {
        let mark = self.mark();
        line.strip_prefix("# ").is_some_and(|rest| {
            rest.starts_with(mark) && rest.as_bytes().get(mark.len()) == Some(&b':')
        })
    }

    fn validate_entry(self, entry: &str) -> Result<(), String> {
        // 入口路径会写入生成脚本的注释与 exec 行，控制字符（含换行）会造成注入。
        if entry.bytes().any(|b| b.is_ascii_control()) {
            return Err("错误:入口路径含控制字符".to_string());
        }
        let p = Path::new(entry);
        if !p.is_file() {
            return Err(match self {
                Self::Bun => format!("错误:入口文件不存在: {entry}"),
                Self::Native => format!("错误:原生二进制不存在: {entry}"),
            });
        }
        if self == Self::Native {
            let executable = fs::metadata(p)
                .map(|m| m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false);
            if !executable {
                return Err(format!("错误:目标不可执行: {entry}"));
            }
        }
        Ok(())
    }

    fn render(self, name: &str, entry: &str, ts: &str) -> String {
        let arg = shell_arg(entry);
        match self {
            Self::Bun => format!(
                "#!/bin/sh\n\
                 # bun-shim: {name} — 强制用 bun 运行(零改源码);删除本文件即回滚到 node 运行时\n\
                 # 入口: {entry}\n\
                 # 生成: {ts}\n\
                 exec bun {arg} \"$@\"\n"
            ),
            Self::Native => format!(
                "#!/bin/sh\n\
                 # native-shim: {name} — 直调原生二进制,跳过 node/bun 包装器;删除本文件即回滚\n\
                 # 入口: {entry}\n\
                 # 生成: {ts}\n\
                 exec {arg} \"$@\"\n"
            ),
        }
    }

    fn add_ok_msg(self, path: &Path, entry: &str) -> String {
        match self {
            Self::Bun => format!("已建立 shim: {} -> bun {entry}", path.display()),
            Self::Native => format!("已建立 native shim: {} -> {entry}", path.display()),
        }
    }
}

/// 常规绝对路径保持与原脚本一致的双引号形态；含 shell 元字符时交给 shlex 安全引用。
fn shell_arg(s: &str) -> String {
    if s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_-./:@+=".contains(&b))
    {
        return format!("\"{s}\"");
    }
    shlex::try_quote(s)
        .map(|q| q.into_owned())
        .unwrap_or_else(|_| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")))
}

fn shim_dir(kind: Kind) -> PathBuf {
    if let Ok(v) = std::env::var(kind.dir_env()) {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    PathBuf::from(pathutil::home()).join(".local/bin")
}

/// 只读文件头最多 3 行：标记在第 1~2 行、入口在第 2~3 行，避免读整个大文件与子进程 grep。
fn read_header_from(file: &mut File) -> io::Result<String> {
    let mut reader = BufReader::new(file);
    let mut out = String::new();
    for _ in 0..3 {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        out.push_str(&line);
    }
    Ok(out)
}

fn read_header(path: &Path) -> Option<String> {
    read_header_from(&mut File::open(path).ok()?).ok()
}

fn header_owned_by(path: &Path, kind: Kind) -> bool {
    // 断链 symlink 无内容可验归属，按「已占用、非本工具产物」处理：
    // remove 借 symlink_metadata 找到它并允许删除以回滚，add 则拒绝覆盖。
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink() && !path.exists()) {
        return false;
    }
    read_header(path).is_some_and(|h| h.lines().any(|line| kind.owns_line(line)))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

fn cmd_add(kind: Kind, dir: &Path, args: &[String]) -> i32 {
    let (Some(name), Some(entry)) = (args.first(), args.get(1)) else {
        eprintln!("用法: atools runtime {} add <name> <entry>", kind.mark());
        return 1;
    };
    if !valid_name(name) {
        eprintln!("错误:非法 shim 名称: {name}");
        return 1;
    }
    if let Err(msg) = kind.validate_entry(entry) {
        eprintln!("{msg}");
        return 1;
    }
    if let Err(e) = fs::create_dir_all(dir) {
        eprintln!("错误:创建目录失败 {}: {e}", dir.display());
        return 1;
    }
    let path = dir.join(name);
    // symlink_metadata 不跟随链接：断链 symlink 也视作已占用，拒绝覆盖。
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            if !header_owned_by(&path, kind) {
                eprintln!(
                    "错误:{} 已存在且不是本工具生成的 shim,拒绝覆盖",
                    path.display()
                );
                return 1;
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            eprintln!("错误:检查 shim 失败 {}: {e}", path.display());
            return 1;
        }
    }
    let ts = Local::now().format("%Y-%m-%d %H:%M").to_string();
    let content = kind.render(name, entry, &ts);
    // 同目录临时文件 + 原子 rename：并发执行时不会读到半截 shim。
    let tmp_path = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    let write_result = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(content.as_bytes())?;
        let mut perms = file.metadata()?.permissions();
        perms.set_mode(0o755);
        file.set_permissions(perms)?;
        drop(file);
        fs::rename(&tmp_path, &path)
    })();
    if let Err(e) = write_result {
        let _ = fs::remove_file(&tmp_path);
        eprintln!("错误:写入 shim 失败 {}: {e}", path.display());
        return 1;
    }
    println!("{}", kind.add_ok_msg(&path, entry));
    0
}

fn cmd_remove(kind: Kind, dir: &Path, args: &[String]) -> i32 {
    let Some(name) = args.first() else {
        eprintln!("用法: atools runtime {} remove <name>", kind.mark());
        return 1;
    };
    if !valid_name(name) {
        eprintln!("错误:非法 shim 名称: {name}");
        return 1;
    }
    let path = dir.join(name);
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            println!("未找到: {}", path.display());
            return 0;
        }
        Err(e) => {
            eprintln!("错误:检查 shim 失败 {}: {e}", path.display());
            return 1;
        }
    };
    // 断链 symlink 无内容可验归属，仅允许删除它本身以回滚；其它归属判定照常。
    let broken_link = meta.file_type().is_symlink() && !path.exists();
    if !broken_link && !header_owned_by(&path, kind) {
        eprintln!("拒绝删除:{} 不是本工具生成的 shim", path.display());
        return 1;
    }
    if let Err(e) = fs::remove_file(&path) {
        eprintln!("错误:删除 shim 失败 {}: {e}", path.display());
        return 1;
    }
    println!("已删除 shim(回滚完成): {}", path.display());
    0
}

fn cmd_list(kind: Kind, dir: &Path) -> i32 {
    let Ok(entries) = fs::read_dir(dir) else {
        println!("{}", kind.empty_list_msg(&dir.display().to_string()));
        return 0;
    };
    let mut lines: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Some(header) = read_header(&path) else {
            continue;
        };
        if !header.lines().any(|line| kind.lists_line(line)) {
            continue;
        }
        let Some(entry_line) = header
            .lines()
            .find(|line| line.starts_with("# 入口: "))
            .map(|line| line.trim_start_matches("# 入口: "))
        else {
            continue;
        };
        lines.push(format!(
            "{}  ->  {}",
            entry.file_name().to_string_lossy(),
            entry_line
        ));
    }
    lines.sort();
    if lines.is_empty() {
        println!("{}", kind.empty_list_msg(&dir.display().to_string()));
    } else {
        for line in lines {
            println!("{line}");
        }
    }
    0
}

fn cmd_check(dir: &Path) -> i32 {
    let home = pathutil::home();
    let bun_dir = format!("{home}/.bun/bin");
    let dir_str = dir.display().to_string();
    let (mut shim_pos, mut bun_pos) = (None, None);
    if let Some(path) = std::env::var_os("PATH") {
        for (i, part) in std::env::split_paths(&path).enumerate() {
            let p = part.to_string_lossy();
            if shim_pos.is_none() && p == dir_str {
                shim_pos = Some(i + 1);
            }
            if bun_pos.is_none() && p == bun_dir {
                bun_pos = Some(i + 1);
            }
            if shim_pos.is_some() && bun_pos.is_some() {
                break;
            }
        }
    }
    println!(
        "shim 目录 {} 位于 PATH 第 {} 位",
        dir_str,
        shim_pos.map_or_else(|| "未找到".to_string(), |p| p.to_string())
    );
    println!(
        "bun  目录 {} 位于 PATH 第 {} 位",
        bun_dir,
        bun_pos.map_or_else(|| "未找到".to_string(), |p| p.to_string())
    );
    if let (Some(s), Some(b)) = (shim_pos, bun_pos) {
        if s < b {
            println!("结论:顺序正确,shim 能遮蔽 ~/.bun/bin 的 symlink");
            return 0;
        }
    }
    eprintln!("结论:顺序不满足遮蔽条件,shim 不会生效");
    1
}

pub fn run(args: &[String]) -> i32 {
    if args
        .first()
        .is_some_and(|s| matches!(s.as_str(), "-h" | "--help" | "help"))
        || args
            .get(1)
            .is_some_and(|s| matches!(s.as_str(), "-h" | "--help" | "help"))
    {
        print!("{HELP}");
        return 0;
    }
    let Some(kind) = args.first().and_then(|s| Kind::parse(s)) else {
        eprintln!("atools runtime: 需要指定类型 bun|native (try --help)");
        return 2;
    };
    let Some(cmd) = args.get(1).map(|s| s.as_str()) else {
        eprintln!("atools runtime: missing command (add|remove|list|check)");
        return 2;
    };
    let dir = shim_dir(kind);
    let rest = &args[2..];
    match cmd {
        "add" => cmd_add(kind, &dir, rest),
        "remove" => cmd_remove(kind, &dir, rest),
        "list" => cmd_list(kind, &dir),
        "check" => cmd_check(&dir),
        other => {
            eprintln!("atools runtime: unknown command {other:?}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!("atools-runtime-shim-{tag}-{nanos}"));
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn render_matches_original_format() {
        let bun = Kind::Bun.render("cmd", "/tmp/entry.mjs", "2026-12-25 10:00");
        assert_eq!(
            bun,
            "#!/bin/sh\n\
             # bun-shim: cmd — 强制用 bun 运行(零改源码);删除本文件即回滚到 node 运行时\n\
             # 入口: /tmp/entry.mjs\n\
             # 生成: 2026-12-25 10:00\n\
             exec bun \"/tmp/entry.mjs\" \"$@\"\n"
        );
        let native = Kind::Native.render("codex", "/tmp/codex", "2026-12-25 10:00");
        assert!(native.contains("# native-shim: codex — "));
        assert!(native.contains("exec \"/tmp/codex\" \"$@\"\n"));
    }

    #[test]
    fn shell_arg_quotes_metacharacters() {
        assert_eq!(shell_arg("/a/b-c.mjs"), "\"/a/b-c.mjs\"");
        assert_eq!(shell_arg("/a/b c.mjs"), "'/a/b c.mjs'");
    }

    #[test]
    fn add_list_remove_roundtrip() {
        let root = tmp_dir("roundtrip");
        let entry = root.join("entry.mjs");
        fs::write(&entry, "").unwrap();
        let dir = root.join("shims");
        let args = vec!["demo".to_string(), entry.display().to_string()];
        assert_eq!(cmd_add(Kind::Bun, &dir, &args), 0);
        assert_eq!(cmd_list(Kind::Bun, &dir), 0);
        assert_eq!(cmd_list(Kind::Native, &dir), 0);
        assert_eq!(cmd_remove(Kind::Bun, &dir, &["demo".to_string()]), 0);
        assert_eq!(cmd_remove(Kind::Bun, &dir, &["demo".to_string()]), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn list_recognizes_marker_after_shebang() {
        let root = tmp_dir("shebang");
        let path = root.join("demo");
        fs::write(
            &path,
            "#!/bin/sh\n# bun-shim: demo — x\n# 入口: /tmp/x.js\n# 生成: 2026-01-01 00:00\nexec bun \"/tmp/x.js\" \"$@\"\n",
        )
        .unwrap();
        assert_eq!(cmd_list(Kind::Bun, &root), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn add_writes_executable_and_rejects_unsafe_names() {
        let root = tmp_dir("atomic");
        let entry = root.join("entry.mjs");
        fs::write(&entry, "").unwrap();
        for bad in ["bad/name", ".hidden", "with space", ""] {
            assert_eq!(
                cmd_add(Kind::Bun, &root, &[bad.into(), entry.display().to_string()]),
                1
            );
        }
        assert_eq!(
            cmd_add(
                Kind::Bun,
                &root,
                &["demo".into(), entry.display().to_string()]
            ),
            0
        );
        let mode = fs::metadata(root.join("demo"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
        assert!(fs::read_dir(&root)
            .unwrap()
            .flatten()
            .all(|e| !e.file_name().to_string_lossy().starts_with(".demo.tmp")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn validates_entry_and_name() {
        assert_eq!(
            Kind::Bun.validate_entry("/tmp/a\nb.js"),
            Err("错误:入口路径含控制字符".to_string())
        );
        let root = tmp_dir("validate");
        assert_eq!(
            cmd_add(Kind::Bun, &root, &["..".into(), "/tmp/x".into()]),
            1
        );
        assert_eq!(cmd_remove(Kind::Bun, &root, &["..".into()]), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn refuses_foreign_shim() {
        let root = tmp_dir("foreign");
        fs::create_dir_all(&root).unwrap();
        let foreign = root.join("other");
        fs::write(&foreign, "#!/bin/sh\necho hi\n").unwrap();
        let entry = root.join("entry.mjs");
        fs::write(&entry, "").unwrap();
        assert_eq!(
            cmd_add(
                Kind::Bun,
                &root,
                &["other".to_string(), entry.display().to_string()]
            ),
            1
        );
        assert_eq!(cmd_remove(Kind::Bun, &root, &["other".to_string()]), 1);
        fs::remove_dir_all(root).unwrap();
    }
}
