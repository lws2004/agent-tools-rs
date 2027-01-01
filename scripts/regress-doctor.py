#!/usr/bin/env python3
"""行为回归：atools doctor 依赖自检契约。

用法: regress-doctor.py [--rust-bin PATH]
退出码: 0 全部通过 / 1 有失败
"""
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RUST = str(ROOT / "target/release/atools")
if "--rust-bin" in sys.argv:
    RUST = sys.argv[sys.argv.index("--rust-bin") + 1]


def run(*args, env=None):
    p = subprocess.run([RUST, "doctor", *args], capture_output=True, text=True, env=env)
    return p.returncode, p.stdout, p.stderr


def main():
    fails = []
    rc, out, _ = run("-h")
    if rc != 0 or "atools doctor" not in out:
        fails.append(("help", rc, out))

    rc, out, _ = run()
    if rc != 0 or "按入口依赖状态" not in out or "结论:" not in out:
        fails.append(("report", rc, out))
    rc, out, _ = run("--json")
    try:
        data = json.loads(out)
    except Exception as e:
        fails.append(("json parse", e, out))
        data = None
    if data is not None:
        if set(data) != {"ok", "missing", "checks"}:
            fails.append(("json keys", data.keys()))
        names = [c["name"] for c in data["checks"]]
        for want in (
            "shim: bfs", "shim: ugrep", "runtime: shim 目录",
            "ovm: ov", "fhctx: 配置", "fhctx: 常驻桥",
        ):
            if want not in names:
                fails.append(("missing check", want))
        for c in data["checks"]:
            if not c.get("impact"):
                fails.append(("missing impact", c["name"]))
            if c["required"] and not c["ok"] and not c["fix"]:
                fails.append(("missing fix", c["name"]))
        if data["ok"] != (data["missing"] == 0):
            fails.append(("ok/missing mismatch", data))

    rc, out, err = run("--bad-flag")
    if rc != 2 or "用法: atools doctor" not in err:
        fails.append(("bad flag", rc, err))

    # 用空 PATH 模拟缺失 bfs/ugrep：必需项应报 MISS 且退出 1
    import os
    env = dict(os.environ)
    env["PATH"] = "/usr/bin:/bin"
    rc, out, err = run("--json", env=env)
    try:
        data = json.loads(out)
        checks = {c["name"]: c for c in data["checks"]}
        if rc != 1 or checks.get("shim: bfs", {}).get("ok") is not False:
            fails.append(("empty PATH missing bfs", rc, out))
    except Exception as e:
        fails.append(("empty PATH json", e, out))

    if fails:
        for f in fails:
            print("FAIL", f)
        return 1
    print("regress-doctor: OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
