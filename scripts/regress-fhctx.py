#!/usr/bin/env python3
"""行为回归：atools fh ctx（上下文取数前端）的契约。

原版 fhctx.sh 已退役（tests/baseline 已删），本脚本用可控 fake `freehand` /
fake `wrapper` 隔离 MCP 后端，按固定期望值断言 rc、stdout、stderr 与传给 MCP
的 JSON 参数（覆盖 exec/file/cache/uncached/batch/index/search/tools/selftest
与参数错误、超限 spill、路径暂存、外部文件、非 shell 语言与 stdin 传码）。
用法: regress-fhctx.py [--rust-bin PATH]
退出码: 0 全部通过 / 1 有失败
"""
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

if "-h" in sys.argv or "--help" in sys.argv:
    print(__doc__)
    sys.exit(0)

ROOT = Path(__file__).resolve().parent.parent
RUST = str(ROOT / "target/release/atools")
if "--rust-bin" in sys.argv:
    RUST = sys.argv[sys.argv.index("--rust-bin") + 1]

FAKE_FREEHAND = '''#!/usr/bin/env python3
import json, os, sys
log = os.environ["FAKE_FH_LOG"]
with open(log, "a") as f:
    f.write(json.dumps(sys.argv[1:], ensure_ascii=False) + "\\n")
if sys.argv[1] == "tools":
    print("TOOLS: " + " ".join(sys.argv[2:]))
    sys.exit(0)
resp = os.environ.get("FAKE_FH_RESP", "OK")
sys.stdout.write(resp)
'''

FAKE_WRAPPER = '''#!/usr/bin/env bash
echo '{"backend":"context-mode","toolPrefix":"","hubServer":"context-mode"}'
'''


def make_env(tmp, resp="OK"):
    bin_dir = tmp / "bin"
    bin_dir.mkdir(exist_ok=True)
    freehand = bin_dir / "freehand"
    freehand.write_text(FAKE_FREEHAND)
    freehand.chmod(0o755)
    home = tmp / "home"
    (home / ".freehand/skills/context-mode/scripts").mkdir(parents=True, exist_ok=True)
    wrapper = home / ".freehand/skills/context-mode/scripts/wrapper"
    wrapper.write_text(FAKE_WRAPPER)
    wrapper.chmod(0o755)
    (home / ".config/magpie").mkdir(parents=True, exist_ok=True)
    (home / ".config/magpie/library.json").write_text("{}")
    (home / ".freehand/config.json").write_text("{}")
    return {
        "HOME": str(home),
        "PATH": f"{bin_dir}:/usr/bin:/bin",
        "XDG_CACHE_HOME": str(tmp / "cache"),
        "FHCTX_CALLER_PWD": str(tmp / "cwd"),
        "FHCTX_STAGE_DIR": str(tmp / "cwd"),
        "FREEHAND_SESSION": "",
        "FAKE_FH_LOG": str(tmp / "calls.jsonl"),
        "FAKE_FH_RESP": resp,
        "LC_ALL": "C",
        "PWD": str(tmp / "cwd"),
    }


def run(cmd, env, stdin_data=None):
    log = Path(env["FAKE_FH_LOG"])
    log.write_text("")
    r = subprocess.run(cmd, env=env, cwd=env["PWD"], input=stdin_data, capture_output=True, text=True)
    calls = [json.loads(line) for line in log.read_text().splitlines() if line.strip()]
    return r.returncode, r.stdout, r.stderr, calls


def norm_calls(obj, tmp):
    if isinstance(obj, str):
        return obj.replace(str(tmp), "<TMP>")
    if isinstance(obj, list):
        return [norm_calls(x, tmp) for x in obj]
    if isinstance(obj, dict):
        return {k: norm_calls(v, tmp) for k, v in obj.items()}
    return obj


