#!/usr/bin/env python3
"""行为回归：atools shim find / grep 的改写与透传契约。

原版 ~/.agents/scripts/{find-to-bfs,grep-to-ugrep}（Python 兼容层）已退役，
本脚本按退役前逐条对拍锁定的固定期望值（rc + stdout / --args JSON）直接断言
Rust 实现，不再依赖任何原版脚本。
覆盖：破坏性动作与命令替换护栏、元选项透传、GNU 扩展旗标、`-delete` 经
find-delete-run、引号内字面量、环境变量前缀与段尾重定向等。

用法: regress-shim.py [--rust-bin PATH]
退出码: 0 全部通过 / 1 有失败
"""
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RUST = str(Path.home() / ".local/bin/atools")
if "--rust-bin" in sys.argv:
    RUST = sys.argv[sys.argv.index("--rust-bin") + 1]

EXPECTED_COMMANDS = [
    {
        "cmd": "find . -name '*.rs'",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -name '*.rs'\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -type f -exec wc -l {} +",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -type f -exec wc -l {} +\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -type f -exec rm {} +",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -type f -exec rm {} +\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -type f -delete",
        "find": [
            0,
            "<ATOOLS> shim find --exec . -type f -delete\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -type f -exec echo {} + -delete",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -type f -fprint out.txt",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -type f -fprint out.txt\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -type f -fprint0 out.bin",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -type f -fprint0 out.bin\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -type f -fprintf out.txt '%p\\n'",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -type f -fprintf out.txt '%p\\n'\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -type f -fls out.txt",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -type f -fls out.txt\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -type f -ok echo {} \\;",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -type f -ok echo {} \\;\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -type f -okdir echo {} \\;",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -type f -okdir echo {} \\;\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -type f -ok echo {} +",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -type f -okdir echo {} +",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -name x > /tmp/o",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -name x > /tmp/o\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -name \"a>b\" | head",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -name \"a>b\" | head\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -name \"a&&b\" | head",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -name \"a&&b\" | head\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -name \"$(echo x)\" | head",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find --help",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find --he",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find -help",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find -version",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find -type f",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find -f . -name x",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -regextype posix-extended -regex '.*\\.rs'",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -regextype posix-extended -regex '.*\\.rs'\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -printf '%p\\n' | head",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -printf '%p\\n' | head\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -name '*.rs' 2>/dev/null | head",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -name '*.rs' 2>/dev/null | head\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "cd /tmp && find . -type f",
        "find": [
            0,
            "cd /tmp && bfs -S dfs -regextype findutils-default . -type f\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "ls && find . -type d",
        "find": [
            0,
            "ls && bfs -S dfs -regextype findutils-default . -type d\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "time find . -maxdepth 2",
        "find": [
            0,
            "time bfs -S dfs -regextype findutils-default . -maxdepth 2\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "FOO=bar find . -name x",
        "find": [
            0,
            "FOO=bar bfs -S dfs -regextype findutils-default . -name x\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "/usr/bin/find . -name x",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -type f -name 'a b'",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -type f -name 'a b'\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -type f -newer /tmp/x",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -type f -newer /tmp/x\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -type f -size +1k",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -type f -size +1k\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "find . -type f -mtime -1",
        "find": [
            0,
            "bfs -S dfs -regextype findutils-default . -type f -mtime -1\n"
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "grep -w TODO src/a.py",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -w TODO src/a.py\n"
        ]
    },
    {
        "cmd": "grep -P \"\\\\d+\" src/a.py",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "/usr/bin/grep -n foo src/a.py",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "grep -rn foo /tmp/x 2>/dev/null | head -20",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -rn foo /tmp/x 2>/dev/null | head -20\n"
        ]
    },
    {
        "cmd": "grep -rn foo /tmp/x 2>&1 | head -20",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -rn foo /tmp/x 2>&1 | head -20\n"
        ]
    },
    {
        "cmd": "grep -rn foo /tmp/x 2>/dev/null",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -rn foo /tmp/x 2>/dev/null\n"
        ]
    },
    {
        "cmd": "grep -rn foo /tmp/x > /tmp/out",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -rn foo /tmp/x > /tmp/out\n"
        ]
    },
    {
        "cmd": "grep -rn foo > /tmp/out /tmp/x | head",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "grep -rn \"->\" src | head",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -rn \"->\" src | head\n"
        ]
    },
    {
        "cmd": "grep -rn \"=>\" src | head",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -rn \"=>\" src | head\n"
        ]
    },
    {
        "cmd": "grep -n \"a>b\" /tmp/x | head",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -n \"a>b\" /tmp/x | head\n"
        ]
    },
    {
        "cmd": "grep --help",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "grep --he",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "grep --version",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "grep --zzz foo",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "grep -V",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "grep -rn \"$(echo x)\" src | head",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "grep -n foo f | head",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -n foo f | head\n"
        ]
    },
    {
        "cmd": "grep -E 'a|b' f",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -E 'a|b' f\n"
        ]
    },
    {
        "cmd": "grep -A 2 -B 3 foo f",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -A 2 -B 3 foo f\n"
        ]
    },
    {
        "cmd": "grep -m5 foo f",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -m5 foo f\n"
        ]
    },
    {
        "cmd": "grep --max-count=5 foo f",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G --max-count=5 foo f\n"
        ]
    },
    {
        "cmd": "grep --max-count 5 foo f",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G --max-count 5 foo f\n"
        ]
    },
    {
        "cmd": "grep --include '*.py' -rn foo .",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G --include '*.py' -rn foo .\n"
        ]
    },
    {
        "cmd": "grep -y foo f",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "grep -z foo f",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "grep -u foo f",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "grep -J 4 foo f",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "grep --perl-regexp foo f",
        "find": [
            1,
            ""
        ],
        "grep": [
            1,
            ""
        ]
    },
    {
        "cmd": "grep -e foo f",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -e foo f\n"
        ]
    },
    {
        "cmd": "grep -e foo -e bar f",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -e foo -e bar f\n"
        ]
    },
    {
        "cmd": "grep -- -foo f",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -- -foo f\n"
        ]
    },
    {
        "cmd": "egrep 'a|b' f",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -E 'a|b' f\n"
        ]
    },
    {
        "cmd": "fgrep 'a.b' f",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -F 'a.b' f\n"
        ]
    },
    {
        "cmd": "cd /tmp && grep -n foo f",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "cd /tmp && ugrep -G -n foo f\n"
        ]
    },
    {
        "cmd": "cat f | grep -n foo",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "cat f | ugrep -G -n foo\n"
        ]
    },
    {
        "cmd": "grep -n foo f && grep -n bar g",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -n foo f && ugrep -G -n bar g\n"
        ]
    },
    {
        "cmd": "grep -n 'a b' f",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -n 'a b' f\n"
        ]
    },
    {
        "cmd": "grep -rn foo . 2>/dev/null > /tmp/x",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -rn foo . 2>/dev/null > /tmp/x\n"
        ]
    },
    {
        "cmd": "grep -c foo f",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -c foo f\n"
        ]
    },
    {
        "cmd": "grep -l foo *.py",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -l foo *.py\n"
        ]
    },
    {
        "cmd": "grep -q foo f",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G -q foo f\n"
        ]
    },
    {
        "cmd": "grep --line-number --ignore-case foo f",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G --line-number --ignore-case foo f\n"
        ]
    },
    {
        "cmd": "grep --color=always foo f",
        "find": [
            1,
            ""
        ],
        "grep": [
            0,
            "ugrep -G --color=always foo f\n"
        ]
    }
]

