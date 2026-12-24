//! find-delete-run — 执行 bfs 的 find -delete，并对齐 macOS find 的退出码。
//!
//! macOS find 在 -delete 失败（权限不足、目录非空）时仍退出 0，而 bfs/GNU find
//! 退出 1；遍历错误（路径不存在、目录不可读）两边都退出 1。本包装先直接跑 bfs；
//! 仅在退出码为 1 且命令行含 -delete 时，用 -true 替换 -delete 再跑一次只读探测
//! （加 -depth 对应 -delete 隐含的深度优先），探测通过说明只有删除失败，返回 0。

use std::process::{Command, Stdio};

const SIDE_EFFECT_ACTIONS: &[&str] = &[
    "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls", "-quit",
];

pub const USAGE: &str = "用法: find-delete-run <bfs 参数...>
执行 bfs，并在 -delete 失败时按 macOS find 的语义归一化退出码。
仅供 find-to-bfs 改写调用；环境变量 BFS_BIN 可覆盖 bfs 可执行文件（默认 bfs）。
";

fn bfs_bin() -> String {
    std::env::var("BFS_BIN").unwrap_or_else(|_| "bfs".to_string())
}

fn status_code(status: std::io::Result<std::process::ExitStatus>) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    match status {
        Ok(st) => match st.code() {
            Some(c) => c,
            None => match st.signal() {
                Some(sig) => 128 + sig,
                None => 1,
            },
        },
        Err(e) => {
            eprintln!("find-delete-run: {}: {}", bfs_bin(), e);
            1
        }
    }
}

pub fn run(argv: &[String]) -> i32 {
    if argv.len() == 1 && (argv[0] == "-h" || argv[0] == "--help") {
        print!("{}", USAGE);
        return 0;
    }
    let bfs = bfs_bin();
    let has_delete = argv.iter().any(|t| t == "-delete");
    let has_side_effect = argv
        .iter()
        .any(|t| SIDE_EFFECT_ACTIONS.contains(&t.as_str()));
    if !has_delete || has_side_effect {
        let st = Command::new(&bfs).args(argv).status();
        return status_code(st);
    }
    let rc = status_code(Command::new(&bfs).args(argv).status());
    if rc != 1 {
        return rc;
    }
    let probe: Vec<String> = argv
        .iter()
        .map(|t| {
            if t == "-delete" {
                "-true".to_string()
            } else {
                t.clone()
            }
        })
        .collect();
    let mut probe_args: Vec<String> = vec!["-depth".to_string()];
    probe_args.extend(probe);
    let probe_status = Command::new(&bfs)
        .args(&probe_args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if status_code(probe_status) == 0 {
        0
    } else {
        1
    }
}
