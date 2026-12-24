#!/usr/bin/env python3
"""差分测试：Rust hook-parallel-patch 与 Python patch.py（--no-app，隔离 HOME）。

覆盖 patched / unpatched / v1 / missing / partial / mismatch 状态与 --ensure 写回、
config.json indent=1 格式、日志。
用法: diff-parallel-patch.py [--rust-bin PATH]
退出码: 0 全部一致 / 1 有差异
"""
import ast
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HOME = Path.home()
RUST = str(Path(__file__).resolve().parent.parent / "target/debug/atools")
if "--rust-bin" in sys.argv:
    RUST = sys.argv[sys.argv.index("--rust-bin") + 1]
PYTHON = sys.executable
PATCH_PY = str(HOME / ".agents/scripts/freehand-parallel/patch.py")
REAL_CLI = HOME / ".local/share/uv/tools/freehand-ai/lib/python3.15/site-packages/freehand"
REL_AGENT = Path(".local/share/uv/tools/freehand-ai/lib/python3.15/site-packages/freehand/runtime/agent.py")
REL_SESSION = Path(".local/share/uv/tools/freehand-ai/lib/python3.15/site-packages/freehand/session.py")
ENV = {"MARK": "# [local-parallel-patch-v2]", "OLD_MARK": "# [local-parallel-patch]"}


def eval_node(n):
    if isinstance(n, ast.Constant):
        return n.value
    if isinstance(n, ast.Name):
        return ENV[n.id]
    if isinstance(n, ast.BinOp) and isinstance(n.op, ast.Add):
        return eval_node(n.left) + eval_node(n.right)
    if isinstance(n, ast.Tuple):
        return tuple(eval_node(e) for e in n.elts)
    if isinstance(n, ast.List):
        return [eval_node(e) for e in n.elts]
    raise ValueError(ast.dump(n))


def load_subs():
    tree = ast.parse(Path(PATCH_PY).read_text())
    out = []
    for node in ast.walk(tree):
        if isinstance(node, ast.FunctionDef) and node.name == "apply_patch":
            for stmt in ast.walk(node):
                if isinstance(stmt, ast.Assign) and any(
                    isinstance(t, ast.Name) and t.id == "subs" for t in stmt.targets
                ):
                    if isinstance(stmt.value, ast.List) and stmt.value.elts:
                        out.append([tuple(eval_node(e)) for e in stmt.value.elts])
    return max(out, key=len), min(out, key=len)


AGENT_SUBS, SESSION_SUBS = load_subs()
PATCHED_AGENT = (REAL_CLI / "runtime/agent.py").read_text()
PATCHED_SESSION = (REAL_CLI / "session.py").read_text()


def unpatched(text, subs):
    out = text
    for old, new in reversed(subs):
        if new not in out:
            raise SystemExit(f"cannot reverse sub: {new[:60]!r}")
        out = out.replace(new, old)
    return out


UNPATCHED_AGENT = unpatched(PATCHED_AGENT, AGENT_SUBS)
UNPATCHED_SESSION = unpatched(PATCHED_SESSION, SESSION_SUBS)
V1_SESSION = PATCHED_SESSION.replace(ENV["MARK"], ENV["OLD_MARK"])
PARTIAL_AGENT = PATCHED_AGENT.replace("self._procs: set[subprocess.Popen] = set()", "self._procs = set()")
MISMATCH_AGENT = UNPATCHED_AGENT.replace("import threading\n", "import threading  # changed\n", 1)


def setup(home, agent_text, session_text, config_text=None):
    for rel, text in ((REL_AGENT, agent_text), (REL_SESSION, session_text)):
        if text is None:
            continue
        p = home / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)
    if config_text is not None:
        cp = home / ".freehand/config.json"
        cp.parent.mkdir(parents=True, exist_ok=True)
        cp.write_text(config_text)


def norm(text, home):
    return text.replace(str(home), "<HOME>")


def run(cmd, home):
    env = {"HOME": str(home), "PATH": os.environ.get("PATH", "/usr/bin:/bin")}
    r = subprocess.run(cmd, capture_output=True, text=True, env=env)
    return r.returncode, norm(r.stdout, home), norm(r.stderr, home)


def strip_log(text, home):
    out = []
    for line in norm(text, home).splitlines():
        parts = line.split(" ", 1)
        out.append("<ts> " + parts[1] if len(parts) == 2 else line)
    return "\n".join(out)


def main():
    failed = 0
    states = [
        ("patched", PATCHED_AGENT, PATCHED_SESSION),
        ("unpatched", UNPATCHED_AGENT, UNPATCHED_SESSION),
        ("v1-session", PATCHED_AGENT, V1_SESSION),
        ("missing", None, None),
        ("partial", PARTIAL_AGENT, PATCHED_SESSION),
        ("mismatch", MISMATCH_AGENT, UNPATCHED_SESSION),
    ]
    configs = [
        None,
        json.dumps({"model": "m", "parallel_bash_calls": False}),
        json.dumps({"model": "m", "connections": {"a": {"config": {"x": 1}}}}, ensure_ascii=False),
    ]
    for state_name, agent_text, session_text in states:
        for cfg_text in configs:
            for mode in ("--check", "--dry-run", "--ensure"):
                py_home = Path(tempfile.mkdtemp(prefix="fh-pp-py-"))
                rs_home = Path(tempfile.mkdtemp(prefix="fh-pp-rs-"))
                try:
                    for h in (py_home, rs_home):
                        setup(h, agent_text, session_text, cfg_text)
                    a = run([PYTHON, PATCH_PY, mode, "--no-app"], py_home)
                    b = run([RUST, "hook", "parallel-patch", mode, "--no-app"], rs_home)
                    if a != b:
                        failed += 1
                        print(f"DIFF {state_name} cfg={cfg_text is not None} {mode}:\n  py  ={a}\n  rust={b}")
                    # 文件与配置写回对比
                    for rel in (REL_AGENT, REL_SESSION, Path(".freehand/config.json")):
                        pa, pb = py_home / rel, rs_home / rel
                        ta = pa.read_text() if pa.exists() else "<missing>"
                        tb = pb.read_text() if pb.exists() else "<missing>"
                        if ta != tb:
                            failed += 1
                            print(f"DIFF {state_name} cfg={cfg_text is not None} {mode} file {rel}")
                    la, lb = py_home / ".freehand/logs/freehand-parallel-patch.log", rs_home / ".freehand/logs/freehand-parallel-patch.log"
                    ta = strip_log(la.read_text(), py_home) if la.exists() else ""
                    tb = strip_log(lb.read_text(), rs_home) if lb.exists() else ""
                    if ta != tb:
                        failed += 1
                        print(f"DIFF {state_name} cfg={cfg_text is not None} {mode} log:\n  py  ={ta!r}\n  rust={tb!r}")
                finally:
                    shutil.rmtree(py_home, ignore_errors=True)
                    shutil.rmtree(rs_home, ignore_errors=True)
    print(f"failed={failed}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
