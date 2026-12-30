#!/usr/bin/env python3
"""行为回归：atools fh hook rtk-shell 生成的 shell function。

原版 rtk-shim.sh 已退役，本脚本用可控 fake rtk / 原生命令在隔离 PATH 下
逐条断言 atools fh hook rtk-shell 的 rc、stdout、stderr 与调用序列：
- 0/3 采纳改写后 eval；1/2 回落原生命令；
- 命令含参数 / 写子命令 / 零参数 rg/ls / cat 无参 / git 无子命令等回落原生；
- eval 退出码透传；rtk 改写结果与原命令等价时不递归；
- 修复原脚本 `|| true; rc=$?` 吞掉 rc=2 的缺陷：rc=2 且带输出时回落原生。
用法: regress-rtk-shell.py [--rust-bin PATH]
退出码: 0 全部通过 / 1 有失败
"""
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

if "-h" in sys.argv or "--help" in sys.argv:
    print(__doc__)
    sys.exit(0)

ROOT = Path(__file__).resolve().parent.parent
RUST = str(Path.home() / ".local/bin/atools")
if "--rust-bin" in sys.argv:
    RUST = sys.argv[sys.argv.index("--rust-bin") + 1]

FAKE_RTK = '''#!/usr/bin/env python3
import os, shlex, sys
log = os.environ["FAKE_RTK_LOG"]
with open(log, "a") as f:
    if sys.argv[1] == "rewrite":
        cmd = sys.argv[3] if len(sys.argv) > 3 else ""
        f.write("rewrite\\t" + cmd + "\\n")
        out = os.environ.get("FAKE_RTK_OUT")
        if out is None:
            out = "rtk " + cmd.strip()
        sys.stdout.write(out)
        sys.exit(int(os.environ.get("FAKE_RTK_RC", "3")))
    f.write("eval\\t" + " ".join(sys.argv[1:]) + "\\n")
    print("EVAL:rtk " + " ".join(sys.argv[1:]))
    sys.exit(int(os.environ.get("FAKE_EVAL_RC", "0")))
'''

FAKE_CMD = '''#!/usr/bin/env python3
import os, sys
name = os.path.basename(sys.argv[0])
with open(os.environ["FAKE_RTK_LOG"], "a") as f:
    f.write("native\\t" + name + "\\t" + " ".join(sys.argv[1:]) + "\\n")
print("NATIVE:" + name + (" " + " ".join(sys.argv[1:]) if len(sys.argv) > 1 else ""))
'''


def make_fake_bin(tmp):
    bin_dir = tmp / "bin"
    bin_dir.mkdir()
    rtk = bin_dir / "rtk"
    rtk.write_text(FAKE_RTK)
    rtk.chmod(0o755)
    for name in ("rg", "ls", "cat", "git"):
        p = bin_dir / name
        p.write_text(FAKE_CMD)
        p.chmod(0o755)
    return bin_dir


def run_case(loader, command, bin_dir, log, extra_env=None):
    if log.exists():
        log.unlink()
    env = {
        "HOME": str(bin_dir.parent),
        "PATH": f"{bin_dir}:/usr/bin:/bin",
        "LC_ALL": "C",
        "FAKE_RTK_LOG": str(log),
    }
    if extra_env:
        env.update(extra_env)
    script = f"{loader}\n{command}\n"
    r = subprocess.run(["bash", "-c", script], env=env, capture_output=True, text=True)
    calls = log.read_text().splitlines() if log.exists() else []
    return r.returncode, r.stdout, r.stderr, calls


