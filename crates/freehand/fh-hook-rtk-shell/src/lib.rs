//! hook-rtk-shell — 生成 freehand bash 会话内的 rtk 改写 shell function。
//!
//! 与 `~/.freehand/shell/rtk-shim.sh` 语义等价，由 `eval "$(atools fh hook rtk-shell)"` 加载；
//! 修复原脚本 `|| true; rc=$?` 导致退出码恒为 0 的契约缺陷（rtk rewrite 的 2=deny 必须回落原生）。

pub const HELP: &str = "用法: atools fh hook rtk-shell

输出 rtk 改写 shell function 到 stdout，供 FREEHAND_SESSION 下 eval 加载：
  eval \"$(atools fh hook rtk-shell)\"

rtk rewrite 退出码契约：0/3 采纳改写，1/2 回落原生命令。

退出码:
  0  成功
  2  参数错误
";

/// 生成的 shell function；热路径仅一次 `rtk rewrite` 调用，无额外子进程。
pub const SCRIPT: &str = r#"#!/usr/bin/env bash
# rtk-shell: freehand bash 会话内把高频只读命令自动改写为 rtk 等价命令。
# 由 `eval "$(atools fh hook rtk-shell)"` 仅在 FREEHAND_SESSION 下加载；
# find/grep 等价改写已由全局 PATH shim 统一承担。
# 退出码契约(rtk rewrite)：0/3=有改写(0 自动放行/3 需宿主批准，此处均采纳改写)，
# 1=无改写、2=deny → 回落系统原生命令。
# 只包裹只读命令/子命令；写操作(git add/commit/push 等)一律回落，避免干扰提交流程。

_rtk_rewrite_or_native() {
  local orig_cmd="$1"; shift
  local rewritten rc
  if rewritten=$(rtk rewrite -- "$orig_cmd" 2>/dev/null); then
    rc=0
  else
    rc=$?
  fi
  if { [ "$rc" -eq 0 ] || [ "$rc" -eq 3 ]; } && [ -n "$rewritten" ]; then
    case "$rewritten" in
      rtk|'rtk '*)
        # 改写结果以 rtk 开头，eval 执行不会再触发本 shim(无递归)。
        eval "$rewritten"
        return $?
        ;;
    esac
  fi
  command "$@"
}

# bash 的 printf '%q ' 在零参数时仍输出一个空串 ''，会拼出 `rg ''` / `ls ''`，
# 经 rewrite 转发成 `rtk rg ''` 报空路径；无参数命令没有可改写内容，直接回落原生。
# 命令串拼接：bash 的 printf '%q ' 在零参数时仍输出一个空串 ''，
# 直接 "cmd $(printf '%q ' "$@")" 会把无参命令变成 `cmd ''`（rtk ls '' 报空路径）。
# 用 ${1+…} 仅在确有参数时追加；无参保持 `cmd`，改写与否交给 rtk rewrite 判定。
rg()  { _rtk_rewrite_or_native "rg${1+ $(printf '%q ' "$@")}" rg "$@"; }
ls()  { _rtk_rewrite_or_native "ls${1+ $(printf '%q ' "$@")}" ls "$@"; }
cat() {
  # 无参数的 cat（如 cat > file <<EOF / cat < file）由 shell 重定向提供数据，
  # 无参时直接回落原生 cat，避免改写偏离读 stdin 语义。
  if [ "$#" -eq 0 ]; then command cat "$@"; return $?; fi
  _rtk_rewrite_or_native "cat${1+ $(printf '%q ' "$@")}" cat "$@"
}

# git 只包裹只读子命令；其余(含 add/commit/push 与无子命令)原样回落。
git() {
  local sub="${1:-}"
  case "$sub" in
    status|log|diff|show|blame|ls-files|ls-tree|shortlog|reflog|whatchanged|describe|grep|branch|tag|remote)
      _rtk_rewrite_or_native "git${1+ $(printf '%q ' "$@")}" git "$@"
      ;;
    *)
      command git "$@"
      ;;
  esac
}
"#;

pub fn run(args: &[String]) -> i32 {
    match args.first().map(|s| s.as_str()) {
        None => {
            print!("{SCRIPT}");
            0
        }
        Some("-h") | Some("--help") | Some("help") => {
            print!("{HELP}");
            0
        }
        Some(other) => {
            eprintln!("atools fh hook rtk-shell: unknown argument {other:?} (try --help)");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_sources_cleanly_in_bash() {
        let out = std::process::Command::new("bash")
            .args(["-n", "-c", SCRIPT])
            .status()
            .unwrap();
        assert!(out.success());
    }

    #[test]
    fn captures_rtk_exit_code() {
        assert!(SCRIPT.contains("else\n    rc=$?\n  fi"));
        assert!(!SCRIPT.contains("|| true; rc=$?"));
    }

    #[test]
    fn guards_against_recursive_rewrite() {
        assert!(SCRIPT.contains("case \"$rewritten\" in"));
        assert!(SCRIPT.contains("'rtk '*"));
    }

    #[test]
    fn cmd_string_omits_zero_arg_empty_token() {
        for cmd in ["rg", "ls", "cat", "git"] {
            let line = format!("{cmd}${{1+ $(printf '%q ' \"$@\")}}");
            assert!(SCRIPT.contains(&line), "missing guarded args for {cmd}");
            assert!(!SCRIPT.contains(&format!("\"{cmd} $(printf '%q ' \"$@\")\"")));
        }
    }
}
