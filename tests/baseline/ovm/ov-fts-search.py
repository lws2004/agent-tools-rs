#!/usr/bin/env python3
"""ov-fts-search.py — 字面/标识符查询，走本机 OpenViking v0.6.0 原生服务端 grep。

用法:
  ovm fts "<query>" [-n 5] [--json] [--no-events]

实现:
  - 多 token 查询逐 token 调 `ov grep --strict -l -i -o json -u ...`;
  - 范围覆盖 user(default)/peers/resources，默认含 events，--no-events 排除;
  - 结果按命中 token 数与出现次数排序，输出 URI + 首个命中片段（与旧 fts 输出形态对齐）;
  - 与旧 rg 影子检索相比，命中走服务端当前真实语料（含 sessions/resources），且不需绕过库直接扫盘。
"""
import sys
import re
import json
import subprocess
from concurrent.futures import ThreadPoolExecutor

ROOTS = (
    "viking://user/default/memories",
    "viking://user/default/peers",
    "viking://resources",
)


def parse_args(argv):
    n, as_json, no_events, rest = 5, False, False, []
    i = 0
    while i < len(argv):
        a = argv[i]
        if a in ("-n", "--limit") and i + 1 < len(argv):
            n = int(argv[i + 1]); i += 2; continue
        if a == "--json": as_json = True; i += 1; continue
        if a == "--no-events": no_events = True; i += 1; continue
        if a in ("-h", "--help"):
            print(__doc__); sys.exit(0)
        rest.append(a); i += 1
    return " ".join(rest).strip(), n, as_json, (not no_events)


def _cjk_grams(q, cap=6):
    grams = []
    for seg in re.findall(r"[\u4e00-\u9fff]{2,}", q):
        for i in range(len(seg) - 1):
            g = seg[i:i + 2]
            if g not in grams:
                grams.append(g)
            if len(grams) >= cap:
                return grams
    return grams


def extract_tokens(q):
    ascii_toks = re.findall(r"[A-Za-z0-9_][A-Za-z0-9_.\-/]{2,}", q)
    seen = []
    for t in ascii_toks:
        t = t.strip(".,/")
        if len(t) >= 3 and t not in seen:
            seen.append(t)
    cjk = _cjk_grams(q) if len(seen) < 2 else []
    toks = seen + cjk
    if not toks:
        s = re.sub(r"\s+", "", q)
        toks = [s[i:i + 2] for i in range(max(0, len(s) - 1))][:8]
    mode = "mixed" if (seen and cjk) else ("ascii" if seen else "bigram")
    return toks, mode


def grep_files(tok, include_events):
    roots = ROOTS
    if not include_events:
        roots = ROOTS[:1]
    args = ["ov", "grep", "--strict", "-l", "-i", "-o", "json", "-n", "1024"]
    for r in roots:
        args += ["-u", r]
    if not include_events:
        args += ["-x", "viking://user/default/memories/events"]
    args.append(tok)
    r = subprocess.run(args, capture_output=True, text=True)
    out = (r.stdout or "") + "\n" + (r.stderr or "")
    # CLI 首行会打印 cmd: ..., 取 JSON 行
    for line in reversed(out.splitlines()):
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            j = json.loads(line)
        except ValueError:
            continue
        if j.get("ok") and isinstance(j.get("result"), dict):
            return set(j["result"].get("files") or [])
    return set()


def snippet_for(uri, toks):
    # 精确片段走原生 ov read 裁剪开销大；仅对最终 top-n 读取并按首个 token 截片段
    r = subprocess.run(["ov", "read", uri], capture_output=True, text=True)
    text = r.stdout if r.returncode == 0 else ""
    low = text.lower()
    first = None
    for tok in toks:
        j = low.find(tok.lower())
        if j >= 0 and (first is None or j < first[0]):
            first = (j, len(tok))
    if first is None:
        return ""
    i0, length = first
    return re.sub(r"\s+", " ", text[max(0, i0 - 60): i0 + length + 140]).strip()


def main():
    q, n, as_json, include_events = parse_args(sys.argv[1:])
    if not q:
        print("缺少查询词。用法: ovm fts \"<query>\" [-n 5] [--json] [--no-events]", file=sys.stderr)
        sys.exit(2)
    tokens, mode = extract_tokens(q)
    if not tokens:
        print("没有可用的检索 token（至少 3 个 ASCII 字符或 2 个中文字）。", file=sys.stderr)
        sys.exit(2)
    hits = {}
    with ThreadPoolExecutor(max_workers=min(8, len(tokens))) as pool:
        for tok, uris in zip(tokens, pool.map(lambda t: grep_files(t, include_events), tokens)):
            for uri in uris:
                hits.setdefault(uri, set()).add(tok)
    out = []
    for uri, matched in hits.items():
        out.append({"uri": uri, "tokens_hit": len(matched), "tokens_total": len(tokens), "snippet": ""})
    out.sort(key=lambda x: (-x["tokens_hit"], x["uri"]))
    out = out[:n]
    with ThreadPoolExecutor(max_workers=min(8, len(out))) as pool:
        for x, snip in zip(out, pool.map(lambda item: snippet_for(item["uri"], tokens), out)):
            x["snippet"] = snip
    if as_json:
        print(json.dumps({"query": q, "mode": mode, "tokens": tokens, "events": include_events, "results": out}, ensure_ascii=False, indent=1))
    else:
        print(f'fts[{mode}] tokens={tokens} events={"in" if include_events else "excluded"} hits={len(out)}')
        for k, x in enumerate(out, 1):
            print(f'{k}. [{x["tokens_hit"]}/{x["tokens_total"]} tok] {x["uri"]}')
            if x["snippet"]:
                print("   " + x["snippet"][:200])


if __name__ == "__main__":
    main()
