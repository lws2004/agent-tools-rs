#!/usr/bin/env python3
"""行为回归：atools fh govern / hook ctx-govern 的治理契约。

原版 govern.py / post_turn.py 已退役（tests/baseline 已删）；本脚本以退役前
逐条对拍锁定的 golden（tests/golden/ctx-govern.json.gz）为准，直接断言 Rust 输出
rc/stdout/stderr 与生成文件树（transcript/state/sidecar/obs）。覆盖
summary/compact/cycle/digest/verify 与 post_turn 各触发路径 + 本地 mock gateway
的语义检查点成功/重试/失败回退。
用法: regress-ctx-govern.py [--rust-bin PATH]
退出码: 0 全部通过 / 1 有失败
"""
import gzip
import json
import re
import shutil
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RUST = str(Path.home() / ".local/bin/atools")
if "--rust-bin" in sys.argv:
    RUST = sys.argv[sys.argv.index("--rust-bin") + 1]
GOLDEN = json.loads(gzip.decompress((ROOT / "tests/golden/ctx-govern.json.gz").read_bytes()).decode("utf-8"))
if "--record" in sys.argv:
    GOLDEN = {"govern": {}, "post_turn": {}, "meta": {"semantic_request_count": 0}}

FAILED = 0
TOTAL = 0


def check(label, cond, detail=""):
    global FAILED, TOTAL
    TOTAL += 1
    if not cond:
        FAILED += 1
        print(f"FAIL {label}\n{detail}")


def run(cmd, env, stdin=None, cwd=None):
    r = subprocess.run(cmd, env=env, input=stdin, capture_output=True, text=True, cwd=cwd)
    return r.returncode, r.stdout, r.stderr


def base_env(home):
    return {
        "HOME": str(home),
        "PATH": "/usr/bin:/bin",
        "LC_ALL": "C.UTF-8",
        "LANG": "C.UTF-8",
        "PYTHONDONTWRITEBYTECODE": "1",
    }


def normalize(text, root):
    text = str(text).replace(str(root), "ROOT")
    text = re.sub(r"govern\.\d+\.json", "govern.TS.json", text)
    text = re.sub(r"digests/transcript\.\d+\.json", "digests/transcript.TS.json", text)
    text = re.sub(r"(?m)^usage: .*$", "usage: USAGE", text)
    text = re.sub(r"127\.0\.0\.1:\d+/v1", "127.0.0.1:PORT/v1", text)
    return text


def tree(root):
    """按相对路径收集生成文件（去掉易变的备份/观测时间戳）。"""
    out = {}
    root = Path(root)
    for p in sorted(root.rglob("*")):
        if p.is_dir():
            continue
        rel = str(p.relative_to(root))
        if rel.startswith("transcript.json"):
            out[rel] = json.loads(p.read_text())
        elif rel.endswith(".state.json") or rel.endswith(".context-govern-state.json"):
            data = json.loads(p.read_text())
            data.pop("updated_at", None)
            out[rel] = data
        elif rel.endswith("governance-observations.jsonl"):
            rows = []
            for line in p.read_text().splitlines():
                row = json.loads(line)
                row.pop("ts", None)
                row["session"] = "SESSION"
                rows.append(row)
            out[rel] = rows
        else:
            out[rel] = p.read_text(errors="replace")
    return _norm_ports(out)


def _norm_ports(obj):
    if isinstance(obj, str):
        return re.sub(r"127\.0\.0\.1:\d+/v1", "127.0.0.1:PORT/v1", obj)
    if isinstance(obj, list):
        return [_norm_ports(x) for x in obj]
    if isinstance(obj, dict):
        return {k: _norm_ports(v) for k, v in obj.items()}
    return obj


def build_heavy_items(n=8):
    big = "\n".join(f"line {i}: payload text error maybe" for i in range(400))
    doc = "---\nname: x\ndescription: y\n---\n# Title\n\npara one\n\n## A\n## B\n"
    items = [{"type": "message", "role": "user", "content": "测试 <context>abc</context> 结束"}]
    for i in range(n):
        cid = f"c{i}"
        args = '{"command":"' + ("x" * 500) + '"}'
        items.append({"type": "function_call", "call_id": cid, "name": "bash", "arguments": args})
        if i in (1, 5):
            out = big
        elif i == 2:
            out = "tiny result\n"
        elif i == 3:
            out = doc
        else:
            out = f"out {i}\n" * 300
        items.append({"type": "function_call_output", "call_id": cid, "output": out})
    items.append({"type": "reasoning", "content": "thinking " * 200})
    items.append({"type": "message", "role": "developer", "content": "[harness] context tokens 100"})
    return {"items": items}


