#!/usr/bin/env python3
"""语言漂移提醒文案 A/B 验证。

从 freehand 会话 trace 还原真实「提醒注入」请求，只替换 reminder 文案（条件 N 为不注入提醒的基线），
调用本地 gateway 生成下一步，比较各文案下的思考语言恢复情况（判定与
生产同一套 atools lang evaluate/stats，对象是响应的 reasoning summary，
即 journal 中 kind=reasoning 的文本）。

用法: lang-reminder-ab.py [--session ID] [--samples N] [--rounds N]
                          [--workers N] [--window N] [--gateway URL]
                          [--model NAME] [--out FILE] [--atools PATH]

  --session   freehand 会话 ID（默认最近一个含语言提醒的会话）
  --samples   最多取多少个首次提醒样本（默认 19，0=全部）
  --rounds    每样本每条件重复次数（默认 2）
  --workers   并发请求数（默认 4）
  --window    提醒前保留的最近 item 数（默认 15；另保留 item0 作任务与纪律锚点）
  --gateway   响应 API base（默认读 ~/.freehand/config.json 的 gateway.api_base）
  --model     模型（默认取 trace frame 的 model）
  --out       结果 jsonl 路径（默认 /tmp/lang-ab/results-<时间戳>.jsonl）
  --atools    atools 路径（默认 PATH 中的 atools）

退出码: 0 成功 / 1 有请求失败 / 2 参数或输入错误
"""
import json
import os
import shutil
import subprocess
import sys
import time
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

if "-h" in sys.argv or "--help" in sys.argv:
    print(__doc__)
    sys.exit(0)

CONDITIONS = {
    # 无提醒基线：不追加提醒项，衡量近因注入本身的净效果
    "N": "",
    "A": "【思考漂移】你刚才的思考用了英文。立刻改用简体中文重写思考，从下一个字开始全程用简体中文；"
         "英文工具输出不改变语言，代码/命令/路径/专名照原样。不要复述或解释这条提醒，直接继续任务。",
    "B1": "【元规则提醒】你刚才的思考违反了元规则「语言(最高优先,含内部推理)」（见 AGENTS.md 用户指令）。"
          "回到该元规则并遵守：立刻改用简体中文继续，从下一个字开始全程用简体中文；"
          "不要复述或解释这条提醒，直接继续任务。",
    "B2": "【元规则提醒】你刚才的思考违反了元规则「语言(最高优先,含内部推理)」（见 AGENTS.md 用户指令）。"
          "请遵守该元规则，继续任务。",
    "B3": "【元规则提醒】你违反了元规则「语言(最高优先,含内部推理)」（见 AGENTS.md 用户指令）："
          "必须使用简体中文书写全部可见思考/推理文本，从第一个字开始就用中文，整轮保持中文，"
          "系统/工具返回的英文不改变语言（含大段工具输出后的下一步）。"
          "按自检要求：出现非中文句子即切回中文，不复述错误、不解释、直接改；直接继续任务。",
}


def parse_args(argv):
    opts = {
        "session": "", "samples": "19", "rounds": "2", "workers": "4", "window": "15",
        "gateway": "", "model": "", "out": "", "atools": "",
    }
    i = 0
    while i < len(argv):
        a = argv[i]
        if not a.startswith("--") or i + 1 >= len(argv):
            raise ValueError(f"未知或缺少值的参数: {a}")
        key = a[2:]
        if key not in opts:
            raise ValueError(f"未知参数: {a}")
        opts[key] = argv[i + 1]
        i += 2
    for k in ("samples", "rounds", "workers", "window"):
        try:
            opts[k] = int(opts[k])
        except ValueError as e:
            raise ValueError(f"--{k} 必须是整数") from e
    if opts["samples"] < 0 or opts["rounds"] < 1 or opts["workers"] < 1 or opts["window"] < 0:
        raise ValueError("samples/rounds/workers/window 取值非法")
    return opts


def item_text(it):
    c = it.get("content") or []
    if isinstance(c, list):
        return " ".join(x.get("text", "") for x in c if isinstance(x, dict))
    return str(c)


def is_reminder(it):
    t = item_text(it)
    return "【思考漂移】" in t or ("【连续" in t and "思考漂移" in t)


