#!/usr/bin/env python3
"""差分测试：Rust atools shim 与 Python 兼容层逐条对拍（rc + stdout）。

用法: diff-shim.py [--rust-bin PATH]
退出码: 0 全部一致 / 1 有差异
"""
import subprocess
import sys
from pathlib import Path

HOME = Path.home()
PY_FIND = str(HOME / ".agents/scripts/find-to-bfs")
PY_GREP = str(HOME / ".agents/scripts/grep-to-ugrep")
RUST = str(Path(__file__).resolve().parent.parent / "target/debug/atools")
if "--rust-bin" in sys.argv:
    RUST = sys.argv[sys.argv.index("--rust-bin") + 1]

COMMANDS = [
    "find . -name '*.rs'",
    "find . -type f -exec wc -l {} +",
    "find . -type f -exec rm {} +",
    "find . -type f -delete",
    "find . -type f -exec echo {} + -delete",
    "find . -type f -fprint out.txt",
    "find . -type f -fprint0 out.bin",
    "find . -type f -fprintf out.txt '%p\\n'",
    "find . -type f -fls out.txt",
    "find . -type f -ok echo {} \\;",
    "find . -type f -okdir echo {} \\;",
    "find . -type f -ok echo {} +",
    "find . -type f -okdir echo {} +",
    "find . -name x > /tmp/o",
    "find . -name \"a>b\" | head",
    "find . -name \"a&&b\" | head",
    "find . -name \"$(echo x)\" | head",
    "find --help",
    "find --he",
    "find -help",
    "find -version",
    "find -type f",
    "find",
    "find -f . -name x",
    "find . -regextype posix-extended -regex '.*\\.rs'",
    "find . -printf '%p\\n' | head",
    "find . -name '*.rs' 2>/dev/null | head",
    "cd /tmp && find . -type f",
    "ls && find . -type d",
    "time find . -maxdepth 2",
    "FOO=bar find . -name x",
    "/usr/bin/find . -name x",
    "find . -type f -name 'a b'",
    "find . -type f -newer /tmp/x",
    "find . -type f -size +1k",
    "find . -type f -mtime -1",
    "grep -w TODO src/a.py",
    "grep -P \"\\\\d+\" src/a.py",
    "/usr/bin/grep -n foo src/a.py",
    "grep -rn foo /tmp/x 2>/dev/null | head -20",
    "grep -rn foo /tmp/x 2>&1 | head -20",
    "grep -rn foo /tmp/x 2>/dev/null",
    "grep -rn foo /tmp/x > /tmp/out",
    "grep -rn foo > /tmp/out /tmp/x | head",
    "grep -rn \"->\" src | head",
    "grep -rn \"=>\" src | head",
    "grep -n \"a>b\" /tmp/x | head",
    "grep --help",
    "grep --he",
    "grep --version",
    "grep --zzz foo",
    "grep -V",
    "grep -rn \"$(echo x)\" src | head",
    "grep -n foo f | head",
    "grep -E 'a|b' f",
    "grep -A 2 -B 3 foo f",
    "grep -m5 foo f",
    "grep --max-count=5 foo f",
    "grep --max-count 5 foo f",
    "grep --include '*.py' -rn foo .",
    "grep -y foo f",
    "grep -z foo f",
    "grep -u foo f",
    "grep -J 4 foo f",
    "grep --perl-regexp foo f",
    "grep -e foo f",
    "grep -e foo -e bar f",
    "grep -- -foo f",
    "egrep 'a|b' f",
    "fgrep 'a.b' f",
    "cd /tmp && grep -n foo f",
    "cat f | grep -n foo",
    "grep -n foo f && grep -n bar g",
    "grep -n 'a b' f",
    "grep -rn foo . 2>/dev/null > /tmp/x",
    "grep -c foo f",
    "grep -l foo *.py",
    "grep -q foo f",
    "grep --line-number --ignore-case foo f",
    "grep --color=always foo f",
]

ARGS_CASES = [
    ("find", [".", "-name", "*.rs"]),
    ("find", ["-type", "f"]),
    ("find", ["--help"]),
    ("find", ["-help"]),
    ("find", [".", "-type", "f", "-delete"]),
    ("find", [".", "-type", "f", "-exec", "echo", "{}", "+", "-delete"]),
    ("find", [".", "-type", "f", "-ok", "echo", "{}", "+"]),
    ("find", [".", "-fprint", "out.txt"]),
    ("find", ["-f", ".", "-name", "x"]),
    ("find", [".", "-name", "a>b"]),
    ("find", ["-H", ".", "-name", "x"]),
    ("find", ["-L", ".", "-type", "l"]),
    ("grep", ["-w", "TODO", "src/a.py"]),
    ("grep", ["-P", "\\d+", "src/a.py"]),
    ("grep", ["--help"]),
    ("grep", ["-V"]),
    ("grep", ["-rn", "foo", "/tmp/x"]),
    ("grep", ["--max-count", "5", "foo", "f"]),
    ("grep", ["--max-count=5", "foo", "f"]),
    ("grep", ["--max-count"]),
    ("grep", ["-m"]),
    ("grep", ["-y", "foo", "f"]),
    ("grep", ["--", "-foo", "f"]),
    ("egrep", ["a|b", "f"]),
    ("fgrep", ["a.b", "f"]),
]


def run(cmd):
    r = subprocess.run(cmd, capture_output=True, text=True)
    return r.returncode, r.stdout, r.stderr


def main():
    failed = 0
    total = 0
    for c in COMMANDS:
        for tool, py, rust_sub in (
            ("find-to-bfs", PY_FIND, "find-to-bfs"),
            ("grep-to-ugrep", PY_GREP, "grep-to-ugrep"),
        ):
            total += 1
            p = run([py, "--command", c])
            r = run([RUST, "shim", rust_sub, "--command", c])
            if p[:2] != r[:2]:
                failed += 1
                print(f"DIFF --command [{tool}] {c!r}\n  py  ={p[:2]}\n  rust={r[:2]}")
    for name, argv in ARGS_CASES:
        for tool, py, rust_sub in (
            ("find-to-bfs", PY_FIND, "find-to-bfs"),
            ("grep-to-ugrep", PY_GREP, "grep-to-ugrep"),
        ):
            if (tool == "find-to-bfs") != (name == "find"):
                continue
            total += 1
            p = run([py, "--args", name, *argv])
            r = run([RUST, "shim", rust_sub, "--args", name, *argv])
            if p[0] != r[0]:
                failed += 1
                print(f"DIFF --args rc [{tool}] {name} {argv}\n  py  ={p}\n  rust={r}")
            elif p[0] == 0:
                import json
                try:
                    pj, rj = json.loads(p[1]), json.loads(r[1])
                except ValueError as e:
                    failed += 1
                    print(f"DIFF --args json [{tool}] {name} {argv}: {e}")
                    continue
                if pj != rj:
                    failed += 1
                    print(f"DIFF --args [{tool}] {name} {argv}\n  py  ={pj}\n  rust={rj}")
    print(f"checked={total} failed={failed}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