# (label, command, extra_env, expected (rc, stdout, stderr, calls))
CASES = [
    ("rg foo", "rg foo", {},
     (0, "EVAL:rtk rg foo\n", "", ["rewrite\trg foo ", "eval\trg foo"])),
    ("rg quoted", "rg -n 'a b' file", {},
     (0, "EVAL:rtk rg -n a b file\n", "", ["rewrite\trg -n a\\ b file ", "eval\trg -n a b file"])),
    ("ls -la", "ls -la", {},
     (0, "EVAL:rtk ls -la\n", "", ["rewrite\tls -la ", "eval\tls -la"])),
    ("cat file", "cat file", {},
     (0, "EVAL:rtk cat file\n", "", ["rewrite\tcat file ", "eval\tcat file"])),
    ("cat no args", "cat", {},
     (0, "NATIVE:cat\n", "", ["native\tcat\t"])),
    ("cat redirect", "cat < /dev/null", {},
     (0, "NATIVE:cat\n", "", ["native\tcat\t"])),
    ("git status", "git status", {},
     (0, "EVAL:rtk git status\n", "", ["rewrite\tgit status ", "eval\tgit status"])),
    ("git log", "git log --oneline -5", {},
     (0, "EVAL:rtk git log --oneline -5\n", "", ["rewrite\tgit log --oneline -5 ", "eval\tgit log --oneline -5"])),
    ("git write", "git add x", {},
     (0, "NATIVE:git add x\n", "", ["native\tgit\tadd x"])),
    ("git no sub", "git", {},
     (0, "NATIVE:git\n", "", ["native\tgit\t"])),
    # 缺陷修复：bash 的 printf '%q ' 零参仍输出 ''，不得把无参数变成空串参数；
    # 无参仍交给 rtk rewrite 判定（ls 采纳改写，rg 在真实 rtk 返回 rc=1 回落原生）。
    ("rg no args rewritten", "rg", {},
     (0, "EVAL:rtk rg\n", "", ["rewrite\trg", "eval\trg"])),
    ("ls no args", "ls", {},
     (0, "EVAL:rtk ls\n", "", ["rewrite\tls", "eval\tls"])),
    ("rg no args rc=1", "rg", {"FAKE_RTK_RC": "1", "FAKE_RTK_OUT": ""},
     (0, "NATIVE:rg\n", "", ["rewrite\trg", "native\trg\t"])),
    ("rc=1 no rewrite", "rg foo", {"FAKE_RTK_RC": "1", "FAKE_RTK_OUT": ""},
     (0, "NATIVE:rg foo\n", "", ["rewrite\trg foo ", "native\trg\tfoo"])),
    ("rc=2 deny empty", "rg foo", {"FAKE_RTK_RC": "2", "FAKE_RTK_OUT": ""},
     (0, "NATIVE:rg foo\n", "", ["rewrite\trg foo ", "native\trg\tfoo"])),
    ("rc=0 auto allow", "ls -la", {"FAKE_RTK_RC": "0"},
     (0, "EVAL:rtk ls -la\n", "", ["rewrite\tls -la ", "eval\tls -la"])),
    ("eval rc propagate", "rg foo", {"FAKE_EVAL_RC": "17"},
     (17, "EVAL:rtk rg foo\n", "", ["rewrite\trg foo ", "eval\trg foo"])),
    # 真实 rtk rewrite 输出为 `rtk rg foo`；此处覆盖带引号的等价形态
    ("rtk quoted form", "rg foo", {"FAKE_RTK_OUT": "rtk 'rg' 'foo'"},
     (0, "EVAL:rtk rg foo\n", "", ["rewrite\trg foo ", "eval\trg foo"])),
    # 缺陷修复：rc=2 且带 deny 输出时必须回落原生，不能误 eval 被拒绝的改写。
    ("deny with output", "rg foo", {"FAKE_RTK_RC": "2", "FAKE_RTK_OUT": "denied message"},
     (0, "NATIVE:rg foo\n", "", ["rewrite\trg foo ", "native\trg\tfoo"])),
    # 防递归：rtk rewrite 原样返回命令时不得 eval 自身。
    ("no recursion", "rg foo", {"FAKE_RTK_RC": "3", "FAKE_RTK_OUT": "rg foo"},
     (0, "NATIVE:rg foo\n", "", ["rewrite\trg foo ", "native\trg\tfoo"])),
]


def main():
    tmp = Path(tempfile.mkdtemp(prefix="atools-rtk-shell-"))
    failed = 0
    try:
        bin_dir = make_fake_bin(tmp)
        log = tmp / "calls.log"
        load_rs = f'eval "$("{RUST}" fh hook rtk-shell)"'
        for label, cmd, extra, expected in CASES:
            got = run_case(load_rs, cmd, bin_dir, log, extra)
            if got != expected:
                failed += 1
                print(f"FAIL {label}:\n  got     ={got}\n  expected={expected}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    print(f"checked={len(CASES)} failed={failed}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
