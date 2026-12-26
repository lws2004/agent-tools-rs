#!/usr/bin/env python3
"""行为回归：atools hook runtime-choice 的拦截契约。

原版 Python 已退役，本脚本只断言 Rust 实现的行为（rc / stderr 文案），
不再依赖任何原版脚本：换道判据保守（仅拦顺手内联 Python），
确需 Python 走 uv run python，且不再有 FH_ALLOW_PYTHON_INLINE 逃逸开关。
用法: diff-runtime-choice.py [--rust-bin PATH]
退出码: 0 全部通过 / 1 有失败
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

HINT = (
    "顺手内联 Python 脚本默认走 bun 跑 .ts（bun -e '<代码>'），本条未命中数据处理/科学计算/"
    "二进制解析或 uv 例外，按纪律改道；确需 Python 时用 uv run python。\n"
)

# (label, command, expected rc, expected stderr)
CASES = [
    ("plain -c", "python3 -c 'print(1+1)'", 2, HINT),
    ("heredoc", "python3 - <<'PY'\nprint(1+1)\nPY", 2, HINT),
    ("numpy", "python3 -c 'import numpy; print(numpy.__version__)'", 0, ""),
    ("subprocess", "python3 -c 'import subprocess; print(1)'", 2, HINT),
    ("uv run", "uv run python -c 'print(1+1)'", 0, ""),
    ("uvx", "uvx ruff check .", 0, ""),
    ("jq", "jq -n '1+1'", 0, ""),
    ("mixed segments", "echo hi; python3 -c 'print(1+1)'", 2, HINT),
    ("quoted separator", "python3 -c 'print(\"a;b\")'", 2, HINT),
    ("binary mode", "python3 -c \"open('x','rb').read()\"", 0, ""),
    ("empty", "   ", 0, ""),
    # 逃逸开关已移除：命令前缀与宿主 env 都不再放行，提示语也不再提该变量。
    ("env prefix no opt-out", "FH_ALLOW_PYTHON_INLINE=1 python3 -c 'print(1+1)'", 2, HINT),
]


def invoke(command, env):
    r = subprocess.run(
        [RUST, "hook", "runtime-choice"],
        input=json.dumps({"command": command}),
        capture_output=True,
        text=True,
        env=env,
    )
    return r.returncode, r.stderr


def main():
    failures = 0
    env = dict(os.environ)
    env.pop("FH_ALLOW_PYTHON_INLINE", None)
    for label, command, want_rc, want_err in CASES:
        rc, err = invoke(command, env)
        if rc != want_rc or (want_rc == 2 and err != want_err) or (want_rc == 0 and err != ""):
            failures += 1
            print(f"FAIL {label}: rc={rc} want={want_rc} err={err!r}")
    host_env = {**env, "FH_ALLOW_PYTHON_INLINE": "1"}
    rc, err = invoke("python3 -c 'print(1+1)'", host_env)
    if rc != 2 or "FH_ALLOW_PYTHON_INLINE" in err:
        failures += 1
        print(f"FAIL host env no opt-out: rc={rc} err={err!r}")
    if failures:
        print(f"diff-runtime-choice: {failures} case(s) failed")
        return 1
    print(f"diff-runtime-choice: {len(CASES) + 1} cases passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
