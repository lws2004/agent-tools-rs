#!/usr/bin/env bash
set -euo pipefail

USAGE=$(cat <<'USAGE_EOF'
用法: fhctx <命令> [参数]

经本地 context-mode 桥（in-process 引擎 + Unix socket 常驻）调用工具，单次约 0.2s。

命令:
  exec CODE [INTENT]       用 ctx_execute 执行代码并提取答案（默认 shell）
                           自动在调用者 cwd 执行，不受 MCP 后端固定 cwd 影响
  exec -l LANG CODE [INTENT]  指定语言（shell/python/javascript/typescript/powershell）
  file PATH [INTENT]       用 ctx_execute 分析大文件（自由摘要）
  cache KEY CODE [INTENT]  ctx_index 缓存：命中直接答，未命中执行后存（按 cwd 隔离）
  uncached CODE [INTENT]   跳过缓存，直接执行（默认 shell；同样自动切到调用者 cwd）
  batch CMD... -- QUERY... 用 ctx_batch 并行收集命令，并按 QUERY 检索匹配片段
                           每条命令自动在调用者 cwd 执行
  index PATH|URL|@content  用 ctx_index 建索引
  search QUERY...          用 ctx_search 检索已有索引和会话记录
  tools [TOOL]             列出 context-mode 工具或查看单个工具 schema
  selftest                 自检内置输出封装逻辑
  help                     打印本帮助

选项:
  -h, --help               打印本帮助并退出 0

示例:
  fhctx exec "git log --oneline -20" "列出最近提交主题"
  fhctx exec -l python 'import json
d={"x":1}
print(json.dumps(d))' "把多行代码当一个参数传"
  # 多行 CODE 首选 stdin（像 ctx_execute 一样自然，无需引号）：
  printf 'import json\nprint(json.dumps({"x":1}))\n' | fhctx exec -l python "意图"
  fhctx exec -l python "意图" <<HERE
  ... 多行代码 ...
  HERE
  printf 'echo multi\n' | fhctx uncached "意图"
  printf 'echo multi\n' | fhctx cache KEY "意图"
  # exec/uncached/cache 都支持 stdin 传 CODE；位置参数传多行仍需单引号包成单个参数
  fhctx file ./large.log "只提取错误堆栈、失败原因和结论"
  fhctx batch "npm test" "git status --short" -- "failed" "modified"
  fhctx index ./docs
  fhctx search "connection pool timeout" "retry policy"
提示: batch 的 QUERY 是检索词，不是问题；No hits 表示未命中。要自由摘要请用 exec/file。

退出码:
  0  成功或帮助
  1  参数错误
  2  MCP 调用失败
USAGE_EOF
)

usage() { printf '%s\n' "$USAGE"; }
die() { printf 'fhctx: %s\n' "$*" >&2; printf '%s\n' '运行 fhctx --help 查看用法。' >&2; exit 1; }

cleanup_external_stage() {
  python3 - <<'PY'
import os, time
from pathlib import Path

session = os.environ.get('FREEHAND_SESSION', '')
workspace = os.environ.get('FHCTX_STAGE_DIR')
if not workspace:
    if session and Path(session).parent.name == 'sessions':
        workspace = str(Path.home() / '.freehand' / 'workspaces' / Path(session).name)
    else:
        workspace = session or os.environ.get('PWD') or os.path.expanduser('~/.freehand/sessions')
root = Path(workspace) / '.fhctx-external'
if not root.is_dir():
    raise SystemExit(0)

cutoff = time.time() - 24 * 60 * 60
for child in root.iterdir():
    try:
        if child.is_file() and child.stat().st_mtime < cutoff:
            child.unlink(missing_ok=True)
    except OSError:
        pass
PY
}

