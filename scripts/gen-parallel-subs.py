#!/usr/bin/env python3
"""从 freehand-parallel/patch.py 的精确锚点生成 Rust 常量（hook-parallel-patch/src/subs.rs）。

用法: gen-parallel-subs.py [--src PATH] [--out PATH] [-h]
"""
import argparse
import ast
from pathlib import Path

ENV = {"MARK": "# [local-parallel-patch-v2]", "OLD_MARK": "# [local-parallel-patch]"}


def eval_node(n):
    if isinstance(n, ast.Constant):
        return n.value
    if isinstance(n, ast.Name):
        return ENV[n.id]
    if isinstance(n, ast.BinOp) and isinstance(n.op, ast.Add):
        return eval_node(n.left) + eval_node(n.right)
    if isinstance(n, ast.Tuple):
        return tuple(eval_node(e) for e in n.elts)
    if isinstance(n, ast.List):
        return [eval_node(e) for e in n.elts]
    raise ValueError(ast.dump(n))


def rust_str(s):
    out = []
    for ch in s:
        if ch == "\\":
            out.append("\\\\")
        elif ch == '"':
            out.append('\\"')
        elif ch == "\n":
            out.append("\\n")
        elif ch == "\r":
            out.append("\\r")
        elif ch == "\t":
            out.append("\\t")
        else:
            out.append(ch)
    return '"' + "".join(out) + '"'


def collect_subs(tree, func_name):
    """按函数内 Assign 的原始顺序返回 [(old,new)]（含 else 分支的 session 版本）。"""
    result = []
    for node in ast.walk(tree):
        if isinstance(node, ast.FunctionDef) and node.name == func_name:
            for stmt in ast.walk(node):
                if isinstance(stmt, ast.Assign) and any(
                    isinstance(t, ast.Name) and t.id == "subs" for t in stmt.targets
                ):
                    if isinstance(stmt.value, ast.List) and stmt.value.elts:
                        result.append([tuple(eval_node(e)) for e in stmt.value.elts])
    return result


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--src", default=str(Path.home() / ".agents/scripts/freehand-parallel/patch.py"))
    ap.add_argument("--out", default=str(Path(__file__).resolve().parent.parent / "crates/hook-parallel-patch/src/subs.rs"))
    args = ap.parse_args()
    tree = ast.parse(Path(args.src).read_text())
    apply_subs = collect_subs(tree, "apply_patch")
    agent_subs = max(apply_subs, key=len)
    session_subs = min(apply_subs, key=len)
    v1_subs = collect_subs(tree, "upgrade_v1_to_v2")
    v1_agent = v1_subs[0] if v1_subs else []
    lines = [
        "//! 由 ~/.agents/scripts/freehand-parallel/patch.py 的精确锚点自动生成的补丁常量。",
        "//! 不要手改：锚点必须与目标源码逐字一致（scripts/gen-parallel-subs.py 生成）。",
        "",
        'pub const MARK: &str = "# [local-parallel-patch-v2]";',
        'pub const OLD_MARK: &str = "# [local-parallel-patch]";',
        "pub const PATCH_MARKERS: &[&str] = &[",
        '    "_procs: set[subprocess.Popen]",',
        '    "_bash_lock = threading.Lock()",',
        '    "ThreadPoolExecutor",',
        '    "parallel_bash_calls",',
        '    "def _exec_tool(",',
        '    "self._procs.add(p)",',
        '    "self._procs.discard(p)",',
        '    "# [local-parallel-patch-v2]",',
        "];",
        'pub const SESSION_MARKERS: &[&str] = &["parallel_bash_calls"];',
        "",
    ]
    for name, subs in (("AGENT_SUBS", agent_subs), ("SESSION_SUBS", session_subs), ("V1_AGENT_SUBS", v1_agent)):
        lines.append(f"pub const {name}: &[(&str, &str)] = &[")
        for old, new in subs:
            lines.append(f"    ({rust_str(old)}, {rust_str(new)}),")
        lines.append("];")
        lines.append("")
    Path(args.out).write_text("\n".join(lines))
    print(f"wrote {args.out}: agent={len(agent_subs)} session={len(session_subs)} v1={len(v1_agent)}")


if __name__ == "__main__":
    main()
