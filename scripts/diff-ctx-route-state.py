#!/usr/bin/env python3
"""差分测试：Rust hook-ctx-route 与 Python route.py 的台账/试探/状态与 hook 模式。

覆盖 ledger.test.py 的场景：probation、exact/shape 台账、普通命令族试探、流命令硬拦、
hook stdin 模式（exit code + stderr）。
用法: diff-ctx-route-state.py [--rust-bin PATH]
退出码: 0 全部一致 / 1 有差异
"""
import hashlib
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HOME = Path.home()
RUST = (
    sys.argv[sys.argv.index("--rust-bin") + 1]
    if "--rust-bin" in sys.argv
    else str(Path(__file__).resolve().parent.parent / "target/debug/atools")
)
PYTHON = sys.executable
PY_HOOK = str(HOME / ".freehand/hooks/ctx-route.py")

spec = importlib.util.spec_from_file_location("route_mod", str(HOME / ".freehand/context-mode/route.py"))
assert spec is not None and spec.loader is not None, "无法加载 route.py"
route_mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(route_mod)

CMD = "python3 - <<'PY'\nprint(open('/etc/hosts').read())\nPY"
INLINE = "python3 -c \"print(open('/etc/hosts').read())\""
NORMAL = "git log"
EXACT = "exact:" + hashlib.sha1(CMD.encode()).hexdigest()
SHAPE = "shape:" + hashlib.sha1(route_mod._shape(CMD).encode()).hexdigest()
NORMAL_EXACT = "exact:" + hashlib.sha1(NORMAL.encode()).hexdigest()


TS_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}$")


def strip_ts(o):
    if isinstance(o, dict):
        return {k: ("<ts>" if k == "ts" else strip_ts(v)) for k, v in o.items()}
    if isinstance(o, str) and TS_RE.match(o):
        return "<ts>"
    return o


class Runner:
    def __init__(self, kind):
        self.kind = kind
        self.home = Path(tempfile.mkdtemp(prefix=f"fh-ctxstate-{kind}-"))
        (self.home / ".freehand/hooks").mkdir(parents=True)
        (self.home / ".agents/scripts").mkdir(parents=True)
        # 隔离 HOME 下补齐 Python 版依赖的共享模块与兼容层脚本
        shutil.copy2(HOME / ".freehand/hooks/state_lock.py", self.home / ".freehand/hooks/state_lock.py")
        for name in ("shell_compat.py", "grep-to-ugrep", "find-to-bfs", "find-delete-run"):
            shutil.copy2(HOME / ".agents/scripts" / name, self.home / ".agents/scripts" / name)
        self.cfg = self.home / ".freehand/hooks/ctx-route.json"
        self.ledger = self.home / "output-ledger.json"
        self.state = self.home / "session-state.json"

    def env(self, extra=None):
        e = {
            "HOME": str(self.home),
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            "FH_CTX_LEDGER": str(self.ledger),
            "FH_CTX_STATE": str(self.state),
        }
        if extra:
            e.update(extra)
        return e

    def set_cfg(self, cfg):
        self.cfg.write_text(json.dumps(cfg))

    def set_ledger(self, data):
        self.ledger.write_text(json.dumps(data))

    def set_state(self, data):
        self.state.write_text(json.dumps(data))

    def check(self, command, session=None):
        if self.kind == "py":
            cmd = [PYTHON, PY_HOOK, "--check", command]
            if session:
                cmd += ["--session", session]
        else:
            cmd = [RUST, "hook", "ctx-route", "--check", command]
            if session:
                cmd += ["--session", session]
        r = subprocess.run(cmd, capture_output=True, text=True, env=self.env())
        return r.returncode, r.stdout.strip(), r.stderr.strip()

    def hook(self, event):
        payload = json.dumps(event)
        if self.kind == "py":
            cmd = [PYTHON, PY_HOOK]
        else:
            cmd = [RUST, "hook", "ctx-route"]
        r = subprocess.run(cmd, input=payload, capture_output=True, text=True, env=self.env())
        return r.returncode, r.stdout, r.stderr

    def read_state(self):
        try:
            return strip_ts(json.loads(self.state.read_text()))
        except Exception:
            return None

    def cleanup(self):
        shutil.rmtree(self.home, ignore_errors=True)