stage_external_file() {
  cleanup_external_stage
  python3 - "$1" <<'PY'
import hashlib, os, shutil, sys
from pathlib import Path

path = sys.argv[1]
if not os.path.isabs(path) or path.startswith('/Users/lanws/'):
    print(path)
    raise SystemExit(0)
src = Path(path).expanduser()
if not src.is_file():
    print(path)
    raise SystemExit(0)
session = os.environ.get('FREEHAND_SESSION', '')
workspace = os.environ.get('FHCTX_STAGE_DIR')
if not workspace:
    if session and Path(session).parent.name == 'sessions':
        workspace = str(Path.home() / '.freehand' / 'workspaces' / Path(session).name)
    else:
        workspace = session or os.environ.get('PWD') or os.path.expanduser('~/.freehand/sessions')
target_root = Path(workspace) / '.fhctx-external'
target_root.mkdir(parents=True, exist_ok=True)
digest = hashlib.sha256(str(src.resolve()).encode('utf-8')).hexdigest()[:16]
target = target_root / f'{digest}-{src.name}'
shutil.copyfile(src, target)
print(target)
PY
}

# 本地桥的引擎按每次调用注入的 _cwd 建实例，projectKey 锚定到调用者 workspace 的 git 根。
# 每条命令同时加 cd 前缀（shell）并注入 _cwd，双保险：相对路径与索引归位都跟随调用者目录。
FHCTX_CALLER_PWD=${FHCTX_CALLER_PWD:-${PWD:-$HOME}}

shell_cd_prefix() {
  printf 'cd %q && ' "$FHCTX_CALLER_PWD"
}

with_cwd() {
  printf '%s%s' "$(shell_cd_prefix)" "$1"
}

print_cwd_prefix() { shell_cd_prefix; }

json_escape() {
  python3 - "$1" <<'PY'
import json,sys
print(json.dumps(sys.argv[1], ensure_ascii=False))
PY
}

# stdin 非 tty（管道/heredoc）时读入 CODE 到全局 STDIN_CODE；空则置空串回退位置参数。
STDIN_CODE=''
read_stdin_code() {
  STDIN_CODE=''
  if [ ! -t 0 ]; then
    STDIN_CODE=$(cat)
  fi
}

# 给 shell 代码加调用者 cwd 前缀；用 python 拼接，避免 sed 替换串里 && 被当"整个匹配"展开。
shell_code_json() {
  FHCTX_STDIN_CODE="$1" FHCTX_CD_PREFIX="$(shell_cd_prefix)" python3 - <<'PYEOF'
import json,os
print(json.dumps(os.environ['FHCTX_CD_PREFIX']+os.environ['FHCTX_STDIN_CODE'], ensure_ascii=False))
PYEOF
}

spill_filter() {
  python3 -c '
import sys, time
from pathlib import Path
cap = int(sys.argv[1])
tool = sys.argv[2]
raw = sys.stdin.buffer.read()
try:
    text = raw.decode("utf-8")
except UnicodeDecodeError:
    text = raw.decode("utf-8", errors="replace")
if len(raw) <= cap:
    sys.stdout.write(text)
    if text and not text.endswith("\n"):
        sys.stdout.write("\n")
    sys.exit(0)
head = text[:6000]
tail = text[-2000:] if len(text) > 8000 else ""
omitted = max(0, len(raw) - len(head.encode("utf-8", errors="replace")) - len(tail.encode("utf-8", errors="replace")))
spill_dir = Path("/tmp/fhctx-spill")
spill_dir.mkdir(parents=True, exist_ok=True)
spill = spill_dir / f"{tool}-{int(time.time()*1000)}.txt"
spill.write_text(text, encoding="utf-8")
lines = [
    f"[fhctx] Output was {len(raw)} bytes (limit {cap}); {omitted} bytes omitted from the middle.",
    f"Full output saved to {spill}.",
    f"Use `fhctx file {spill} \"extract only the relevant facts\"`; if repeated queries are needed, copy it into the worktree and run `fhctx index PATH`.",
    "",
    "--- head ---", head,
]
if tail:
    lines += ["", "--- tail ---", tail]
sys.stdout.write("\n".join(lines) + "\n")
' "$1" "$2"
}

fallback_hint() {
  printf '%s\n' 'fhctx: context-mode 工具本次不可用（桥未启动或 server 未配置）。不要反复重试 ctx_*；改用有界原生命令（fd/ugrep/rg/head/tail）并保持输出小。' >&2
}