EXPECTED_ARGS = [
    {
        "tool": "find",
        "name": "find",
        "argv": [
            ".",
            "-name",
            "*.rs"
        ],
        "rc": 0,
        "stdout": [
            "bfs",
            "-S",
            "dfs",
            "-regextype",
            "findutils-default",
            ".",
            "-name",
            "*.rs"
        ]
    },
    {
        "tool": "find",
        "name": "find",
        "argv": [
            "-type",
            "f"
        ],
        "rc": 1,
        "stdout": ""
    },
    {
        "tool": "find",
        "name": "find",
        "argv": [
            "--help"
        ],
        "rc": 1,
        "stdout": ""
    },
    {
        "tool": "find",
        "name": "find",
        "argv": [
            "-help"
        ],
        "rc": 1,
        "stdout": ""
    },
    {
        "tool": "find",
        "name": "find",
        "argv": [
            ".",
            "-type",
            "f",
            "-delete"
        ],
        "rc": 0,
        "stdout": [
            "<ATOOLS>",
            "shim",
            "find",
            "--exec",
            ".",
            "-type",
            "f",
            "-delete"
        ]
    },
    {
        "tool": "find",
        "name": "find",
        "argv": [
            ".",
            "-type",
            "f",
            "-exec",
            "echo",
            "{}",
            "+",
            "-delete"
        ],
        "rc": 1,
        "stdout": ""
    },
    {
        "tool": "find",
        "name": "find",
        "argv": [
            ".",
            "-type",
            "f",
            "-ok",
            "echo",
            "{}",
            "+"
        ],
        "rc": 1,
        "stdout": ""
    },
    {
        "tool": "find",
        "name": "find",
        "argv": [
            ".",
            "-fprint",
            "out.txt"
        ],
        "rc": 0,
        "stdout": [
            "bfs",
            "-S",
            "dfs",
            "-regextype",
            "findutils-default",
            ".",
            "-fprint",
            "out.txt"
        ]
    },
    {
        "tool": "find",
        "name": "find",
        "argv": [
            "-f",
            ".",
            "-name",
            "x"
        ],
        "rc": 1,
        "stdout": ""
    },
    {
        "tool": "find",
        "name": "find",
        "argv": [
            ".",
            "-name",
            "a>b"
        ],
        "rc": 0,
        "stdout": [
            "bfs",
            "-S",
            "dfs",
            "-regextype",
            "findutils-default",
            ".",
            "-name",
            "a>b"
        ]
    },
    {
        "tool": "find",
        "name": "find",
        "argv": [
            "-H",
            ".",
            "-name",
            "x"
        ],
        "rc": 0,
        "stdout": [
            "bfs",
            "-S",
            "dfs",
            "-regextype",
            "findutils-default",
            "-H",
            ".",
            "-name",
            "x"
        ]
    },
    {
        "tool": "find",
        "name": "find",
        "argv": [
            "-L",
            ".",
            "-type",
            "l"
        ],
        "rc": 0,
        "stdout": [
            "bfs",
            "-S",
            "dfs",
            "-regextype",
            "findutils-default",
            "-L",
            ".",
            "-type",
            "l"
        ]
    },
    {
        "tool": "grep",
        "name": "grep",
        "argv": [
            "-w",
            "TODO",
            "src/a.py"
        ],
        "rc": 0,
        "stdout": [
            "ugrep",
            "-G",
            "-w",
            "TODO",
            "src/a.py"
        ]
    },
    {
        "tool": "grep",
        "name": "grep",
        "argv": [
            "-P",
            "\\d+",
            "src/a.py"
        ],
        "rc": 1,
        "stdout": ""
    },
    {
        "tool": "grep",
        "name": "grep",
        "argv": [
            "--help"
        ],
        "rc": 1,
        "stdout": ""
    },
    {
        "tool": "grep",
        "name": "grep",
        "argv": [
            "-V"
        ],
        "rc": 1,
        "stdout": ""
    },
    {
        "tool": "grep",
        "name": "grep",
        "argv": [
            "-rn",
            "foo",
            "/tmp/x"
        ],
        "rc": 0,
        "stdout": [
            "ugrep",
            "-G",
            "-rn",
            "foo",
            "/tmp/x"
        ]
    },
    {
        "tool": "grep",
        "name": "grep",
        "argv": [
            "--max-count",
            "5",
            "foo",
            "f"
        ],
        "rc": 0,
        "stdout": [
            "ugrep",
            "-G",
            "--max-count",
            "5",
            "foo",
            "f"
        ]
    },
    {
        "tool": "grep",
        "name": "grep",
        "argv": [
            "--max-count=5",
            "foo",
            "f"
        ],
        "rc": 0,
        "stdout": [
            "ugrep",
            "-G",
            "--max-count=5",
            "foo",
            "f"
        ]
    },
    {
        "tool": "grep",
        "name": "grep",
        "argv": [
            "--max-count"
        ],
        "rc": 1,
        "stdout": ""
    },
    {
        "tool": "grep",
        "name": "grep",
        "argv": [
            "-m"
        ],
        "rc": 1,
        "stdout": ""
    },
    {
        "tool": "grep",
        "name": "grep",
        "argv": [
            "-y",
            "foo",
            "f"
        ],
        "rc": 1,
        "stdout": ""
    },
    {
        "tool": "grep",
        "name": "grep",
        "argv": [
            "--",
            "-foo",
            "f"
        ],
        "rc": 0,
        "stdout": [
            "ugrep",
            "-G",
            "--",
            "-foo",
            "f"
        ]
    },
    {
        "tool": "grep",
        "name": "egrep",
        "argv": [
            "a|b",
            "f"
        ],
        "rc": 0,
        "stdout": [
            "ugrep",
            "-E",
            "a|b",
            "f"
        ]
    },
    {
        "tool": "grep",
        "name": "fgrep",
        "argv": [
            "a.b",
            "f"
        ],
        "rc": 0,
        "stdout": [
            "ugrep",
            "-F",
            "a.b",
            "f"
        ]
    }
]


