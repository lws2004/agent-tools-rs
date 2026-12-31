#!/usr/bin/env python3
"""工作区统一版本计算与门禁判定（release.sh 与 check-version.sh 共用同一口径）。

规则（与 CONTRIBUTING.md 约定一致）：
- 基线：最近一次 `chore(release)` 提交，版本号取该提交的 Cargo.toml。
- 触发升版：基线之后存在 `feat|fix|perf|refactor|build` 提交标题，且 `crates/`
  非纯文档/注释路径（排除 `*.md` 与 `doc.rs`）有改动；docs/chore/style/test/ci
  或纯脚本/配置改动不触发升版。
- 幅度：含 `!` 破坏性标记升 major；有 `feat` 升 minor；其余触发类型升 patch。
"""
from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

TRIGGER_RE = re.compile(r"^(feat|fix|perf|refactor|build)(\(.+\))?(!)?: ")
BREAKING_RE = re.compile(r"^(feat|fix|perf|refactor|build)(\(.+\))?!: ")
FEAT_RE = re.compile(r"^feat(\(.+\))?!?: ")


def git(*args: str) -> str:
    r = subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)} 失败: {r.stderr.strip()}")
    return r.stdout


def workspace_version(text: str) -> str:
    m = re.search(r"(?ms)^\[workspace\.package\].*?^version = \"([^\"]+)\"", text)
    if not m:
        raise RuntimeError("Cargo.toml 缺少 [workspace.package] version")
    return m.group(1)


def lock_version() -> str:
    text = (ROOT / "Cargo.lock").read_text(encoding="utf-8")
    m = re.search(r'(?m)^name = "atools"\nversion = "([^"]+)"', text)
    return m.group(1) if m else ""


def base_commit() -> str:
    return git("log", "--format=%H", "--grep=^chore(release)", "-1").strip()


def bump_needed(base: str) -> tuple[bool, list[str]]:
    subjects = git("log", "--format=%s", f"{base}..HEAD").splitlines()
    subjects = [s for s in subjects if TRIGGER_RE.match(s)]
    if not subjects:
        return False, []
    r = subprocess.run(
        ["git", "diff", "--quiet", base, "--", "crates", ":!*.md", ":!*/doc.rs"],
        cwd=ROOT,
    )
    if r.returncode == 0:
        return False, []
    return True, subjects


def next_version(cur: str, subjects: list[str]) -> str:
    major, minor, patch = (int(x) for x in cur.split(".")[:3])
    if any(BREAKING_RE.match(s) for s in subjects):
        return f"{major + 1}.0.0"
    if any(FEAT_RE.match(s) for s in subjects):
        return f"{major}.{minor + 1}.0"
    return f"{major}.{minor}.{patch + 1}"


def write_version(ver: str) -> None:
    cargo = ROOT / "Cargo.toml"
    text = cargo.read_text(encoding="utf-8")
    new, n = re.subn(
        r"(?ms)(^\[workspace\.package\].*?^version = \")[^\"]+(\")",
        lambda m: m.group(1) + ver + m.group(2),
        text,
        count=1,
    )
    if n != 1:
        raise RuntimeError("未能替换 Cargo.toml 版本号")
    cargo.write_text(new, encoding="utf-8")
    subprocess.run(["cargo", "metadata", "--format-version", "1", "--quiet"],
                   cwd=ROOT, check=True, stdout=subprocess.DEVNULL)


def main(argv: list[str]) -> int:
    cur = workspace_version((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    base = base_commit()
    if not base:
        print("release: 未找到 chore(release) 基线提交" if "--apply" in argv
              else "check-version: 未找到版本基线提交，跳过")
        return 1 if "--apply" in argv else 0

    if argv == ["--check"]:
        if lock_version() != cur:
            print(f"check-version: Cargo.toml={cur} 与 Cargo.lock(atools)={lock_version()} 不一致，请运行 cargo check 同步锁文件", file=sys.stderr)
            return 1
        base_ver = workspace_version(git("show", f"{base}:Cargo.toml"))
        needed, subjects = bump_needed(base)
        if needed and (cur == base_ver or tuple(map(int, cur.split('.'))) <= tuple(map(int, base_ver.split('.')))):
            print(f"check-version: 自 {base[:8]} ({base_ver}) 以来存在行为/API 变更提交，但版本仍为 {cur}", file=sys.stderr)
            print("  请运行 scripts/release.sh 生成版本与单独提交 chore(release): X.Y.Z", file=sys.stderr)
            for s in subjects:
                print(f"  {s}", file=sys.stderr)
            return 1
        return 0

    if argv == ["--apply"]:
        base_ver = workspace_version(git("show", f"{base}:Cargo.toml"))
        if cur != base_ver:
            print(f"release: Cargo.toml 当前已是 {cur}（基线 {base_ver} 之后已升过版本）；如仍需重算，请先确认无未发布提交或手工调整")
            return 0
        needed, subjects = bump_needed(base)
        if not needed:
            print(f"release: 自 {base[:8]} ({base_ver}) 以来无可触发升版的 crates 改动，版本保持 {cur}")
            return 0
        nxt = next_version(base_ver, subjects)
        write_version(nxt)
        print(f"release: 版本已更新为 {nxt}（基线 {base_ver}，{len(subjects)} 条触发提交）")
        print(f"下一步: git add Cargo.toml Cargo.lock && git commit -m 'chore(release): {nxt}' && git tag atools-v{nxt}")
        return 0

    print("用法: release_version.py --check | --apply", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
