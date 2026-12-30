#!/usr/bin/env python3
"""ovm 行为回归：对比 Rust 入口与基线脚本的输出契约（不依赖旧脚本运行）。"""
import json
import os
import re
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

BIN = os.environ.get("ATOOLS_BIN", os.path.join(os.path.dirname(__file__), "..", "target", "release", "atools"))
BASE = os.path.join(os.path.dirname(__file__), "..", "tests", "baseline", "ovm")
QUERIES = ["test", "timestamp_version_mismatch CAS 冲突", "OpenViking 记忆栈 检索", "freehand-acp"]


def run(cmd):
    return subprocess.run(cmd, capture_output=True, text=True)


def main():
    ok = True
    targets = (
        ("fts", "ov-fts-search.py", [sys.executable]),
        ("recall", "ov-recall.mjs", [os.path.expanduser("~/.bun/bin/bun")]),
    )

    def check(q, sub, base_script, runner):
        b = run(runner + [os.path.join(BASE, base_script), q, "-n", "5", "--json"])
        r = run([BIN, "ovm", sub, q, "-n", "5", "--json"])
        bj, rj = json.loads(b.stdout), json.loads(r.stdout)
        if sub == "recall":
            bj.pop("ms", None)
            rj.pop("ms", None)
        if bj != rj or b.returncode != r.returncode:
            return f"FAIL {sub} {q!r}: rc {b.returncode}/{r.returncode}"
        return None

    jobs = [(q, *t) for q in QUERIES for t in targets]
    with ThreadPoolExecutor(max_workers=8) as pool:
        for msg in pool.map(lambda job: check(*job), jobs):
            if msg:
                print(msg, file=sys.stderr)
                ok = False
    with tempfile.TemporaryDirectory() as td:
        body = os.path.join(td, "body.md")
        with open(body, "w", encoding="utf-8") as f:
            f.write("# 对拍测试\n\n一条用于验证契约的临时内容。\n")
        b = run([sys.executable, os.path.join(BASE, "ov-remember.py"), "--help"])
        r = run([BIN, "ovm", "remember", "--help"])
        if b.stdout != r.stdout or b.returncode != r.returncode:
            print("FAIL remember --help", file=sys.stderr)
            ok = False
        r = run([BIN, "ovm", "write", "--file", body, "--title", "ovm_diff_probe", "--dry-run"])
        expected = "[将新建] viking://user/default/memories/events/"
        if r.returncode != 0 or expected not in r.stdout or not r.stdout.endswith("ovm_diff_probe.md  (通道 viking)\n"):
            print("FAIL write --dry-run", file=sys.stderr)
            ok = False
        for flag in ("--help", "-h"):
            for sub in ("recall", "fts", "remember", "write", "replace"):
                r = run([BIN, "ovm", sub, flag])
                if r.returncode != 0:
                    print(f"FAIL help {sub} {flag}", file=sys.stderr)
                    ok = False
        r = run([BIN, "ovm", "unknown-cmd"])
        if r.returncode != 2:
            print("FAIL unknown-cmd rc", file=sys.stderr)
            ok = False
        # argv0 硬链入口的透传不得重复拼子命令名
        for sub, target in (("read", "viking://user/default/memories/bench_qwen4_scratch/OVZQTEST.md"),
                            ("ls", "viking://user/default/memories/bench_qwen4_scratch")):
            r = run([BIN, "ovm", sub, target])
            if "read read" in r.stdout or "ls ls" in r.stdout or r.returncode != 0:
                print(f"FAIL argv0 passthrough {sub}", file=sys.stderr)
                ok = False
    print("ovm diff: ok" if ok else "ovm diff: FAILED")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
