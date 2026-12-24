#!/usr/bin/env bash
# rtk-shim: freehand bash 会话内把高频只读命令自动改写为 rtk 等价命令。
# 仅 FREEHAND_SESSION 下 source；find/grep 等价改写已由全局 PATH shim 统一承担。
# 退出码契约(rtk rewrite)：0/3=有改写(0 自动放行/3 需宿主批准，此处均采纳改写)，
# 1=无改写、2=deny → 回落系统原生命令。
# 只包裹只读命令/子命令；写操作(git add/commit/push 等)一律回落，避免干扰提交流程。

_rtk_rewrite_or_native() {
  local orig_cmd="$1"; shift
  local rewritten rc
  rewritten=$(rtk rewrite -- "$orig_cmd" 2>/dev/null) || true; rc=$?
  if { [ "$rc" -eq 0 ] || [ "$rc" -eq 3 ]; } && [ -n "$rewritten" ]; then
    # 改写结果以 rtk 开头，eval 执行不会再触发本 shim(无递归)。
    eval "$rewritten"
    return $?
  fi
  command "$@"
}

rg()  { _rtk_rewrite_or_native "rg $(printf '%q ' "$@")" rg "$@"; }
ls()  { _rtk_rewrite_or_native "ls $(printf '%q ' "$@")" ls "$@"; }
cat() {
  # 无参数的 cat（如 cat > file <<EOF / cat < file）由 shell 重定向提供数据，
  # rewrite 会误改成 rtk read ''；直接回落原生 cat。
  if [ "$#" -eq 0 ]; then command cat "$@"; return $?; fi
  _rtk_rewrite_or_native "cat $(printf '%q ' "$@")" cat "$@"
}

# git 只包裹只读子命令；其余(含 add/commit/push 与无子命令)原样回落。
git() {
  local sub="${1:-}"
  case "$sub" in
    status|log|diff|show|blame|ls-files|ls-tree|shortlog|reflog|whatchanged|describe|grep|branch|tag|remote)
      _rtk_rewrite_or_native "git $(printf '%q ' "$@")" git "$@"
      ;;
    *)
      command git "$@"
      ;;
  esac
}