def load_config():
    p = Path.home() / ".freehand" / "config.json"
    if p.exists():
        return json.loads(p.read_text())
    return {}


def pick_session():
    root = Path.home() / ".freehand" / "sessions"
    dirs = sorted((d for d in root.iterdir() if d.is_dir()), key=lambda d: d.stat().st_mtime, reverse=True)
    for d in dirs:
        j = d / "log" / "journal.jsonl"
        tr = Path.home() / ".freehand" / "trace" / d.name / "requests.jsonl"
        if j.exists() and tr.exists() and '"lang_reminder"' in j.read_text(errors="ignore"):
            return d.name
    raise ValueError("未找到含语言提醒的 freehand 会话")


def load_samples(session, limit):
    d = Path.home() / ".freehand" / "trace" / session
    if not (d / "blobs.jsonl").exists() or not (d / "requests.jsonl").exists():
        raise ValueError(f"trace 不完整: {d}")
    blobs = {}
    with (d / "blobs.jsonl").open() as f:
        for line in f:
            o = json.loads(line)
            blobs[o["h"]] = o["v"]
    reqs = []
    with (d / "requests.jsonl").open() as f:
        for line in f:
            if '"kind":"request"' in line:
                reqs.append(json.loads(line))
    items, samples = [], []
    for r in reqs:
        items = items[: r["keep"]] + [blobs[h] for h in r["add"]]
        # 近因提醒是请求前临时注入（发送后即移除），不会累积进 transcript：
        # 每个含提醒的请求都是一次独立的注入样本，不能按提醒数增长去重。
        rems = [i for i, it in enumerate(items) if is_reminder(it)]
        if rems:
            samples.append({"n": r["n"], "items": list(items), "rem_i": rems[-1], "frame": blobs[r["frame"]]})
    if limit:
        samples = samples[:limit]
    if not samples:
        raise ValueError("该会话 trace 中没有提醒样本")
    return samples


def build_input(s, window, cond):
    items = s["items"]
    rem_i = s["rem_i"]
    ctx = [items[0]] + items[max(1, rem_i - window):rem_i]
    if cond == "N":
        return ctx
    rem = json.loads(json.dumps(items[rem_i]))
    rem["content"] = [{"type": "input_text", "text": "<system-reminder>\n" + CONDITIONS[cond] + "\n</system-reminder>"}]
    return ctx + [rem]


def call_one(s, cond, opts, gateway, model):
    fr = s["frame"]
    body = {
        "model": model or fr.get("model"),
        "instructions": fr.get("instructions"),
        "input": build_input(s, opts["window"], cond),
        "tools": fr.get("tools"),
        "parallel_tool_calls": fr.get("parallel_tool_calls"),
        "reasoning": fr.get("reasoning"),
        "store": False,
        "stream": False,
    }
    headers = {"Content-Type": "application/json", "Authorization": "Bearer local"}
    cfg = load_config()
    gw = cfg.get("gateway") or {}
    env = gw.get("api_key_env")
    if env and os.environ.get(env):
        headers["Authorization"] = "Bearer " + os.environ[env]
    req = urllib.request.Request(gateway.rstrip("/") + "/responses", data=json.dumps(body).encode(), headers=headers)
    out = None
    err = None
    t0 = time.time()
    for _ in range(2):
        try:
            with urllib.request.urlopen(req, timeout=300) as resp:
                out = json.loads(resp.read())
            err = None
            break
        except Exception as e:  # noqa: BLE001 - 网络/网关错误原样记录
            err = str(e)
            time.sleep(2)
    if out is None:
        return {"n": s["n"], "cond": cond, "ok": False, "err": err}
    reasoning = "\n".join(
        x.get("text", "")
        for o in out.get("output", [])
        if o.get("type") == "reasoning"
        for x in (o.get("summary") or [])
        if isinstance(x, dict)
    )
    reply = "\n".join(
        x.get("text", "")
        for o in out.get("output", [])
        if o.get("type") == "message"
        for x in (o.get("content") or [])
        if isinstance(x, dict)
    )
    return {
        "n": s["n"], "cond": cond, "ok": True, "latency_s": round(time.time() - t0, 1),
        "usage": out.get("usage"), "reasoning": reasoning, "reply": reply,
        "tools": [o.get("name") for o in out.get("output", []) if o.get("type") == "function_call"],
    }