def norm(res, tmp):
    rc, out, err, calls = res
    spill = re.sub(r"/tmp/fhctx-spill/[A-Za-z0-9_.-]+\.txt", "<SPILL>", out)
    return [
        rc,
        spill.replace(str(tmp), "<TMP>"),
        err.replace(str(tmp), "<TMP>"),
        norm_calls(calls, tmp),
    ]

EXPECTED = {
 "help short": [
  0,
  "用法: fhctx <命令> [参数]\n\n经本地 context-mode 桥（in-process 引擎 + Unix socket 常驻）调用工具，单次约 0.2s。\n\n命令:\n  exec CODE [INTENT]       用 ctx_execute 执行代码并提取答案（默认 shell）\n                           自动在调用者 cwd 执行，不受 MCP 后端固定 cwd 影响\n  exec -l LANG CODE [INTENT]  指定语言（shell/python/javascript/typescript/powershell）\n  file PATH [INTENT]       用 ctx_execute 分析大文件（自由摘要）\n  cache KEY CODE [INTENT]  ctx_index 缓存：命中直接答，未命中执行后存（按 cwd 隔离）\n  uncached CODE [INTENT]   跳过缓存，直接执行（默认 shell；同样自动切到调用者 cwd）\n  batch CMD... -- QUERY... 用 ctx_batch 并行收集命令，并按 QUERY 检索匹配片段\n                           每条命令自动在调用者 cwd 执行\n  index PATH|URL|@content  用 ctx_index 建索引\n  search QUERY...          用 ctx_search 检索已有索引和会话记录\n  auto PATH|- [--intent CMD] [--session ID] [--error]\n                           自动上下文模式：把命令输出（文件或 stdin）交引擎索引+摘录替换\n  tools [TOOL]             列出 context-mode 工具或查看单个工具 schema\n  selftest                 自检内置输出封装逻辑\n  help                     打印本帮助\n\n选项:\n  -h, --help               打印本帮助并退出 0\n\n示例:\n  fhctx exec \"git log --oneline -20\" \"列出最近提交主题\"\n  fhctx exec -l python 'import json\nd={\"x\":1}\nprint(json.dumps(d))' \"把多行代码当一个参数传\"\n  # 多行 CODE 首选 stdin（像 ctx_execute 一样自然，无需引号）：\n  printf 'import json\\nprint(json.dumps({\"x\":1}))\\n' | fhctx exec -l python \"意图\"\n  fhctx exec -l python \"意图\" <<HERE\n  ... 多行代码 ...\n  HERE\n  printf 'echo multi\\n' | fhctx uncached \"意图\"\n  printf 'echo multi\\n' | fhctx cache KEY \"意图\"\n  # exec/uncached/cache 都支持 stdin 传 CODE；位置参数传多行仍需单引号包成单个参数\n  fhctx file ./large.log \"只提取错误堆栈、失败原因和结论\"\n  fhctx batch \"npm test\" \"git status --short\" -- \"failed\" \"modified\"\n  fhctx index ./docs\n  fhctx search \"connection pool timeout\" \"retry policy\"\n提示: batch 的 QUERY 是检索词，不是问题；No hits 表示未命中。要自由摘要请用 exec/file。\n\n退出码:\n  0  成功或帮助\n  1  参数错误\n  2  MCP 调用失败\n  3  引擎未替换（输出未超阈值），调用方回退截断\n",
  "",
  []
 ],
 "help long": [
  0,
  "用法: fhctx <命令> [参数]\n\n经本地 context-mode 桥（in-process 引擎 + Unix socket 常驻）调用工具，单次约 0.2s。\n\n命令:\n  exec CODE [INTENT]       用 ctx_execute 执行代码并提取答案（默认 shell）\n                           自动在调用者 cwd 执行，不受 MCP 后端固定 cwd 影响\n  exec -l LANG CODE [INTENT]  指定语言（shell/python/javascript/typescript/powershell）\n  file PATH [INTENT]       用 ctx_execute 分析大文件（自由摘要）\n  cache KEY CODE [INTENT]  ctx_index 缓存：命中直接答，未命中执行后存（按 cwd 隔离）\n  uncached CODE [INTENT]   跳过缓存，直接执行（默认 shell；同样自动切到调用者 cwd）\n  batch CMD... -- QUERY... 用 ctx_batch 并行收集命令，并按 QUERY 检索匹配片段\n                           每条命令自动在调用者 cwd 执行\n  index PATH|URL|@content  用 ctx_index 建索引\n  search QUERY...          用 ctx_search 检索已有索引和会话记录\n  auto PATH|- [--intent CMD] [--session ID] [--error]\n                           自动上下文模式：把命令输出（文件或 stdin）交引擎索引+摘录替换\n  tools [TOOL]             列出 context-mode 工具或查看单个工具 schema\n  selftest                 自检内置输出封装逻辑\n  help                     打印本帮助\n\n选项:\n  -h, --help               打印本帮助并退出 0\n\n示例:\n  fhctx exec \"git log --oneline -20\" \"列出最近提交主题\"\n  fhctx exec -l python 'import json\nd={\"x\":1}\nprint(json.dumps(d))' \"把多行代码当一个参数传\"\n  # 多行 CODE 首选 stdin（像 ctx_execute 一样自然，无需引号）：\n  printf 'import json\\nprint(json.dumps({\"x\":1}))\\n' | fhctx exec -l python \"意图\"\n  fhctx exec -l python \"意图\" <<HERE\n  ... 多行代码 ...\n  HERE\n  printf 'echo multi\\n' | fhctx uncached \"意图\"\n  printf 'echo multi\\n' | fhctx cache KEY \"意图\"\n  # exec/uncached/cache 都支持 stdin 传 CODE；位置参数传多行仍需单引号包成单个参数\n  fhctx file ./large.log \"只提取错误堆栈、失败原因和结论\"\n  fhctx batch \"npm test\" \"git status --short\" -- \"failed\" \"modified\"\n  fhctx index ./docs\n  fhctx search \"connection pool timeout\" \"retry policy\"\n提示: batch 的 QUERY 是检索词，不是问题；No hits 表示未命中。要自由摘要请用 exec/file。\n\n退出码:\n  0  成功或帮助\n  1  参数错误\n  2  MCP 调用失败\n  3  引擎未替换（输出未超阈值），调用方回退截断\n",
  "",
  []
 ],
 "help cmd": [
  0,
  "用法: fhctx <命令> [参数]\n\n经本地 context-mode 桥（in-process 引擎 + Unix socket 常驻）调用工具，单次约 0.2s。\n\n命令:\n  exec CODE [INTENT]       用 ctx_execute 执行代码并提取答案（默认 shell）\n                           自动在调用者 cwd 执行，不受 MCP 后端固定 cwd 影响\n  exec -l LANG CODE [INTENT]  指定语言（shell/python/javascript/typescript/powershell）\n  file PATH [INTENT]       用 ctx_execute 分析大文件（自由摘要）\n  cache KEY CODE [INTENT]  ctx_index 缓存：命中直接答，未命中执行后存（按 cwd 隔离）\n  uncached CODE [INTENT]   跳过缓存，直接执行（默认 shell；同样自动切到调用者 cwd）\n  batch CMD... -- QUERY... 用 ctx_batch 并行收集命令，并按 QUERY 检索匹配片段\n                           每条命令自动在调用者 cwd 执行\n  index PATH|URL|@content  用 ctx_index 建索引\n  search QUERY...          用 ctx_search 检索已有索引和会话记录\n  auto PATH|- [--intent CMD] [--session ID] [--error]\n                           自动上下文模式：把命令输出（文件或 stdin）交引擎索引+摘录替换\n  tools [TOOL]             列出 context-mode 工具或查看单个工具 schema\n  selftest                 自检内置输出封装逻辑\n  help                     打印本帮助\n\n选项:\n  -h, --help               打印本帮助并退出 0\n\n示例:\n  fhctx exec \"git log --oneline -20\" \"列出最近提交主题\"\n  fhctx exec -l python 'import json\nd={\"x\":1}\nprint(json.dumps(d))' \"把多行代码当一个参数传\"\n  # 多行 CODE 首选 stdin（像 ctx_execute 一样自然，无需引号）：\n  printf 'import json\\nprint(json.dumps({\"x\":1}))\\n' | fhctx exec -l python \"意图\"\n  fhctx exec -l python \"意图\" <<HERE\n  ... 多行代码 ...\n  HERE\n  printf 'echo multi\\n' | fhctx uncached \"意图\"\n  printf 'echo multi\\n' | fhctx cache KEY \"意图\"\n  # exec/uncached/cache 都支持 stdin 传 CODE；位置参数传多行仍需单引号包成单个参数\n  fhctx file ./large.log \"只提取错误堆栈、失败原因和结论\"\n  fhctx batch \"npm test\" \"git status --short\" -- \"failed\" \"modified\"\n  fhctx index ./docs\n  fhctx search \"connection pool timeout\" \"retry policy\"\n提示: batch 的 QUERY 是检索词，不是问题；No hits 表示未命中。要自由摘要请用 exec/file。\n\n退出码:\n  0  成功或帮助\n  1  参数错误\n  2  MCP 调用失败\n  3  引擎未替换（输出未超阈值），调用方回退截断\n",
  "",
  []
 ],
 "no args": [
  1,
  "",
  "用法: fhctx <命令> [参数]\n\n经本地 context-mode 桥（in-process 引擎 + Unix socket 常驻）调用工具，单次约 0.2s。\n\n命令:\n  exec CODE [INTENT]       用 ctx_execute 执行代码并提取答案（默认 shell）\n                           自动在调用者 cwd 执行，不受 MCP 后端固定 cwd 影响\n  exec -l LANG CODE [INTENT]  指定语言（shell/python/javascript/typescript/powershell）\n  file PATH [INTENT]       用 ctx_execute 分析大文件（自由摘要）\n  cache KEY CODE [INTENT]  ctx_index 缓存：命中直接答，未命中执行后存（按 cwd 隔离）\n  uncached CODE [INTENT]   跳过缓存，直接执行（默认 shell；同样自动切到调用者 cwd）\n  batch CMD... -- QUERY... 用 ctx_batch 并行收集命令，并按 QUERY 检索匹配片段\n                           每条命令自动在调用者 cwd 执行\n  index PATH|URL|@content  用 ctx_index 建索引\n  search QUERY...          用 ctx_search 检索已有索引和会话记录\n  auto PATH|- [--intent CMD] [--session ID] [--error]\n                           自动上下文模式：把命令输出（文件或 stdin）交引擎索引+摘录替换\n  tools [TOOL]             列出 context-mode 工具或查看单个工具 schema\n  selftest                 自检内置输出封装逻辑\n  help                     打印本帮助\n\n选项:\n  -h, --help               打印本帮助并退出 0\n\n示例:\n  fhctx exec \"git log --oneline -20\" \"列出最近提交主题\"\n  fhctx exec -l python 'import json\nd={\"x\":1}\nprint(json.dumps(d))' \"把多行代码当一个参数传\"\n  # 多行 CODE 首选 stdin（像 ctx_execute 一样自然，无需引号）：\n  printf 'import json\\nprint(json.dumps({\"x\":1}))\\n' | fhctx exec -l python \"意图\"\n  fhctx exec -l python \"意图\" <<HERE\n  ... 多行代码 ...\n  HERE\n  printf 'echo multi\\n' | fhctx uncached \"意图\"\n  printf 'echo multi\\n' | fhctx cache KEY \"意图\"\n  # exec/uncached/cache 都支持 stdin 传 CODE；位置参数传多行仍需单引号包成单个参数\n  fhctx file ./large.log \"只提取错误堆栈、失败原因和结论\"\n  fhctx batch \"npm test\" \"git status --short\" -- \"failed\" \"modified\"\n  fhctx index ./docs\n  fhctx search \"connection pool timeout\" \"retry policy\"\n提示: batch 的 QUERY 是检索词，不是问题；No hits 表示未命中。要自由摘要请用 exec/file。\n\n退出码:\n  0  成功或帮助\n  1  参数错误\n  2  MCP 调用失败\n  3  引擎未替换（输出未超阈值），调用方回退截断\n",
  []
 ],
 "unknown cmd": [
  1,
  "",
  "fhctx: 未知命令: nope\n运行 fhctx --help 查看用法。\n",
  []
 ],
 "exec missing code": [
  1,
  "",
  "fhctx: exec 需要 CODE 参数（位置参数或 stdin）\n运行 fhctx --help 查看用法。\n",
  []
 ],
 "exec simple": [
  0,
  "OK\n",
  "",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_execute",
    "{\"language\":\"shell\",\"code\":\"cd <TMP>/cwd && echo hi\",\"intent\":\"只输出答案\",\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "exec default intent": [
  0,
  "OK\n",
  "",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_execute",
    "{\"language\":\"shell\",\"code\":\"cd <TMP>/cwd && echo hi\",\"intent\":\"summarize relevant facts and answer the user question\",\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "exec -l python": [
  0,
  "OK\n",
  "fhctx: 非 shell 语言不自动切换 cwd；请在代码里自行 chdir/process.chdir。\n",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_execute",
    "{\"language\":\"python\",\"code\":\"print(1)\",\"intent\":\"answer\",\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "exec -l missing": [
  1,
  "",
  "fhctx: exec -l 需要语言参数\n运行 fhctx --help 查看用法。\n",
  []
 ],
 "exec stdin shell": [
  0,
  "OK\n",
  "",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_execute",
    "{\"language\":\"shell\",\"code\":\"cd <TMP>/cwd && echo stdin\",\"intent\":\"intent\",\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "exec stdin python": [
  0,
  "OK\n",
  "fhctx: 非 shell 语言不自动切换 cwd；请在代码里自行 chdir/process.chdir。\n",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_execute",
    "{\"language\":\"python\",\"code\":\"print(1)\",\"intent\":\"intent\",\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "exec quote escaping": [
  0,
  "OK\n",
  "",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_execute",
    "{\"language\":\"shell\",\"code\":\"cd <TMP>/cwd && echo 'a b' \\\"c\\\"\",\"intent\":\"intent\",\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "uncached simple": [
  0,
  "OK\n",
  "",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_execute",
    "{\"language\":\"shell\",\"code\":\"cd <TMP>/cwd && echo hi\",\"intent\":\"intent\",\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "uncached stdin": [
  0,
  "OK\n",
  "",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_execute",
    "{\"language\":\"shell\",\"code\":\"cd <TMP>/cwd && echo stdin\",\"intent\":\"intent\",\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "uncached missing": [
  1,
  "",
  "fhctx: uncached 需要 CODE 参数（位置参数或 stdin）\n运行 fhctx --help 查看用法。\n",
  []
 ],
 "file": [
  0,
  "OK\n",
  "",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_execute",
    "{\"language\":\"shell\",\"code\":\"cat \\\"$CTX_FILE\\\"\",\"file\":\"./docs/a.log\",\"intent\":\"找错误\",\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "file missing": [
  1,
  "",
  "fhctx: file 需要 PATH 参数\n运行 fhctx --help 查看用法。\n",
  []
 ],
 "batch": [
  0,
  "OK\n",
  "",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_batch",
    "{\"commands\":[\"cd <TMP>/cwd && echo a\",\"cd <TMP>/cwd && echo b\"],\"queries\":[\"failed\",\"modified\"],\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "batch no cmd": [
  1,
  "",
  "fhctx: batch 至少需要一个 CMD\n运行 fhctx --help 查看用法。\n",
  []
 ],
 "batch no query": [
  1,
  "",
  "fhctx: batch 至少需要一个 QUERY（用 -- 分隔）\n运行 fhctx --help 查看用法。\n",
  []
 ],
 "cache": [
  0,
  "OK\n",
  "",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_search",
    "{\"queries\":[\"<TMP>/cwd|k1\"],\"source\":\"fhctx-cache:<TMP>/cwd|k1\",\"scope\":\"session\",\"_cwd\":\"<TMP>/cwd\"}"
   ],
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_execute",
    "{\"language\":\"shell\",\"code\":\"cd <TMP>/cwd && echo hi\",\"summary\":false,\"_cwd\":\"<TMP>/cwd\"}"
   ],
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_index",
    "{\"content\":\"OK|hash:56a79f3b1154\",\"source\":\"fhctx-cache:<TMP>/cwd|k1\",\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "cache stdin": [
  0,
  "OK\n",
  "",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_search",
    "{\"queries\":[\"<TMP>/cwd|k2\"],\"source\":\"fhctx-cache:<TMP>/cwd|k2\",\"scope\":\"session\",\"_cwd\":\"<TMP>/cwd\"}"
   ],
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_execute",
    "{\"language\":\"shell\",\"code\":\"cd <TMP>/cwd && echo hi\",\"summary\":false,\"_cwd\":\"<TMP>/cwd\"}"
   ],
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_index",
    "{\"content\":\"OK|hash:56a79f3b1154\",\"source\":\"fhctx-cache:<TMP>/cwd|k2\",\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "cache missing": [
  1,
  "",
  "fhctx: cache 需要 KEY 和 CODE 参数\n运行 fhctx --help 查看用法。\n",
  []
 ],
 "index path": [
  0,
  "OK\n",
  "",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_index",
    "{\"path\":\"./docs\",\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "index url": [
  0,
  "OK\n",
  "",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_index",
    "{\"url\":\"https://example.com\",\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "index content": [
  0,
  "OK\n",
  "",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_index",
    "{\"content\":\"hello\",\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "index missing": [
  1,
  "",
  "fhctx: index 需要 PATH、URL 或 @content 参数\n运行 fhctx --help 查看用法。\n",
  []
 ],
 "search": [
  0,
  "OK\n",
  "",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_search",
    "{\"queries\":[\"a\",\"b c\"],\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "search missing": [
  1,
  "",
  "fhctx: search 至少需要一个 QUERY\n运行 fhctx --help 查看用法。\n",
  []
 ],
 "tools": [
  0,
  "OK",
  "",
  [
   [
    "mcp",
    "tools",
    "context-mode"
   ]
  ]
 ],
 "selftest": [
  0,
  "fhctx selftest passed\n"
 ],
 "spill": [
  0,
  "OK\n"
 ],
 "spill tail": [
  0,
  "OK\n"
 ],
 "bridge unavailable": [
  0,
  "No MCP server: context-mode\n"
 ],
 "file external": [
  0,
  "OK\n",
  "",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_execute",
    "{\"language\":\"shell\",\"code\":\"cat \\\"$CTX_FILE\\\"\",\"file\":\"<TMP>/cwd/.fhctx-external/2a41b700b5eab848-fhctx-external-probe.txt\",\"intent\":\"intent\",\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ],
 "cache hit": [
  0,
  "hello\n",
  "",
  [
   [
    "mcp",
    "call",
    "context-mode",
    "ctx_search",
    "{\"queries\":[\"<TMP>/cwd|k\"],\"source\":\"fhctx-cache:<TMP>/cwd|k\",\"scope\":\"session\",\"_cwd\":\"<TMP>/cwd\"}"
   ]
  ]
 ]
}


