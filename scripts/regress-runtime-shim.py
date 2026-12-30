#!/usr/bin/env python3
"""行为回归：atools runtime <bun|native> 的 add/remove/list/check 契约。

原版 bun-shim.sh / native-shim.sh 已退役（tests/baseline 已删），本脚本用固定期望值
（由退役前原版逐条对拍锁定的契约，占位符 <ENTRY>/<NATIVE>/<NONEXEC>/<HOME>/<TS>）
直接断言 Rust 输出 rc/stdout/stderr 与生成的 shim 文件内容和权限位。
用法: regress-runtime-shim.py [--rust-bin PATH]
退出码: 0 全部通过 / 1 有失败
"""
import json
import os
import shutil
import stat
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

EXPECTED = {
    "bun": {
        "add": {
            "result": [
                0,
                "已建立 shim: <HOME>/shims/demo -> bun <ENTRY>\n",
                ""
            ],
            "files": {
                "demo": [
                    "#!/bin/sh\n# bun-shim: demo — 强制用 bun 运行(零改源码);删除本文件即回滚到 node 运行时\n# 入口: <ENTRY>\n<TS>\nexec bun \"<ENTRY>\" \"$@\"",
                    "0o755"
                ]
            }
        },
        "add overwrite own": {
            "result": [
                0,
                "已建立 shim: <HOME>/shims/demo -> bun <ENTRY>\n",
                ""
            ],
            "files": {
                "demo": [
                    "#!/bin/sh\n# bun-shim: demo — 强制用 bun 运行(零改源码);删除本文件即回滚到 node 运行时\n# 入口: <ENTRY>\n<TS>\nexec bun \"<ENTRY>\" \"$@\"",
                    "0o755"
                ]
            }
        },
        "add missing entry": {
            "result": [
                1,
                "",
                "错误:入口文件不存在: /tmp/no-such-entry-xyz\n"
            ],
            "files": {}
        },
        "add foreign target": {
            "result": [
                1,
                "",
                "错误:<HOME>/shims/foreign 已存在且不是本工具生成的 shim,拒绝覆盖\n"
            ],
            "files": {
                "foreign": [
                    "#!/bin/sh\necho foreign",
                    "0o644"
                ]
            }
        },
        "add cross-kind target": {
            "result": [
                1,
                "",
                "错误:<HOME>/shims/seeded 已存在且不是本工具生成的 shim,拒绝覆盖\n"
            ],
            "files": {
                "seeded": [
                    "#!/bin/sh\n# native-shim: seeded — seed\n# 入口: /tmp/seed.js\n<TS>\nexec \"/tmp/seed.js\" \"$@\"",
                    "0o755"
                ]
            }
        },
        "list empty": {
            "result": [
                0,
                "(无 shim 位于 <HOME>/shims)\n",
                ""
            ],
            "files": {}
        },
        "list with noise": {
            "result": [
                0,
                "seeded  ->  /tmp/seed.js\n",
                ""
            ],
            "files": {
                "other-file": [
                    "data",
                    "0o644"
                ],
                "seeded": [
                    "#!/bin/sh\n# bun-shim: seeded — seed\n# 入口: /tmp/seed.js\n<TS>\nexec bun \"/tmp/seed.js\" \"$@\"",
                    "0o755"
                ],
                "with space": [
                    "#!/bin/sh\necho spaced",
                    "0o644"
                ]
            }
        },
        "remove own": {
            "result": [
                0,
                "已删除 shim(回滚完成): <HOME>/shims/seeded\n",
                ""
            ],
            "files": {}
        },
        "remove missing": {
            "result": [
                0,
                "未找到: <HOME>/shims/nope\n",
                ""
            ],
            "files": {}
        },
        "remove foreign": {
            "result": [
                1,
                "",
                "拒绝删除:<HOME>/shims/foreign 不是本工具生成的 shim\n"
            ],
            "files": {
                "foreign": [
                    "#!/bin/sh\necho foreign",
                    "0o644"
                ]
            }
        },
        "check before": {
            "result": [
                0,
                "shim 目录 <HOME>/shims 位于 PATH 第 1 位\nbun  目录 <HOME>/.bun/bin 位于 PATH 第 2 位\n结论:顺序正确,shim 能遮蔽 ~/.bun/bin 的 symlink\n",
                ""
            ],
            "files": {}
        },
        "check after": {
            "result": [
                1,
                "shim 目录 <HOME>/shims 位于 PATH 第 2 位\nbun  目录 <HOME>/.bun/bin 位于 PATH 第 1 位\n",
                "结论:顺序不满足遮蔽条件,shim 不会生效\n"
            ],
            "files": {}
        },
        "check no-bun": {
            "result": [
                1,
                "shim 目录 <HOME>/shims 位于 PATH 第 1 位\nbun  目录 <HOME>/.bun/bin 位于 PATH 第 未找到 位\n",
                "结论:顺序不满足遮蔽条件,shim 不会生效\n"
            ],
            "files": {}
        },
        "check no-path": {
            "result": [
                1,
                "shim 目录 <HOME>/shims 位于 PATH 第 未找到 位\nbun  目录 <HOME>/.bun/bin 位于 PATH 第 未找到 位\n",
                "结论:顺序不满足遮蔽条件,shim 不会生效\n"
            ],
            "files": {}
        },
        "add bad name": {
            "result": [1, "", "错误:非法 shim 名称: bad/name\n"],
            "files": {}
        },
        "remove broken symlink": {
            "result": [0, "已删除 shim(回滚完成): <HOME>/shims/broken\n", ""],
            "files": {}
        },
        "add over broken symlink": {
            "result": [1, "", "错误:<HOME>/shims/broken 已存在且不是本工具生成的 shim,拒绝覆盖\n"],
            "files": {"broken": ["__BROKEN_SYMLINK__", "0o777"]}
        }
    },
    "native": {
        "add": {
            "result": [
                0,
                "已建立 native shim: <HOME>/shims/demo -> <NATIVE>\n",
                ""
            ],
            "files": {
                "demo": [
                    "#!/bin/sh\n# native-shim: demo — 直调原生二进制,跳过 node/bun 包装器;删除本文件即回滚\n# 入口: <NATIVE>\n<TS>\nexec \"<NATIVE>\" \"$@\"",
                    "0o755"
                ]
            }
        },
        "add overwrite own": {
            "result": [
                0,
                "已建立 native shim: <HOME>/shims/demo -> <NATIVE>\n",
                ""
            ],
            "files": {
                "demo": [
                    "#!/bin/sh\n# native-shim: demo — 直调原生二进制,跳过 node/bun 包装器;删除本文件即回滚\n# 入口: <NATIVE>\n<TS>\nexec \"<NATIVE>\" \"$@\"",
                    "0o755"
                ]
            }
        },
        "add missing entry": {
            "result": [
                1,
                "",
                "错误:原生二进制不存在: /tmp/no-such-entry-xyz\n"
            ],
            "files": {}
        },
        "add foreign target": {
            "result": [
                1,
                "",
                "错误:<HOME>/shims/foreign 已存在且不是本工具生成的 shim,拒绝覆盖\n"
            ],
            "files": {
                "foreign": [
                    "#!/bin/sh\necho foreign",
                    "0o644"
                ]
            }
        },
        "add cross-kind target": {
            "result": [
                1,
                "",
                "错误:<HOME>/shims/seeded 已存在且不是本工具生成的 shim,拒绝覆盖\n"
            ],
            "files": {
                "seeded": [
                    "#!/bin/sh\n# bun-shim: seeded — seed\n# 入口: /tmp/seed.js\n<TS>\nexec bun \"/tmp/seed.js\" \"$@\"",
                    "0o755"
                ]
            }
        },
        "list empty": {
            "result": [
                0,
                "(无 native shim 位于 <HOME>/shims)\n",
                ""
            ],
            "files": {}
        },
        "list with noise": {
            "result": [
                0,
                "seeded  ->  /tmp/seed.js\n",
                ""
            ],
            "files": {
                "other-file": [
                    "data",
                    "0o644"
                ],
                "seeded": [
                    "#!/bin/sh\n# native-shim: seeded — seed\n# 入口: /tmp/seed.js\n<TS>\nexec \"/tmp/seed.js\" \"$@\"",
                    "0o755"
                ],
                "with space": [
                    "#!/bin/sh\necho spaced",
                    "0o644"
                ]
            }
        },
        "remove own": {
            "result": [
                0,
                "已删除 shim(回滚完成): <HOME>/shims/seeded\n",
                ""
            ],
            "files": {}
        },
        "remove missing": {
            "result": [
                0,
                "未找到: <HOME>/shims/nope\n",
                ""
            ],
            "files": {}
        },
        "remove foreign": {
            "result": [
                1,
                "",
                "拒绝删除:<HOME>/shims/foreign 不是本工具生成的 shim\n"
            ],
            "files": {
                "foreign": [
                    "#!/bin/sh\necho foreign",
                    "0o644"
                ]
            }
        },
        "check before": {
            "result": [
                0,
                "shim 目录 <HOME>/shims 位于 PATH 第 1 位\nbun  目录 <HOME>/.bun/bin 位于 PATH 第 2 位\n结论:顺序正确,shim 能遮蔽 ~/.bun/bin 的 symlink\n",
                ""
            ],
            "files": {}
        },
        "check after": {
            "result": [
                1,
                "shim 目录 <HOME>/shims 位于 PATH 第 2 位\nbun  目录 <HOME>/.bun/bin 位于 PATH 第 1 位\n",
                "结论:顺序不满足遮蔽条件,shim 不会生效\n"
            ],
            "files": {}
        },
        "check no-bun": {
            "result": [
                1,
                "shim 目录 <HOME>/shims 位于 PATH 第 1 位\nbun  目录 <HOME>/.bun/bin 位于 PATH 第 未找到 位\n",
                "结论:顺序不满足遮蔽条件,shim 不会生效\n"
            ],
            "files": {}
        },
        "check no-path": {
            "result": [
                1,
                "shim 目录 <HOME>/shims 位于 PATH 第 未找到 位\nbun  目录 <HOME>/.bun/bin 位于 PATH 第 未找到 位\n",
                "结论:顺序不满足遮蔽条件,shim 不会生效\n"
            ],
            "files": {}
        },
        "add non-exec": {
            "result": [
                1,
                "",
                "错误:目标不可执行: <NONEXEC>\n"
            ],
            "files": {}
        },
        "add bad name": {
            "result": [1, "", "错误:非法 shim 名称: bad/name\n"],
            "files": {}
        },
        "remove broken symlink": {
            "result": [0, "已删除 shim(回滚完成): <HOME>/shims/broken\n", ""],
            "files": {}
        },
        "add over broken symlink": {
            "result": [1, "", "错误:<HOME>/shims/broken 已存在且不是本工具生成的 shim,拒绝覆盖\n"],
            "files": {"broken": ["__BROKEN_SYMLINK__", "0o777"]}
        }
    }
}