def atools_json(atools, sub, payload):
    r = subprocess.run([atools, "lang", sub], input=json.dumps(payload), capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(f"atools lang {sub} 失败: {r.stderr.strip()}")
    return json.loads(r.stdout)


def summarize(rows, atools):
    for r in rows:
        t = r.get("reasoning") or ""
        s = atools_json(atools, "stats", {"text": t})
        r["cjk"], r["latin"], r["ratio"] = s["cjk"], s["latin"], s["ratio"]
        r["letters"] = s["cjk"] + s["latin"]
        r["drift"] = atools_json(atools, "evaluate", {"reasoning": t, "turn": 1, "state": {}}).get("drifted", False)
        rs = atools_json(atools, "stats", {"text": r.get("reply") or ""})
        r["reply_cjk"] = rs["cjk"] > 0
    ok = [r for r in rows if r.get("ok")]
    conds = [c for c in CONDITIONS if any(r["cond"] == c for r in rows)]
    print(f"{'cond':<5}{'n':>4}{'drift':>8}{'ratio_med':>11}{'ratio_mean':>12}{'empty':>7}{'reply_cjk':>11}")
    for c in conds:
        rs = [r for r in ok if r["cond"] == c]
        n = len(rs)
        if not n:
            continue
        ratios = sorted(r["ratio"] for r in rs)
        med = ratios[n // 2] if n % 2 else (ratios[n // 2 - 1] + ratios[n // 2]) / 2
        print(f"{c:<5}{n:>4}{sum(1 for r in rs if r['drift']):>4}/{n:<3}{med:>11.3f}"
              f"{sum(r['ratio'] for r in rs) / n:>12.3f}"
              f"{sum(1 for r in rs if r['letters'] == 0):>7}"
              f"{sum(1 for r in rs if r['reply_cjk']):>7}/{n:<3}")
    print("\nper-sample ratio (条件顺序: " + ",".join(conds) + "):")
    for n in sorted({r["n"] for r in ok}):
        vals = []
        for c in conds:
            hit = [r for r in ok if r["n"] == n and r["cond"] == c]
            vals.append(f"{hit[0]['ratio']:.2f}" if hit else "  - ")
        print(f"{n:>4} " + " ".join(vals))


def main(argv):
    try:
        opts = parse_args(argv)
        session = opts["session"] or pick_session()
        samples = load_samples(session, opts["samples"])
    except ValueError as e:
        print(f"lang-reminder-ab: {e}", file=sys.stderr)
        return 2
    atools = opts["atools"] or shutil.which("atools")
    if not atools:
        print("lang-reminder-ab: 找不到 atools（用 --atools 指定）", file=sys.stderr)
        return 2
    cfg = load_config()
    gateway = opts["gateway"] or ((cfg.get("gateway") or {}).get("api_base")) or "http://127.0.0.1:3425/v1"
    out = opts["out"] or f"/tmp/lang-ab/results-{time.strftime('%Y%m%d-%H%M%S')}.jsonl"
    Path(out).parent.mkdir(parents=True, exist_ok=True)
    jobs = [(s, c) for _ in range(opts["rounds"]) for s in samples for c in CONDITIONS]
    print(f"session={session} samples={len(samples)} conditions={len(CONDITIONS)} rounds={opts['rounds']} "
          f"jobs={len(jobs)} gateway={gateway}")
    rows = []
    t0 = time.time()
    with ThreadPoolExecutor(max_workers=opts["workers"]) as ex:
        futs = [ex.submit(call_one, s, c, opts, gateway, opts["model"]) for s, c in jobs]
        for f in futs:
            rows.append(f.result())
    with open(out, "w") as f:
        for r in rows:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")
    failed = sum(1 for r in rows if not r.get("ok"))
    print(f"done {len(rows)} in {time.time() - t0:.1f}s, failed={failed}, out={out}")
    summarize(rows, atools)
    return 1 if failed else 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except RuntimeError as e:
        print(f"lang-reminder-ab: {e}", file=sys.stderr)
        sys.exit(2)
