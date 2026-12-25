#!/usr/bin/env python3
"""Freehand post_turn hook：按缓存友好门槛自动执行统一上下文治理。

输入：post_turn JSON（含 session/cwd/status/elapsed_s，可选 token 字段；缺 token 时回读会话 journal 的 input_tokens）。
行为：仅处理 replied/done；用 session id 锁定 transcript；达到门槛时先裁剪旧工具输出并保留最近工具对，再追加轻量检查点；低占用不改写以保留 prompt cache。
"""
import argparse
import json
import os
import subprocess
import sys
import urllib.error
import urllib.request
from pathlib import Path

import govern as _gov

GOVERN = Path(__file__).with_name('govern.py')
DEFAULT_SESSIONS = Path.home() / '.freehand' / 'sessions'
DEFAULT_TIMEOUT_S = 15.0
MAX_TIMEOUT_S = 120.0
CHECKPOINT_TITLE = '自动检查点'


def parse_args():
    p = argparse.ArgumentParser(description='Freehand post_turn 上下文治理 hook')
    p.add_argument('--apply', action='store_true', help='允许治理脚本写回；默认只做 dry-run')
    p.add_argument('--context-tokens', type=int, default=None, help='覆盖 context token 数；不读 harness meter 时使用')
    p.add_argument('--min-context-tokens', type=int, default=None, help='token 触发门槛；默认按 min(真实窗口, reference-window) 的 15%% 动态计算')
    p.add_argument('--min-context-ratio', type=float, default=0.15, help='token 触发比例（默认 0.15）')
    p.add_argument('--max-tool-outputs', type=int, default=None, help='工具输出条数门槛；默认 max(20, min(窗口, reference-window)÷25000)（≥200K 窗口即 20）')
    p.add_argument('--min-tool-output-tokens', type=int, default=None, help='工具输出体量门槛（token）；默认 max(9362, min(窗口, reference-window)×0.10)（≥200K 窗口即 20000 tokens）')
    p.add_argument('--keep-recent-tool-pairs', type=int, default=5, help='保留最近几对工具调用/输出（默认 5）')
    p.add_argument('--growth-tokens', type=int, default=None, help='增长触发体量（token）；默认 max(71428, min(窗口, reference-window)×0.5)（≥200K 窗口即 100000 tokens）')
    p.add_argument('--sidecar-min-tokens', type=int, default=None, help='旧工具输出超过此体量才留摘录（token）；默认 max(571, min(窗口, reference-window)×0.002/3.5 取整)（≥200K 窗口即 571）')
    p.add_argument('--keep-small-tokens', type=int, default=None, help='旧工具输出不超过此体量时原样保留（token）；默认 max(228, min(窗口, reference-window)×0.0008/3.5 取整)（≥200K 窗口即 228）')
    p.add_argument('--keep-min-tokens', type=int, default=114, help='摘录保留量的 token 下限（默认 114 tokens ≈ 400 chars）')
    p.add_argument('--keep-ratio-of-threshold', type=float, default=0.075, help='摘录保留量占触发阈值的比例（默认 0.075=7.5%%）')
    p.add_argument('--doc-exempt-max-tokens', type=int, default=6857, help='文档类工具输出不超过该 token 数时不折叠（保留原文；默认 6857 tokens≈24000 chars，对齐 dsh ccrDocKeepTokens；0 关闭）')
    p.add_argument('--protected-tools', default='todo_write', help='受保护工具名，逗号分隔（默认 todo_write）')
    p.add_argument('--min-reduction-ratio', type=float, default=0.05, help='最小内容收益比例；低于此值不写回（默认 0.05）')
    p.add_argument('--emergency-ratio', type=float, default=0.90, help='紧急兜底比例：token 达窗口该比例时强制压缩（默认 0.90）')
    p.add_argument('--timeout-s', type=float, default=DEFAULT_TIMEOUT_S, help='治理脚本超时秒数（默认 15）')
    p.add_argument('--reference-window', type=int, default=200000, help='边缘门槛比例换算的窗口上限；实际窗口超过它时按它算（默认 200000）')
    p.add_argument('--min-context-share', type=float, default=0.05, help='低档最小收益占上下文体量的比例（默认 0.05）；透传给 govern compact')
    p.add_argument('--ccr-mid-ratio', type=float, default=0.7, help='无损前移档系数（默认 0.7，2026-12-17 由 0.5 调高）；达全量门槛该比例才触发；透传给 govern compact')
    p.add_argument('--ccr-window-share', type=float, default=0.08, help='token 压力档的真实窗口占比下限（默认 0.08）；低于该占比时仅靠 token 压力不触发 ccr/discard')
    p.add_argument('--semantic-checkpoint', dest='semantic_checkpoint', action='store_true', default=True,
                   help='全量档触发时用会话模型写语义检查点（默认开）')
    p.add_argument('--no-semantic-checkpoint', dest='semantic_checkpoint', action='store_false', help='关闭语义检查点，只用确定性摘录')
    p.add_argument('--semantic-timeout', type=float, default=20.0, help='语义检查点模型调用超时秒数（默认 20）')
    p.add_argument('--digest', dest='digest', action='store_true', default=True, help='上下文达高水位且确定性压无可压时做一次全量摘要（默认开）')
    p.add_argument('--no-digest', dest='digest', action='store_false', help='关闭 digest 全量摘要')
    p.add_argument('--digest-tokens', type=int, default=384000, help='digest 触发的 token 高水位（默认 384000）')
    p.add_argument('--digest-min-share', type=float, default=0.6, help='确定性可压量占上下文低于此比例才 digest（默认 0.6）')
    p.add_argument('--digest-keep-pairs', type=int, default=6, help='digest 保留最近几轮（默认 6）')
    p.add_argument('--debug-log', help='追加调试日志到指定路径')
    args = p.parse_args()
    if not 0 < args.emergency_ratio <= 1:
        p.error('--emergency-ratio 必须在 (0, 1] 内')
    return args


