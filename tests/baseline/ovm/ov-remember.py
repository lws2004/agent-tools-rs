#!/usr/bin/env python3
"""ov-remember.py — `ovm remember`: 提交文本给 OpenViking 后台抽取（等价 MCP openviking__remember）。
用法: ovm remember "<text>" | ovm remember --file <path.md> | ovm remember --role assistant "<text>"
环境: OV_ENDPOINT 可覆盖默认 http://127.0.0.1:1933
"""
import sys, os, json, uuid, urllib.request

BASE = os.environ.get("OV_ENDPOINT", "http://127.0.0.1:1933").rstrip("/")

def post(path, payload):
    req = urllib.request.Request(BASE + path, data=json.dumps(payload).encode(),
                                 headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=30) as r:
        b = r.read().decode()
    return json.loads(b) if b.strip() else {}

def main(argv):
    role, text, file = "user", None, None
    i = 0
    while i < len(argv):
        a = argv[i]
        if a == "--role": role = argv[i+1]; i += 2; continue
        if a == "--file": file = argv[i+1]; i += 2; continue
        if a in ("-h","--help"): print(__doc__); return 0
        text = a if text is None else text + "\n" + a
        i += 1
    if file: text = open(file, encoding="utf-8").read()
    if not text or not text.strip():
        print('用法: ovm remember "<text>" | --file <path> [--role user|assistant]', file=sys.stderr); return 2
    sid = "ovm-store-" + uuid.uuid4().hex[:12]
    post("/api/v1/sessions", {"session_id": sid})
    post(f"/api/v1/sessions/{sid}/messages", {"role": role, "content": text})
    res = post(f"/api/v1/sessions/{sid}/commit", {})
    task = res.get("task_id") or (res.get("result") or {}).get("task_id")
    if task:
        print(f"Submitted 1 message(s) for memory extraction (session {sid}, task_id={task}). 后台抽取自动决定新建/更新记忆。")
        return 0
    print("未提交成功（无 task_id）:", json.dumps(res, ensure_ascii=False)[:400], file=sys.stderr)
    return 1

if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
