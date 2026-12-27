#!/usr/bin/env python3
"""文档门禁：受管 Markdown 的尾换行、相对链接目标与 AGENTS.md 预算。"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DOCS = ("AGENTS.md", "CONTRIBUTING.md", "README.md", "CHANGELOG.md", "SECURITY.md")
ADR_DIR = "docs/adr"
AGENTS_MAX_LINES = 60

USAGE = """用法: scripts/check-docs.py [-h]

文档门禁：检查 AGENTS.md / CONTRIBUTING.md / README.md / CHANGELOG.md / SECURITY.md / docs/adr/*.md：
  - 文件以恰好一个换行结尾
  - 相对 Markdown 链接目标存在（忽略外链、锚点与围栏代码）
  - AGENTS.md 不超过 60 行（常驻规则预算，细则链接到所属文档）

参数:
  -h, --help  打印本用法并退出 0

退出码: 0 全部通过；1 存在违规；2 参数错误。
"""

LINK_RE = re.compile(r'\[[^\]]*\]\(([^)\s]+)(?:\s+"[^"]*")?\)')


def check_file(path: Path) -> list[str]:
    rel = path.relative_to(ROOT)
    text = path.read_text(encoding="utf-8")
    issues = []
    if not text.endswith("\n") or text.endswith("\n\n"):
        issues.append(f"{rel}: 文件须以恰好一个换行结尾")
    body = re.sub(r"```.*?```", "", text, flags=re.S)
    for match in LINK_RE.finditer(body):
        target = match.group(1)
        if target.startswith(("http://", "https://", "mailto:", "#")):
            continue
        path_part = target.split("#", 1)[0]
        if not path_part:
            continue
        if not (path.parent / path_part).resolve().exists():
            issues.append(f"{rel}: 死链 {target}")
    return issues


def main(argv: list[str]) -> int:
    if "-h" in argv or "--help" in argv:
        print(USAGE.rstrip())
        return 0
    if argv:
        print(f"未知参数: {' '.join(argv)}", file=sys.stderr)
        print(USAGE.rstrip(), file=sys.stderr)
        return 2
    paths = [ROOT / name for name in DOCS]
    paths += sorted((ROOT / ADR_DIR).glob("*.md"))
    issues = []
    for path in paths:
        if not path.is_file():
            issues.append(f"{path.relative_to(ROOT)}: 文件不存在")
            continue
        issues.extend(check_file(path))
    agents = ROOT / "AGENTS.md"
    if agents.is_file():
        lines = len(agents.read_text(encoding="utf-8").splitlines())
        if lines > AGENTS_MAX_LINES:
            issues.append(f"AGENTS.md: {lines} 行超过预算 {AGENTS_MAX_LINES} 行（细则移入所属文档并链接）")
    if issues:
        print("\n".join(issues), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
