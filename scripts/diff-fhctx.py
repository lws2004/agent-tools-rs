#!/usr/bin/env python3
"""差分测试：atools fhctx 与 tests/baseline/fhctx.sh 逐条对拍。

用可控 fake `freehand` 与 fake `wrapper` 隔离 MCP 后端，比较 rc/stdout/stderr 与
传给 MCP 的 JSON 参数。覆盖 exec/file/cache/uncached/batch/index/search/tools/selftest
与参数错误、超限 spill、路径暂存、外部文件、非 shell 语言与 stdin 传码。
用法: diff-fhctx.py [--rust-bin PATH]
退出码: 0 全部一致 / 1 有差异
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

if "-h" in sys.argv or "--help" in sys.argv:
    print(__doc__)
    sys.exit(0)

ROOT = Path(__file__).resolve().parent.parent
RUST = str(ROOT / "target/debug/atools")
if "--rust-bin" in sys.argv:
    RUST = sys.argv[sys.argv.index("--rust-bin") + 1]
BASELINE = ROOT / "tests/baseline/fhctx.sh"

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
    # 清掉调用日志，捕获本侧 MCP 参数
    log = Path(env["FAKE_FH_LOG"])
    log.write_text("")
    r = subprocess.run(cmd, env=env, cwd=env["PWD"], input=stdin_data, capture_output=True, text=True)
    calls = [json.loads(line) for line in log.read_text().splitlines() if line.strip()]
    return r.returncode, r.stdout, r.stderr, calls


def norm(res, tmp):
    rc, out, err, calls = res
    spill = re.sub(r"/tmp/fhctx-spill/[A-Za-z0-9_.-]+\.txt", "<SPILL>", out)
    return (
        rc,
        spill.replace(str(tmp), "<TMP>"),
        err.replace(str(tmp), "<TMP>"),
        calls,
    )


def case(label, args, *, stdin_data=None, resp="OK", extra_env=None, stdout_only=False):
    tmp = Path(tempfile.mkdtemp(prefix="atools-fhctx-"))
    failed = []
    try:
        env = make_env(tmp, resp)
        (tmp / "cwd").mkdir(exist_ok=True)
        if extra_env:
            env.update(extra_env)
        py = run(["bash", str(BASELINE), *args], env, stdin_data)
        rs = run([RUST, "fhctx", *args], env, stdin_data)
        a, b = norm(py, tmp), norm(rs, tmp)
        if stdout_only:
            a, b = (a[0], a[1]), (b[0], b[1])
        if a != b:
            failed.append((label, a, b))
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return failed


def main():
    cases = [
        ("help short", ["-h"]),
        ("help long", ["--help"]),
        ("help cmd", ["help"]),
        ("no args", []),
        ("unknown cmd", ["nope"]),
        ("exec missing code", ["exec"]),
        ("exec simple", ["exec", "echo hi", "只输出答案"]),
        ("exec default intent", ["exec", "echo hi"]),
        ("exec -l python", ["exec", "-l", "python", "print(1)", "answer"]),
        ("exec -l missing", ["exec", "-l"]),
        ("exec stdin shell", ["exec", "intent"], "echo stdin"),
        ("exec stdin python", ["exec", "-l", "python", "intent"], "print(1)\n"),
        ("exec quote escaping", ["exec", "echo 'a b' \"c\"", "intent"]),
        ("uncached simple", ["uncached", "echo hi", "intent"]),
        ("uncached stdin", ["uncached", "intent"], "echo stdin"),
        ("uncached missing", ["uncached"]),
        ("file", ["file", "./docs/a.log", "找错误"]),
        ("file missing", ["file"]),
        ("batch", ["batch", "echo a", "echo b", "--", "failed", "modified"]),
        ("batch no cmd", ["batch", "--", "q"]),
        ("batch no query", ["batch", "echo a", "--"]),
        ("cache", ["cache", "k1", "echo hi", "intent"]),
        ("cache stdin", ["cache", "k2", "intent"], "echo hi"),
        ("cache missing", ["cache", "k"]),
        ("index path", ["index", "./docs"]),
        ("index url", ["index", "https://example.com"]),
        ("index content", ["index", "@hello"]),
        ("index missing", ["index"]),
        ("search", ["search", "a", "b c"]),
        ("search missing", ["search"]),
        ("tools", ["tools"]),
        ("selftest", ["selftest"], None, None, True),
        # 通道返回超限时截断与 spill 提示（selftest 输出含时间戳路径，只核 rc/stdout 归一化）
        (
            "spill",
            ["exec", "echo hi"],
            None,
            {"FHCTX_MAX_BYTES": "20", "FH_CTX_MAX_BYTES": "20"},
            True,
        ),
        # 超限 + 无 intent，校验 tail 段
        (
            "spill tail",
            ["exec", "echo hi"],
            None,
            {"FHCTX_MAX_BYTES": "10", "FH_CTX_MAX_BYTES": "10"},
            True,
        ),
        # 桥不可用提示
        ("bridge unavailable", ["exec", "echo hi"], None, {"FAKE_FH_RESP": "No MCP server: context-mode"}, True),
    ]
    all_failed = []
    for item in cases:
        label, args = item[0], item[1]
        stdin_data = item[2] if len(item) > 2 else None
        resp = "OK"
        extra_env = item[3] if len(item) > 3 else None
        stdout_only = item[4] if len(item) > 4 else False
        if label == "bridge unavailable":
            resp = "No MCP server: context-mode"
            extra_env = None
        all_failed.extend(
            case(label, args, stdin_data=stdin_data, resp=resp, extra_env=extra_env, stdout_only=stdout_only)
        )
    Path("/tmp/fhctx-external-probe.txt").write_text("probe\n")
    all_failed.extend(case("file external", ["file", "/tmp/fhctx-external-probe.txt", "intent"]))
    Path("/tmp/fhctx-external-probe.txt").unlink(missing_ok=True)

    # cache 命中路径：fake 响应里注入 ctx_search 命中行
    # 由 case 动态构造较复杂，单列一个直接用例
    tmp = Path(tempfile.mkdtemp(prefix="atools-fhctx-cache-"))
    try:
        env = make_env(tmp)
        (tmp / "cwd").mkdir(exist_ok=True)
        code = "echo hi"
        import hashlib
        h = hashlib.sha256(code.encode()).hexdigest()[:12]
        source = f"fhctx-cache:{tmp}/cwd|k"
        resp = f'Source "{source}" in order, bytes\nhello|hash:{h}\n'
        env["FAKE_FH_RESP"] = resp
        py = run(["bash", str(BASELINE), "cache", "k", code], env)
        rs = run([RUST, "fhctx", "cache", "k", code], env)
        if norm(py, tmp) != norm(rs, tmp):
            all_failed.append(("cache hit", norm(py, tmp), norm(rs, tmp)))
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    if all_failed:
        for label, a, b in all_failed:
            print(f"FAIL {label}\n  py: {a}\n  rs: {b}", file=sys.stderr)
        print(f"{len(all_failed)} case(s) differ", file=sys.stderr)
        return 1
    print(f"diff-fhctx: {len(cases) + 1} cases passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