# (label, args, stdin_data, resp, extra_env, stdout_only)
CASES = [
    ("help short", ["-h"], None, "OK", None, False),
    ("help long", ["--help"], None, "OK", None, False),
    ("help cmd", ["help"], None, "OK", None, False),
    ("no args", [], None, "OK", None, False),
    ("unknown cmd", ["nope"], None, "OK", None, False),
    ("exec missing code", ["exec"], None, "OK", None, False),
    ("exec simple", ["exec", "echo hi", "只输出答案"], None, "OK", None, False),
    ("exec default intent", ["exec", "echo hi"], None, "OK", None, False),
    ("exec -l python", ["exec", "-l", "python", "print(1)", "answer"], None, "OK", None, False),
    ("exec -l missing", ["exec", "-l"], None, "OK", None, False),
    ("exec stdin shell", ["exec", "intent"], "echo stdin", "OK", None, False),
    ("exec stdin python", ["exec", "-l", "python", "intent"], "print(1)\n", "OK", None, False),
    ("exec quote escaping", ["exec", "echo 'a b' \"c\"", "intent"], None, "OK", None, False),
    ("uncached simple", ["uncached", "echo hi", "intent"], None, "OK", None, False),
    ("uncached stdin", ["uncached", "intent"], "echo stdin", "OK", None, False),
    ("uncached missing", ["uncached"], None, "OK", None, False),
    ("file", ["file", "./docs/a.log", "找错误"], None, "OK", None, False),
    ("file missing", ["file"], None, "OK", None, False),
    ("batch", ["batch", "echo a", "echo b", "--", "failed", "modified"], None, "OK", None, False),
    ("batch no cmd", ["batch", "--", "q"], None, "OK", None, False),
    ("batch no query", ["batch", "echo a", "--"], None, "OK", None, False),
    ("cache", ["cache", "k1", "echo hi", "intent"], None, "OK", None, False),
    ("cache stdin", ["cache", "k2", "intent"], "echo hi", "OK", None, False),
    ("cache missing", ["cache", "k"], None, "OK", None, False),
    ("index path", ["index", "./docs"], None, "OK", None, False),
    ("index url", ["index", "https://example.com"], None, "OK", None, False),
    ("index content", ["index", "@hello"], None, "OK", None, False),
    ("index missing", ["index"], None, "OK", None, False),
    ("search", ["search", "a", "b c"], None, "OK", None, False),
    ("search missing", ["search"], None, "OK", None, False),
    ("tools", ["tools"], None, "OK", None, False),
    # selftest 输出含时间戳路径，只核 rc/stdout 归一化
    ("selftest", ["selftest"], None, "OK", None, True),
    # 通道返回超限时截断与 spill 提示
    ("spill", ["exec", "echo hi"], None, "OK", {"FHCTX_MAX_BYTES": "20", "FH_CTX_MAX_BYTES": "20"}, True),
    ("spill tail", ["exec", "echo hi"], None, "OK", {"FHCTX_MAX_BYTES": "10", "FH_CTX_MAX_BYTES": "10"}, True),
    ("bridge unavailable", ["exec", "echo hi"], None, "No MCP server: context-mode", None, True),
]


