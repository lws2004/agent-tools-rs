#!/usr/bin/env python3
"""行为回归：atools fh hook lang / skills link / hook skill-autolink / hook output-ledger。

原版 Python 脚本（output-ledger.py / skill-autolink.py / link-agent-skills.sh）已退役，
本脚本以退役前逐条对拍锁定的 golden（tests/golden/hooks-other.json）为准直接断言
Rust 输出与生成物；lang 部分直接校验 Rust 行为（--clean 清理快照、--check 幂等、
post_turn 漂移注入/去重/恢复后重提醒、非 post_turn 事件与非法 stdin 容错、--help）。
用法: regress-hooks.py [--rust-bin PATH]
退出码: 0 全部通过 / 1 有失败
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HOME = Path.home()
ROOT = Path(__file__).resolve().parent.parent
RUST = str(ROOT / "target/debug/atools")
if "--rust-bin" in sys.argv:
    RUST = sys.argv[sys.argv.index("--rust-bin") + 1]
GOLDEN = json.loads((ROOT / "tests/golden/hooks-other.json").read_text())


def run(cmd, env, stdin=None, cwd=None):
    r = subprocess.run(cmd, env=env, input=stdin, capture_output=True, text=True, cwd=cwd)
    return r.returncode, r.stdout, r.stderr


def base_env(home, extra=None):
    env = {
        "HOME": str(home),
        "PATH": "/usr/bin:/bin",
        "LC_ALL": "C",
        "LANG": "C",
    }
    if extra:
        env.update(extra)
    return env


def snapshot(root, rels):
    out = {}
    for rel in rels:
        p = Path(root) / rel
        if p.is_symlink():
            out[rel] = "LINK:" + os.readlink(p)
        elif p.is_dir():
            out[rel] = "DIR"
        elif p.is_file():
            out[rel] = p.read_text(errors="replace")
        else:
            out[rel] = "MISSING"
    return out


def setup_lang_fixture(home):
    disc = home / ".agents/discipline"
    disc.mkdir(parents=True)
    shutil.copy(HOME / ".agents/discipline/global-discipline.md", disc / "global-discipline.md")
    sessions = home / ".freehand/sessions"
    (sessions / "s1").mkdir(parents=True)
    (sessions / "s1/prompt.md").write_text("你好\n", encoding="utf-8")
    (sessions / "s2").mkdir(parents=True)
    (sessions / "s2/prompt.md").write_text(
        "abc\n\n<!-- language-anchor:start -->\n"
        "<!-- 本区块由 ~/.freehand/hooks/lang.py (on_session_start hook) 从 SSOT 的语言条目生成,请勿手改。 -->\n"
        "OLD\n<!-- language-anchor:end -->\n\n"
        "<!-- lang-near:start -->\n[lang-near] old\n<!-- lang-near:end -->\n",
        encoding="utf-8",
    )
    (sessions / "s4").mkdir(parents=True)
    (sessions / "s4/prompt.md").write_text("x\n<!-- lang-near:start -->\nstray\n", encoding="utf-8")
    (sessions / "s5").mkdir(parents=True)
    (sessions / "s5/prompt.md").write_text(
        "<!-- language-anchor:start -->\na\n<!-- language-anchor:end -->\n"
        "<!-- language-anchor:start -->\nb\n<!-- language-anchor:end -->\n",
        encoding="utf-8",
    )
    (home / ".freehand/AGENTS.md").write_text(
        "# Agents\n\n内容\n\n<!-- lang-near:start -->\n[lang-near] old\n<!-- lang-near:end -->\n",
        encoding="utf-8",
    )


DRIFT_TEXT = (
    "Let me check the parser again. The current implementation seems wrong because it "
    "drops trailing tokens, and I need to verify how the caller handles the fallback path in that case."
)
OK_TEXT = "我先看一下解析器的实现，当前看起来有问题：它会丢掉尾部 token。需要确认调用方在 fallback 路径下怎么处理，然后再决定改哪里。"


def write_journal(session, entries):
    log = session / "log"
    log.mkdir(parents=True, exist_ok=True)
    with (log / "journal.jsonl").open("a", encoding="utf-8") as f:
        for turn, text in entries:
            f.write(json.dumps({"ts": 1, "turn": turn, "kind": "reasoning", "text": text}) + "\n")


def write_transcript(session, items):
    (session / "transcript.json").write_text(json.dumps({"items": items}, ensure_ascii=False), encoding="utf-8")


def read_transcript(session):
    return json.loads((session / "transcript.json").read_text(encoding="utf-8"))["items"]
def test_lang():
    """hook lang 新行为: --clean 清旧注入、--check 幂等、post_turn 漂移检测/注入/去重/恢复重提醒。"""
    failed = 0
    home = Path(tempfile.mkdtemp(prefix="fh-lang-"))
    try:
        setup_lang_fixture(home)
        env = base_env(home, {"ATOOLS_LANG_NO_BRIDGE": "1"})
        rels = [f".freehand/sessions/{s}/prompt.md" for s in ("s1", "s2", "s4", "s5")] + [".freehand/AGENTS.md"]

        rc, out, _ = run([RUST, "fh", "hook", "lang", "--check"], env)
        if rc != 1 or "残留旧语言注入: prompt.md 3 个 | AGENTS.md 1 个" not in out:
            failed += 1
            print(f"FAIL lang --check: rc={rc} out={out!r}")

        rc, out, _ = run([RUST, "fh", "hook", "lang", "--clean"], env)
        if rc != 0 or "已清理旧语言注入: prompt.md 3 个 | AGENTS.md 1 个" not in out:
            failed += 1
            print(f"FAIL lang --clean: rc={rc} out={out!r}")
        snap = snapshot(home, rels)
        expect = {
            ".freehand/sessions/s1/prompt.md": "你好\n",
            ".freehand/sessions/s2/prompt.md": "abc\n",
            ".freehand/sessions/s4/prompt.md": "x\nstray\n",
            ".freehand/sessions/s5/prompt.md": "",
            ".freehand/AGENTS.md": "# Agents\n\n内容\n",
        }
        if snap != expect:
            failed += 1
            print(f"FAIL lang --clean snapshot:\n  got   ={snap}\n  expect={expect}")

        rc, out, _ = run([RUST, "fh", "hook", "lang", "--check"], env)
        if rc != 0 or "残留旧语言注入: prompt.md 0 个 | AGENTS.md 0 个" not in out:
            failed += 1
            print(f"FAIL lang --check(2): rc={rc} out={out!r}")

        # hook 模式: 漂移注入 / 去重 / 恢复后重新提醒
        s7 = home / ".freehand/sessions/s7"
        s7.mkdir(parents=True)
        write_transcript(s7, [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "继续"}]}])
        write_journal(s7, [(0, OK_TEXT)])
        ev = json.dumps({"event": "post_turn", "session": "s7"})
        # 首次调用只记 journal 游标基线（不扫历史）
        run([RUST, "fh", "hook", "lang"], env, stdin=ev)
        baseline = (s7 / "log" / "journal.jsonl").stat().st_size
        write_journal(s7, [(1, DRIFT_TEXT)])
        rc, out, err = run([RUST, "fh", "hook", "lang"], env, stdin=ev)
        items = read_transcript(s7)
        if rc != 0 or out or err or len(items) != 2:
            failed += 1
            print(f"FAIL lang drift inject: rc={rc} out={out!r} err={err!r} items={items}")
        else:
            added = items[1]
            text = added.get("content", [{}])[0].get("text", "")
            if added.get("role") != "user" or "<system-reminder>" not in text or "中文" not in text:
                failed += 1
                print(f"FAIL lang drift reminder shape: {added}")
        state = s7 / ".state/lang_drift.json"
        if not state.is_file() or f'"reminded_turn":{baseline}' not in state.read_text().replace(" ", ""):
            failed += 1
            print(f"FAIL lang state: {state.read_text() if state.is_file() else 'MISSING'}")

        # 同一漂移未恢复: 不重复
        run([RUST, "fh", "hook", "lang"], env, stdin=ev)
        if len(read_transcript(s7)) != 2:
            failed += 1
            print("FAIL lang dedupe: repeated injection")
        # 恢复(中文) -> 连续 3 步才算复位; 模拟 freehand 追加新消息
        write_journal(s7, [(2, OK_TEXT)])
        run([RUST, "fh", "hook", "lang"], env, stdin=ev)
        if '"reminded_turn":null' in state.read_text().replace(" ", ""):
            failed += 1
            print(f"FAIL lang state early reset: {state.read_text()}")
        write_journal(s7, [(2, OK_TEXT)])
        run([RUST, "fh", "hook", "lang"], env, stdin=ev)
        if '"reminded_turn":null' in state.read_text().replace(" ", ""):
            failed += 1
            print(f"FAIL lang state reset(2 步不应复位): {state.read_text()}")
        write_journal(s7, [(2, OK_TEXT)])
        run([RUST, "fh", "hook", "lang"], env, stdin=ev)
        if '"reminded_turn":null' not in state.read_text().replace(" ", ""):
            failed += 1
            print(f"FAIL lang state reset: {state.read_text()}")
        items = read_transcript(s7)
        items.append({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "好的"}]})
        write_transcript(s7, items)
        # 再次漂移: 重新提醒
        write_journal(s7, [(3, DRIFT_TEXT)])
        run([RUST, "fh", "hook", "lang"], env, stdin=ev)
        if len(read_transcript(s7)) != 4:
            failed += 1
            print(f"FAIL lang re-remind: items={len(read_transcript(s7))}")

        # 非 post_turn 事件不动作; 非法 stdin 容错
        s8 = home / ".freehand/sessions/s8"
        s8.mkdir(parents=True)
        write_transcript(s8, [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]}])
        write_journal(s8, [(1, DRIFT_TEXT)])
        run([RUST, "fh", "hook", "lang"], env, stdin=json.dumps({"event": "on_session_start", "session": "s8"}))
        if len(read_transcript(s8)) != 1:
            failed += 1
            print("FAIL lang on_session_start should not inject")
        for payload in ("not-json", "{}", json.dumps({"event": "post_turn", "session": "missing"})):
            rc, out, err = run([RUST, "fh", "hook", "lang"], env, stdin=payload)
            if rc != 0 or out or err:
                failed += 1
                print(f"FAIL lang stdin {payload!r}: rc={rc} out={out!r} err={err!r}")
        # --help 返回 0
        rc, out, _ = run([RUST, "fh", "hook", "lang", "--help"], env)
        if rc != 0 or "用法" not in out:
            failed += 1
            print(f"FAIL lang --help: rc={rc} out={out!r}")

        # 桥标记存在但运行进程未消费 pending(滞留)时, 回退写 transcript 并清掉 pending
        bridge_home = Path(tempfile.mkdtemp(prefix="fh-lang-bridge-"))
        try:
            setup_lang_fixture(bridge_home)
            agent = bridge_home / ".local/share/uv/tools/freehand-ai/lib/python3.15/site-packages/freehand/runtime/agent.py"
            agent.parent.mkdir(parents=True)
            agent.write_text("# [local-lang-append-note-v1]\n", encoding="utf-8")
            benv = base_env(bridge_home, {})
            sb = bridge_home / ".freehand/sessions/s9"
            sb.mkdir(parents=True)
            write_transcript(sb, [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "继续"}]}])
            write_journal(sb, [(0, OK_TEXT)])
            ev = json.dumps({"event": "post_turn", "session": "s9"})
            run([RUST, "fh", "hook", "lang"], benv, stdin=ev)  # 游标基线
            write_journal(sb, [(1, DRIFT_TEXT)])
            rc, out, err = run([RUST, "fh", "hook", "lang"], benv, stdin=ev)
            pend = sb / ".state/lang_reminder.pending"
            items = read_transcript(sb)
            if not pend.is_file() or len(items) != 1:
                failed += 1
                print(f"FAIL lang bridge queue: rc={rc} pending={pend.is_file()} items={len(items)}")
            # 冷却期内(2 步)即使 pending 滞留也不再生成提醒；第 3 步漂移才回退 transcript 并清 pending
            if pend.is_file():
                old = time.time() - 120
                os.utime(pend, (old, old))
            for seq in (2, 3, 4):
                write_journal(sb, [(seq, DRIFT_TEXT)])
                run([RUST, "fh", "hook", "lang"], benv, stdin=ev)
            items = read_transcript(sb)
            if pend.is_file() or len(items) != 2:
                failed += 1
                print(f"FAIL lang bridge fallback: pending={pend.is_file()} items={len(items)}")
            # 3 步中文恢复后, 冷却结束后继续走静默桥
            for seq in (5, 6, 7):
                write_journal(sb, [(seq, OK_TEXT)])
                run([RUST, "fh", "hook", "lang"], benv, stdin=ev)
            write_journal(sb, [(8, DRIFT_TEXT)])
            run([RUST, "fh", "hook", "lang"], benv, stdin=ev)
            if not pend.is_file() or len(read_transcript(sb)) != 2:
                failed += 1
                print(f"FAIL lang bridge resume: pending={pend.is_file()} items={len(read_transcript(sb))}")
        finally:
            shutil.rmtree(bridge_home, ignore_errors=True)

        # 会话首行 reasoning(偏移 0)也要被评估: 首次游标从最后一条 reasoning 起算, 且 seq=0 不算已处理
        s11 = home / ".freehand/sessions/s11"
        s11.mkdir(parents=True)
        write_transcript(s11, [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "继续"}]}])
        write_journal(s11, [(1, DRIFT_TEXT)])
        ev11 = json.dumps({"event": "post_turn", "session": "s11"})
        run([RUST, "fh", "hook", "lang"], env, stdin=ev11)
        if len(read_transcript(s11)) != 2:
            failed += 1
            print(f"FAIL lang first-line drift: items={read_transcript(s11)}")

        # 步内事件（任意事件名带合法 session）与 post_turn/post_bash 同判定
        s13 = home / ".freehand/sessions/s13"
        s13.mkdir(parents=True)
        write_transcript(s13, [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "继续"}]}])
        write_journal(s13, [(1, DRIFT_TEXT)])
        ev13 = json.dumps({"event": "post_tool", "session": "s13", "tool": "read"})
        run([RUST, "fh", "hook", "lang"], env, stdin=ev13)
        if len(read_transcript(s13)) != 2:
            failed += 1
            print(f"FAIL lang post_tool drift: items={read_transcript(s13)}")

        # 事件名不绑定：任意携带 session 的事件名（如宿主自定义 tool_end）同样触发增量检测
        s14 = home / ".freehand/sessions/s14"
        s14.mkdir(parents=True)
        write_transcript(s14, [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "继续"}]}])
        write_journal(s14, [(1, DRIFT_TEXT)])
        ev14 = json.dumps({"event": "tool_end", "session": "s14", "tool": "edit"})
        run([RUST, "fh", "hook", "lang"], env, stdin=ev14)
        if len(read_transcript(s14)) != 2:
            failed += 1
            print(f"FAIL lang custom-event drift: items={read_transcript(s14)}")

        # openai-responses 会话: transcript 提醒用 developer 角色(权重高于 user)
        s10 = home / ".freehand/sessions/s10"
        s10.mkdir(parents=True)
        (s10 / "config.json").write_text(json.dumps({"provider": "openai-responses"}), encoding="utf-8")
        write_transcript(s10, [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "继续"}]}])
        write_journal(s10, [(0, OK_TEXT)])
        ev10 = json.dumps({"event": "post_turn", "session": "s10"})
        run([RUST, "fh", "hook", "lang"], env, stdin=ev10)
        write_journal(s10, [(1, DRIFT_TEXT)])
        run([RUST, "fh", "hook", "lang"], env, stdin=ev10)
        items = read_transcript(s10)
        if len(items) != 2 or items[1].get("role") != "developer":
            failed += 1
            print(f"FAIL lang developer role: items={items[1:] if len(items) > 1 else items}")

        # 连续短英文思考跨步累计达标后触发提醒（单条短英文不触发）
        s12 = home / ".freehand/sessions/s12"
        s12.mkdir(parents=True)
        write_transcript(s12, [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "继续"}]}])
        write_journal(s12, [(0, OK_TEXT)])
        ev12 = json.dumps({"event": "post_turn", "session": "s12"})
        run([RUST, "fh", "hook", "lang"], env, stdin=ev12)
        short_en = "Let me check the hook now."
        write_journal(s12, [(1, short_en)])
        run([RUST, "fh", "hook", "lang"], env, stdin=ev12)
        if len(read_transcript(s12)) != 1:
            failed += 1
            print(f"FAIL lang short-en single step should not inject: items={len(read_transcript(s12))}")
        write_journal(s12, [(2, short_en)])
        run([RUST, "fh", "hook", "lang"], env, stdin=ev12)
        if len(read_transcript(s12)) != 1:
            failed += 1
            print(f"FAIL lang short-en two steps should not inject: items={len(read_transcript(s12))}")
        write_journal(s12, [(3, short_en)])
        run([RUST, "fh", "hook", "lang"], env, stdin=ev12)
        if len(read_transcript(s12)) != 2:
            failed += 1
            print(f"FAIL lang short-en cumulative inject: items={len(read_transcript(s12))}")
        state12 = s12 / ".state/lang_drift.json"
        if not state12.is_file() or '"short_en":0' not in state12.read_text().replace(" ", ""):
            failed += 1
            print(f"FAIL lang short-en state: {state12.read_text() if state12.is_file() else 'MISSING'}")
    finally:
        shutil.rmtree(home, ignore_errors=True)
    return failed




def test_combined_entries():
    """合并入口：pre-bash = ctx-route，post-bash = ctx-route 观测台账；ctx-govern = post_turn 治理。"""
    failed = 0
    home = Path(tempfile.mkdtemp(prefix="fh-combined-"))
    try:
        # 1) pre-bash：与单入口同样的事件序列逐一对比
        for label, ev, want_rc in (
            ("plain allow", {"session": "c1", "cwd": "/tmp", "command": "ls -la"}, 0),
            ("python inline", {"session": "c1", "cwd": "/tmp", "command": "python3 -c 'print(1+1)'"}, 0),
            ("git log", {"session": "c1", "cwd": "/tmp", "command": "git log"}, 2),
            ("empty command", {"session": "c1", "cwd": "/tmp", "command": ""}, 0),
            ("invalid session", {"session": "../x", "cwd": "/tmp", "command": "git log"}, 2),
        ):
            env = base_env(home)
            payload = json.dumps(ev)
            rc, out, err = run([RUST, "fh", "hook", "pre-bash"], env, stdin=payload)
            if rc != want_rc:
                failed += 1
                print(f"FAIL pre-bash {label}: rc={rc} want={want_rc} err={err!r}")
        # 非法 stdin 容错退出 0
        rc, out, err = run([RUST, "fh", "hook", "pre-bash"], base_env(home), stdin="not-json")
        if rc != 0 or out or err:
            failed += 1
            print(f"FAIL pre-bash not-json: rc={rc} out={out!r} err={err!r}")
        # 多余参数报错
        rc, _, err = run([RUST, "fh", "hook", "pre-bash", "--check", "x"], base_env(home))
        if rc != 2 or "unrecognized" not in err:
            failed += 1
            print(f"FAIL pre-bash extra args: rc={rc} err={err!r}")
        rc, out, _ = run([RUST, "fh", "hook", "pre-bash", "--help"], base_env(home))
        if rc != 0 or "用法" not in out:
            failed += 1
            print(f"FAIL pre-bash --help: rc={rc} out={out!r}")

        # 2) ctx-govern：post_turn 治理入口，语言漂移不再经此注入（freehand 请求前补丁负责）
        s1 = home / ".freehand/sessions/s1"
        s1.mkdir(parents=True)
        write_transcript(s1, [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "继续"}]}])
        write_journal(s1, [(0, OK_TEXT)])
        (home / ".freehand/config.json").write_text("{}")
        ev = json.dumps({"event": "post_turn", "session": "s1"})
        turn_env = base_env(home, {"ATOOLS_LANG_NO_BRIDGE": "1"})
        run([RUST, "fh", "hook", "ctx-govern", "--apply"], turn_env, stdin=ev)
        write_journal(s1, [(1, DRIFT_TEXT)])
        rc, out, err = run([RUST, "fh", "hook", "ctx-govern", "--apply"], turn_env, stdin=ev)
        items = read_transcript(s1)
        if rc != 0 or out or err or len(items) != 1:
            failed += 1
            print(f"FAIL ctx-govern drift: rc={rc} out={out!r} err={err!r} items={len(items)}")
        if (s1 / ".state/lang_drift.json").exists():
            failed += 1
            print("FAIL ctx-govern should not touch lang state")
        # 非 post_turn 事件不动作
        s2 = home / ".freehand/sessions/s2"
        s2.mkdir(parents=True)
        write_transcript(s2, [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]}])
        write_journal(s2, [(1, DRIFT_TEXT)])
        rc, out, err = run([RUST, "fh", "hook", "ctx-govern", "--apply"], base_env(home),
                           stdin=json.dumps({"event": "on_session_start", "session": "s2"}))
        if rc != 0 or len(read_transcript(s2)) != 1:
            failed += 1
            print(f"FAIL ctx-govern on_session_start: rc={rc} items={len(read_transcript(s2))}")
        for payload in ("not-json", "{}"):
            rc, out, err = run([RUST, "fh", "hook", "ctx-govern", "--apply"], base_env(home), stdin=payload)
            if rc != 0 or out or err:
                failed += 1
                print(f"FAIL ctx-govern stdin {payload!r}: rc={rc} out={out!r} err={err!r}")
        rc, out, _ = run([RUST, "fh", "hook", "ctx-govern", "--help"], base_env(home))
        if rc != 0 or "用法" not in out:
            failed += 1
            print(f"FAIL ctx-govern --help: rc={rc} out={out!r}")
    finally:
        shutil.rmtree(home, ignore_errors=True)
    return failed


def setup_link_fixture(home):
    skills = home / ".agents/skills"
    for name in ("a", "b", "lark-x", "real", "old"):
        (skills / name).mkdir(parents=True)
        (skills / name / "SKILL.md").write_text(f"# {name}\n", encoding="utf-8")
    dst = home / ".freehand/skills"
    dst.mkdir(parents=True)
    (dst / "real").mkdir()
    (dst / "real/SKILL.md").write_text("# own\n", encoding="utf-8")
    os.symlink("/tmp/elsewhere", dst / "old")
    os.symlink("../../.agents/skills/gone", dst / "gone")
    os.symlink("../../.agents/skills/a", dst / "keep")


def dst_state(home):
    dst = home / ".freehand/skills"
    out = {}
    for p in sorted(dst.iterdir()):
        if p.is_symlink():
            out[p.name] = "LINK:" + os.readlink(p)
        elif p.is_dir():
            out[p.name] = "DIR"
        else:
            out[p.name] = "FILE"
    return out


def test_link_skills():
    failed = 0
    rs_home = Path(tempfile.mkdtemp(prefix="fh-link-rs-"))
    try:
        setup_link_fixture(rs_home)
        cases = [
            ["--client", "freehand"],
            ["--client", "freehand", "--dry-run"],
            ["--client", "freehand", "--force"],
            ["--client", "freehand", "--only", "a*"],
            ["--client", "freehand", "--exclude", "b*"],
            ["--client", "freehand", "--no-prune"],
        ]

        def norm(res, home):
            rc, out, err = res
            return [rc, out.replace(str(home), "<HOME>"), err.replace(str(home), "<HOME>")]

        for args in cases:
            g = GOLDEN["link"][" ".join(args)]
            got = norm(run([RUST, "fh", "skills", "link", *args], base_env(rs_home)), rs_home)
            if got != g["result"]:
                failed += 1
                print(f"FAIL link {args}:\n  got ={got}\n  want={g['result']}")
            state = dst_state(rs_home)
            if state != g["state"]:
                failed += 1
                print(f"FAIL link state {args}:\n  got ={state}\n  want={g['state']}")
        g = GOLDEN["link"]["bad client"]
        got = list(run([RUST, "fh", "skills", "link", "--client", "foo"], base_env(rs_home)))
        if got != g["result"]:
            failed += 1
            print(f"FAIL link bad client:\n  got ={got}\n  want={g['result']}")
        empty = Path(tempfile.mkdtemp(prefix="fh-link-empty-"))
        try:
            g = GOLDEN["link"]["no src"]
            r = run([RUST, "fh", "skills", "link"], base_env(empty))
            got = [r[0], r[1].replace(str(empty), "<HOME>"), r[2].replace(str(empty), "<HOME>")]
            if got != g["result"]:
                failed += 1
                print(f"FAIL link no src:\n  got ={got}\n  want={g['result']}")
        finally:
            shutil.rmtree(empty, ignore_errors=True)
    finally:
        shutil.rmtree(rs_home, ignore_errors=True)
    return failed


def setup_autolink_fixture(home):
    for name in ("a", "b"):
        d = home / ".agents/skills" / name
        d.mkdir(parents=True)
        (d / "SKILL.md").write_text(f"# {name}\n", encoding="utf-8")
    (home / ".freehand/skills").mkdir(parents=True)


def test_skill_autolink():
    failed = 0
    rs_home = Path(tempfile.mkdtemp(prefix="fh-auto-rs-"))
    try:
        setup_autolink_fixture(rs_home)
        for round_no in (1, 2):
            g = GOLDEN["autolink"][f"round{round_no}"]
            got = list(run([RUST, "fh", "hook", "skill-autolink"], base_env(rs_home)))
            if got != g["result"]:
                failed += 1
                print(f"FAIL autolink round{round_no}:\n  got ={got}\n  want={g['result']}")
            state = dst_state(rs_home)
            if state != g["state"]:
                failed += 1
                print(f"FAIL autolink state round{round_no}:\n  got ={state}\n  want={g['state']}")
            sig_p = rs_home / ".freehand/state/skill-autolink.sig"
            sig = sig_p.read_text() if sig_p.exists() else ""
            if sig != g["sig"]:
                failed += 1
                print(f"FAIL autolink sig round{round_no}:\n  got ={sig!r}\n  want={g['sig']!r}")
            log_p = rs_home / ".freehand/logs/skill-autolink.log"
            log = log_p.read_text().replace(str(rs_home), "<HOME>") if log_p.exists() else ""
            if log != g["log"]:
                failed += 1
                print(f"FAIL autolink log round{round_no}:\n  got ={log!r}\n  want={g['log']!r}")
    finally:
        shutil.rmtree(rs_home, ignore_errors=True)
    return failed


TS_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}$")


LEDGER_CWD = Path("/tmp")
LEDGER_CWD_TOKEN = "<ledger-cwd>"


def normalize_cwd(obj):
    """把隔离 cwd 归一化成固定标记，golden 不随 mkdtemp 名字变化。"""
    if isinstance(obj, dict):
        return {k: normalize_cwd(v) for k, v in obj.items()}
    if isinstance(obj, list):
        return [normalize_cwd(v) for v in obj]
    if isinstance(obj, str):
        if obj == str(LEDGER_CWD) or obj == "/tmp":
            return LEDGER_CWD_TOKEN
        return obj.replace(str(LEDGER_CWD), LEDGER_CWD_TOKEN)
    return obj


def strip_ts(obj):
    if isinstance(obj, dict):
        return {k: ("<ts>" if k == "ts" else strip_ts(v)) for k, v in obj.items()}
    if isinstance(obj, str) and TS_RE.match(obj):
        return "<ts>"
    return obj


def read_json(p):
    try:
        return json.loads(p.read_text())
    except Exception:
        return None


def setup_ledger_fixture(home):
    out = home / ".freehand/sessions/s1/log/outputs"
    out.mkdir(parents=True)
    (out / "t1_c1.txt").write_text("$ git log\nline1\nERROR: boom\n", encoding="utf-8")
    (out / "t2_c1.txt").write_text("$ cat f\nhello\n", encoding="utf-8")
    (out / "t3_c1.txt").write_text("$ cargo test\nrunning 1 test\nFAILED test_x\n", encoding="utf-8")
    (out / "t4_c1.txt").write_text("$ cd /tmp && cat f && cargo test\nboom\n", encoding="utf-8")


def test_output_ledger():
    failed = 0
    rs_home = Path(tempfile.mkdtemp(prefix="fh-ledger-rs-"))
    # cwd 固定用隔离的空目录：`ap_sieve_id` 读 `<cwd>/.sieve/*.meta.json`，
    # 用共享 /tmp 会让结果取决于机器上有没有跑过 `ap sieve`（golden 会随机器漂）。
    global LEDGER_CWD
    LEDGER_CWD = Path(tempfile.mkdtemp(prefix="fh-ledger-cwd-"))
    try:
        setup_ledger_fixture(rs_home)
        events = [
            {"session": "s1", "cwd": str(LEDGER_CWD), "command": "git log", "exit_code": 1},
            {"session": "s1", "cwd": str(LEDGER_CWD), "command": "cat f", "exit_code": 0},
            {"session": "s1", "cwd": str(LEDGER_CWD), "command": "cargo test", "exit_code": 101},
            {"session": "s1", "cwd": str(LEDGER_CWD), "command": "cd /tmp && cat f && cargo test", "exit_code": 1},
            {"session": "s1", "cwd": str(LEDGER_CWD), "command": "export X=1 && git log", "exit_code": 0},
            {"session": "s1", "cwd": str(LEDGER_CWD), "command": "  ", "exit_code": 0},
            {"session": "s1", "cwd": str(LEDGER_CWD), "command": "git log", "exit_code": "0"},
            {"session": "s1", "cwd": str(LEDGER_CWD), "command": "make", "exit_code": "1"},
        ]
        for i, ev in enumerate(events):
            g = GOLDEN["ledger"][i]
            payload = json.dumps(ev)
            got = list(run([RUST, "fh", "hook", "output-ledger"], base_env(rs_home), stdin=payload))
            if got != g["result"]:
                failed += 1
                print(f"FAIL ledger run {ev}:\n  got ={got}\n  want={g['result']}")
            ledger = normalize_cwd(strip_ts(read_json(rs_home / ".freehand/state/ctx-route/output-ledger.json")))
            if ledger != normalize_cwd(g["ledger"]):
                failed += 1
                print(f"FAIL ledger file after {ev}:\n  got ={ledger}\n  want={g['ledger']}")
            state = normalize_cwd(strip_ts(read_json(rs_home / ".freehand/state/ctx-route/session-state.json")))
            if state != g["state"]:
                failed += 1
                print(f"FAIL state file after {ev}:\n  got ={state}\n  want={g['state']}")
            fp = rs_home / ".freehand/state/ctx-route/failures.jsonl"
            rows = [normalize_cwd(strip_ts(json.loads(l))) for l in fp.read_text().splitlines()] if fp.exists() else []
            if rows != normalize_cwd(g["failures"]):
                failed += 1
                print(f"FAIL failures after {ev}:\n  got ={rows}\n  want={g['failures']}")
        # 非法 stdin（非 JSON）：新版容错退出 0（golden 记录原版行为）
        g = GOLDEN["ledger"][-1]
        got = list(run([RUST, "fh", "hook", "output-ledger"], base_env(rs_home), stdin="not-json"))
        if got[0] != 0 or got != g["result"]:
            failed += 1
            print(f"FAIL ledger stdin not-json:\n  got ={got}\n  want={g['result']}")
        # 合并入口 hook post-bash：一次 stdin 读取，台账生效（lang 已移除，不再写语言状态）
        merge_home = Path(tempfile.mkdtemp(prefix="fh-ledger-merge-"))
        try:
            setup_ledger_fixture(merge_home)
            ev = {"session": "s1", "cwd": "/tmp", "command": "cat f", "exit_code": 0}
            got = list(run([RUST, "fh", "hook", "post-bash"], base_env(merge_home), stdin=json.dumps(ev)))
            ledger = read_json(merge_home / ".freehand/state/ctx-route/output-ledger.json")
            if got[0] != 0 or not ledger or "exact:" not in json.dumps(ledger):
                failed += 1
                print(f"FAIL ledger post-bash merge: got={got} ledger={ledger}")
            if (merge_home / ".freehand/sessions/s1/.state/lang_drift.json").exists():
                failed += 1
                print("FAIL post-bash should not touch lang state")
        finally:
            shutil.rmtree(merge_home, ignore_errors=True)
    finally:
        shutil.rmtree(rs_home, ignore_errors=True)
    return failed


def test_help_contract():
    """帮助契约：子命令 -h/--help 返回 0，输出含用法与退出码说明。"""
    failed = 0
    home = Path(tempfile.mkdtemp(prefix="fh-help-"))
    try:
        env = base_env(home)
        cases = [
            ["--help"],
            ["shim", "find", "--help"],
            ["shim", "grep", "--help"],
            ["runtime", "--help"],
            ["lang", "--help"],
            ["fh", "--help"],
            ["fh", "hook", "pre-bash", "--help"],
            ["fh", "hook", "post-bash", "--help"],
            ["fh", "hook", "lang", "--help"],
            ["fh", "hook", "skill-autolink", "--help"],
            ["fh", "hook", "output-ledger", "--help"],
            ["fh", "hook", "ctx-route", "--help"],
            ["fh", "hook", "rtk-shell", "--help"],
            ["fh", "hook", "ctx-govern", "--help"],
            ["fh", "govern", "--help"],
            ["fh", "skills", "link", "--help"],
            ["fh", "skills", "--help"],
            ["fh", "ctx", "--help"],
        ]
        for sub in ("summary", "compact", "cycle", "digest", "verify"):
            cases.append(["fh", "govern", sub, "--help"])
        for argv in cases:
            rc, out, err = run([RUST, *argv], env)
            if rc != 0 or ("退出码" not in out and "exit" not in out.lower()):
                failed += 1
                print(f"FAIL help {argv}: rc={rc} out={out[:120]!r} err={err[:120]!r}")
    finally:
        shutil.rmtree(home, ignore_errors=True)
    return failed


def main():
    failed = 0
    for name, fn in (
        ("lang", test_lang),
        ("link-agent-skills", test_link_skills),
        ("skill-autolink", test_skill_autolink),
        ("output-ledger", test_output_ledger),
        ("combined", test_combined_entries),
        ("help-contract", test_help_contract),
    ):
        f = fn()
        print(f"{name}: {'OK' if f == 0 else f'FAILED ({f})'}")
        failed += f
    print(f"total failed={failed}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