def setup_query_file(root, tag):
    (Path(root) / "note.txt").write_text("阶段结论正文\n", encoding="utf-8")


def compare_govern_case(label, argv_builder):
    with tempfile.TemporaryDirectory() as tb:
        p = Path(tb) / "transcript.json"
        p.write_text(json.dumps(build_heavy_items(), ensure_ascii=False))
        setup_query_file(Path(tb), "rs")
        env = base_env(tb)
        pb = Path(tb) / "transcript.json"
        rb = run([RUST, "fh", "govern"] + [x.replace("{TRANSCRIPT}", str(pb)) for x in argv_builder("rs")], env, cwd=tb)
        ob = (rb[0], normalize(rb[1], tb), normalize(rb[2], tb))
        tb_tree = tree(tb)
        want = GOLDEN["govern"].setdefault(label, {})
        if "--record" in sys.argv:
            want["result"] = list(ob)
            want["tree"] = tb_tree
            return
        oa = tuple(want["result"])
        ta_tree = want["tree"]
        detail = ""
        if list(ob) != list(oa):
            detail += f"  out/rc differ:\n   want={oa}\n   got ={ob}\n"
        if tb_tree != ta_tree:
            for k in sorted(set(ta_tree) | set(tb_tree)):
                if ta_tree.get(k) != tb_tree.get(k):
                    detail += f"  file {k} differ:\n   want={str(ta_tree.get(k))[:600]}\n   got ={str(tb_tree.get(k))[:600]}\n"
                    break
        check(label, list(ob) == list(oa) and tb_tree == ta_tree, detail)


def govern_cases():
    cases = [
        ("verify default", lambda tag: ["verify", "--transcript", "{TRANSCRIPT}"]),
        ("verify missing section", lambda tag: ["verify", "--transcript", "{TRANSCRIPT}", "--section-title", "无"]),
        ("summary dry-run", lambda tag: ["summary", "--transcript", "{TRANSCRIPT}", "--text", "阶段结论X"]),
        ("summary missing text/file", lambda tag: ["summary", "--transcript", "{TRANSCRIPT}"]),
        ("summary apply assistant", lambda tag: ["summary", "--transcript", "{TRANSCRIPT}", "--text", "阶段结论X", "--apply"]),
        (
            "summary apply checkpoint append-only",
            lambda tag: [
                "summary", "--transcript", "{TRANSCRIPT}", "--section-title", "自动检查点",
                "--text", "阶段结论X", "--apply", "--append-only",
            ],
        ),
        (
            "summary file + replace",
            lambda tag: [
                "summary", "--transcript", "{TRANSCRIPT}", "--file", "note.txt", "--apply", "--replace",
                "--section-title", "自动检查点",
            ],
        ),
        ("compact force dry-run", lambda tag: ["compact", "--transcript", "{TRANSCRIPT}", "--force"]),
        (
            "compact force apply",
            lambda tag: [
                "compact", "--transcript", "{TRANSCRIPT}", "--force", "--apply",
                "--keep-recent-tool-pairs", "1", "--context-tokens", "100000", "--window-tokens", "200000",
            ],
        ),
        ("compact below threshold", lambda tag: ["compact", "--transcript", "{TRANSCRIPT}", "--context-tokens", "5000"]),
        ("digest dry-run", lambda tag: ["digest", "--transcript", "{TRANSCRIPT}", "--context-tokens", "400000"]),
        ("digest apply", lambda tag: ["digest", "--transcript", "{TRANSCRIPT}", "--context-tokens", "400000", "--apply"]),
        ("cycle dry-run", lambda tag: ["cycle", "--transcript", "{TRANSCRIPT}", "--text", "阶段结论X", "--force"]),
        ("cycle apply", lambda tag: ["cycle", "--transcript", "{TRANSCRIPT}", "--text", "阶段结论X", "--force", "--apply"]),
    ]
    for label, builder in cases:
        compare_govern_case(label, builder)