def run(cmd, env):
    r = subprocess.run(cmd, env=env, capture_output=True, text=True)
    return r.returncode, r.stdout, r.stderr


def norm(res, home):
    rc, out, err = res
    return [rc, out.replace(str(home), "<HOME>"), err.replace(str(home), "<HOME>")]


def read_shim(path):
    if not path.exists():
        return "MISSING"
    text = path.read_text()
    lines = [("<TS>" if l.startswith("# 生成: ") else l) for l in text.splitlines()]
    return ["\n".join(lines), oct(stat.S_IMODE(path.stat().st_mode))]


def seed_own(kind, name="seeded", entry="/tmp/seed.js"):
    def _prepare(shim_dir):
        p = shim_dir / name
        p.write_text(
            f"#!/bin/sh\n# {kind}-shim: {name} — seed\n# 入口: {entry}\n# 生成: 2026-01-01 00:00\n"
            f'exec {"bun " if kind == "bun" else ""}"{entry}" "$@"\n'
        )
        p.chmod(0o755)
    return _prepare


def seed_broken_symlink(name="broken"):
    def _prepare(shim_dir):
        (shim_dir / name).symlink_to(shim_dir / "missing-target")
    return _prepare


def seed_foreign(name="foreign"):
    def _prepare(shim_dir):
        (shim_dir / name).write_text("#!/bin/sh\necho foreign\n")
    return _prepare


