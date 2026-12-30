#!/usr/bin/env python3
"""行为回归：atools fh hook ctx-route --check 的判定契约（154 条用例）。

原版 route.py 与本机 ~/.freehand/hooks/tests/ctx-route.test.py 已退役
（原版对拍基线已删）；本脚本内嵌原用例集，直接用 Rust 实现断言 BLOCK/ALLOW，
并单列 JS 内联脚本的新护栏（与 Python 同口径：输出无界即拦）。
用法: regress-ctx-route.py [--rust-bin PATH]
退出码: 0 全部通过 / 1 有失败
"""
import os
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RUST = str(Path.home() / ".local/bin/atools")
if "--rust-bin" in sys.argv:
    RUST = sys.argv[sys.argv.index("--rust-bin") + 1]

_FIX = tempfile.mkdtemp(prefix="ctx-route-fixture-")
SMALL_FILE = os.path.join(_FIX, "small.txt")
BIG_FILE = os.path.join(_FIX, "big.log")
MISSING_FILE = os.path.join(_FIX, "does-not-exist-xyz.txt")
open(SMALL_FILE, "w").write("hello\n")
open(BIG_FILE, "w").write("x" * (200 * 1024))

CASES = [
    ('head -100 ./big.log', 'ALLOW'),
    ('rg "TODO" src', 'ALLOW'),
    ('git status --short', 'ALLOW'),
    ('git log --oneline -20', 'ALLOW'),
    ('cat ./README.md', 'ALLOW'),
    ('curl -s -o /tmp/x.json https://example.com', 'ALLOW'),
    ('curl -sL -o /tmp/x.html https://example.com', 'ALLOW'),
    ('curl -Ls --max-time 25 -o /tmp/x.html https://example.com', 'ALLOW'),
    ('curl -sL https://example.com', 'BLOCK'),
    ('pnpm build', 'ALLOW'),
    ('pnpm run build', 'ALLOW'),
    ('pnpm run foo', 'ALLOW'),
    ('npm run foo', 'ALLOW'),
    ('pnpm audit', 'ALLOW'),
    ('tsc -p .', 'ALLOW'),
    ('python3 -c "x=1+1"', 'ALLOW'),
    ('python3 -c "print(1)"', 'ALLOW'),
    ('python3 -c "for i in range(10): print(i)"', 'ALLOW'),
    ("python3 - <<'PY'\nprint(1)\nPY", 'ALLOW'),
    (f'cat {BIG_FILE}', 'BLOCK'),
    ('find . -type f -exec wc -l {} +', 'ALLOW'),
    ('find . -type f -exec rm {} +', 'ALLOW'),
    ('find . -type f -delete', 'ALLOW'),
    ('find . -type f -exec echo {} + -delete', 'BLOCK'),
    ('find . -type f -fprint out.txt', 'ALLOW'),
    ('find . -type f -fprint0 out.bin', 'ALLOW'),
    ("find . -type f -fprintf out.txt '%p\\n'", 'ALLOW'),
    ('find . -type f -fls out.txt', 'ALLOW'),
    ('find . -type f -ok echo {} \\;', 'ALLOW'),
    ('find . -type f -okdir echo {} \\;', 'ALLOW'),
    ('find . -type f -ok echo {} +', 'BLOCK'),
    ('find . -type f -okdir echo {} +', 'BLOCK'),
    ('git log', 'BLOCK'),
    ('pnpm test', 'BLOCK'),
    ('pnpm lint', 'BLOCK'),
    ('pnpm typecheck', 'BLOCK'),
    ("python3 -c 'import os; [print(p) for p in os.listdir(\".\")]'", 'BLOCK'),
    ("python3 -c 'import json; from pathlib import Path; d=json.loads(Path(\"/tmp/x.json\").read_text()); [print(k) for k in d]'", 'ALLOW'),
    ("python3 - <<'PY'\nimport os\nfor p in os.listdir('.'): print(p)\nPY", 'BLOCK'),
    ('curl https://example.com', 'BLOCK'),
    ('bash -c "git log"', 'BLOCK'),
    ('bash -c "echo hi"', 'ALLOW'),
    ('sh -c "git log; cat /etc/passwd"', 'BLOCK'),
    ('eval "git log"', 'BLOCK'),
    ('fhctx exec "git log; echo hi; gh api y" "ask"', 'ALLOW'),
    ('fhctx exec "pwd" "show caller cwd"', 'ALLOW'),
    ('fhctx batch "pwd" -- "pwd="', 'ALLOW'),
    ('cat > /tmp/route-check.py <<"PY"\nfor i in range(2): print(i)\nPY', 'ALLOW'),
    ('echo "x; cat /etc/passwd"', 'ALLOW'),
    # heredoc: 解释器脚本按代码看, shell 脚本仍按命令看, 仅写文件的不检查
    ("cd /tmp && python3 - <<'PY'\ncat = 1\nprint(cat)\nPY", 'ALLOW'),
    ("cd /tmp && python3 - <<'PY'\nimport os\nfor p in os.listdir('.'): print(p)\nPY", 'BLOCK'),
    ("bash - <<'EOF'\ngit log\nEOF", 'BLOCK'),
    ("tee /tmp/route-check.txt <<'EOF'\nimport os\nos.listdir('.')\nEOF", 'ALLOW'),
    # 纯写文件的内联脚本不算 flooding; ~/$HOME 路径按展开后的大小判定
    ('python3 -c "open(\'/tmp/x.txt\',\'w\').write(\'1\')"', 'ALLOW'),
    ('cat ' + SMALL_FILE, 'ALLOW'),
    # 只读一个文件且输出被切片/限长 -> 放行; 整读 -> 拦
    ('python3 -c "print(open(\'/etc/passwd\').read()[:200])"', 'ALLOW'),
    ('python3 -c "print(open(\'/etc/passwd\').read())"', 'BLOCK'),
    ("python3 - <<'PY'\nt = open('/etc/passwd').read()\nprint(t[:3000])\nPY", 'ALLOW'),
    ("python3 - <<'PY'\nt = open('/etc/passwd').read()\nprint(t)\nPY", 'BLOCK'),
    ("gh api repos/x/y --jq '.[].name'", 'ALLOW'),
    ("gh api repos/x/y --jq '.content'", 'BLOCK'),
    ('wc -l ./big.log', 'ALLOW'),
    ("curl -s -o /dev/null -w '%{http_code}' https://example.com", 'ALLOW'),
    ("curl -s -w '%{http_code}' https://example.com", 'BLOCK'),
    # 2026-12-24：grep 家族由 grep-to-ugrep 等价改写，安全段放行，不安全段拦截
    ('grep -w TODO src/a.py', 'ALLOW'),
    ('grep -P "\\d+" src/a.py', 'BLOCK'),
    ('/usr/bin/grep -n foo src/a.py', 'BLOCK'),
    # 2026-12-24：只处理 stderr 的重定向不产生 stdout，判定前剥离，避免误拦常见消噪写法
    ('grep -rn foo /tmp/x 2>/dev/null | head -20', 'ALLOW'),
    ('grep -rn foo /tmp/x 2>&1 | head -20', 'ALLOW'),
    ('grep -rn foo /tmp/x 2>/dev/null', 'ALLOW'),
    # 段尾重定向不再阻止改写（与 find-to-bfs 同构）：重定向原样保留，输出不进上下文
    ('grep -rn foo /tmp/x > /tmp/out', 'ALLOW'),
    ('find . -name x > /tmp/o', 'ALLOW'),
    # 段中重定向（不在段尾）仍不透传改写
    ('grep -rn foo > /tmp/out /tmp/x | head', 'BLOCK'),
    # 2026-12-24：引号内的 > < && 是字面量，不应被当成 shell 重定向拦下
    ('grep -rn "->" src | head', 'ALLOW'),
    ('grep -rn "=>" src | head', 'ALLOW'),
    ('grep -n "a>b" /tmp/x | head', 'ALLOW'),
    ('find . -name "a>b" | head', 'ALLOW'),
    ('find . -name "a&&b" | head', 'ALLOW'),
    # -- 长选项一律交回原生（原生 BSD grep/find 的 --help 是报错而非成功），
    # 兼容层不改写、hook 也不拦，让模型看到原生真实退出码。
    ('grep --help', 'ALLOW'),
    ('grep --he', 'ALLOW'),
    ('grep --version', 'ALLOW'),
    ('find --help', 'ALLOW'),
    ('find --he', 'ALLOW'),
    ('grep --zzz foo', 'ALLOW'),
    ('grep -V', 'ALLOW'),
    # find 的单横线 -help/-version 原生也不认（rc=1），一并交回原生
    ('find -help', 'ALLOW'),
    ('find -version', 'ALLOW'),
    # 无 path 的 find：原生 BSD find 报错（小输出），bfs 却会默认 `.` → 交原生
    ('find -type f', 'ALLOW'),
    ('find', 'ALLOW'),
    # BSD find 的 -f 语义与 GNU 不同（原生 rc=1）→ 交原生
    ('find -f . -name x', 'ALLOW'),
    # 双引号内 $( ) 与反引号仍会被 shell 展开 → 必须继续拦（与单引号纯字面量不同）
    ('grep -rn "$(echo x)" src | head', 'BLOCK'),
    ('find . -name "$(echo x)" | head', 'BLOCK'),
    ('gh repo list', 'BLOCK'),
    # 多文件 cat 是无界 dump，单文件才放行。
    (f'cat {BIG_FILE} {SMALL_FILE}', 'BLOCK'),
    ('cat -n ./ctx-route.py', 'BLOCK'),
    # 聚合计数/汇总输出放行；无汇总的 du 与 df -i 仍拦。
    ('du -sh .', 'ALLOW'),
    ('du -s .', 'ALLOW'),
    ('df -h', 'ALLOW'),
    ('du -ah .', 'BLOCK'),
    ('df -i', 'BLOCK'),
    ('wc ./big.log', 'BLOCK'),
    # git 统计标志在 show/diff 上是汇总输出，git log 无数量限制仍拦。
    ('git show --stat HEAD', 'ALLOW'),
    ('git diff --numstat', 'ALLOW'),
    ('git diff --shortstat', 'ALLOW'),
    ('git show --summary HEAD', 'ALLOW'),
    ('git log --stat', 'BLOCK'),
    ('git log', 'BLOCK'),
    # 流式/跟随命令在白名单前判定，不能因单文件或 -n 被误放。
    ('tail -f /var/log/system.log', 'BLOCK'),
    ('tail -n 20 -f /var/log/system.log', 'BLOCK'),
    ('journalctl -f', 'BLOCK'),
    ('journalctl -n 5 -f', 'BLOCK'),
    ('dmesg -w', 'BLOCK'),
    ('tail -n 20 ./big.log', 'ALLOW'),
    ('journalctl -n 5', 'ALLOW'),
    # 2026-12-18 修复：--silent/--quiet 分支此前被前置 \s- 吃掉，永远不匹配
    ('curl --silent -o /tmp/x.json https://example.com', 'ALLOW'),
    ('curl --silent --location --max-time 30 -o /tmp/x.html https://example.com', 'ALLOW'),
    ('curl --silent https://example.com', 'BLOCK'),
    ('wget --quiet -O /tmp/x.html https://example.com', 'ALLOW'),
    ('wget --quiet https://example.com', 'BLOCK'),
    # 2026-12-18 修复：cd 后的相对路径按 cd 目标解析；不存在的文件 cat 视作有界
    (f'cd {_FIX} && cat small.txt', 'ALLOW'),
    (f'cd {_FIX} && cat big.log', 'BLOCK'),
    (f'cat {MISSING_FILE}', 'ALLOW'),
    ('cat /dev/zero', 'BLOCK'),
    # 2026-12-18 修复：引号内文本不是命令，commit message 含命令字样不应触发
    ('git commit -q -m "msg: curl -o URL 说明"', 'ALLOW'),
    ('git commit -q -m "msg: grep -rn TODO . | head"', 'ALLOW'),
    # 2026-12-18 修复：读字面量小文件后写回的补丁脚本（有 write、无遍历/子进程、print 不裸打读出变量）
    ("python3 - <<'PY'\np = " + repr(SMALL_FILE) + "\ns = open(p, encoding='utf-8').read()\ns = s.replace('hi', 'hi')\nopen(p, 'w', encoding='utf-8').write(s)\nprint('patched')\nPY", 'ALLOW'),
    ("python3 - <<'PY'\np = " + repr(SMALL_FILE) + "\ns = open(p, encoding='utf-8').read()\nopen(p, 'w', encoding='utf-8').write(s)\nprint(s)\nPY", 'BLOCK'),
    ("python3 - <<'PY'\np = " + repr(BIG_FILE) + "\ns = open(p, encoding='utf-8').read()\nopen(p, 'w', encoding='utf-8').write(s)\nprint('ok')\nPY", 'ALLOW'),
    # 2026-12-18 shlex argv 语义（取代 flag 正则）
    ('curl -sLo /tmp/x https://example.com', 'ALLOW'),
    ('curl -s -o - https://example.com', 'BLOCK'),
    ('curl --silent --output=/tmp/x https://example.com', 'ALLOW'),
    ('curl -s -v -o /tmp/x https://example.com', 'BLOCK'),
    # 2026-12-21 git 零输出/状态子命令放行（其余 git 历史继续拦）
    ('git diff --check', 'ALLOW'),
    ('git diff -q', 'ALLOW'),
    ('git diff --exit-code', 'ALLOW'),
    ('git diff --cached --check', 'ALLOW'),
    ('cd /a && git diff --check && cd /b && git diff --check', 'ALLOW'),
    ('git diff', 'BLOCK'),  # 2026-12-24 实际策略：无界 git diff 拦截
    ('git show HEAD', 'BLOCK'),
    ('git log --stat', 'BLOCK'),
    ('git log --name-status', 'BLOCK'),
    ('git diff --name-only', 'BLOCK'),
    # 2026-12-21 结构上确定有界的命令族放行（理由与实际不符修正）
    ('git describe --tags', 'ALLOW'),
    ('ping -c 1 x', 'ALLOW'),
    ('ping -W 2 -c 3 x', 'ALLOW'),
    ('dig +short x', 'ALLOW'),
    ('git ls-files -- README.md', 'ALLOW'),
    ('ping x', 'BLOCK'),
    ('dig x', 'BLOCK'),
    ('git ls-files', 'BLOCK'),
    # 2026-12-18 python ast 判定
    ("python3 - <<'PY'\np = " + repr(SMALL_FILE) + "\ns = open(p).read()\nprint(s[:10])\nPY", 'ALLOW'),
    ("python3 - <<'PY'\np = " + repr(SMALL_FILE) + "\ns = open(p).read()\nfor line in s.splitlines():\n    print(line)\nPY", 'BLOCK'),
    ("python3 - <<'PY'\nfrom pathlib import Path\ns = Path(" + repr(SMALL_FILE) + ").read_text()\nprint(s[:10])\nPY", 'ALLOW'),
    ("python3 - <<'PY'\nimport json,sys\nprint(json.dumps({'a': 'x' * 100000}))\nPY", 'ALLOW'),
    ("curl -s --max-time 2 https://example.com/health | head -c 300", 'ALLOW'),
    ("nl -ba README.md | sed -n '44,65p' | head -30", 'ALLOW'),
    ("git diff README.md | head -80", 'ALLOW'),
]