def log_debug(path, message):
    if not path:
        return
    try:
        with open(path, 'a', encoding='utf-8') as handle:
            handle.write(message.rstrip() + '\n')
    except OSError:
        pass


def read_event():
    try:
        event = json.loads(sys.stdin.read() or '{}')
    except (OSError, ValueError):
        event = {}
    return event if isinstance(event, dict) else {}


def extract_context_tokens(event):
    values = []
    for key in ('context_tokens', 'contextTokens'):
        value = event.get(key)
        if isinstance(value, (int, float)):
            values.append(int(value))
    for parent_key in ('meter', 'context', 'usage', 'token_usage'):
        parent = event.get(parent_key)
        if not isinstance(parent, dict):
            continue
        for key in ('context_tokens', 'contextTokens', 'tokens', 'input', 'current', 'used'):
            value = parent.get(key)
            if isinstance(value, (int, float)):
                values.append(int(value))
    return max(values) if values else None


def _journal_tokens(lines):
    """从 journal 行里取最近一次模型请求的输入规模（含该次输出，近似下一轮输入）。"""
    tokens = None
    for line in lines:
        try:
            row = json.loads(line)
        except ValueError:
            continue
        if not isinstance(row, dict) or row.get('kind') != 'model_call':
            continue
        value = row.get('input_tokens')
        if isinstance(value, int) and value > 0:
            output = row.get('output_tokens')
            tokens = value + (output if isinstance(output, int) and output > 0 else 0)
    return tokens


def extract_journal_tokens(session_dir, tail_bytes=262144):
    """post_turn 事件不带 token 计量时，回读会话 journal 最近一次模型请求的规模。"""
    journal = Path(session_dir) / 'log' / 'journal.jsonl'
    try:
        with journal.open('rb') as handle:
            handle.seek(0, os.SEEK_END)
            size = handle.tell()
            start = max(0, size - tail_bytes)
            handle.seek(start)
            chunk = handle.read().decode('utf-8', errors='replace')
    except OSError:
        return None
    tokens = _journal_tokens(chunk.splitlines())
    if tokens is None and start > 0:
        try:
            chunk = journal.read_text(encoding='utf-8', errors='replace')
        except OSError:
            return None
        tokens = _journal_tokens(chunk.splitlines())
    return tokens


CONFIG_PATH = Path.home() / '.freehand' / 'config.json'


def extract_context_window(event, session_dir=None):
    if session_dir is not None:
        try:
            value = json.loads((Path(session_dir) / 'config.json').read_text(encoding='utf-8')).get('context_window')
        except (OSError, ValueError):
            value = None
        if isinstance(value, (int, float)) and value > 0:
            return int(value)
    values = []
    for key in ('context_window', 'context_window_tokens', 'window', 'limit', 'max', 'total'):
        value = event.get(key)
        if isinstance(value, (int, float)):
            values.append(int(value))
    for parent_key in ('meter', 'context', 'usage', 'token_usage'):
        parent = event.get(parent_key)
        if not isinstance(parent, dict):
            continue
        for key in ('context_window', 'context_window_tokens', 'window', 'limit', 'max', 'total'):
            value = parent.get(key)
            if isinstance(value, (int, float)):
                values.append(int(value))
    if values:
        return max(values)
    try:
        config = json.loads(CONFIG_PATH.read_text())
    except (OSError, ValueError):
        return None
    candidates = [config.get('context_window')]
    connections = config.get('connections')
    active = config.get('active_connection')
    if isinstance(connections, dict) and isinstance(active, str):
        connection = connections.get(active)
        if isinstance(connection, dict) and isinstance(connection.get('config'), dict):
            candidates.append(connection['config'].get('context_window'))
    for value in candidates:
        if isinstance(value, (int, float)) and value > 0:
            return int(value)
    return None