def case(label, args, *, stdin_data=None, resp="OK", extra_env=None, stdout_only=False):
    tmp = Path(tempfile.mkdtemp(prefix="atools-fhctx-"))
    try:
        env = make_env(tmp, resp)
        (tmp / "cwd").mkdir(exist_ok=True)
        if extra_env:
            env.update(extra_env)
        got = norm(run([RUST, "fh", "ctx", *args], env, stdin_data), tmp)
        if stdout_only:
            got = got[:2]
        want = EXPECTED[label]
        if got != want:
            return [(label, got, want)]
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return []


def main():
    all_failed = []
    with ThreadPoolExecutor(max_workers=min(8, os.cpu_count() or 4)) as pool:
        results = list(pool.map(
            lambda c: case(c[0], c[1], stdin_data=c[2], resp=c[3], extra_env=c[4], stdout_only=c[5]),
            CASES,
        ))
    for failed in results:
        all_failed.extend(failed)

    Path("/tmp/fhctx-external-probe.txt").write_text("probe\n")
    try:
        all_failed.extend(case("file external", ["file", "/tmp/fhctx-external-probe.txt", "intent"]))
    finally:
        Path("/tmp/fhctx-external-probe.txt").unlink(missing_ok=True)

    # cache 命中路径：fake 响应里注入 ctx_search 命中行
    tmp = Path(tempfile.mkdtemp(prefix="atools-fhctx-cache-"))
    try:
        env = make_env(tmp)
        (tmp / "cwd").mkdir(exist_ok=True)
        code = "echo hi"
        h = hashlib.sha256(code.encode()).hexdigest()[:12]
        source = f"fhctx-cache:{tmp}/cwd|k"
        env["FAKE_FH_RESP"] = f'Source "{source}" in order, bytes\nhello|hash:{h}\n'
        got = norm(run([RUST, "fh", "ctx", "cache", "k", code], env), tmp)
        if got != EXPECTED["cache hit"]:
            all_failed.append(("cache hit", got, EXPECTED["cache hit"]))
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    # auto 子命令：文件输入（剥 `$ cmd` 首行）、stdin 输入、空返回 exit 3、参数错误
    tmp = Path(tempfile.mkdtemp(prefix="atools-fhctx-auto-"))
    try:
        env = make_env(tmp)
        (tmp / "cwd").mkdir(exist_ok=True)
        outfile = tmp / "out.txt"
        outfile.write_text("$ pytest -q\n" + "line\n" * 50, encoding="utf-8")
        env["FAKE_FH_RESP"] = "EXCERPT\nCut, 250 B. Call ctx_search(...)"
        got = norm(run([RUST, "fh", "ctx", "auto", str(outfile), "--intent", "pytest -q", "--session", "sess1"], env), tmp)
        want = [
            0,
            "EXCERPT\nCut, 250 B. Call ctx_search(...)\n",
            "",
            [["mcp", "call", "context-mode", "ctx_auto_replace",
              '{"sessionId":"sess1","toolName":"bash","toolCallId":"","input":{"command":"pytest -q","description":""},"content":"' + ("line\\n" * 50) + '","isError":false,"_cwd":"<TMP>/cwd"}']],
        ]
        if got != want:
            all_failed.append(("auto file", got, want))
        env["FAKE_FH_RESP"] = "EXCERPT"
        got = norm(run([RUST, "fh", "ctx", "auto", "-", "--intent", "intent"], env, "line1\nline2\n"), tmp)
        want = [
            0, "EXCERPT\n", "",
            [["mcp", "call", "context-mode", "ctx_auto_replace",
              '{"sessionId":"","toolName":"bash","toolCallId":"","input":{"command":"intent","description":""},"content":"line1\\nline2","isError":false,"_cwd":"<TMP>/cwd"}']],
        ]
        if got != want:
            all_failed.append(("auto stdin", got, want))
        env["FAKE_FH_RESP"] = ""
        got = norm(run([RUST, "fh", "ctx", "auto", "-", "--intent", "x"], env, "line\n"), tmp)
        if got[:2] != [3, ""]:
            all_failed.append(("auto not replaced", got[:2], [3, ""]))
        got = norm(run([RUST, "fh", "ctx", "auto"], env), tmp)
        want = [1, "", "fhctx: auto 需要 PATH 参数（或 - 从 stdin 读）\n运行 fhctx --help 查看用法。\n", []]
        if got != want:
            all_failed.append(("auto missing path", got, want))
        got = norm(run([RUST, "fh", "ctx", "auto", "-", "--bogus"], env), tmp)
        want = [1, "", "fhctx: auto 未知选项: --bogus\n运行 fhctx --help 查看用法。\n", []]
        if got != want:
            all_failed.append(("auto unknown option", got, want))
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    if all_failed:
        for label, got, want in all_failed:
            print(f"FAIL {label}\n  got : {got}\n  want: {want}", file=sys.stderr)
        print(f"{len(all_failed)} case(s) failed", file=sys.stderr)
        return 1
    print(f"diff-fhctx: {len(CASES) + 7} cases passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