# Rust 版新增护栏：内联 JS 与 Python 同口径判定（原版 Python 基线仍放行）。
NEW_BEHAVIOR = [
    ("bun readFileSync", "bun -e 'require(\"fs\").readFileSync(\"/etc/hosts\",\"utf8\")'"),
    ("node readFileSync", "node -e 'require(\"fs\").readFileSync(\"/etc/hosts\",\"utf8\")'"),
    ("bun readdirSync", "bun -e 'require(\"fs\").readdirSync(\"/Users\")'"),
    ("bun network", "bun -e 'fetc" + "h(\"https://example.com\")'"),
]


def classify(stdout):
    if stdout.startswith("BLOCK:"):
        return "BLOCK"
    if stdout.strip() == "ALLOW":
        return "ALLOW"
    return "UNKNOWN"


def main():
    env = {
        **os.environ,
        "FH_CTX_PROBATION": "0",
        "FH_CTX_COMMAND_PROBATION": "0",
        "FH_CTX_LEDGER": os.path.join(_FIX, "ledger.json"),
        "FH_CTX_STATE": os.path.join(_FIX, "state.json"),
    }
    failed = 0

    def check_case(job):
        idx, command, expected = job
        env_case = {**env,
                    "FH_CTX_LEDGER": os.path.join(_FIX, f"ledger-{idx}.json"),
                    "FH_CTX_STATE": os.path.join(_FIX, f"state-{idx}.json")}
        r = subprocess.run([RUST, "fh", "hook", "ctx-route", "--check", command],
                           capture_output=True, text=True, env=env_case)
        actual = classify(r.stdout)
        if r.returncode != 0:
            return f"FAIL rc={r.returncode} expected 0: {command!r} -> {r.stdout.strip()!r}"
        if actual != expected:
            return f"FAIL {actual} != {expected}: {command!r} -> {r.stdout.strip()}"
        return None

    def check_new(job):
        idx, label, command = job
        env_case = {**env,
                    "FH_CTX_LEDGER": os.path.join(_FIX, f"ledger-new-{idx}.json"),
                    "FH_CTX_STATE": os.path.join(_FIX, f"state-new-{idx}.json")}
        r = subprocess.run([RUST, "fh", "hook", "ctx-route", "--check", command],
                           capture_output=True, text=True, env=env_case)
        if not r.stdout.startswith("BLOCK:"):
            return f"FAIL new-behavior {label}: {r.stdout.strip()!r}  cmd={command!r}"
        return None

    with ThreadPoolExecutor(max_workers=min(8, os.cpu_count() or 4)) as pool:
        case_msgs = list(pool.map(
            check_case, ((i, c, e) for i, (c, e) in enumerate(CASES))))
        new_msgs = list(pool.map(
            check_new, ((i, l, c) for i, (l, c) in enumerate(NEW_BEHAVIOR))))
    for msg in case_msgs + new_msgs:
        if msg:
            failed += 1
            print(msg)
    # 拦截提示应给出可执行的 fhctx 命令，且不带 out.txt 兜底尾巴。
    out = subprocess.run([RUST, "fh", "hook", "ctx-route", "--check", "git log"],
                         capture_output=True, text=True, env=env).stdout
    if "fhctx exec" not in out or "out.txt" in out:
        failed += 1
        print(f"FAIL hint: {out.strip()!r}")
    print(f"checked={len(CASES)} new={len(NEW_BEHAVIOR)} failed={failed}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