def seed_noise(shim_dir):
    (shim_dir / "other-file").write_text("data\n")
    (shim_dir / "a directory").mkdir()
    (shim_dir / "with space").write_text("#!/bin/sh\necho spaced\n")


def make_env(home, kind, shim_dir, path_spec):
    return {
        "HOME": str(home),
        "PATH": path_spec,
        "LC_ALL": "C",
        ("BUN_SHIM_DIR" if kind == "bun" else "NATIVE_SHIM_DIR"): str(shim_dir),
    }


def check_case(kind, label, args, expected, *, prepare=None, path_mode="before", extra_files=None):
    tmp = Path(tempfile.mkdtemp(prefix=f"atools-runtime-shim-{kind}-"))
    failed = 0
    try:
        home = tmp / "home"
        shim_dir = home / "shims"
        shim_dir.mkdir(parents=True)
        entry = tmp / "entry.mjs"
        entry.write_text("// entry\n")
        native_bin = tmp / "native-bin"
        native_bin.write_text("#!/bin/sh\nexit 0\n")
        native_bin.chmod(0o755)
        non_exec = tmp / "non-exec"
        non_exec.write_text("not executable\n")
        non_exec.chmod(0o644)
        if prepare:
            prepare(shim_dir)
        if extra_files:
            extra_files(shim_dir)
        bun_bin = home / ".bun/bin"
        bun_bin.mkdir(parents=True)
        if path_mode == "before":
            path_spec = f"{shim_dir}:{bun_bin}:/usr/bin:/bin"
        elif path_mode == "after":
            path_spec = f"{bun_bin}:{shim_dir}:/usr/bin:/bin"
        elif path_mode == "no-bun":
            path_spec = f"{shim_dir}:/usr/bin:/bin"
        else:
            path_spec = f"/usr/bin:/bin"
        env = make_env(home, kind, shim_dir, path_spec)
        effective = [
            a.replace("<ENTRY>", str(entry))
            .replace("<NATIVE>", str(native_bin))
            .replace("<NONEXEC>", str(non_exec))
            for a in args
        ]
        res = norm(run([RUST, "runtime", kind, *effective], env), home)
        entries = {
            p.name: (["__BROKEN_SYMLINK__", "0o777"] if p.is_symlink() and not p.exists() else read_shim(p))
            for p in sorted(shim_dir.iterdir()) if p.is_file() or p.is_symlink()
        }
        # 参考期望里 <ENTRY>/<NATIVE>/<NONEXEC> 指真实临时文件路径，此处同样替换，
        # 并像 norm() 一样把 <HOME> 归一化（期望值侧保持占位符，实际输出侧已替换为 <HOME>）。
        def fill(s):
            return (
                s.replace("<ENTRY>", str(entry))
                .replace("<NATIVE>", str(native_bin))
                .replace("<NONEXEC>", str(non_exec))
            )

        want_res = [
            expected["result"][0],
            fill(expected["result"][1]),
            fill(expected["result"][2]),
        ]
        if res != want_res:
            failed += 1
            print(f"FAIL {kind} {label}:\n  got ={res}\n  want={want_res}")
        want_files = {
            name: [
                txt.replace("<ENTRY>", str(entry))
                .replace("<NATIVE>", str(native_bin))
                .replace("<NONEXEC>", str(non_exec)),
                mode,
            ]
            for name, (txt, mode) in expected["files"].items()
        }
        if entries != want_files:
            failed += 1
            print(f"FAIL {kind} {label} files:\n  got ={entries}\n  want={want_files}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return failed


def main():
    failed = 0
    total = 0
    for kind in ("bun", "native"):
        expected_kind = EXPECTED[kind]
        good_entry = "<ENTRY>" if kind == "bun" else "<NATIVE>"
        cases = [
            ("add", ["add", "demo", good_entry], None, "before", None),
            ("add overwrite own", ["add", "demo", good_entry], seed_own(kind, "demo"), "before", None),
            ("add missing entry", ["add", "demo", "/tmp/no-such-entry-xyz"], None, "before", None),
            ("add foreign target", ["add", "foreign", good_entry], seed_foreign(), "before", None),
            ("add cross-kind target", ["add", "seeded", good_entry], seed_own("native" if kind == "bun" else "bun", "seeded"), "before", None),
            ("list empty", ["list"], None, "before", None),
            ("list with noise", ["list"], seed_own(kind), "before", seed_noise),
            ("remove own", ["remove", "seeded"], seed_own(kind), "before", None),
            ("remove missing", ["remove", "nope"], None, "before", None),
            ("remove foreign", ["remove", "foreign"], seed_foreign(), "before", None),
            ("add bad name", ["add", "bad/name", good_entry], None, "before", None),
            ("remove broken symlink", ["remove", "broken"], seed_broken_symlink(), "before", None),
            ("add over broken symlink", ["add", "broken", good_entry], seed_broken_symlink(), "before", None),
            ("check before", ["check"], None, "before", None),
            ("check after", ["check"], None, "after", None),
            ("check no-bun", ["check"], None, "no-bun", None),
            ("check no-path", ["check"], None, "empty", None),
        ]
        if kind == "native":
            cases.append(("add non-exec", ["add", "demo", "<NONEXEC>"], None, "before", None))
        for label, args, prepare, path_mode, extra in cases:
            total += 1
            failed += check_case(
                kind, label, args, expected_kind[label],
                prepare=prepare, path_mode=path_mode, extra_files=extra,
            )
    print(f"checked={total} failed={failed}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