def norm_delete_run(text):
    """`-delete` 改写走 atools `--exec`：把 atools 路径归一化为 <ATOOLS>，
    避免 golden 依赖本机部署状态。"""
    text = re.sub(r"(?:[^\s\"'\[\],]*/)?atools(?=\s+shim\s+find)", "<ATOOLS>", text)
    return text


def norm_argv(argv):
    """--args 输出是 argv 数组：首元素为 atools 路径时归一化为 <ATOOLS>。"""
    if argv and re.fullmatch(r"[^\s]*/atools", argv[0]):
        return ["<ATOOLS>"] + argv[1:]
    return argv


def run(cmd):
    r = subprocess.run(cmd, capture_output=True, text=True)
    return [r.returncode, norm_delete_run(r.stdout)]


def main():
    failed = 0
    total = 0
    for row in EXPECTED_COMMANDS:
        c = row["cmd"]
        for tool, sub in (("find", "find"), ("grep", "grep")):
            total += 1
            got = run([RUST, "shim", sub, "--command", c])
            want = row[tool]
            if got != want:
                failed += 1
                print(f"FAIL --command [{sub}] {c!r}\n  got ={got}\n  want={want}")
    for row in EXPECTED_ARGS:
        total += 1
        name, argv, tool = row["name"], row["argv"], row["tool"]
        got_rc, got_out = run([RUST, "shim", tool, "--args", name, *argv])
        want_rc, want_out = row["rc"], row["stdout"]
        if got_rc != want_rc:
            failed += 1
            print(f"FAIL --args rc [{tool}] {name} {argv}\n  got ={got_rc}\n  want={want_rc}")
            continue
        if want_rc == 0:
            try:
                got_json = json.loads(got_out)
            except ValueError as e:
                failed += 1
                print(f"FAIL --args json [{tool}] {name} {argv}: {e}")
                continue
            got_json = norm_argv(got_json)
            if got_json != want_out:
                failed += 1
                print(f"FAIL --args [{tool}] {name} {argv}\n  got ={got_json}\n  want={want_out}")
        elif got_out != want_out:
            failed += 1
            print(f"FAIL --args stdout [{tool}] {name} {argv}\n  got ={got_out!r}\n  want={want_out!r}")
    # 显式 `atools shim <name>`：无模式旗标默认 --exec（等价 argv0）；
    # --help 走入口帮助，不再依赖已删除的 find-to-bfs / grep-to-ugrep 名。
    extra = [
        (["shim", "find", "/tmp", "-maxdepth", "0"], 0, lambda out: out == "/tmp\n"),
        (["shim", "find", "--help"], 0, lambda out: "atools shim find" in out),
        (["shim", "grep", "-c", "atools", str(ROOT / "README.md")], 0, lambda out: out.strip().isdigit()),
        (["shim", "grep", "--help"], 0, lambda out: "atools shim grep" in out),
    ]
    for argv, want_rc, check_out in extra:
        total += 1
        r = subprocess.run([RUST, *argv], capture_output=True, text=True)
        if r.returncode != want_rc or not check_out(r.stdout):
            failed += 1
            print(f"FAIL shim default {argv}\n  got rc={r.returncode} out={r.stdout!r} err={r.stderr!r}")
    # egrep/fgrep 入口已恢复：显式子命令按 -E/-F 改写，argv0 同样分发到 grep 家族。
    for name, mode in (("egrep", "-E"), ("fgrep", "-F")):
        total += 1
        r = subprocess.run(
            [RUST, "shim", name, "--command", f"{name} 'a' f"], capture_output=True, text=True)
        if r.returncode != 0 or r.stdout != f"ugrep {mode} 'a' f\n":
            failed += 1
            print(f"FAIL shim {name} --command\n  got rc={r.returncode} out={r.stdout!r} err={r.stderr!r}")
    with tempfile.TemporaryDirectory() as td:
        probe = Path(td) / "probe.txt"
        probe.write_text("alpha\nbeta\n")
        env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C"}
        for name, pattern, want in (("egrep", "alpha|beta", "alpha\nbeta\n"), ("fgrep", "alpha", "alpha\n")):
            total += 1
            link = Path(td) / name
            link.symlink_to(RUST)
            r = subprocess.run([str(link), pattern, str(probe)],
                               capture_output=True, text=True, env=env)
            if r.returncode != 0 or r.stdout != want:
                failed += 1
                print(f"FAIL argv0 {name}\n  got rc={r.returncode} out={r.stdout!r} err={r.stderr!r}")
    print(f"checked={total} failed={failed}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
