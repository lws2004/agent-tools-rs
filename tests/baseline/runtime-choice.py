#!/usr/bin/env python3
"""pre_bash hook: 顺手内联 Python 脚本默认改道 bun，只在明确需要 Python 时放行。

事件: stdin JSON {"command": "..."}。退出码 0 放行，2 拦截并在 stderr 给出改道方向。
保守判定: 仅拦顶层 python/python3 的 `-c` / stdin heredoc 内联顺手脚本；
经 uv 调用、含数据处理/科学计算/二进制解析特征、调用模块、执行脚本文件均不拦。
"""
from __future__ import annotations

import json
import os
import re
import shlex
import sys

# 需要 Python 生态或二进制能力的特征: 出现即放行
PY_ONLY = re.compile(
    r"\b(?:numpy|pandas|scipy|torch|sklearn|matplotlib|PIL|cv2|struct|zlib|gzip|"
    r"sqlite3|pickle|marshal|hashlib|cryptography|sympy|pydantic|httpx|requests|"
    r"asyncio|unittest|pytest|doctest|venv|site|sysconfig|importlib|ctypes)\b|"
    r"['\"]rb['\"]|['\"]wb['\"]|\bbytes\b|\bmemoryview\b|\barray\.array\b",
    re.IGNORECASE,
)

PY_PREFIX = re.compile(
    r"^(?:[A-Za-z_][A-Za-z0-9_]*=\S+\s+)*(?:[^\s=]*\/)?python3?(?:\.\d+)?\s+"
)
INLINE_C = re.compile(r"^-c(?=\s|$)")
STDIN_DASH = re.compile(r"^-(?=\s|$)")
HEREDOC = re.compile(r"<<-?\s*['\"]?([A-Za-z_][A-Za-z0-9_]*)['\"]?")


def segments(command: str) -> list[str]:
    """按 shell 管道/分号切段，忽略引号内的分隔符。"""
    out, buf, quote, esc = [], [], "", False
    for ch in command:
        if esc:
            buf.append(ch); esc = False; continue
        if ch == "\\" and quote != "'":
            buf.append(ch); esc = True; continue
        if quote:
            buf.append(ch)
            if ch == quote: quote = ""
            continue
        if ch in ("'", '"'):
            quote = ch; buf.append(ch); continue
        if ch == "\n" and buf and buf[-1] == ">":
            pass
        if (ch in ";|" or (ch == "&" and buf and buf[-1] == "&")):
            s = "".join(buf).strip()
            if s: out.append(s)
            buf = []
            if ch == "&": buf.append("&")
            continue
        buf.append(ch)
    s = "".join(buf).strip()
    if s: out.append(s)
    return out


def inline_body(seg: str) -> str | None:
    """返回内联脚本正文；非内联形态返回 None。"""
    s = seg.strip()
    if re.search(r"\buv\s+(?:run|python)\b", s) or re.search(r"\buvx\b", s):
        return None
    m = PY_PREFIX.match(s)
    if not m:
        return None
    rest = s[m.end():]
    try:
        parts = shlex.split(rest)
    except ValueError:
        return None
    if not parts:
        return None
    if INLINE_C.match(parts[0]):
        return " ".join(parts[1:])
    if STDIN_DASH.match(parts[0]) and len(parts) > 1:
        rest_after = rest[1:]
        h = HEREDOC.search(rest_after)
        if h:
            return _heredoc_body(rest_after, h.group(1))
    h = HEREDOC.search(rest)
    if h:
        return _heredoc_body(rest, h.group(1))
    return None


def _heredoc_body(text: str, marker: str) -> str:
    lines = text.splitlines()
    body = []
    for line in lines[1:]:
        if line.strip() == marker:
            break
        body.append(line)
    return "\n".join(body)


def reason_for(command: str) -> str | None:
    if os.environ.get("FH_ALLOW_PYTHON_INLINE") == "1":
        return None
    for seg in segments(command):
        body = inline_body(seg)
        if body is None or PY_ONLY.search(body):
            continue
        return (
            "顺手内联 Python 脚本默认走 bun 跑 .ts（bun -e '<代码>'），"
            "本条未命中数据处理/科学计算/二进制解析或 uv 例外，按纪律改道；"
            "确需 Python 时用 uv run python，或由宿主进程设置 FH_ALLOW_PYTHON_INLINE=1。"
        )
    return None


def main() -> int:
    raw = sys.stdin.read()
    try:
        event = json.loads(raw)
    except json.JSONDecodeError:
        return 0
    command = event.get("command") if isinstance(event, dict) else None
    if not isinstance(command, str) or not command.strip():
        return 0
    reason = reason_for(command)
    if reason:
        print(reason, file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
