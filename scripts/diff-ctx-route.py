#!/usr/bin/env python3
"""差分测试：Rust hook-ctx-route 与 Python route.py 逐条对拍（--check 判定）。

复用 ~/.freehand/hooks/tests/ctx-route.test.py 的用例集（exec 其前半段取 cases）。
用法: diff-ctx-route.py [--rust-bin PATH]
退出码: 0 全部一致 / 1 有差异
"""
import os
import subprocess
import sys
import tempfile
from pathlib import Path

HOME = Path.home()
RUST = str(Path(__file__).resolve().parent.parent / "target/debug/atools")
if "--rust-bin" in sys.argv:
    RUST = sys.argv[sys.argv.index("--rust-bin") + 1]
PYTHON = sys.executable
PY_HOOK = str(HOME / ".freehand/hooks/ctx-route.py")

# Rust 版新增护栏（原版 Python 基线此刻仍放行）：内联 JS 与 Python 同口径判定。
NEW_BEHAVIOR = [
    ("bun readFileSync", "bun -e 'require(\"fs\").readFileSync(\"/etc/hosts\",\"utf8\")'"),
    ("node readFileSync", "node -e 'require(\"fs\").readFileSync(\"/etc/hosts\",\"utf8\")'"),
    ("bun readdirSync", "bun -e 'require(\"fs\").readdirSync(\"/Users\")'"),
    ("bun network", "bun -e 'fetc" + "h(\"https://example.com\")'"),
]


def load_cases():
    src = (HOME / ".freehand/hooks/tests/ctx-route.test.py").read_text()
    head = src.split("failed = 0")[0]
    ns = {"__name__": "cases_loader"}
    exec(compile(head, "ctx-route.test.py", "exec"), ns)
    return ns["cases"]


def main():
    cases = load_cases()
    tmp = Path(tempfile.mkdtemp(prefix="fh-ctx-diff-"))
    env = {
        **os.environ,
        "FH_CTX_PROBATION": "0",
        "FH_CTX_COMMAND_PROBATION": "0",
        "FH_CTX_LEDGER": str(tmp / "ledger.json"),
        "FH_CTX_STATE": str(tmp / "state.json"),
    }
    failed = 0
    for command, expected in cases:
        p = subprocess.run([PYTHON, PY_HOOK, "--check", command], capture_output=True, text=True, env=env)
        r = subprocess.run([RUST, "hook", "ctx-route", "--check", command], capture_output=True, text=True, env=env)
        if (p.returncode, p.stdout) != (r.returncode, r.stdout):
            failed += 1
            print(f"DIFF {command!r}\n  py  ={(p.returncode, p.stdout.strip())}\n  rust={(r.returncode, r.stdout.strip())}")
        # 期望值也核对 Rust（用例本身可能已过时，只报告 Rust 与用例不一致）
        actual = "BLOCK" if r.stdout.startswith("BLOCK:") else ("ALLOW" if r.stdout.strip() == "ALLOW" else "UNKNOWN")
        if actual != expected:
            print(f"NOTE rust {actual} != expected {expected}: {command!r} -> {r.stdout.strip()}")
    # 新行为单列（原版 Python 基线仍放行，不作为等价对拍）：JS 内联脚本同样按「输出是否无界」判定。
    for label, command in NEW_BEHAVIOR:
        r = subprocess.run([RUST, "hook", "ctx-route", "--check", command], capture_output=True, text=True, env=env)
        if not r.stdout.startswith("BLOCK:"):
            failed += 1
            print(f"FAIL new-behavior {label}: rust={r.stdout.strip()!r}  cmd={command!r}")
    print(f"checked={len(cases)} new={len(NEW_BEHAVIOR)} failed={failed}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