def main():
    failed = 0
    steps = [
        ("no-probation-block", {}, {}, {}, CMD, None),
        ("probation-allow", {"probation": True}, {}, {}, CMD, None),
        ("exact-small", {"probation": True}, {EXACT: {"max": 900, "n": 1}}, {}, CMD, None),
        ("exact-big", {"probation": True}, {EXACT: {"max": 50000, "n": 1}}, {}, CMD, None),
        ("exact-bad", {"probation": True}, {EXACT: {"max": 900, "n": 1, "bad": True}}, {}, CMD, None),
        ("shape-small", {"probation": True}, {SHAPE: {"max": 1500, "n": 3}}, {}, CMD, None),
        ("shape-bad", {"probation": True}, {SHAPE: {"max": 1500, "n": 3, "bad": True}}, {}, CMD, None),
        ("inline-probation", {"probation": True}, {}, {}, INLINE, None),
        ("cmd-probation-off", {"command_probation": 0}, {}, {}, NORMAL, "s1"),
        ("cmd-probation-on-1", {"command_probation": 1}, {}, {}, NORMAL, "s1"),
        ("cmd-probation-on-2", {"command_probation": 1}, {}, None, NORMAL, "s1"),
        ("stream-follow-hard", {"command_probation": 1}, {}, None, "tail -f /tmp/x", "s2"),
        ("normal-big-ledger", {}, {NORMAL_EXACT: {"max": 99999, "n": 1}}, None, NORMAL, "s3"),
    ]
    runners = {"py": Runner("py"), "rs": Runner("rs")}
    try:
        for name, cfg, ledger, state, command, session in steps:
            for r in runners.values():
                r.set_cfg(cfg)
                r.set_ledger(ledger)
                if state is not None:
                    r.set_state(state)
            a = runners["py"].check(command, session)
            b = runners["rs"].check(command, session)
            # 新版修正：--check 为只读判定，不写试探状态。
            sa, sb = runners["py"].read_state(), runners["rs"].read_state()
            if sb != {}:
                failed += 1
                print(f"DIFF {name} check-readonly state: rust={sb}")
            if name == "cmd-probation-on-2":
                # 原版靠 --check 污染状态实现第二次拦截，新版 --check 只读故继续放行。
                if b != (0, "ALLOW", ""):
                    failed += 1
                    print(f"DIFF {name} check-readonly: rust={b}")
                continue
            if a != b:
                failed += 1
                print(f"DIFF {name}:\n  py  ={a}\n  rust={b}")
        # 新版修正：--check 为只读判定，不写试探计数；非法 session 拒绝。
        for r in runners.values():
            r.set_cfg({"command_probation": 1})
            r.set_state({})
        s1 = "s-check-readonly"
        a = runners["rs"].check(NORMAL, s1)
        b = runners["rs"].check(NORMAL, s1)
        st = runners["rs"].read_state()
        if a != b or st:
            failed += 1
            print(f"DIFF check-readonly: a={a} b={b} state={st}")
        bad = runners["rs"].check(NORMAL, "../escape")
        if bad[0] != 2:
            failed += 1
            print(f"DIFF invalid-session: {bad}")
        # 新版机械护栏：直接 cat 二进制文件拦截；管道/重定向下游消化放行。
        for r in runners.values():
            r.set_cfg({})
            r.set_ledger({})
        binp = Path("/Users/lanws/.local/bin/shims/grep")
        if binp.is_file():
            cases = [
                ("binary-dump-block", f"cat {binp}", True),
                ("binary-dump-pipe-allow", f"cat {binp} | strings | head -n 5", False),
                ("binary-dump-redirect-allow", f"cat {binp} > /tmp/x.bin", False),
            ]
            for name, cmd, want_block in cases:
                _, out, _ = runners["rs"].check(cmd)
                blocked = out.startswith("BLOCK:")
                if blocked != want_block:
                    failed += 1
                    print(f"DIFF {name}: want_block={want_block} got={out[:120]}")
                # 同步更新 scripts/diff-ctx-route.py 中对应的新行为期望
                if name == "binary-dump-block" and not blocked:
                    failed += 1
        # hook 模式（stdin event）
        hook_cases = [
            ("hook-block", {"command_probation": 1}, {"command": NORMAL, "session": "h1"}),
            ("hook-block-again", {"command_probation": 1}, {"command": NORMAL, "session": "h1"}),
            ("hook-allow", {}, {"command": "echo hi", "session": "h2"}),
            ("hook-empty", {}, {"command": "  ", "session": "h3"}),
            ("hook-invalid", {}, {"session": "h4"}),
        ]
        for name, cfg, event in hook_cases:
            for r in runners.values():
                r.set_cfg(cfg)
            a = runners["py"].hook(event)
            b = runners["rs"].hook(event)
            if a != b:
                failed += 1
                print(f"DIFF {name}:\n  py  ={a}\n  rust={b}")
    finally:
        for r in runners.values():
            r.cleanup()
    print(f"failed={failed}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