def make_session(home, sid, transcript, model="m1", window=200000, journal_tokens=100, state=None,
                 gateway=None):
    sdir = Path(home) / ".freehand/sessions" / sid
    (sdir / "log").mkdir(parents=True, exist_ok=True)
    (Path(home) / ".freehand").mkdir(parents=True, exist_ok=True)
    cfg = {"model": model, "connections": {}, "context_window": window}
    if gateway:
        cfg["gateway"] = {"api_base": gateway}
    (Path(home) / ".freehand/config.json").write_text(json.dumps(cfg, ensure_ascii=False))
    (sdir / "config.json").write_text(
        json.dumps({"model": model, "context_window": window}, ensure_ascii=False)
    )
    (sdir / "transcript.json").write_text(json.dumps(transcript, ensure_ascii=False))
    (sdir / "log/journal.jsonl").write_text(
        json.dumps({"kind": "model_call", "input_tokens": journal_tokens, "output_tokens": 10}) + "\n"
    )
    if state is not None:
        (sdir / ".context-govern-state.json").write_text(json.dumps(state, ensure_ascii=False))
    return sdir


def compare_post_turn_case(label, event, transcript=None, model="m1", window=200000, state=None,
                           journal_tokens=100, apply=True, extra_args=None, gateway=None):
    with tempfile.TemporaryDirectory() as tb:
        home = tb
        sid = event.get("session")
        if sid:
            sd = make_session(home, sid, transcript or build_heavy_items(), model, window,
                              journal_tokens, state, gateway)
            (sd / "debug.log").write_text("")
        env = base_env(home)
        stdin = json.dumps(event, ensure_ascii=False)
        args = list(extra_args or [])
        if apply:
            args = ["--apply"] + args
        cmd = [RUST, "fh", "hook", "ctx-govern"] + args + (["--debug-log", str(Path(home) / f".freehand/sessions/{sid}/debug.log")] if sid else [])
        rb = run(cmd, env, stdin=stdin)
        ob = (rb[0], normalize(rb[1], tb), normalize(rb[2], tb))
        tb_tree = tree(tb)
        for k in list(tb_tree):
            if k.endswith("debug.log"):
                text = tb_tree[k]
                text = re.sub(r'ROOT|' + re.escape(str(tb)), "ROOT", text)
                text = re.sub(r"sid=(None|'[^']*')", "sid=SID", text)
                text = re.sub(r"govern\.\d+\.json", "govern.TS.json", text)
                tb_tree[k] = text
        want = GOLDEN["post_turn"].setdefault(label, {})
        if "--record" in sys.argv:
            want["result"] = list(ob)
            want["tree"] = tb_tree
            return
        oa = tuple(want["result"])
        ta_tree = want["tree"]
        detail = ""
        if list(ob) != list(oa):
            detail += f"  out/rc differ:\n   want={oa}\n   got ={ob}\n"
        if tb_tree != ta_tree:
            for k in sorted(set(ta_tree) | set(tb_tree)):
                if ta_tree.get(k) != tb_tree.get(k):
                    detail += f"  file {k} differ:\n   want={str(ta_tree.get(k))[:900]}\n   got ={str(tb_tree.get(k))[:900]}\n"
                    break
        check(label, list(ob) == list(oa) and tb_tree == ta_tree, detail)


class MockGateway:
    """模拟本地 gateway：带 thinking 字段的请求回 400，其它回 200 带围栏 JSON。"""

    def __init__(self, always_fail=False):
        self.requests = []
        self.always_fail = always_fail
        outer = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                n = int(self.headers.get("Content-Length", "0"))
                body = self.rfile.read(n).decode("utf-8", "replace")
                outer.requests.append(body)
                if outer.always_fail:
                    self.send_response(500)
                    self.end_headers()
                    return
                if '"thinking"' in body:
                    self.send_response(400)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                content = "```json\n" + json.dumps(
                    {"decision": "语义结论X", "unresolved_error": "", "next_step": "继续验证"},
                    ensure_ascii=False,
                ) + "\n```"
                payload = json.dumps(
                    {"choices": [{"message": {"content": content}}]}, ensure_ascii=False
                ).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

        self.server = HTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    @property
    def base(self):
        return f"http://127.0.0.1:{self.port}/v1"

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *exc):
        self.server.shutdown()
        self.server.server_close()


