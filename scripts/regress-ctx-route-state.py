#!/usr/bin/env python3
"""行为回归：atools fh hook ctx-route 的台账/试探/状态与 hook 模式。

原版 route.py 已退役（原版对拍基线已删）；本脚本用隔离 HOME 下的临时状态，
直接断言 Rust 实现的 probed/台账/试探规则、--check 只读、非法 session 拒绝、
二进制直读拦截，以及 hook stdin 模式（exit code + stderr）。
用法: regress-ctx-route-state.py [--rust-bin PATH]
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
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RUST = (
    sys.argv[sys.argv.index("--rust-bin") + 1]
    if "--rust-bin" in sys.argv
    else str(Path.home() / ".local/bin/atools")
)

CMD = "python3 - <<'PY'\nprint(open('/etc/hosts').read())\nPY"
INLINE = "python3 -c \"print(open('/etc/hosts').read())\""
NORMAL = "git log"


def shape(command):
    s = re.sub(r"'(?:[^'\\]|\\.)*'", "<s>", command)
    s = re.sub(r'"(?:[^"\\]|\\.)*"', "<s>", s)
    s = re.sub(r"\b\d+\b", "<n>", s)
    return re.sub(r"\s+", " ", s).strip()[:400]


EXACT = "exact:" + hashlib.sha1(CMD.encode()).hexdigest()
SHAPE = "shape:" + hashlib.sha1(shape(CMD).encode()).hexdigest()
NORMAL_EXACT = "exact:" + hashlib.sha1(NORMAL.encode()).hexdigest()


class Runner:
    """隔离 HOME + 临时 ledger/state；配置与台账直接写文件。"""

    def __init__(self):
        self.home = Path(tempfile.mkdtemp(prefix="fh-ctxstate-"))
        (self.home / ".freehand/context-mode").mkdir(parents=True)
        self.cfg = self.home / ".freehand/context-mode/route.json"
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
        cmd = [RUST, "fh", "hook", "ctx-route", "--check", command]
        if session:
            cmd += ["--session", session]
        r = subprocess.run(cmd, capture_output=True, text=True, env=self.env())
        return r.returncode, r.stdout.strip(), r.stderr.strip()

    def hook(self, event):
        payload = json.dumps(event)
        r = subprocess.run([RUST, "fh", "hook", "ctx-route"], input=payload,
                           capture_output=True, text=True, env=self.env())
        return r.returncode, r.stdout, r.stderr

    def read_state(self):
        try:
            return json.loads(self.state.read_text())
        except Exception:
            return None

    def cleanup(self):
        shutil.rmtree(self.home, ignore_errors=True)


def is_block(out):
    return out.startswith("BLOCK:")


def main():
    failed = 0
    r = Runner()
    try:
        # (name, cfg, ledger, expected verdict, command, session)
        steps = [
            ("no-probation-block", {}, {}, True, CMD, None),
            ("probation-allow", {"probation": True}, {}, False, CMD, None),
            ("exact-small", {"probation": True}, {EXACT: {"max": 900, "n": 1}}, False, CMD, None),
            ("exact-big", {"probation": True}, {EXACT: {"max": 50000, "n": 1}}, True, CMD, None),
            ("exact-bad", {"probation": True}, {EXACT: {"max": 900, "n": 1, "bad": True}}, True, CMD, None),
            ("shape-small", {"probation": True}, {SHAPE: {"max": 1500, "n": 3}}, False, CMD, None),
            ("shape-bad", {"probation": True}, {SHAPE: {"max": 1500, "n": 3, "bad": True}}, True, CMD, None),
            ("inline-probation", {"probation": True}, {}, False, INLINE, None),
            ("cmd-probation-off", {"command_probation": 0}, {}, True, NORMAL, "s1"),
            ("cmd-probation-on-1", {"command_probation": 1}, {}, False, NORMAL, "s1"),
            ("cmd-probation-on-2", {"command_probation": 1}, {}, False, NORMAL, "s1"),
            ("stream-follow-hard", {"command_probation": 1}, {}, True, "tail -f /tmp/x", "s2"),
            ("normal-big-ledger", {}, {NORMAL_EXACT: {"max": 99999, "n": 1}}, True, NORMAL, "s3"),
        ]
        for name, cfg, ledger, want_block, command, session in steps:
            r.set_cfg(cfg)
            r.set_ledger(ledger)
            r.set_state({})
            rc, out, err = r.check(command, session)
            if rc != 0:
                failed += 1
                print(f"FAIL {name}: rc={rc} err={err!r}")
            elif is_block(out) != want_block:
                failed += 1
                print(f"FAIL {name}: want_block={want_block} got={out[:120]!r}")
            # 新版契约：--check 为只读判定，不写试探状态。
            st = r.read_state()
            if st != {}:
                failed += 1
                print(f"FAIL {name} check-readonly state: {st}")
        # cmd-probation-on-2 仍放行（因 --check 只读不消耗试探额度，已在上表断言）。
        # 非法 session 拒绝。
        r.set_cfg({"command_probation": 1})
        r.set_state({})
        rc, out, err = r.check(NORMAL, "../escape")
        if rc != 2 or "invalid session" not in err:
            failed += 1
            print(f"FAIL invalid-session: rc={rc} out={out!r} err={err!r}")
        # 机械护栏：直接 cat 二进制文件拦截；管道/重定向下游消化放行。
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
                _, out, _ = r.check(cmd)
                if is_block(out) != want_block:
                    failed += 1
                    print(f"FAIL {name}: want_block={want_block} got={out[:120]!r}")
        # hook 模式（stdin event）：首跑试探放行，第二次拦截；其余事件放行/容错。
        r.set_cfg({"command_probation": 1})
        r.set_ledger({})
        r.set_state({})
        hook_cases = [
            ("hook-block", {"command": NORMAL, "session": "h1"}, 0, ""),
            ("hook-block-again", {"command": NORMAL, "session": "h1"}, 2,
             "git 历史输出，输出无界。（触发段: git log）fhctx exec 'git log -n 20' '列出关键信息'"),
            ("hook-allow", {"command": "echo hi", "session": "h2"}, 0, ""),
            ("hook-empty", {"command": "  ", "session": "h3"}, 0, ""),
            ("hook-invalid", {"session": "h4"}, 0, ""),
        ]
        for name, event, want_rc, want_err in hook_cases:
            rc, out, err = r.hook(event)
            if rc != want_rc or out != "" or err.strip() != want_err:
                failed += 1
                print(f"FAIL {name}: got rc={rc} out={out!r} err={err!r} want=({want_rc}, '', {want_err!r})")
    finally:
        r.cleanup()
    print(f"failed={failed}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