call_fail() {
  local raw="$1"
  printf '%s\n' "$raw" >&2
  if printf '%s' "$raw" | grep -q 'outside the project'; then
    printf '%s\n' 'fhctx: 目标路径在 context-mode 工作区外；把文件先复制到当前工作区再调用 fhctx。' >&2
  fi
  # 桥/工具不可用（对齐 dsh-compact-governor 的 FALLBACK_ROUTING_TEXT）：别重试 ctx_*，
  # 改用有界原生命令。rc!=0 的错误（如 persistent server did not start）走这里。
  if printf '%s' "$raw" | grep -qiE 'did not start|persistent server|No MCP server|unknown tool|connection refused|not provided|MCP server.*not'; then
    fallback_hint
  fi
}

# 通道常量唯一来源: 本 skill 的 scripts/wrapper info（后端名/hub server/工具前缀）
_ctx_cache="${XDG_CACHE_HOME:-$HOME/.cache}/fhctx/context-mode-info.json"
_ctx_src1="$HOME/.config/magpie/library.json"
_ctx_src2="${FREEHAND_CONFIG:-$HOME/.freehand/config.json}"
if [ ! -s "$_ctx_cache" ] || [ "$_ctx_src1" -nt "$_ctx_cache" ] || [ "$_ctx_src2" -nt "$_ctx_cache" ]; then
  mkdir -p "${_ctx_cache%/*}"
  "$HOME/.freehand/skills/context-mode/scripts/wrapper" info > "$_ctx_cache" 2>/dev/null || rm -f "$_ctx_cache"