def semantic_transcript():
    """足以触发 full 档（有损压缩）的 transcript：大量可压缩输出 + 足够收益。"""
    big = "\n".join(f"line {i}: payload text" for i in range(300))
    items = [{"type": "message", "role": "user", "content": "修一下 hook"}]
    for i in range(30):
        cid = f"c{i}"
        items.append({"type": "function_call", "call_id": cid, "name": "bash", "arguments": "{}"})
        items.append({"type": "function_call_output", "call_id": cid, "output": f"out {i}\n" + big})
    items.append({"type": "message", "role": "assistant", "content": "结论：已定位到 post_turn。\n下一步：对拍。"})
    return {"items": items}


def post_turn_cases():
    with MockGateway() as gw:
        compare_post_turn_case(
            "post_turn semantic checkpoint http",
            {"status": "replied", "session": "20261225-000000-sem", "context_tokens": 120000, "elapsed_s": 2},
            transcript=semantic_transcript(), gateway=gw.base,
        )
        if "--record" in sys.argv:
            GOLDEN["meta"]["semantic_request_count"] = len(gw.requests)
        else:
            check("post_turn semantic request count",
                  len(gw.requests) == GOLDEN["meta"]["semantic_request_count"],
                  f"expected {GOLDEN['meta']['semantic_request_count']} requests, got {len(gw.requests)}")
        check("post_turn semantic retry dropped thinking",
              all('"thinking"' not in r for r in gw.requests[1::2]),
              "second request of each run should omit thinking")
    with MockGateway(always_fail=True) as gw:
        compare_post_turn_case(
            "post_turn semantic fallback on 500",
            {"status": "replied", "session": "20261225-000000-sem2", "context_tokens": 120000, "elapsed_s": 2},
            transcript=semantic_transcript(), gateway=gw.base,
        )
    sid = "20261225-000000-test"
    compare_post_turn_case("post_turn skip status", {"status": "streaming", "session": sid},
                           transcript=build_heavy_items())
    compare_post_turn_case("post_turn invalid session", {"status": "done", "session": "a/b"})
    compare_post_turn_case("post_turn missing transcript", {"status": "done", "session": "nope"})
    compare_post_turn_case("post_turn low context no-op", {"status": "replied", "session": sid, "context_tokens": 5000},
                           transcript=build_heavy_items())
    compare_post_turn_case("post_turn compact full apply",
                           {"status": "replied", "session": sid, "context_tokens": 50000, "elapsed_s": 12},
                           transcript=build_heavy_items())
    compare_post_turn_case("post_turn digest apply",
                           {"status": "replied", "session": sid, "context_tokens": 400000, "elapsed_s": 3},
                           transcript=build_heavy_items(n=4))
    compare_post_turn_case("post_turn model switch digest",
                           {"status": "replied", "session": sid, "context_tokens": 200000},
                           transcript=build_heavy_items(n=4),
                           state={"last_model": "old", "last_context_tokens": 1000, "last_tier": "full"})
    compare_post_turn_case("post_turn window shrunk preemptive",
                           {"status": "replied", "session": sid, "context_tokens": 50000, "elapsed_s": 1},
                           transcript=build_heavy_items(),
                           state={"last_context_window": 400000, "last_model": "m1"})
    compare_post_turn_case("post_turn cooldown skip",
                           {"status": "replied", "session": sid, "context_tokens": 50000},
                           transcript=build_heavy_items(),
                           state={"updated_at": 4102444800.0, "last_model": "m1"})
    compare_post_turn_case("post_turn no digest flag",
                           {"status": "replied", "session": sid, "context_tokens": 400000},
                           transcript=build_heavy_items(n=4), extra_args=["--no-digest"])
    compare_post_turn_case("post_turn journal tokens fallback",
                           {"status": "replied", "session": sid, "elapsed_s": 2},
                           transcript=build_heavy_items(), journal_tokens=50000)


def main():
    govern_cases()
    post_turn_cases()
    if "--record" in sys.argv:
        out = ROOT / "tests/golden/ctx-govern.json.gz"
        out.write_bytes(gzip.compress(json.dumps(GOLDEN, ensure_ascii=False, indent=1).encode("utf-8")))
        print(f"recorded {out}")
        return 0
    if FAILED:
        print(f"diff-ctx-govern: {FAILED}/{TOTAL} cases failed")
        return 1
    print(f"diff-ctx-govern: {TOTAL} cases passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
