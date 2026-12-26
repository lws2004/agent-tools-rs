#!/usr/bin/env python3
"""差分测试：atools hook runtime-choice 与 tests/baseline/runtime-choice.py 对拍。

等价用例逐项比对 rc/stderr；新增行为（命令前缀豁免、修正失效提示语）单列验证。
用法: diff-runtime-choice.py [--rust-bin PATH]
退出码: 0 全部一致 / 1 有差异
"""
import json
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RUST = str(ROOT / "target/debug/atools")
if "--rust-bin" in sys.argv:
    RUST = sys.argv[sys.argv.index("--rust-bin") + 1]
BASELINE = ROOT / "tests/baseline/runtime-choice.py"

EQUIV = [
    ("plain -c", "python3 -c 'print(1+1)'"),
    ("heredoc", "python3 - <<'PY'\nprint(1+1)\nPY"),
    ("numpy", "python3 -c 'import numpy; print(numpy.__version__)'"),
    ("subprocess", "python3 -c 'import subprocess; print(1)'"),
    ("uv run", "uv run python -c 'print(1+1)'"),
    ("uvx", "uvx ruff check ."),
    ("jq", "jq -n '1+1'"),
    ("mixed segments", "echo hi; python3 -c 'print(1+1)'"),
    ("quoted separator", "python3 -c 'print(\"a;b\")'"),
    ("binary mode", "python3 -c \"open('x','rb').read()\""),
    ("empty", "   "),
]

# 原版「env 前缀自助豁免」已按 0007 修订移除：新实现与原版一致都拦截；
# 提示语也不再提 FH_ALLOW_PYTHON_INLINE。
NEW_BEHAVIOR = [
    ("env prefix no longer opt-out", "FH_ALLOW_PYTHON_INLINE=1 python3 -c 'print(1+1)'"),
]

def invoke(cmd, command):
    env = dict(os.environ)
    env.pop("FH_ALLOW_PYTHON_INLINE", None)
    return subprocess.run(cmd, input=json.dumps({"command": command}),
                          capture_output=True, text=True, env=env)

failures = 0
for label, command in EQUIV:
    py = invoke([sys.executable, str(BASELINE)], command)
    rs = invoke([RUST, "hook", "runtime-choice"], command)
    # 原版提示语尾句「…或由宿主进程设置 FH_ALLOW_PYTHON_INLINE=1。」已随逃逸开关移除。
    norm = lambda t: t.replace("，或由宿主进程设置 FH_ALLOW_PYTHON_INLINE=1。", "。").replace(
        "或设置 FH_ALLOW_PYTHON_INLINE=1。", "。"
    )
    if (py.returncode, norm(py.stderr.strip())) != (rs.returncode, norm(rs.stderr.strip())):
        failures += 1
        print(f"FAIL {label}:\n  py=({py.returncode}, {py.stderr.strip()!r})\n  rs=({rs.returncode}, {rs.stderr.strip()!r})")

for label, command in NEW_BEHAVIOR:
    py = invoke([sys.executable, str(BASELINE)], command)
    rs = invoke([RUST, "hook", "runtime-choice"], command)
    if py.returncode != 2 or rs.returncode != 2 or "FH_ALLOW_PYTHON_INLINE" in rs.stderr:
        failures += 1
        print(f"FAIL {label}: py={py.returncode} rs={rs.returncode} err={rs.stderr.strip()!r}")

if failures:
    print(f"diff-runtime-choice: {failures} case(s) differ")
    sys.exit(1)
print(f"diff-runtime-choice: {len(EQUIV) + len(NEW_BEHAVIOR)} cases passed")
