#!/usr/bin/env python3
"""差分测试：atools runtime-shim 与 tests/baseline/{bun-shim,native-shim}.sh 逐条对拍。

覆盖 bun/native 的 add/remove/list/check、拒绝覆盖/删除、PATH 顺序与生成文件格式。
用法: diff-runtime-shim.py [--rust-bin PATH]
退出码: 0 全部一致 / 1 有差异
"""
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
RUST = str(ROOT / "target/debug/atools")
if "--rust-bin" in sys.argv:
    RUST = sys.argv[sys.argv.index("--rust-bin") + 1]
BASELINE = ROOT / "tests/baseline"


def run(cmd, env):
    r = subprocess.run(cmd, env=env, capture_output=True, text=True)
    return r.returncode, r.stdout, r.stderr


def norm(res, home):
    rc, out, err = res
    return (rc, out.replace(str(home), "<HOME>"), err.replace(str(home), "<HOME>"))


def read_shim(path):
    if not path.exists():
        return "MISSING"
    text = path.read_text()
    lines = [("<TS>" if l.startswith("# 生成: ") else l) for l in text.splitlines()]
    return ("\n".join(lines), oct(stat.S_IMODE(path.stat().st_mode)))


def make_env(home, kind, shim_dir, path_spec):
    env = {
        "HOME": str(home),
        "PATH": path_spec,
        "LC_ALL": "C",
        ("BUN_SHIM_DIR" if kind == "bun" else "NATIVE_SHIM_DIR"): str(shim_dir),
    }
    return env


def check_case(kind, label, args, *, prepare=None, path_mode="before", extra_files=None, rc_only=False):
    """在同一临时根下分别跑原版与 Rust 版，逐项比较 rc/stdout/stderr 与文件状态。"""
    tmp = Path(tempfile.mkdtemp(prefix=f"atools-runtime-shim-{kind}-"))
    failed = 0
    try:
        entries = {}
        results = {}
        for side in ("py", "rs"):
            home = tmp / side
            shim_dir = home / "shims"
            shim_dir.mkdir(parents=True)
            entry = tmp / "entry.mjs"
            if not entry.exists():
                entry.write_text("// entry\n")
            native_bin = tmp / "native-bin"
            if not native_bin.exists():
                native_bin.write_text("#!/bin/sh\nexit 0\n")
                native_bin.chmod(0o755)
            non_exec = tmp / "non-exec"
            if not non_exec.exists():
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
            effective = [a.replace("<ENTRY>", str(entry)).replace("<NATIVE>", str(native_bin)).replace("<NONEXEC>", str(non_exec)) for a in args]
            if side == "py":
                cmd = ["bash", str(BASELINE / f"{kind}-shim.sh"), *effective]
            else:
                cmd = [RUST, "runtime-shim", kind, *effective]
            res = norm(run(cmd, env), home)
            results[side] = res
            entries[side] = {
                p.name: read_shim(p) for p in sorted(shim_dir.iterdir()) if p.is_file()
            }
        if results["py"] != results["rs"]:
            # 原版 check 在 PATH 缺 ~/.bun/bin 时因 set -e 静默退出；Rust 版保留诊断输出，仅对齐退出码。
            same = results["py"][0] == results["rs"][0] if rc_only else results["py"] == results["rs"]
            if not same:
                failed += 1
                print(f"DIFF {kind} {label}:\n  py  ={results['py']}\n  rust={results['rs']}")
        # 两侧文件集合归一化：只有本工具生成的 shim 内容需一致
        if entries["py"] != entries["rs"]:
            failed += 1
            print(f"DIFF {kind} {label} files:\n  py  ={entries['py']}\n  rust={entries['rs']}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return failed


def seed_own(kind, name="seeded", entry="/tmp/seed.js"):
    def _prepare(shim_dir):
        p = shim_dir / name
        p.write_text(
            f"#!/bin/sh\n# {kind}-shim: {name} — seed\n# 入口: {entry}\n# 生成: 2026-01-01 00:00\n"
            f'exec {"bun " if kind == "bun" else ""}"{entry}" "$@"\n'
        )
        p.chmod(0o755)
    return _prepare


def seed_foreign(name="foreign"):
    def _prepare(shim_dir):
        (shim_dir / name).write_text("#!/bin/sh\necho foreign\n")
    return _prepare


def seed_noise(shim_dir):
    (shim_dir / "other-file").write_text("data\n")
    (shim_dir / "a directory").mkdir()
    (shim_dir / "with space").write_text("#!/bin/sh\necho spaced\n")


def main():
    failed = 0
    total = 0
    for kind in ("bun", "native"):
        good_entry = "<ENTRY>" if kind == "bun" else "<NATIVE>"
        cases = [
            ("add", ["add", "demo", good_entry], None, "before", None, False),
            ("add overwrite own", ["add", "demo", good_entry], seed_own(kind, "demo"), "before", None, False),
            ("add missing entry", ["add", "demo", "/tmp/no-such-entry-xyz"], None, "before", None, False),
            ("add foreign target", ["add", "foreign", good_entry], seed_foreign(), "before", None, False),
            ("add cross-kind target", ["add", "seeded", good_entry], seed_own("native" if kind == "bun" else "bun", "seeded"), "before", None, False),
            ("list empty", ["list"], None, "before", None, False),
            ("list with noise", ["list"], seed_own(kind), "before", seed_noise, False),
            ("remove own", ["remove", "seeded"], seed_own(kind), "before", None, False),
            ("remove missing", ["remove", "nope"], None, "before", None, False),
            ("remove foreign", ["remove", "foreign"], seed_foreign(), "before", None, False),
            ("check before", ["check"], None, "before", None, False),
            ("check after", ["check"], None, "after", None, False),
            # 原版 check 在 PATH 缺 ~/.bun/bin 时因 set -e 静默退出，Rust 版保留诊断输出
            ("check no-bun", ["check"], None, "no-bun", None, True),
            ("check no-path", ["check"], None, "empty", None, True),
        ]
        if kind == "native":
            cases.append(("add non-exec", ["add", "demo", "<NONEXEC>"], None, "before", None, False))
        for label, args, prepare, path_mode, extra, rc_only in cases:
            total += 1
            failed += check_case(
                kind, label, args, prepare=prepare, path_mode=path_mode, extra_files=extra, rc_only=rc_only
            )
    print(f"checked={total} failed={failed}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
