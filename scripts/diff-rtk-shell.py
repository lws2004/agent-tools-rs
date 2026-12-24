#!/usr/bin/env python3
"""差分测试：atools hook rtk-shell 与 tests/baseline/rtk-shim.sh 逐条对拍。

用可控 fake rtk / 原生命令在隔离 PATH 下比较 rc、stdout、stderr 与调用序列；
额外验证原脚本 `|| true; rc=$?` 退出码缺陷的修复（rc=2 且带输出时回落原生）。
用法: diff-rtk-shell.py [--rust-bin PATH]
退出码: 0 全部一致 / 1 有差异
"""
import shlex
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
BASELINE = ROOT / "tests/baseline/rtk-shim.sh"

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


def main():
    tmp = Path(tempfile.mkdtemp(prefix="atools-rtk-shell-"))
    failed = 0
    total = 0
    try:
        bin_dir = make_fake_bin(tmp)
        log = tmp / "calls.log"
        load_py = f'source "{BASELINE}"'
        load_rs = f'eval "$("{RUST}" hook rtk-shell)"'
        cases = [
            ("rg foo", "rg foo", {}),
            ("rg quoted", "rg -n 'a b' file", {}),
            ("ls -la", "ls -la", {}),
            ("cat file", "cat file", {}),
            ("cat no args", "cat", {}),
            ("cat redirect", "cat < /dev/null", {}),
            ("git status", "git status", {}),
            ("git log", "git log --oneline -5", {}),
            ("git write", "git add x", {}),
            ("git no sub", "git", {}),
            ("rg no args", "rg", {}),
            ("rc=1 no rewrite", "rg foo", {"FAKE_RTK_RC": "1", "FAKE_RTK_OUT": ""}),
            ("rc=2 deny empty", "rg foo", {"FAKE_RTK_RC": "2", "FAKE_RTK_OUT": ""}),
            ("rc=0 auto allow", "ls -la", {"FAKE_RTK_RC": "0"}),
            ("eval rc propagate", "rg foo", {"FAKE_EVAL_RC": "17"}),
            # 真实 rtk rewrite 输出为 `rtk rg foo`；此处覆盖带引号的等价形态
            ("rtk quoted form", "rg foo", {"FAKE_RTK_OUT": "rtk 'rg' 'foo'"}),
        ]
        for label, cmd, extra in cases:
            total += 1
            a = run_case(load_py, cmd, bin_dir, log, extra)
            b = run_case(load_rs, cmd, bin_dir, log, extra)
            if a != b:
                failed += 1
                print(f"DIFF {label}:\n  py  ={a}\n  rust={b}")

        # 修复验证：原脚本 `|| true; rc=$?` 把 rc=2 当作 0，误 eval deny 消息；
        # Rust 版正确捕获 rc=2 并回落原生命令。
        total += 1
        rc, out, err, calls = run_case(
            load_rs, "rg foo", bin_dir, log, {"FAKE_RTK_RC": "2", "FAKE_RTK_OUT": "denied message"}
        )
        if (rc, out, calls) != (0, "NATIVE:rg foo\n", ["rewrite\trg foo ", "native\trg\tfoo"]):
            failed += 1
            print(f"DIFF deny-with-output fix: rc={rc} out={out!r} calls={calls}")

        # 防递归：rtk rewrite 原样返回命令时不得 eval 自身。
        total += 1
        rc, out, err, calls = run_case(
            load_rs,
            "rg foo",
            bin_dir,
            log,
            {"FAKE_RTK_RC": "3", "FAKE_RTK_OUT": "rg foo"},
        )
        if (rc, out, calls) != (0, "NATIVE:rg foo\n", ["rewrite\trg foo ", "native\trg\tfoo"]):
            failed += 1
            print(f"DIFF no-recursion: rc={rc} out={out!r} calls={calls}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    print(f"checked={total} failed={failed}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