fi
_ctx_info=$(cat "$_ctx_cache" 2>/dev/null || true)
_ctx_sep=$(printf '\t')
_ctx_vars=$(printf '%s' "$_ctx_info" | jq -r --arg s "$_ctx_sep" '[(.hubServer//""), (.toolPrefix//""), (.backend//"")] | join($s)' 2>/dev/null || true)
CTX_HUB=${_ctx_vars%%"$_ctx_sep"*}
_ctx_rest=${_ctx_vars#*"$_ctx_sep"}
CTX_PREFIX=${_ctx_rest%%"$_ctx_sep"*}
CTX_BACKEND=${_ctx_rest#*"$_ctx_sep"}
[ -n "${CTX_HUB:-}" ] || CTX_HUB=context-mode
[ -n "${CTX_PREFIX:-}" ] || CTX_PREFIX=''
[ -n "${CTX_BACKEND:-}" ] || CTX_BACKEND=context-mode

call() {
  local tool="$1" args="$2" output raw rc
  raw=''
  set +e
  # 本地桥直接暴露裸名工具；注入 _cwd 让引擎按调用者目录归位 projectKey。
  local bridged
  bridged=$(jq -c --arg cwd "$FHCTX_CALLER_PWD" '. + {_cwd: $cwd}' <<< "$args")
  raw=$(freehand mcp call "$CTX_HUB" "$tool" "$bridged" 2>&1)
  rc=$?
  set -e
  if [ "$rc" -ne 0 ]; then
    call_fail "$raw"
    return 2
  fi
  # 桥/工具不可用时给降级指引（对齐 dsh-compact-governor 的 FALLBACK_ROUTING_TEXT）：
  # freehand 的 mcp call 失败仍返回 exit 0，故按错误文本判定，不靠 rc。
  if printf '%s' "$raw" | grep -qiE 'No MCP server|unknown tool|connection refused|not provided|MCP server.*not|did not start|persistent server.*not|server.*not start'; then
    fallback_hint
  fi
  output=$(printf '%s\n' "$raw" | spill_filter "${FH_CTX_MAX_BYTES:-${FHCTX_MAX_BYTES:-40000}}" "$tool") || return 2
  if [ "$tool" = ctx_batch ] && printf '%s' "$output" | grep -qE '(^|[[:space:]])No hits\.'; then
    printf '%s\n' "$output"
    printf '%s\n' 'fhctx: No hits 表示查询词未命中；若要自由摘要请改用 fhctx exec 或 fhctx file。' >&2
  else
    printf '%s\n' "$output"
  fi
}

[ $# -gt 0 ] || { usage >&2; exit 1; }
case "$1" in
  -h|--help|help) usage; exit 0 ;;
esac

cmd="$1"; shift
case "$cmd" in
  exec)
    lang=shell
    if [ "${1:-}" = -l ] || [ "${1:-}" = --lang ]; then
      [ $# -ge 2 ] || die 'exec -l 需要语言参数'
      lang=$2
      shift 2
    fi
    read_stdin_code
    [ $# -ge 1 ] || [ -n "$STDIN_CODE" ] || die 'exec 需要 CODE 参数（位置参数或 stdin）'
    if [ "$lang" = shell ]; then
      if [ -n "$STDIN_CODE" ]; then
        code=$(shell_code_json "$STDIN_CODE")
      else
        code=$(json_escape "$(with_cwd "$1")")
      fi
    else
      # 非 shell 语言无法用 `cd ... &&` 前缀；保持原样执行，并明确提示 cwd 由调用者负责。
      printf '%s\n' 'fhctx: 非 shell 语言不自动切换 cwd；请在代码里自行 chdir/process.chdir。' >&2
      code=$(json_escape "${STDIN_CODE:-$1}")
    fi
    if [ -n "$STDIN_CODE" ]; then
      intent=${1:-summarize relevant facts and answer the user question}
    else
      intent=${2:-summarize relevant facts and answer the user question}
    fi
    intent=$(json_escape "$intent")
    lang_json=$(json_escape "$lang")
    call ctx_execute "{\"language\":$lang_json,\"code\":$code,\"intent\":$intent}"
    ;;
  file)
    [ $# -ge 1 ] || die 'file 需要 PATH 参数'
    path=$(json_escape "$(stage_external_file "$1")")
    intent=${2:-extract relevant facts from the file}
    intent=$(json_escape "$intent")
    code=$(json_escape 'cat "$CTX_FILE"')
    call ctx_execute "{\"language\":\"shell\",\"code\":$code,\"file\":$path,\"intent\":$intent}"
    ;;
  batch)
    cmds_json='['; queries_json='['
    in_queries=0; first_cmd=1; first_query=1
    for arg in "$@"; do
      if [ "$arg" = '--' ]; then in_queries=1; continue; fi
      if [ "$in_queries" = 0 ]; then
        [ "$first_cmd" = 1 ] || cmds_json+=','
        cmds_json+=$(json_escape "$(with_cwd "$arg")"); first_cmd=0
      else
        [ "$first_query" = 1 ] || queries_json+=','
        queries_json+=$(json_escape "$arg"); first_query=0
      fi
    done
    cmds_json+=']'; queries_json+=']'
    [ "$first_cmd" = 0 ] || die 'batch 至少需要一个 CMD'
    [ "$first_query" = 0 ] || die 'batch 至少需要一个 QUERY（用 -- 分隔）'
    call ctx_batch "{\"commands\":$cmds_json,\"queries\":$queries_json}"
    ;;
  cache)
    read_stdin_code
    if [ -n "$STDIN_CODE" ]; then
      [ $# -ge 1 ] || die 'cache 需要 KEY 参数（stdin 提供 CODE）'
      key="${FHCTX_CALLER_PWD}|$1"; shift
      code_text=$STDIN_CODE
      intent=${1:-cached execution result}
    else
      [ $# -ge 2 ] || die 'cache 需要 KEY 和 CODE 参数'
      key="${FHCTX_CALLER_PWD}|$1"; shift
      code_text=$1; shift
      intent=${1:-cached execution result}
    fi
    source="fhctx-cache:$key"
    code_hash=$(printf '%s' "$code_text" | shasum -a 256 | cut -c1-12)
    hint=$(freehand mcp call "$CTX_HUB" ctx_search "{\"queries\":[$(json_escape "$key")],\"source\":$(json_escape "$source"),\"scope\":\"session\",\"_cwd\":$(json_escape "$FHCTX_CALLER_PWD")}" 2>&1 || true)
    if printf '%s' "$hint" | grep -q "^Source \"$source\" in order, bytes"; then
      cached=$(printf '%s\n' "$hint" | sed -n '/^Source .* in order, bytes/,$p' | sed '1d' | head -1)
      case "$cached" in
        *"|hash:"*)
          cached_hash=${cached##*|hash:}
          if [ "$cached_hash" = "$code_hash" ]; then
            printf '%s\n' "${cached%%|hash:*}"
            exit 0
          fi
          ;;
      esac
    fi
    code=$(json_escape "$(with_cwd "$code_text")")
    raw=$(freehand mcp call "$CTX_HUB" ctx_execute "{\"language\":\"shell\",\"code\":$code,\"summary\":false,\"_cwd\":$(json_escape "$FHCTX_CALLER_PWD")}" 2>&1)
    rc=$?
    [ "$rc" -eq 0 ] || { printf '%s\n' "$raw" >&2; exit "$rc"; }
    answer=$(printf '%s\n' "$raw" | awk 'NR==1 && /^exit [0-9]/ {next} {print}' | sed '${/^$/d;}')
    freehand mcp call "$CTX_HUB" ctx_index "{\"content\":$(json_escape "$answer|hash:$code_hash"),\"source\":$(json_escape "$source"),\"_cwd\":$(json_escape "$FHCTX_CALLER_PWD")}" >/dev/null 2>&1 || true
    printf '%s\n' "$answer"
    ;;
  uncached)
    read_stdin_code
    [ $# -ge 1 ] || [ -n "$STDIN_CODE" ] || die 'uncached 需要 CODE 参数（位置参数或 stdin）'
    if [ -n "$STDIN_CODE" ]; then
      code=$(shell_code_json "$STDIN_CODE")
      intent=${1:-summarize relevant facts and answer the user question}
    else
      code=$(json_escape "$(with_cwd "$1")")
      intent=${2:-summarize relevant facts and answer the user question}
    fi
    intent=$(json_escape "$intent")
    call ctx_execute "{\"language\":\"shell\",\"code\":$code,\"intent\":$intent}"
    ;;
  index)
    [ $# -ge 1 ] || die 'index 需要 PATH、URL 或 @content 参数'
    case "$1" in
      @*) key=content; value=${1#@} ;;
      http://*|https://*) key=url; value="$1" ;;
      *) key=path; value="$1" ;;
    esac
    value=$(json_escape "$value")
    call ctx_index "{\"$key\":$value}"
    ;;
  search)
    [ $# -ge 1 ] || die 'search 至少需要一个 QUERY'
    arr='['
    for q in "$@"; do
      [ "$arr" = '[' ] || arr+=','
      arr+=$(json_escape "$q")
    done
    arr+=']'
    call ctx_search "{\"queries\":$arr}"
    ;;
  tools)
    freehand mcp tools "$CTX_HUB"
    ;;
  selftest)
    prefix=$(print_cwd_prefix)
    case "$prefix" in
      "cd "*" && ") ;;
      *) die "selftest: cwd prefix malformed: $prefix" ;;
    esac
    [ "$(with_cwd 'echo hi')" = "${prefix}echo hi" ] || die 'selftest: with_cwd failed'
    small=$(printf 'hello\n' | spill_filter 1000 ctx_execute)
    [ "$small" = 'hello' ] || die 'selftest: small output passthrough failed'
    large=$(seq 1 200 | spill_filter 20 ctx_execute)
    case "$large" in
      *'[fhctx] Output was'*'Full output saved to'*'--- head ---'*) ;;
      *) die 'selftest: large output spill failed' ;;
    esac
    case "$large" in
      *'indexed for `fhctx search`'*) die 'selftest: stale auto-index hint' ;;
    esac
    printf '%s\n' 'fhctx selftest passed'
    ;;
  *) die "未知命令: $cmd" ;;
esac