def resolve_scaled_thresholds(args, event, session_dir=None):
    """工具输出类阈值按真实窗口推导；显式传参仍可覆盖。

    窗口封顶到 reference_window：大窗口（如 1M）下按比例线性放大输出门槛，
    会涨到会话里永远够不到的量级，门槛实际失效；封顶后跨窗口保持可触发。
    """
    window = extract_context_window(event, session_dir) or 0
    base = window if window > 0 else 200000
    ref = args.reference_window if isinstance(args.reference_window, int) and args.reference_window > 0 else 200000
    base = min(base, ref)
    if args.max_tool_outputs is None:
        args.max_tool_outputs = max(20, base // 25000)
    if args.min_tool_output_tokens is None:
        args.min_tool_output_tokens = max(_gov.chars_to_tokens(32768), int(base * 0.10))
    if args.growth_tokens is None:
        args.growth_tokens = max(_gov.chars_to_tokens(250000), int(base * 0.5))
    if args.sidecar_min_tokens is None:
        args.sidecar_min_tokens = _gov.chars_to_tokens(max(2000, int(base * 0.002)))
    if args.keep_small_tokens is None:
        args.keep_small_tokens = _gov.chars_to_tokens(max(800, int(base * 0.0008)))
    return args


def resolve_min_tokens(args, event, session_dir=None):
    """token 触发门槛；与输出类门槛同口径封顶到 reference_window。

    1M 窗口下 window×0.15 = 150000 tokens，实际会话永远够不到，token 压力档
    （无损档的触发器）等于失效；封顶到 min(窗口, reference_window) 后回到
    30K，与条数/体量门槛同一量级，分档机制两条腿都能走。
    """
    if args.min_context_tokens is not None:
        return args.min_context_tokens
    window = extract_context_window(event, session_dir) or 0
    base = window if window > 0 else 200000
    ref = args.reference_window if isinstance(args.reference_window, int) and args.reference_window > 0 else 200000
    base = min(base, ref)
    return max(1, int(base * args.min_context_ratio))


def extract_compact_reason(stdout):
    if not stdout:
        return ''
    for line in stdout.splitlines():
        if line.startswith('compact: 原因: '):
            return line.split('compact: 原因: ', 1)[1].strip()
    return ''


def extract_compact_tier(stdout):
    if not stdout:
        return ''
    for line in stdout.splitlines():
        if line.startswith('compact: 档位: '):
            return line.split('compact: 档位: ', 1)[1].strip()
    return ''


def _plain_text(value):
    if isinstance(value, str):
        return value
    if isinstance(value, list):
        return ' '.join(_plain_text(v) for v in value)
    if isinstance(value, dict):
        return _plain_text(value.get('text', ''))
    return '' if value is None else str(value)


def _clip(text, limit=200):
    text = ' '.join(_plain_text(text).split())
    return text if len(text) <= limit else text[:limit] + '…'


def _clean_anchor_line(line):
    line = ' '.join(str(line or '').split())
    if not line:
        return ''
    if line.startswith(('```', '#', '{', '"', '[harness]', '<system-reminder>')):
        return ''
    if 'context_compaction_snapshot' in line or 'Use these facts as working memory' in line:
        return ''
    for prefix in ('- ', '* ', '> ', '1. ', '2. ', '3. '):
        if line.startswith(prefix):
            line = line[len(prefix):].strip()
    if not line or line.startswith(('当前目标：', '关键决策：', '下一步：')):
        return ''
    bare_labels = (
        '结论：', '结论:', '最终结论：', '最终结论:', '最终判断：', '最终判断:',
        '当前判断：', '当前判断:', '关键决策：', '关键决策:', '未解决错误：',
        '未解决错误:', '错误：', '错误:', '根因：', '根因:', '问题：', '问题:',
        '阻塞：', '阻塞:', '失败原因：', '失败原因:',
    )
    if line in bare_labels:
        return ''
    if any(line.startswith(label) and not line[len(label):].strip() for label in bare_labels):
        return ''
    if line.endswith(('：', ':')) and len(line) <= 80:
        return ''
    return line


def _latest_message_text(items, wanted_role):
    for item in reversed(items):
        if not isinstance(item, dict) or item.get('type') != 'message' or item.get('role') != wanted_role:
            continue
        text = _plain_text(item.get('content'))
        if any(marker in text for marker in ('<system-reminder>', '[harness]', 'context_compaction_snapshot')):
            continue
        return text
    return ''


def recent_assistant_text(items, count=4, max_chars=1600):
    """最近几条 assistant 消息的文本（新→旧），供摘要模型看到上下文走向。

    只用最后一条时常常抓到一句过程描述（如“我修正后重跑”），摘要会跑偏；
    给最近几条能显著提升 decision/next_step 的准确度。
    """
    chunks = []
    for item in reversed(items):
        if not isinstance(item, dict) or item.get('type') != 'message' or item.get('role') != 'assistant':
            continue
        text = _plain_text(item.get('content')).strip()
        if not text or any(m in text for m in ('<system-reminder>', '[harness]', 'context_compaction_snapshot')):
            continue
        chunks.append(text[:500])
        if len(chunks) >= count:
            break
    return '\n---\n'.join(chunks)[:max_chars]


def _pick_anchor_line(text, markers=(), fallback=False):
    lines = []
    for raw in (text or '').splitlines():
        line = _clean_anchor_line(raw)
        if line:
            lines.append(line)
    for line in lines:
        for marker in markers:
            if marker not in line:
                continue
            rest = line.split(marker, 1)[1].strip(' ：:，,。；;')
            if marker.endswith(('：', ':')) and len(rest) < 4:
                continue
            if not marker.endswith(('：', ':')) and len(line) <= len(marker) + 2:
                continue
            if line.endswith(('：', ':')):
                continue
            return line
    if fallback:
        for line in lines:
            if line.startswith(('我先', '我继续', '我核对', '刚才')):
                continue
            if len(line) <= 240:
                return line
        if lines:
            return lines[0]
    return ''


def extract_anchor(transcript):
    try:
        data = json.loads(transcript.read_text())
    except (OSError, ValueError):
        return {'user': '', 'assistant': '', 'error': ''}
    items = data.get('items', []) if isinstance(data, dict) else []
    user_text = _latest_message_text(items, 'user')
    assistant_text = _plain_text(_latest_message_text(items, 'assistant'))
    goal = _pick_anchor_line(user_text, fallback=True)
    decision = _pick_anchor_line(
        assistant_text,
        ('结论：', '结论:', '最终结论', '最终判断', '最终判断：', '已修复', '已完成', '已改为', '验证通过', '修复完成', '当前判断'),
        fallback=True,
    )
    error = _pick_anchor_line(
        assistant_text,
        ('未解决错误：', '错误：', '失败：', '阻塞：', '根因：', '问题：', '报错', '失败原因'),
        fallback=False,
    )
    return {'user': goal, 'assistant': decision, 'error': error}


def session_model(session_dir):
    """会话级模型（随模型切换自动更新）；读不到则用全局 active_connection 配置。"""
    try:
        model = json.loads((Path(session_dir) / 'config.json').read_text(encoding='utf-8')).get('model')
        if isinstance(model, str) and model.strip():
            return model.strip()
    except (OSError, ValueError):
        pass
    try:
        cfg = json.loads(CONFIG_PATH.read_text())
        conns = cfg.get('connections')
        active = cfg.get('active_connection')
        if isinstance(conns, dict) and isinstance(active, str):
            conn = conns.get(active)
            if isinstance(conn, dict):
                m = (conn.get('config') or {}).get('model')
                if isinstance(m, str) and m.strip():
                    return m.strip()
        if isinstance(cfg.get('model'), str) and cfg['model'].strip():
            return cfg['model'].strip()
    except (OSError, ValueError):
        pass
    return ''


def _recent_assistant_from_transcript(transcript, count=4, max_chars=1600):
    try:
        data = json.loads(Path(transcript).read_text())
    except (OSError, ValueError):
        return ''
    return recent_assistant_text(data.get('items', []), count, max_chars)


def summarize_checkpoint(anchor, model, transcript, timeout=20.0):
    """全量档触发时用会话模型写一段真正的『当前结论/下一步』。

    只在大压缩（有损、改写前缀）时调一次，不在每轮调，避免前缀漂移的账。
    任何失败（gateway 不通/超时/解析不了）都返回 None，调用方回退到确定性摘录。
    """
    if not model or not anchor:
        return None
    try:
        cfg = json.loads(CONFIG_PATH.read_text())
        base = ((cfg.get('gateway') or {}).get('api_base') or '').rstrip('/')
        if not base:
            conns = cfg.get('connections') or {}
            conn = conns.get(cfg.get('active_connection')) if isinstance(conns, dict) else None
            base = (((conn or {}).get('config') or {}).get('gateway') or {}).get('api_base', '').rstrip('/')
    except (OSError, ValueError):
        base = ''
    if not base:
        return None
    recent = anchor.get('recent') or anchor.get('assistant', '')
    prompt = (
        '你是上下文压缩检查点生成器。只根据给定的用户目标与助手最近输出，输出一个 JSON 对象，'
        '禁止任何解释、分析、前后缀或代码围栏。\n'
        '字段规则：\n'
        '- decision：本轮已确认的结论/改动（<=60字，写结论不写过程）；若助手输出只是过程描述，就据用户目标与已做改动写最小结论。\n'
        '- unresolved_error：未解决阻塞，没有就写空串 ""，不要写“无”。\n'
        '- next_step：下一步最该做的一件事（<=40字）。\n'
        '不要编造给定文本里没有的数字、文件名或结论。\n\n'
        f'用户目标: {anchor.get("user", "")[:400]}\n'
        f'助手最近输出（新→旧）: {recent[:1600]}'
    )
    body = {
        'model': model,
        'messages': [{'role': 'user', 'content': prompt}],
        'max_tokens': 800,
        'temperature': 0,
        'stream': False,
        # 摘要任务不需要思考：实测关闭思考后 reasoning_content 归零，耗时 2.5s→1.0s，
        # 且不再出现 reasoning 吃掉 max_tokens 导致 JSON 被截断、解析失败的问题。
        'thinking': {'type': 'disabled'},
    }
    try:
        text = ''
        for attempt in (0, 1):
            try:
                req = urllib.request.Request(
                    base + '/chat/completions',
                    data=json.dumps(body).encode('utf-8'),
                    headers={'Content-Type': 'application/json'},
                )
                with urllib.request.urlopen(req, timeout=timeout) as resp:
                    data = json.loads(resp.read())
                text = (((data.get('choices') or [{}])[0].get('message') or {}).get('content') or '').strip()
                break
            except urllib.error.HTTPError:
                if attempt == 0 and 'thinking' in body:
                    # 网关不认 thinking 字段：退回不带该字段的老调用方式
                    body = {k: v for k, v in body.items() if k != 'thinking'}
                    continue
                raise
        text = text.strip('`').strip()
        if text.startswith('```'):
            text = text.split('\n', 1)[1] if '\n' in text else text
            text = text.rsplit('```', 1)[0]
        obj = _parse_json_lenient(text)
        if not isinstance(obj, dict):
            return None
        out = {k: _clip(str(obj.get(k, '') or ''), 240) for k in ('decision', 'unresolved_error', 'next_step')}
        if not out.get('decision') and not out.get('next_step'):
            return None
        return out
    except Exception:
        return None


def _parse_json_lenient(text):
    """解析模型输出：容忍代码围栏、前后缀文字，以及被截断的 JSON（补齐引号/大括号）。"""
    if not text:
        return None
    start = text.find('{')
    if start < 0:
        return None
    body = text[start:]
    end = body.rfind('}')
    if end > 0:
        try:
            return json.loads(body[:end + 1])
        except ValueError:
            pass
    # 截断修复：逐个补上收尾，取第一个能解析的
    for suffix in ('"', '"}', '"}}', '}', '}}'):
        for tail in ('', ', "unresolved_error": "", "next_step": ""}', '}'):
            try:
                return json.loads(body.rstrip().rstrip(',') + suffix)
            except ValueError:
                continue
    return None


def build_checkpoint(transcript, event, context_tokens, compact_reason='', compact_stdout='', semantic=None):
    """输出模型友好的结构化检查点（JSON 对象）。"""
    anchor = extract_anchor(transcript)
    semantic = semantic if isinstance(semantic, dict) else {}
    stats = []
    for line in (compact_stdout or '').splitlines():
        if line.startswith(('compact: items:', 'compact: 移除:', 'compact: sidecar 摘录=')):
            stats.append(_clip(line, 180))
    payload = {
        "checkpoint": {
            "kind": "context_compaction_snapshot",
            "visibility": "model_only",
            "instruction": "Use these facts as working memory after compaction; do not repeat as user-facing text.",
            "goal": _clip(anchor['user'], 220) or "延续本轮任务；目标与约束以用户原话和 AGENTS.md 为准。",
            "decision": semantic.get('decision') or _clip(anchor['assistant'], 220),
            "unresolved_error": semantic.get('unresolved_error') or _clip(anchor['error'], 180) or "无未关闭阻塞。",
            "next_step": semantic.get('next_step') or "按用户最后一条有效指令继续。",
            "retrieval": "需要回读被压缩的历史时，先查本会话 digests/ 归档，再按 full output 或 tool_sidecars 指针回读；不要把完整日志重新带入上下文。",
        },
        "governance": {
            "reason": compact_reason or "threshold reached",
            "stats": stats,
            "context_tokens": context_tokens,
            "elapsed_s": int(event['elapsed_s']) if isinstance(event.get('elapsed_s'), (int, float)) else None,
        },
    }
    return json.dumps(payload, ensure_ascii=False, separators=(',', ':'))

def checkpoint_semantic_payload(text):
    """提取检查点中需要模型感知的核心字段；治理统计变化不算语义变化。"""
    try:
        obj = json.loads(str(text or '').strip())
    except (TypeError, ValueError):
        return {'raw': ' '.join(str(text or '').split())}
    cp = obj.get('checkpoint') if isinstance(obj, dict) else None
    if not isinstance(cp, dict):
        return {'raw': ' '.join(str(text or '').split())}
    keys = ('goal', 'decision', 'unresolved_error', 'next_step', 'retrieval')
    return {key: ' '.join(str(cp.get(key, '')).split()) for key in keys}


def latest_checkpoint_payload(transcript):
    try:
        data = json.loads(transcript.read_text())
    except (OSError, ValueError):
        return None
    items = data.get('items', []) if isinstance(data, dict) else []
    best = None
    for item in reversed(items):
        if not isinstance(item, dict) or item.get('role') != 'developer':
            continue
        raw = _plain_text(item.get('content'))
        if 'context_compaction_snapshot' not in raw:
            continue
        try:
            obj = json.loads(raw.strip())
        except (TypeError, ValueError):
            continue
        if isinstance(obj, dict) and isinstance(obj.get('checkpoint'), dict):
            best = obj
            break
    return checkpoint_semantic_payload(json.dumps(best, ensure_ascii=False)) if best is not None else None


def run_govern(cmd, timeout, debug_log):
    try:
        result = subprocess.run(cmd, check=False, capture_output=True, text=True,
                                timeout=max(1.0, min(timeout, MAX_TIMEOUT_S)),
                                env={**os.environ, 'PYTHONDONTWRITEBYTECODE': '1'})
    except subprocess.TimeoutExpired:
        log_debug(debug_log, 'govern timeout')
        return None
    except OSError as exc:
        log_debug(debug_log, f'govern launch error {exc}')
        return None
    log_debug(debug_log, (result.stdout + result.stderr).strip())
    return result


def main():
    args = parse_args()
    event = read_event()
    status = event.get('status')
    log_debug(args.debug_log, f'event={json.dumps(event, ensure_ascii=False)}')
    if status not in ('replied', 'done'):
        log_debug(args.debug_log, f'skip status={status}')
        return 0

    sid = event.get('session')
    if not isinstance(sid, str) or not sid or '/' in sid or '..' in sid:
        log_debug(args.debug_log, f'invalid session={sid!r}')
        return 0
    sessions_root = Path(os.environ.get('FREEHAND_SESSIONS_DIR', str(DEFAULT_SESSIONS)))
    transcript = sessions_root / sid / 'transcript.json'
    if not transcript.is_file():
        log_debug(args.debug_log, f'missing transcript={transcript}')
        return 0

    context_tokens = args.context_tokens if args.context_tokens is not None else extract_context_tokens(event)
    if context_tokens is None:
        context_tokens = extract_journal_tokens(sessions_root / sid)
    resolve_scaled_thresholds(args, event, transcript.parent)
    _digest_done = False
    _digest_semantic = None
    # 状态与模型切换检测（模型切换时缓存必然全量重建一次，压缩是免费的 → 趁机大幅压）
    state_path = transcript.parent / '.context-govern-state.json'
    try:
        prev_state = json.loads(state_path.read_text())
    except (OSError, ValueError):
        prev_state = {}
    cur_model = session_model(transcript.parent)
    prev_model = prev_state.get('last_model') if isinstance(prev_state, dict) else None
    model_switched = bool(cur_model) and isinstance(prev_model, str) and prev_model != cur_model
    # digest 触发：① 高水位+压无可压；② 模型切换且上下文已达 digest_tokens 的一半（缓存沉没，趁机压）
    _digest_precond = (args.digest and context_tokens is not None
                       and context_tokens >= args.digest_tokens * 0.5)
    if _digest_precond:
        try:
            sys.path.insert(0, str(GOVERN.parent))
            import govern as _gov
            _d = json.loads(transcript.read_text())
            _items = _d.get('items', [])
            _oc, _och = _gov.governable_output_stats(_items, set(), _gov.tokens_to_chars(args.keep_small_tokens or 228), _gov._doc_exempt_max_tokens(args))
            _ac, _ach = _gov.governable_args_stats(_items, set(), _gov.tokens_to_chars(args.keep_small_tokens or 228))
            _total = sum(_gov.item_context_chars(it) for it in _items)
            _share = (_och + _ach) / _total if _total else 0
            high_and_stuck = context_tokens >= args.digest_tokens and _share < args.digest_min_share
            # 切换触发需「实质增长」：距上次治理水位的增量达增长门槛（对齐 DSH rearmed），
            # 否则 A→B 压过、回切 A 时缓存虽重建但历史没增长，不该再压一次。
            prev_ctx = prev_state.get('last_context_tokens') if isinstance(prev_state, dict) else None
            prev_tier = prev_state.get('last_tier') if isinstance(prev_state, dict) else None
            grown = isinstance(prev_ctx, int) and context_tokens - prev_ctx >= args.growth_tokens
            # 若上次是 digest（上下文已大幅压低），回切必须等实质增长；否则首次切换照常压。
            need_growth = prev_tier == 'digest'
            switch_free = model_switched and context_tokens >= args.digest_tokens * 0.5 and (grown or not need_growth)
            if high_and_stuck or switch_free:
                log_debug(args.debug_log, f'digest trigger: tokens={context_tokens} share={_share:.2%} model_switched={model_switched}')
                # 语义摘要正文（会话模型，关闭思考）
                _anchor = extract_anchor(transcript)
                _anchor['recent'] = _recent_assistant_from_transcript(transcript)
                _semantic = summarize_checkpoint(_anchor, session_model(transcript.parent), transcript,
                                                 timeout=args.semantic_timeout)
                _digest_cmd = [sys.executable, '-B', str(GOVERN), 'digest', '--transcript', str(transcript),
                               '--context-tokens', str(context_tokens), '--keep-recent-pairs', str(args.digest_keep_pairs)]
                if _semantic:
                    _digest_cmd += ['--summary-text', _semantic.get('decision', '')]
                if args.apply:
                    _digest_cmd.append('--apply')
                _dr = run_govern(_digest_cmd, args.timeout_s, args.debug_log)
                log_debug(args.debug_log, f'digest: {"ok" if _dr and _dr.returncode == 0 else "skip"}')
                if _dr and _dr.returncode == 0 and args.apply:
                    # digest 已改写并归档；继续走检查点写入，把语义摘要作为工作记忆。
                    _digest_semantic = _semantic
                    _digest_done = True
        except Exception as _e:
            log_debug(args.debug_log, f'digest error: {_e}')
    min_tokens = resolve_min_tokens(args, event, transcript.parent)
    window = extract_context_window(event, transcript.parent) or 0
    emergency = bool(window) and context_tokens is not None and context_tokens >= window * args.emergency_ratio
    # 窗口变小预压（对齐 governor 的模型切换压缩，但不看模型名、只比窗口数值）：
    # 切到更小窗口时历史可能装不下，先压一次；同样受 emergency 门槛之外的普通门槛约束。
    prev_window = prev_state.get('last_context_window') if isinstance(prev_state, dict) else None
    window_shrunk = bool(window) and isinstance(prev_window, int) and prev_window > 0 and window < prev_window
    # 模型切换时缓存必然重建：若 digest 已大幅压过，这里不再做重复全量压缩。
    preemptive = window_shrunk and context_tokens is not None and context_tokens >= min_tokens and not _digest_done
    if preemptive:
        log_debug(args.debug_log, f'window shrunk {prev_window} -> {window}; preemptive compact')
    if emergency:
        log_debug(args.debug_log, f'emergency: {context_tokens}/{window} >= {args.emergency_ratio:.0%}')
    window_tokens = window or 0
    window_share = getattr(args, 'ccr_window_share', 0.08)
    window_floor = int(window_tokens * window_share) if window_tokens and window_share > 0 else 0
    effective_min_tokens = max(min_tokens, window_floor)
    log_debug(args.debug_log, f'min-context-tokens={effective_min_tokens} (absolute={min_tokens}, window_floor={window_floor}, window_share={window_share:.0%})')
    log_debug(args.debug_log, f'scaled: outputs={args.max_tool_outputs} min_tokens={args.min_tool_output_tokens} growth_tokens={args.growth_tokens} sidecar_tokens={args.sidecar_min_tokens} keep_small_tokens={args.keep_small_tokens}')
    log_debug(args.debug_log, f'window={window} emergency={emergency} preemptive={preemptive}')
    base = [sys.executable, '-B', str(GOVERN)]
    compact_cmd = base + ['compact', '--transcript', str(transcript),
                          '--min-context-tokens', str(min_tokens),
                          '--max-tool-outputs', str(args.max_tool_outputs),
                          '--min-tool-output-tokens', str(args.min_tool_output_tokens),
                          '--keep-recent-tool-pairs', str(args.keep_recent_tool_pairs),
                          '--growth-tokens', str(args.growth_tokens),
                          '--sidecar-min-tokens', str(args.sidecar_min_tokens),
                          '--keep-small-tokens', str(args.keep_small_tokens),
                          '--doc-exempt-max-tokens', str(args.doc_exempt_max_tokens),
                          '--keep-min-tokens', str(args.keep_min_tokens),
                          '--keep-ratio-of-threshold', str(getattr(args, 'keep_ratio_of_threshold', 0.075)),
                          '--protected-tools', str(args.protected_tools),
                          '--min-reduction-ratio', str(args.min_reduction_ratio),
                          '--min-context-share', str(args.min_context_share),
                          '--ccr-mid-ratio', str(args.ccr_mid_ratio),
                          '--ccr-window-share', str(args.ccr_window_share)]
    if context_tokens is not None:
        compact_cmd += ['--context-tokens', str(context_tokens)]
    else:
        log_debug(args.debug_log, 'context token 不可用；仅按工具输出门槛触发')
    if emergency:
        compact_cmd += ['--emergency']
    if preemptive:
        compact_cmd += ['--preemptive']
    if window:
        compact_cmd += ['--window-tokens', str(window)]
    if args.apply:
        compact_cmd.append('--apply')

    if _digest_done:
        # 跳过常规 compact，直接写一个带语义摘要的检查点
        cp_text = build_checkpoint(transcript, event, context_tokens, 'digest 全量摘要',
                                   'digest: 旧区已归档', _digest_semantic)
        if args.apply:
            run_govern([sys.executable, '-B', str(GOVERN), 'summary', '--transcript', str(transcript),
                        '--section-title', CHECKPOINT_TITLE, '--text', cp_text,
                        '--append-only', '--max-sections', '3', '--apply'], args.timeout_s, args.debug_log)
        return 0
    compact_result = run_govern(compact_cmd, args.timeout_s, args.debug_log)
    if compact_result is None or compact_result.returncode != 0 or '无需修剪' in compact_result.stdout:
        return 0
    compact_reason = extract_compact_reason(compact_result.stdout)
    try:
        compacted_tokens = json.loads((transcript.parent / '.context-govern-state.json').read_text()).get('last_context_tokens')
    except (OSError, ValueError):
        compacted_tokens = None
    if not isinstance(compacted_tokens, int) or compacted_tokens <= 0:
        compacted_tokens = context_tokens
    semantic = None
    tier = extract_compact_tier(compact_result.stdout)
    if args.semantic_checkpoint and tier == 'full':
        anchor = extract_anchor(transcript)
        anchor['recent'] = _recent_assistant_from_transcript(transcript)
        semantic = summarize_checkpoint(anchor, session_model(transcript.parent), transcript,
                                        timeout=args.semantic_timeout)
        log_debug(args.debug_log, f'semantic checkpoint: {"ok" if semantic else "fallback"}')
    checkpoint_text = build_checkpoint(transcript, event, compacted_tokens, compact_reason, compact_result.stdout, semantic)
    if latest_checkpoint_payload(transcript) == checkpoint_semantic_payload(checkpoint_text):
        log_debug(args.debug_log, 'checkpoint skipped: no semantic change')
        return 0

    if args.apply:
        summary_cmd = base + ['summary', '--transcript', str(transcript), '--section-title', CHECKPOINT_TITLE,
                              '--text', checkpoint_text, '--append-only', '--max-sections', '3', '--apply']
        summary_result = run_govern(summary_cmd, args.timeout_s, args.debug_log)
        if summary_result is None or summary_result.returncode != 0:
            log_debug(args.debug_log, 'checkpoint summary failed')
    else:
        summary_cmd = base + ['summary', '--transcript', str(transcript), '--section-title', CHECKPOINT_TITLE,
                              '--text', checkpoint_text, '--append-only', '--max-sections', '3']
        run_govern(summary_cmd, args.timeout_s, args.debug_log)
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
