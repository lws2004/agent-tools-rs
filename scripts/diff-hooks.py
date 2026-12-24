#!/usr/bin/env python3
"""差分测试：Rust hook 与 Python 原版在隔离 HOME 下逐项对拍。

覆盖 hook-lang / link-agent-skills / hook-skill-autolink / hook-output-ledger。
用法: diff-hooks.py [--rust-bin PATH]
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

HOME = Path.home()
RUST = str(Path(__file__).resolve().parent.parent / "target/debug/atools")
if "--rust-bin" in sys.argv:
    RUST = sys.argv[sys.argv.index("--rust-bin") + 1]
PYTHON = sys.executable
LANG_PY = str(HOME / ".freehand/hooks/lang.py")
LEDGER_PY = str(HOME / ".freehand/hooks/output-ledger.py")
AUTOLINK_PY = str(HOME / ".freehand/hooks/skill-autolink.py")
LINK_SH = str(HOME / ".agents/scripts/link-agent-skills.sh")


def run(cmd, env, stdin=None, cwd=None):
    r = subprocess.run(cmd, env=env, input=stdin, capture_output=True, text=True, cwd=cwd)
    return r.returncode, r.stdout, r.stderr


def base_env(home, extra=None):
    env = {
        "HOME": str(home),
        "PATH": "/usr/bin:/bin",
        "LC_ALL": "C",
        "LANG": "C",
    }
    if extra:
        env.update(extra)
    return env


def snapshot(root, rels):
    out = {}
    for rel in rels:
        p = Path(root) / rel
        if p.is_symlink():
            out[rel] = "LINK:" + os.readlink(p)
        elif p.is_dir():
            out[rel] = "DIR"
        elif p.is_file():
            out[rel] = p.read_text(errors="replace")
        else:
            out[rel] = "MISSING"
    return out


def diff_snapshot(label, a, b):
    failed = 0
    for k in sorted(set(a) | set(b)):
        if a.get(k) != b.get(k):
            failed += 1
            print(f"DIFF {label} {k}:\n  py  ={a.get(k)!r}\n  rust={b.get(k)!r}")
    return failed


def setup_lang_fixture(home):
    disc = home / ".agents/discipline"
    disc.mkdir(parents=True)
    shutil.copy(HOME / ".agents/discipline/global-discipline.md", disc / "global-discipline.md")
    shutil.copy(HOME / ".agents/discipline/language_source.py", disc / "language_source.py")
    (home / ".agents/skills").mkdir(parents=True)
    sessions = home / ".freehand/sessions"
    (sessions / "s1").mkdir(parents=True)
    (sessions / "s1/prompt.md").write_text("你好\n", encoding="utf-8")
    (sessions / "s2").mkdir(parents=True)
    (sessions / "s2/prompt.md").write_text(
        "abc\n\n<!-- language-anchor:start -->\n"
        "<!-- 本区块由 ~/.freehand/hooks/lang.py (on_session_start hook) 从 SSOT 的语言条目生成,请勿手改。 -->\n"
        "OLD\n<!-- language-anchor:end -->\n\n"
        "<!-- lang-near:start -->\n[lang-near] old\n<!-- lang-near:end -->\n",
        encoding="utf-8",
    )
    (sessions / "s3").mkdir(parents=True)
    (sessions / "s4").mkdir(parents=True)
    (sessions / "s4/prompt.md").write_text("x\n<!-- lang-near:start -->\nstray\n", encoding="utf-8")
    (sessions / "s5").mkdir(parents=True)
    (sessions / "s5/prompt.md").write_text(
        "<!-- language-anchor:start -->\na\n<!-- language-anchor:end -->\n"
        "<!-- language-anchor:start -->\nb\n<!-- language-anchor:end -->\n",
        encoding="utf-8",
    )
    (home / ".freehand/AGENTS.md").write_text("# Agents\n\n内容\n", encoding="utf-8")


def test_lang():
    failed = 0
    py_home = Path(tempfile.mkdtemp(prefix="fh-lang-py-"))
    rs_home = Path(tempfile.mkdtemp(prefix="fh-lang-rs-"))
    try:
        for h in (py_home, rs_home):
            setup_lang_fixture(h)
        env_py = base_env(py_home)
        env_rs = base_env(rs_home)
        # --check
        a = run([PYTHON, LANG_PY, "--check"], env_py)
        b = run([RUST, "hook", "lang", "--check"], env_rs)
        if a != b:
            failed += 1
            print(f"DIFF lang --check:\n  py  ={a}\n  rust={b}")
        # --all
        a = run([PYTHON, LANG_PY, "--all"], env_py)
        b = run([RUST, "hook", "lang", "--all"], env_rs)
        if a != b:
            failed += 1
            print(f"DIFF lang --all:\n  py  ={a}\n  rust={b}")
        rels = [f".freehand/sessions/{s}/prompt.md" for s in ("s1", "s2", "s3", "s4", "s5")] + [".freehand/AGENTS.md"]
        failed += diff_snapshot("lang --all", snapshot(py_home, rels), snapshot(rs_home, rels))
        # 幂等再跑 --check
        a = run([PYTHON, LANG_PY, "--check"], env_py)
        b = run([RUST, "hook", "lang", "--check"], env_rs)
        if a != b:
            failed += 1
            print(f"DIFF lang --check(2):\n  py  ={a}\n  rust={b}")
        # hook 模式 stdin
        (py_home / ".freehand/sessions/s6").mkdir(parents=True)
        (py_home / ".freehand/sessions/s6/prompt.md").write_text("fresh\n", encoding="utf-8")
        (rs_home / ".freehand/sessions/s6").mkdir(parents=True)
        (rs_home / ".freehand/sessions/s6/prompt.md").write_text("fresh\n", encoding="utf-8")
        ev = json.dumps({"event": "on_session_start", "session": "s6"})
        a = run([PYTHON, LANG_PY], env_py, stdin=ev)
        b = run([RUST, "hook", "lang"], env_rs, stdin=ev)
        if a != b:
            failed += 1
            print(f"DIFF lang hook:\n  py  ={a}\n  rust={b}")
        rels2 = [".freehand/sessions/s6/prompt.md"]
        failed += diff_snapshot("lang hook", snapshot(py_home, rels2), snapshot(rs_home, rels2))
        # 非法 stdin / 未知 session
        for payload in ("not-json", "{}", json.dumps({"session": "missing"})):
            a = run([PYTHON, LANG_PY], env_py, stdin=payload)
            b = run([RUST, "hook", "lang"], env_rs, stdin=payload)
            if a != b:
                failed += 1
                print(f"DIFF lang stdin {payload!r}:\n  py  ={a}\n  rust={b}")
    finally:
        shutil.rmtree(py_home, ignore_errors=True)
        shutil.rmtree(rs_home, ignore_errors=True)
    return failed


def setup_link_fixture(home):
    skills = home / ".agents/skills"
    for name in ("a", "b", "lark-x", "real", "old"):
        (skills / name).mkdir(parents=True)
        (skills / name / "SKILL.md").write_text(f"# {name}\n", encoding="utf-8")
    dst = home / ".freehand/skills"
    dst.mkdir(parents=True)
    (dst / "real").mkdir()
    (dst / "real/SKILL.md").write_text("# own\n", encoding="utf-8")
    os.symlink("/tmp/elsewhere", dst / "old")
    os.symlink("../../.agents/skills/gone", dst / "gone")
    os.symlink("../../.agents/skills/a", dst / "keep")


def dst_state(home):
    dst = home / ".freehand/skills"
    out = {}
    for p in sorted(dst.iterdir()):
        if p.is_symlink():
            out[p.name] = "LINK:" + os.readlink(p)
        elif p.is_dir():
            out[p.name] = "DIR"
        else:
            out[p.name] = "FILE"
    return out


def test_link_skills():
    failed = 0
    py_home = Path(tempfile.mkdtemp(prefix="fh-link-py-"))
    rs_home = Path(tempfile.mkdtemp(prefix="fh-link-rs-"))
    try:
        for h in (py_home, rs_home):
            setup_link_fixture(h)
        cases = [
            ["--client", "freehand"],
            ["--client", "freehand", "--dry-run"],
            ["--client", "freehand", "--force"],
            ["--client", "freehand", "--only", "a*"],
            ["--client", "freehand", "--exclude", "b*"],
            ["--client", "freehand", "--no-prune"],
        ]
        def norm(res, home):
            rc, out, err = res
            return (rc, out.replace(str(home), "<HOME>"), err.replace(str(home), "<HOME>"))
        for args in cases:
            a = norm(run(["bash", LINK_SH, *args], base_env(py_home)), py_home)
            b = norm(run([RUST, "link-agent-skills", *args], base_env(rs_home)), rs_home)
            if a != b:
                failed += 1
                print(f"DIFF link {args}:\n  py  ={a}\n  rust={b}")
            sa, sb = dst_state(py_home), dst_state(rs_home)
            if sa != sb:
                failed += 1
                print(f"DIFF link state {args}:\n  py  ={sa}\n  rust={sb}")
        # 不支持 client
        a = run(["bash", LINK_SH, "--client", "foo"], base_env(py_home))
        b = run([RUST, "link-agent-skills", "--client", "foo"], base_env(rs_home))
        if a != b:
            failed += 1
            print(f"DIFF link bad client:\n  py  ={a}\n  rust={b}")
        # 源目录不存在
        empty = Path(tempfile.mkdtemp(prefix="fh-link-empty-"))
        try:
            a = run(["bash", LINK_SH], base_env(empty))
            b = run([RUST, "link-agent-skills"], base_env(empty))
            if a != b:
                failed += 1
                print(f"DIFF link no src:\n  py  ={a}\n  rust={b}")
        finally:
            shutil.rmtree(empty, ignore_errors=True)
    finally:
        shutil.rmtree(py_home, ignore_errors=True)
        shutil.rmtree(rs_home, ignore_errors=True)
    return failed


def setup_autolink_fixture(home):
    for name in ("a", "b"):
        d = home / ".agents/skills" / name
        d.mkdir(parents=True)
        (d / "SKILL.md").write_text(f"# {name}\n", encoding="utf-8")
    (home / ".freehand/skills").mkdir(parents=True)
    scripts = home / ".agents/scripts"
    scripts.mkdir(parents=True)
    shutil.copy(LINK_SH, scripts / "link-agent-skills.sh")
    os.chmod(scripts / "link-agent-skills.sh", 0o755)


def test_skill_autolink():
    failed = 0
    py_home = Path(tempfile.mkdtemp(prefix="fh-auto-py-"))
    rs_home = Path(tempfile.mkdtemp(prefix="fh-auto-rs-"))
    try:
        for h in (py_home, rs_home):
            setup_autolink_fixture(h)
        for round_no in (1, 2):
            a = run([PYTHON, AUTOLINK_PY], base_env(py_home))
            b = run([RUST, "hook", "skill-autolink"], base_env(rs_home))
            if a != b:
                failed += 1
                print(f"DIFF autolink round{round_no}:\n  py  ={a}\n  rust={b}")
            sa, sb = dst_state(py_home), dst_state(rs_home)
            if sa != sb:
                failed += 1
                print(f"DIFF autolink state round{round_no}:\n  py  ={sa}\n  rust={sb}")
            state_a = (py_home / ".freehand/state/skill-autolink.sig").read_text() if (py_home / ".freehand/state/skill-autolink.sig").exists() else ""
            state_b = (rs_home / ".freehand/state/skill-autolink.sig").read_text() if (rs_home / ".freehand/state/skill-autolink.sig").exists() else ""
            if state_a != state_b:
                failed += 1
                print(f"DIFF autolink sig round{round_no}:\n  py  ={state_a!r}\n  rust={state_b!r}")
            la = (py_home / ".freehand/logs/skill-autolink.log").read_text() if (py_home / ".freehand/logs/skill-autolink.log").exists() else ""
            lb = (rs_home / ".freehand/logs/skill-autolink.log").read_text() if (rs_home / ".freehand/logs/skill-autolink.log").exists() else ""
            la = la.replace(str(py_home), "<HOME>")
            lb = lb.replace(str(rs_home), "<HOME>")
            if la != lb:
                failed += 1
                print(f"DIFF autolink log round{round_no}:\n  py  ={la!r}\n  rust={lb!r}")
    finally:
        shutil.rmtree(py_home, ignore_errors=True)
        shutil.rmtree(rs_home, ignore_errors=True)
    return failed


TS_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}$")


def strip_ts(obj):
    if isinstance(obj, dict):
        return {k: ("<ts>" if k == "ts" else strip_ts(v)) for k, v in obj.items()}
    if isinstance(obj, str) and TS_RE.match(obj):
        return "<ts>"
    return obj


def read_json(p):
    try:
        return json.loads(p.read_text())
    except Exception:
        return None


def setup_ledger_fixture(home):
    out = home / ".freehand/sessions/s1/log/outputs"
    out.mkdir(parents=True)
    (out / "t1_c1.txt").write_text("$ git log\nline1\nERROR: boom\n", encoding="utf-8")
    (out / "t2_c1.txt").write_text("$ cat f\nhello\n", encoding="utf-8")
    (out / "t3_c1.txt").write_text("$ cargo test\nrunning 1 test\nFAILED test_x\n", encoding="utf-8")
    (out / "t4_c1.txt").write_text("$ cd /tmp && cat f && cargo test\nboom\n", encoding="utf-8")


def test_output_ledger():
    failed = 0
    py_home = Path(tempfile.mkdtemp(prefix="fh-ledger-py-"))
    rs_home = Path(tempfile.mkdtemp(prefix="fh-ledger-rs-"))
    try:
        for h in (py_home, rs_home):
            setup_ledger_fixture(h)
        events = [
            {"session": "s1", "cwd": "/tmp", "command": "git log", "exit_code": 1},
            {"session": "s1", "cwd": "/tmp", "command": "cat f", "exit_code": 0},
            {"session": "s1", "cwd": "/tmp", "command": "cargo test", "exit_code": 101},
            {"session": "s1", "cwd": "/tmp", "command": "cd /tmp && cat f && cargo test", "exit_code": 1},
            {"session": "s1", "cwd": "/tmp", "command": "export X=1 && git log", "exit_code": 0},
            {"session": "s1", "cwd": "/tmp", "command": "  ", "exit_code": 0},
            {"session": "s1", "cwd": "/tmp", "command": "git log", "exit_code": "0"},
            {"session": "s1", "cwd": "/tmp", "command": "make", "exit_code": "1"},
        ]
        for ev in events:
            payload = json.dumps(ev)
            a = run([PYTHON, LEDGER_PY], base_env(py_home), stdin=payload)
            b = run([RUST, "hook", "output-ledger"], base_env(rs_home), stdin=payload)
            if a != b:
                failed += 1
                print(f"DIFF ledger run {ev}:\n  py  ={a}\n  rust={b}")
            la = read_json(py_home / ".freehand/state/ctx-route/output-ledger.json")
            lb = read_json(rs_home / ".freehand/state/ctx-route/output-ledger.json")
            if strip_ts(la) != strip_ts(lb):
                failed += 1
                print(f"DIFF ledger file after {ev}:\n  py  ={la}\n  rust={lb}")
            sa = read_json(py_home / ".freehand/state/ctx-route/session-state.json")
            sb = read_json(rs_home / ".freehand/state/ctx-route/session-state.json")
            if strip_ts(sa) != strip_ts(sb):
                failed += 1
                print(f"DIFF state file after {ev}:\n  py  ={sa}\n  rust={sb}")
            fa = py_home / ".freehand/state/ctx-route/failures.jsonl"
            fb = rs_home / ".freehand/state/ctx-route/failures.jsonl"
            ra = [strip_ts(json.loads(l)) for l in fa.read_text().splitlines()] if fa.exists() else []
            rb = [strip_ts(json.loads(l)) for l in fb.read_text().splitlines()] if fb.exists() else []
            if ra != rb:
                failed += 1
                print(f"DIFF failures after {ev}:\n  py  ={ra}\n  rust={rb}")
        # 非法 stdin：Python 对非对象 JSON 会抛 AttributeError，Rust 容错返回 0（已知改进）
        for payload in ("not-json", "[]"):
            a = run([PYTHON, LEDGER_PY], base_env(py_home), stdin=payload)
            b = run([RUST, "hook", "output-ledger"], base_env(rs_home), stdin=payload)
            if payload == "not-json":
                if a != b:
                    failed += 1
                    print(f"DIFF ledger stdin {payload!r}:\n  py  ={a}\n  rust={b}")
            elif b[0] != 0:
                failed += 1
                print(f"DIFF ledger stdin {payload!r}: rust should exit 0, got {b}")
    finally:
        shutil.rmtree(py_home, ignore_errors=True)
        shutil.rmtree(rs_home, ignore_errors=True)
    return failed


def main():
    failed = 0
    for name, fn in (
        ("lang", test_lang),
        ("link-agent-skills", test_link_skills),
        ("skill-autolink", test_skill_autolink),
        ("output-ledger", test_output_ledger),
    ):
        f = fn()
        print(f"{name}: {'OK' if f == 0 else f'FAILED ({f})'}")
        failed += f
    print(f"total failed={failed}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
