#!/usr/bin/env python3
"""Freehand 上下文治理统一入口：摘要写入、历史压缩、回读验证与组合流程。

用法:
  govern.py summary --section-title 标题 --text 正文 [--apply]
  govern.py compact [--force|--context-tokens N] [--apply]
  govern.py cycle --text 正文 [--section-title 标题] [--apply]
  govern.py verify [--section-title 标题]
退出码: 0=成功或无需操作, 2=参数错误, 3=压缩未达门槛, 4=文件/数据错误
"""
import argparse
import hashlib
import json
import os
import re
import shutil
import sys
import tempfile
import time
from pathlib import Path

TRIGGER_MARKER = '[freehand-context-compact-trigger]'
SIDECAR_MARKER = '[完整工具输出已保存：'
SESSIONS_DIR = Path.home() / '.freehand' / 'sessions'


def default_transcript():
    transcripts = list(SESSIONS_DIR.glob('*/transcript.json'))
    if not transcripts:
        return SESSIONS_DIR / 'nonexistent-transcript.json'
    return max(transcripts, key=lambda item: item.stat().st_mtime)


def usage_error(parser, message):
    print(message, file=sys.stderr)
    print(parser.format_usage().rstrip(), file=sys.stderr)
    raise SystemExit(2)


def parser_formatter():
    class Formatter(argparse.HelpFormatter):
        def _get_help_string(self, action):
            return action.help
    return Formatter


def add_common(parser):
    parser.add_argument('--transcript', default=None, help='transcript.json 路径（默认最近修改的会话）')


def parse_args():
    parser = argparse.ArgumentParser(
        description='统一上下文治理：写入阶段摘要、压缩已消费历史、回读验证。',
        formatter_class=parser_formatter(),
    )
    sub = parser.add_subparsers(dest='command', required=True)

    summary = sub.add_parser('summary', help='写入阶段摘要到 transcript')
    add_common(summary)
    summary.add_argument('--section-title', default='阶段摘要', help='摘要标题（默认：阶段摘要）')
    summary.add_argument('--text', help='摘要正文；用 - 表示从标准输入读取')
    summary.add_argument('--file', help='从文件读取摘要正文')
    summary.add_argument('--apply', action='store_true', help='实际写回；默认 dry-run')
    summary.add_argument('--replace', action='store_true', help='同名章节已存在时替换正文')
    summary.add_argument('--append-only', action='store_true', help='始终在尾部新增摘要章节，不替换同名章节')
    summary.add_argument('--max-sections', type=int, default=3, help='append-only 时同名章节最多保留数（默认 3）')

    compact = sub.add_parser('compact', help='压缩已消费工具输出与推理块')
    add_common(compact)
    compact.add_argument('--apply', action='store_true', help='实际写回；默认 dry-run')
    compact.add_argument('--force', action='store_true', help='忽略自动触发门槛')
    compact.add_argument('--context-tokens', type=int, default=None, help='当前 harness context token 数')
    compact.add_argument('--min-context-tokens', type=int, default=30000, help='触发 token 门槛（默认 30000 = min(窗口,200000)×15%%）')
    compact.add_argument('--max-tool-outputs', type=int, default=20, help='触发工具输出数门槛（默认 20）')
    compact.add_argument('--min-tool-output-tokens', type=int, default=9362, help='触发工具输出体量门槛（token；默认 9362 = 32768 chars/3.5 等效）')
    compact.add_argument('--keep-recent-tool-pairs', type=int, default=5, help='保留最近几对工具调用/输出（默认 5，与 post_turn/SKILL 一致）')
    compact.add_argument('--sidecar-min-tokens', type=int, default=571, help='已弃用：超过 --keep-small-tokens 即留摘录，此参数仅为兼容保留')
    compact.add_argument('--keep-small-tokens', type=int, default=228, help='旧工具输出不超过此体量时原样保留（token；默认 228 = 800 chars/3.5 等效）')
    compact.add_argument('--keep-min-tokens', type=int, default=114, help='摘录保留量的 token 下限（默认 114 tokens ≈ 400 chars，对齐 dsh ccrKeepMinTokens）')
    compact.add_argument('--keep-ratio-of-threshold', type=float, default=0.075, help='摘录保留量占触发阈值的比例（默认 0.075=7.5%%）')
    compact.add_argument('--doc-exempt-max-tokens', type=int, default=6857, help='文档类工具输出不超过该 token 数时不折叠（保留原文；默认 6857 tokens≈24000 chars，对齐 dsh ccrDocKeepTokens；0 关闭）')
    compact.add_argument('--args-head-chars', type=int, default=300, help='function_call 参数压缩保留的头部字符数（默认 300）')
    compact.add_argument('--no-sidecar', action='store_true', help='禁用 sidecar 摘录；旧工具输出按旧逻辑直接删除')
    compact.add_argument('--growth-tokens', type=int, default=14286, help='相对上次治理基线的增长触发体量（token；默认 14286 = 50000 chars/3.5 等效）')
    compact.add_argument('--protected-tools', default='todo_write', help='受保护工具名，逗号分隔；最新输出匹配时不裁剪（默认 todo_write）')
    compact.add_argument('--min-reduction-ratio', type=float, default=0.05, help='最小内容收益比例；低于此值不写回（默认 0.05）')
    compact.add_argument('--cooldown-after-compact', type=int, default=700, help='上次成功压缩后多少秒内跳过自动压缩（默认 700；紧急/显式/预压不受限；0 关闭）')
    compact.add_argument('--emergency', action='store_true', help='紧急兜底：无视重武装与收益门槛，仅保留安全校验')
    compact.add_argument('--window-tokens', type=int, default=None, help='当前窗口 token，用于记录/对比窗口是否变小（默认不记录）')
    compact.add_argument('--min-context-share', type=float, default=0.05, help='低档最小收益占上下文体量的比例（默认 0.05）：可摘录量不足上下文的该比例时先不压，等攒够')
    compact.add_argument('--ccr-mid-ratio', type=float, default=0.7, help='无损前移档系数：未治理体量/条数达全量门槛的该比例即先做无损摘录（<1 前移，默认 0.7；2026-12-17 由 0.5 调高）')
    compact.add_argument('--ccr-window-share', type=float, default=0.0, help='token 压力档的真实窗口占比下限；低于该占比时仅靠 token 压力不触发 ccr/discard（hook 默认透传 0.08）')
    compact.add_argument('--preemptive', action='store_true', help='窗口变小预压：仅按体量/条数/增长命中即压，不要求 token 高占用')
    compact.add_argument('--state-file', help='治理状态文件路径；默认 transcript 同目录 .context-govern-state.json')

    cycle = sub.add_parser('cycle', help='组合流程：写摘要 -> 压缩 -> 回读验证')
    add_common(cycle)
    cycle.add_argument('--section-title', default='阶段摘要', help='摘要章节标题')
    cycle.add_argument('--text', help='摘要正文；与 --file 二选一')
    cycle.add_argument('--file', help='从文件读取摘要正文')
    cycle.add_argument('--apply', action='store_true', help='实际写回；默认 dry-run')
    cycle.add_argument('--replace', action='store_true', help='同名章节已存在时替换正文')
    cycle.add_argument('--force', action='store_true', help='压缩忽略自动触发门槛')
    cycle.add_argument('--context-tokens', type=int, default=None, help='当前 harness context token 数')
    cycle.add_argument('--min-context-tokens', type=int, default=30000, help='触发 token 门槛（默认 30000 = min(窗口,200000)×15%%）')
    cycle.add_argument('--max-tool-outputs', type=int, default=20, help='触发工具输出数门槛（默认 20）')
    cycle.add_argument('--min-tool-output-tokens', type=int, default=9362, help='触发工具输出体量门槛（token；默认 9362 = 32768 chars/3.5 等效）')
    cycle.add_argument('--keep-recent-tool-pairs', type=int, default=5, help='保留最近几对工具调用/输出（默认 5，与 post_turn/SKILL 一致）')
    cycle.add_argument('--sidecar-min-tokens', type=int, default=571, help='旧工具输出超过此体量时改为 sidecar 摘录+指针（token；默认 571 = 2000 chars/3.5 等效）')
    cycle.add_argument('--keep-min-tokens', type=int, default=114, help='摘录保留量的 token 下限（默认 114 tokens ≈ 400 chars，对齐 dsh ccrKeepMinTokens）')
    cycle.add_argument('--keep-ratio-of-threshold', type=float, default=0.075, help='摘录保留量占触发阈值的比例（默认 0.075=7.5%%）')
    cycle.add_argument('--doc-exempt-max-tokens', type=int, default=6857, help='文档类工具输出不超过该 token 数时不折叠（保留原文；默认 6857 tokens≈24000 chars，对齐 dsh ccrDocKeepTokens；0 关闭）')
    cycle.add_argument('--args-head-chars', type=int, default=300, help='function_call 参数压缩保留的头部字符数（默认 300）')
    cycle.add_argument('--no-sidecar', action='store_true', help='禁用 sidecar 摘录；旧工具输出按旧逻辑直接删除')
    cycle.add_argument('--growth-tokens', type=int, default=14286, help='相对上次治理基线的增长触发体量（token；默认 14286 = 50000 chars/3.5 等效）')
    cycle.add_argument('--protected-tools', default='todo_write', help='受保护工具名，逗号分隔；最新输出匹配时不裁剪（默认 todo_write）')
    cycle.add_argument('--min-reduction-ratio', type=float, default=0.05, help='最小内容收益比例；低于此值不写回（默认 0.05）')
    cycle.add_argument('--emergency', action='store_true', help='紧急兜底：无视重武装与收益门槛，仅保留安全校验')
    cycle.add_argument('--window-tokens', type=int, default=None, help='当前窗口 token，用于记录/对比窗口是否变小（默认不记录）')
    cycle.add_argument('--min-context-share', type=float, default=0.05, help='低档最小收益占上下文体量的比例（默认 0.05）：可摘录量不足上下文的该比例时先不压，等攒够')
    cycle.add_argument('--ccr-mid-ratio', type=float, default=0.7, help='无损前移档系数：未治理体量/条数达全量门槛的该比例即先做无损摘录（<1 前移，默认 0.7；2026-12-17 由 0.5 调高）')
    cycle.add_argument('--ccr-window-share', type=float, default=0.0, help='token 压力档的真实窗口占比下限；低于该占比时仅靠 token 压力不触发 ccr/discard（hook 默认透传 0.08）')
    cycle.add_argument('--preemptive', action='store_true', help='窗口变小预压：仅按体量/条数/增长命中即压，不要求 token 高占用')
    cycle.add_argument('--state-file', help='治理状态文件路径；默认 transcript 同目录 .context-govern-state.json')

    digest = sub.add_parser('digest', help='大上下文全量摘要：旧区归档到文件后移除，只留最近 N 轮与检查点')
    add_common(digest)
    digest.add_argument('--apply', action='store_true', help='实际写回；默认 dry-run')
    digest.add_argument('--context-tokens', type=int, default=None, help='当前 context token 数')
    digest.add_argument('--min-context-tokens', type=int, default=384000, help='触发 digest 的 token 门槛（默认 384000）')
    digest.add_argument('--min-share', type=float, default=0.6, help='可压量占上下文比例门槛（默认 0.6：确定性压无可压时才 digest）')
    digest.add_argument('--keep-recent-pairs', type=int, default=6, help='保留最近几对工具调用/输出（默认 6）')
    digest.add_argument('--state-file', help='治理状态文件路径')
    digest.add_argument('--summary-text', help='语义摘要正文（来自会话模型）；缺省则只归档不写新摘要')

    verify = sub.add_parser('verify', help='只读验证 transcript 结构与可选摘要章节')
    add_common(verify)
    verify.add_argument('--section-title', default=None, help='需要确认存在的摘要章节标题')

    args = parser.parse_args()
    if args.command in ('summary', 'cycle') and bool(args.text) == bool(args.file):
        usage_error(parser, 'summary/cycle 必须在 --text 与 --file 中指定一个')
    for name in ('context_tokens', 'min_context_tokens', 'max_tool_outputs', 'min_tool_output_tokens', 'keep_recent_tool_pairs', 'sidecar_min_tokens', 'keep_min_tokens', 'max_sections', 'growth_tokens', 'min_reduction_ratio', 'window_tokens', 'min_context_share', 'ccr_mid_ratio', 'doc_exempt_max_tokens'):
        if hasattr(args, name) and getattr(args, name) is not None and getattr(args, name) < 0:
            usage_error(parser, '数字参数不能为负数')
    return args


def resolve_path(args):
    path = Path(args.transcript).expanduser().resolve() if args.transcript else default_transcript().resolve()
    return path


def load_transcript(path):
    try:
        data = json.loads(path.read_text())
    except (OSError, ValueError) as exc:
        print(f'读取 transcript 失败: {exc}', file=sys.stderr)
        raise SystemExit(4)
    if not isinstance(data, dict) or not isinstance(data.get('items'), list):
        print('transcript 顶层必须是含 items 数组的对象', file=sys.stderr)
        raise SystemExit(4)
    return data


def transcript_signature(path):
    """写回前竞争检测：文件大小与纳秒 mtime 快照。"""
    try:
        stat = path.stat()
    except OSError:
        return None
    return (stat.st_size, stat.st_mtime_ns)


BACKUP_KEEP = 10


def prune_backups(backup_dir, keep=BACKUP_KEEP):
    try:
        backups = sorted(backup_dir.glob('govern.*.json'),
                         key=lambda p: p.stat().st_mtime_ns, reverse=True)
    except OSError:
        return
    for stale in backups[keep:]:
        try:
            stale.unlink()
        except OSError:
            pass


def write_data(path, data):
    backup_dir = Path('/tmp/context-guard')
    backup_dir.mkdir(parents=True, exist_ok=True)
    backup = backup_dir / f'govern.{int(time.time())}.json'
    shutil.copy2(path, backup)
    prune_backups(backup_dir)
    fd, tmp_name = tempfile.mkstemp(dir=str(path.parent), prefix='.transcript.', suffix='.json')
    os.close(fd)
    tmp = Path(tmp_name)
    try:
        tmp.write_text(json.dumps(data, ensure_ascii=False, separators=(',', ':')))
        os.replace(tmp, path)
    finally:
        if tmp.exists():
            tmp.unlink()
    return backup


def read_body(args):
    if args.file:
        return Path(args.file).expanduser().read_text().strip()
    if args.text == '-':
        return sys.stdin.read().strip()
    return args.text.strip()


def normalize_title(title):
    return title.strip().lstrip('#').strip() or '阶段摘要'


def section_marker(title):
    return f'## {normalize_title(title)}'


def item_text(item):
    if not isinstance(item, dict):
        return ''
    content = item.get('content')
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return ''.join(p.get('text', '') for p in content if isinstance(p, dict))
    if isinstance(content, dict):
        return str(content.get('text', ''))
    return ''


def tool_output_chars(items):
    total = 0
    for item in items:
        if not isinstance(item, dict) or item.get('type') != 'function_call_output':
            continue
        content = item.get('output', item.get('content', ''))
        if isinstance(content, str):
            total += len(content)
        elif isinstance(content, (list, dict)):
            total += len(item_text({'content': content}))
        else:
            total += len(str(content))
    return total


ARGS_MARKER = '[调用参数已截断：'


def call_arguments(item):
    if not isinstance(item, dict):
        return ''
    args = item.get('arguments')
    if isinstance(args, str):
        return args
    if isinstance(args, (dict, list)):
        return json.dumps(args, ensure_ascii=False)
    return ''


def governable_args_stats(items, excluded_ids=None, min_chars=0):
    """统计可压缩的 function_call 参数体量（占上下文最大的一块，之前从未压过）。"""
    excluded = set(excluded_ids or ())
    count = 0
    total = 0
    for item in items:
        if not isinstance(item, dict) or item.get('type') != 'function_call':
            continue
        call_id = item.get('call_id') or item.get('id')
        if call_id in excluded:
            continue
        args = call_arguments(item)
        if ARGS_MARKER in args:
            continue
        if min_chars and len(args) <= min_chars:
            continue
        count += 1
        total += len(args)
    return count, total


def shrink_call_arguments(item, index, transcript_path, args, new_sidecars):
    """把超长 function_call 参数压成 head + 指针（完整参数写 sidecar，无损）。"""
    raw = call_arguments(item)
    limit = _keep_small_chars(args)
    if len(raw) <= limit or ARGS_MARKER in raw:
        return False
    head_chars = max(120, int(getattr(args, 'args_head_chars', 300)))
    if getattr(args, 'apply', False) and transcript_path is not None:
        pointer = write_tool_sidecar(transcript_path, index, str(item.get('call_id') or item.get('id')) + '.args', raw)
        new_sidecars.append(str(transcript_path.parent / pointer))
    else:
        pointer = 'tool_sidecars/（dry-run 未写盘）'
    try:
        obj = json.loads(raw)
    except ValueError:
        obj = None
    if isinstance(obj, dict):
        for k, v in obj.items():
            if isinstance(v, str) and len(v) > head_chars:
                obj[k] = v[:head_chars] + f'…{ARGS_MARKER}原 {len(v)} chars，完整参数见 {pointer}]'
        new_raw = json.dumps(obj, ensure_ascii=False)
    else:
        new_raw = raw[:head_chars] + f'…{ARGS_MARKER}原 {len(raw)} chars，完整参数见 {pointer}]'
    if len(new_raw) >= len(raw):
        return False
    item['arguments'] = new_raw
    return True


def governable_output_stats(items, excluded_ids=None, min_chars=0, doc_exempt_max_tokens=0):
    """统计可治理工具输出：排除已 sidecar 摘录、最近保留对、受保护工具和不会摘录的小输出。

    min_chars 与执行侧 keep_small_chars 同口径：不超过它的输出永远不会被摘录
    （实测一次触发里 58 条未治理中有 52 条是 <=800 chars 的小输出，把条数门槛
    撑满却几乎压不出内容，收益只有几个百分点）。判定必须只数「压得到」的。
    """
    excluded = set(excluded_ids or ())
    count = 0
    total = 0
    for item in items:
        if not isinstance(item, dict) or item.get('type') != 'function_call_output':
            continue
        call_id = item.get('call_id')
        if call_id in excluded:
            continue
        content = output_payload(item)
        if SIDECAR_MARKER in content:
            continue
        if min_chars and len(content) <= min_chars:
            continue
        if doc_exempt_max_tokens and is_doc_exempt_output(content, doc_exempt_max_tokens):
            continue
        count += 1
        total += len(content)
    return count, total


def output_payload(item):
    for key in ('output', 'content'):
        value = item.get(key)
        if isinstance(value, str):
            return value
        if isinstance(value, (list, dict)):
            return item_text({'content': value})
    return ''


def set_output_payload(item, text):
    if isinstance(item.get('output'), str):
        item['output'] = text
    elif isinstance(item.get('content'), str):
        item['content'] = text
    else:
        item['output'] = text


def write_tool_sidecar(transcript_path, index, call_id, text):
    sidecar_dir = transcript_path.parent / 'tool_sidecars'
    sidecar_dir.mkdir(parents=True, exist_ok=True)
    safe_id = ''.join(ch if ch.isalnum() or ch in ('-', '_') else '_' for ch in str(call_id or index))[:80]
    filename = f'{transcript_path.stem}.{index:05d}.{safe_id}.txt'
    target = sidecar_dir / filename
    target.write_text(text)
    return f'tool_sidecars/{filename}'


def shape_sketch(text):
    """结构草图：让模型看一眼就知道这是什么、多大、有没有报错，从而决定要不要回读。"""
    lines = text.split('\n')
    parts = [f'{len(lines)} 行']
    errs = sum(1 for l in lines if re.search(r'\b(error|exception|traceback|failed|fatal|warning)\b', l, re.I))
    if errs:
        parts.append(f'{errs} 行报错/警告')
    head = text.lstrip()
    if head.startswith(('{', '[')):
        try:
            parsed = json.loads(head)
            if isinstance(parsed, list):
                parts.append(f'JSON 数组 {len(parsed)} 项')
            elif isinstance(parsed, dict):
                parts.append('JSON 对象键: ' + ', '.join(list(parsed)[:8]))
        except ValueError:
            pass
    elif re.search(r'^\s*(import |from |const |function |class |def )', text, re.M):
        imports = len(re.findall(r'^\s*(import |from )', text, re.M))
        decls = len(re.findall(r'^\s*(export )?(async )?(function|class|def|const|interface|type) ', text, re.M))
        parts.append(f'代码/import {imports} / 声明 {decls}')
    else:
        passed = len(re.findall(r'\b(PASS|passed)\b', text, re.I))
        failed = len(re.findall(r'\b(FAIL|failed)\b', text, re.I))
        if passed or failed:
            parts.append(f'测试 PASS {passed} / FAIL {failed}')
    return ' / '.join(parts)


DOC_EXCERPT_MAX_CHARS = 24000
KEEP_RATIO_OF_THRESHOLD = 0.075
# 摘录保留量的 token 下限（对齐 dsh ccrKeepMinTokens；114 tokens ≈ 400 chars）。
KEEP_MIN_TOKENS = 114
# 低收益守卫：折叠后省不到一半，就不制造回取，跳过折叠保留原文。
MIN_FOLD_SAVING_RATIO = 0.5

# 单位统一（2026-12-18）：所有体量阈值按 token 计（与 dsh token-meter 的 CHARS_PER_TOKEN 同常数）。
# transcript 里的长度仍是字符；字符↔token 换算只经这里，不再在阈值/统计里混用两种单位。
CHARS_PER_TOKEN = 3.5


def chars_to_tokens(chars):
    return max(0, int(float(chars) / CHARS_PER_TOKEN))


def tokens_to_chars(tokens):
    return int(round(float(tokens) * CHARS_PER_TOKEN))


def _keep_small_chars(args):
    """keep_small 阈值（token）换算成比较用的字符数。"""
    return tokens_to_chars(getattr(args, 'keep_small_tokens', 228))

DOC_EXEMPT_MAX_TOKENS = 6857


def _doc_exempt_max_tokens(args):
    """文档类工具输出不折叠豁免的 token 上限（<=0 关闭）。默认 6857 tokens≈24000 chars，对齐 dsh ccrDocKeepTokens。"""
    value = getattr(args, 'doc_exempt_max_tokens', None)
    return DOC_EXEMPT_MAX_TOKENS if value is None else max(0, int(value))


def is_doc_exempt_output(text, max_tokens):
    """文档类输出（md/rst/标题密集/frontmatter）≤ token 上限时不折叠：模型要逐条读正文，折了会迫使其回读。"""
    if max_tokens <= 0 or not isinstance(text, str):
        return False
    return chars_to_tokens(len(text)) <= max_tokens and looks_like_document(text)


def _log_like_output(text):
    """日志/测试形态：有真实报错或测试结论行时即使像文档也按告警折叠（对齐 dsh ccrDocExempt）。
    排除 `FAIL: 0 | WARN: 0` 这类零计数汇总行（那是 lint 通过标志，不是错误）。
    """
    for line in text.splitlines():
        if re.match(r'^\s*(FAIL|ERROR|FATAL|WARN)[:\s]+0\b', line, re.I):
            continue
        if re.match(r'^\s*(PASS|FAIL|passed|failed)\b', line, re.I):
            return True
        if re.match(r'^\[?(ERROR|FATAL|Exception|Traceback)\b', line, re.I):
            return True
        if re.search(r'\b(error|exception|fatal):\s*\S', line, re.I):
            return True
    return False


def looks_like_document(text):
    """是否按文档形态保留结构骨架（对齐 dsh ccrDocExempt，2026-12-19）。"""
    head = text[:4000]
    if _log_like_output(text):
        return False
    # frontmatter 必须在文本开头 `---\n<key>:`（dsh 口径是 name/description，本机兼容 title 等）；
    # 正文中的 `---` 分隔线（ls/diff/脚本）不再算文档。
    if re.match(r'^---\s*\n[A-Za-z_][\w-]*:', text.lstrip()):
        return True
    # 工具输出常在文档前加一行状态前缀（如 `replaced: 1`），允许后接 frontmatter
    first_nl = text.find('\n')
    if first_nl > 0 and len(text[:first_nl]) < 80:
        rest = text[first_nl + 1:]
        if re.match(r'^---\s*\n[A-Za-z_][\w-]*:', rest):
            return True
    # 代码输出不算文档（#!/、import、from 开头）
    if re.match(r'^(#!/|import\s|from\s)', text.lstrip()[:80]):
        return False
    sample_lines = [line for line in head.splitlines()[:60] if line.strip()]
    if not sample_lines:
        return False
    headings = sum(1 for line in sample_lines if re.match(r'^#{1,6}\s+\S', line))
    return headings >= 2 and headings >= len(sample_lines) * 0.15

def content_kind(text):
    """按内容形态分类保留：文档给骨架，日志/测试给头尾，代码给头部。"""
    if len(text) <= DOC_EXCERPT_MAX_CHARS and looks_like_document(text):
        return 'document'
    if re.search(r'^\s*(?:import\s+\w|from\s+\w+\s+import\s|#include\s*<|def\s+\w+\s*\(|function\s+\w+\s*\(|class\s+\w+\b|const\s+\w+\s*=|#\[derive\()', text, re.M):
        return 'code'
    if re.search(r'^\s*(PASS|FAIL|ok\s|not ok\s|\d+(?:\.\d+)?s\s|Ran \d+|tests? passed|tests? failed)\b|\b(Traceback|ERROR|WARN|INFO|DEBUG|FAILED)\b', text, re.M):
        return 'log'
    return 'log'


def excerpt_content(text, kind, keep):
    lines = text.splitlines()
    if kind == 'document':
        # frontmatter 描述 + 去重标题 + 首段正文。
        head_lines: list[str] = []
        in_front = False
        seen_titles: set[str] = set()
        first_para: list[str] = []
        for i, line in enumerate(lines):
            stripped = line.strip()
            if i == 0 and stripped == '---':
                in_front = True
                head_lines.append(stripped)
                continue
            if in_front:
                head_lines.append(line)
                if stripped == '---':
                    in_front = False
                if len(head_lines) >= 12:
                    break
                continue
            if re.match(r'^#{1,6}\s+\S', stripped):
                if stripped not in seen_titles:
                    seen_titles.add(stripped)
                    head_lines.append(line)
            elif not seen_titles and stripped:
                first_para.append(line)
        if first_para:
            head_lines = head_lines[:8] + first_para[:2] + head_lines[8:]
        return '\n'.join(head_lines[:16])[:keep], None
    if kind == 'code':
        head_lines = [line for line in lines[:max(3, len(lines) // 4)]
                      if re.match(r'^\s*(?:import\s|from\s|def\s|class\s|function\s|const\s|#\[|#include\s)', line)]
        if not head_lines:
            head_lines = lines[:max(3, len(lines) // 4)]
        return '\n'.join(head_lines)[:keep], None
    # 日志/测试：结论常在尾部，头尾各半。
    head_keep = max(1, keep // 2)
    tail_keep = max(1, keep - head_keep)
    window = 8
    head = '\n'.join(lines[:window])[:head_keep]
    tail = '\n'.join(lines[-window:])[-tail_keep:]
    return head, tail



# 图片在上下文中只占视觉 token，与 base64 载荷字符长度无关；体量估算时不得把 base64 计入，
# 否则图片会稀释 total_chars / 收益比，让压缩门槛失真（实测某会话图片占 transcript 79%）。
IMAGE_PART_TYPES = ('input_image', 'image', 'image_url', 'output_image')
IMAGE_PART_PLACEHOLDER_CHARS = 1200


def item_context_chars(item):
    """估算 transcript 条目的上下文体量（字符）：图片 part 用固定占位代替 base64。"""
    if not isinstance(item, dict):
        return 0
    if item.get('type') == 'message' and isinstance(item.get('content'), list):
        parts = []
        changed = False
        for part in item['content']:
            if isinstance(part, dict) and part.get('type') in IMAGE_PART_TYPES:
                parts.append({'type': part.get('type'), 'image': 'x' * IMAGE_PART_PLACEHOLDER_CHARS})
                changed = True
            else:
                parts.append(part)
        if changed:
            clone = dict(item)
            clone['content'] = parts
            return len(json.dumps(clone, ensure_ascii=False))
    return len(json.dumps(item, ensure_ascii=False))


def excerpt_with_pointer(text, head_chars, pointer):
    """按内容形态做无损摘录。head_chars 由调用方按触发阈值 × 7.5% 传入。"""
    head_chars = max(0, int(head_chars))
    lines = text.splitlines()
    sketch = shape_sketch(text)
    marker = (f'\n[完整工具输出已保存：{pointer}；{sketch}；{len(text)} chars。'
              '如需原文请按指针回读，不要重跑命令、不要假设内容仍在主上下文。]\n')
    if head_chars <= 0:
        return marker.lstrip('\n')
    kind = content_kind(text)
    head, tail = excerpt_content(text, kind, head_chars)
    if tail:
        out = head + '\n...[中间省略]...\n' + tail + marker
    else:
        out = head + '\n...[已截断]...' + marker
    if len(out) >= len(text) or len(text) - len(out) < len(text) * MIN_FOLD_SAVING_RATIO:
        return text
    return out


ARCHIVE_MARKER = '## 历史摘要（tier-2）'


def is_json_checkpoint_text(text):
    stripped = text.strip()
    if not stripped.startswith('{') or ARCHIVE_MARKER in stripped:
        return False
    try:
        obj = json.loads(stripped)
    except ValueError:
        return False
    return isinstance(obj, dict) and isinstance(obj.get('checkpoint'), dict)


def summary_indices(data, title):
    marker = section_marker(title)
    indices = []
    for idx, item in enumerate(data['items']):
        if not isinstance(item, dict):
            continue
        text = item_text(item)
        if marker in text or (item.get('role') == 'developer' and is_json_checkpoint_text(text)):
            indices.append(idx)
    return indices


def checkpoint_digest(text, limit=260):
    """把旧检查点压成一行要点，供 tier-2 归档保留早期决策。"""
    try:
        data = json.loads(text)
    except ValueError:
        return ' '.join(text.split())[:limit]
    checkpoint = data.get('checkpoint') if isinstance(data, dict) else None
    if not isinstance(checkpoint, dict):
        return ' '.join(text.split())[:limit]
    parts = []
    for key in ('goal', 'decision', 'unresolved_error'):
        value = checkpoint.get(key)
        if isinstance(value, str) and value.strip() and value.strip().rstrip('。') not in ('无', '无未关闭阻塞'):
            parts.append(f'{key}: {value.strip()}')
    return '；'.join(parts)[:limit]


def condense_rows(body, max_lines):
    """归档超过上限时把最早的溢出条目合并成一条蒸馏行，而不是直接丢弃。"""
    if len(body) <= max_lines:
        return body
    def clean(row):
        text = row.lstrip('- ').strip()
        return text[6:] if text.startswith('（早期蒸馏）') else text
    overflow = len(body) - max_lines + 1
    merged = '；'.join(clean(row) for row in body[:overflow])
    return [f'- （早期蒸馏）{merged[:400]}'] + body[overflow:]


def archive_checkpoints(data, removed_items, max_lines=12):
    """被剪掉的检查点折叠进一条 tier-2 归档，而不是直接消失。"""
    lines = []
    for item in removed_items:
        digest = checkpoint_digest(item_text(item))
        if digest:
            lines.append(f'- {digest}')
    if not lines:
        return 0
    existing = None
    for item in data['items']:
        if isinstance(item, dict) and item.get('role') == 'developer' and ARCHIVE_MARKER in item_text(item):
            existing = item
            break
    if existing is None:
        lines = condense_rows(lines, max_lines)
        data['items'].append({'type': 'message', 'role': 'developer',
                              'content': [{'type': 'input_text', 'text': f'{ARCHIVE_MARKER}\n' + '\n'.join(lines)}]})
        return 1
    rows = [row for row in (item_text(existing) + '\n' + '\n'.join(lines)).splitlines() if row.strip()]
    head, body = rows[0], rows[1:]
    set_item_text(existing, head + '\n' + '\n'.join(condense_rows(body, max_lines)))
    return 1


def prune_old_checkpoints(data, title, max_sections):
    if max_sections is None or max_sections < 0:
        return 0
    indices = summary_indices(data, title)
    if len(indices) <= max_sections:
        return 0
    marker = section_marker(title)
    removed = 0
    removed_items = []
    for idx in reversed(indices[:len(indices) - max_sections]):
        item = data['items'][idx]
        text = item_text(item).strip()
        if (text.count(marker) == 1 and text.startswith(marker)) or is_json_checkpoint_text(text):
            removed_items.append(item)
            del data['items'][idx]
            removed += 1
    if removed_items:
        removed_items.reverse()
        archive_checkpoints(data, removed_items)
    return removed


def set_item_text(item, text):
    content = item.get('content')
    if isinstance(content, list):
        first = None
        kept = []
        text_types = {'text', 'input_text', 'output_text'}
        for part in content:
            if isinstance(part, dict) and part.get('type') in text_types and first is None:
                first = part
                kept.append(part)
            elif isinstance(part, dict) and part.get('type') in text_types:
                continue
            else:
                kept.append(part)
        if first is not None:
            first['text'] = text
            item['content'] = kept
        else:
            item['content'] = [{'type': 'text', 'text': text}]
    else:
        item['content'] = text


def replace_section(text, title, body):
    marker = section_marker(title)
    start = text.find(marker)
    if start == -1:
        return text + f'\n\n{marker}\n{body}\n'
    next_heading = text.find('\n## ', start + len(marker))
    end = len(text) if next_heading == -1 else next_heading
    prefix = text[:start].rstrip()
    suffix = text[end:]
    return f'{prefix}\n\n{marker}\n{body}\n{suffix}'


def find_summary_target(data, title):
    marker = section_marker(title)
    items = data['items']
    for idx in range(len(items) - 1, -1, -1):
        item = items[idx]
        if not isinstance(item, dict) or item.get('type') != 'message':
            continue
        if item.get('role') not in (None, 'assistant', 'developer'):
            continue
        text = item_text(item)
        if marker in text:
            return idx, 'existing'
    for idx in range(len(items) - 1, -1, -1):
        item = items[idx]
        if not isinstance(item, dict) or item.get('type') != 'message':
            continue
        if item.get('role') not in (None, 'assistant', 'developer'):
            continue
        if '## ' in item_text(item):
            return idx, 'append'
    return len(items), 'new'


def make_summary_item(title, body):
    if normalize_title(title) == '自动检查点':
        return {'type': 'message', 'role': 'developer', 'content': [{'type': 'input_text', 'text': body}]}
    return {'type': 'message', 'role': 'assistant', 'content': body}


def is_internal_checkpoint(item):
    if not isinstance(item, dict) or item.get('role') != 'developer':
        return False
    text = item_text(item)
    return '## 自动检查点' in text or ARCHIVE_MARKER in text


def plan_summary(data, args, body):
    if getattr(args, 'append_only', False):
        marker_text = '' if body.lstrip().startswith('{') else section_marker(args.section_title)
        text = f'\n\n{marker_text}\n{body}\n' if marker_text else f'\n\n{body}\n'
        return len(data['items']), 'append', text, None
    idx, state = find_summary_target(data, args.section_title)
    marker = section_marker(args.section_title)
    if state == 'existing' and not args.replace:
        return idx, state, None, '同名摘要章节已存在；未加 --replace，跳过写入'
    if state == 'new':
        text = f'\n\n{marker}\n{body}\n'
    else:
        old = item_text(data['items'][idx])
        text = replace_section(old, args.section_title, body) if args.replace else old + f'\n\n{marker}\n{body}\n'
    return idx, state, text, None


def do_summary(path, args, body, standalone=True):
    signature = transcript_signature(path)
    data = load_transcript(path)
    before_bytes = path.stat().st_size
    if normalize_title(args.section_title) == '自动检查点':
        body = staged_summary_body(data['items'], body)
    idx, state, new_text, skip = plan_summary(data, args, body)
    if skip:
        print(f'summary: {skip}')
        return 0
    print(f"summary: target index={idx} state={state} section={section_marker(args.section_title)}")
    print(f'summary: body chars={len(body)}')
    if not args.apply:
        print('dry-run：未写回；加 --apply 生效')
        return 0
    if state in ('new', 'append'):
        data['items'].append(make_summary_item(args.section_title, new_text))
    else:
        set_item_text(data['items'][idx], new_text)
    if state == 'append':
        pruned = prune_old_checkpoints(data, args.section_title, getattr(args, 'max_sections', 3))
        if pruned:
            print(f'summary: 已清理旧检查点 {pruned} 个')
    if transcript_signature(path) != signature:
        print('summary: 放弃写回：治理期间 transcript 已被追加（检测到排队/插入消息）')
        return 3
    backup = write_data(path, data)
    after_bytes = path.stat().st_size
    check = load_transcript(path)
    target_idx, target_state = find_summary_target(check, args.section_title)
    if target_state == 'existing':
        print(f'summary: 已回读确认 index={target_idx}')
    elif any(isinstance(item, dict) and item_text(item).strip() == new_text.strip() for item in check['items']):
        print('summary: 已回读确认（无标题检查点，按内容核对）')
    else:
        print('错误：写入后回读未找到摘要章节', file=sys.stderr)
        raise SystemExit(4)
    print(f'备份: {backup}')
    print(f'文件字节: {before_bytes} -> {after_bytes}')
    return 0


def count_types(items):
    counts = {}
    for item in items:
        typ = item.get('type') if isinstance(item, dict) else None
        counts[typ] = counts.get(typ, 0) + 1
    return counts


def has_trigger_marker(items):
    for item in items:
        if not isinstance(item, dict) or item.get('type') != 'message' or item.get('role') != 'user':
            continue
        content = item.get('content')
        parts = content if isinstance(content, list) else [content]
        for part in parts:
            text = part.get('text') if isinstance(part, dict) else part
            if isinstance(text, str) and TRIGGER_MARKER in text:
                return True
    return False


def state_file_path(path, args):
    if getattr(args, 'state_file', None):
        return Path(args.state_file).expanduser().resolve()
    return path.parent / '.context-govern-state.json'


def load_growth_state(state_path):
    try:
        data = json.loads(state_path.read_text())
    except (OSError, ValueError):
        return None
    return data if isinstance(data, dict) else None


def session_model_name(transcript_path):
    """会话级模型名（随模型切换更新）；读不到返回 None。"""
    try:
        cfg = json.loads((transcript_path.parent / 'config.json').read_text(encoding='utf-8'))
        model = cfg.get('model')
        if isinstance(model, str) and model.strip():
            return model.strip()
    except (OSError, ValueError):
        pass
    return None


def save_growth_state(state_path, chars, context_tokens=None, window_tokens=None, tier=None, model=None):
    previous = load_growth_state(state_path) or {}
    state = dict(previous)
    state['last_output_chars'] = int(chars)
    state['last_output_tokens'] = chars_to_tokens(chars)
    state['updated_at'] = time.time()
    if tier:
        state['last_tier'] = tier
    if context_tokens is not None:
        state['last_context_tokens'] = int(context_tokens)
    if isinstance(window_tokens, int) and window_tokens > 0:
        state['last_context_window'] = int(window_tokens)
    if isinstance(model, str) and model.strip():
        state['last_model'] = model.strip()
    state_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = state_path.with_suffix(state_path.suffix + '.tmp')
    tmp_path.write_text(json.dumps(state, ensure_ascii=False))
    os.replace(tmp_path, state_path)


def protected_tool_names(value):
    return {part.strip() for part in str(value or '').split(',') if part.strip()}


def tool_name(item):
    if not isinstance(item, dict):
        return ''
    for key in ('name', 'tool', 'tool_name'):
        value = item.get(key)
        if isinstance(value, str):
            return value
    return ''


def latest_output_mentions_protected(items, protected):
    if not protected:
        return False
    for index in range(len(items) - 1, -1, -1):
        item = items[index]
        if not isinstance(item, dict) or item.get('type') != 'function_call_output':
            continue
        text = output_payload(item)
        if any(tool in text for tool in protected):
            return True
        call_id = item.get('call_id')
        if call_id:
            for call in reversed(items[:index]):
                if isinstance(call, dict) and call.get('type') == 'function_call' and call.get('call_id') == call_id:
                    name = tool_name(call)
                    return name in protected
        return False
    return False


def staged_summary_body(items, body):
    if body.lstrip().startswith('{'):
        return body
    markers = ['## 自动检查点', '## 阶段摘要']
    found = []
    for item in items:
        if not isinstance(item, dict):
            continue
        text = item_text(item)
        positions = []
        for marker in markers:
            start = 0
            while True:
                idx = text.find(marker, start)
                if idx == -1:
                    break
                positions.append(idx)
                start = idx + len(marker)
        for idx in sorted(positions):
            line_end = text.find('\n', idx)
            starts_after_marker = line_end + 1 if line_end != -1 else len(text)
            end = text.find('\n## ', starts_after_marker)
            chunk = text[starts_after_marker: end if end != -1 else len(text)].strip()
            if chunk and '## 历史检查点合并' not in chunk:
                found.append(chunk)
    if not found:
        return body
    lines = [body, '', '## 历史检查点合并']
    for idx, chunk in enumerate(found[-3:], 1):
        lines.append(f'{idx}. {chunk[:600]}')
    return '\n'.join(lines)


def should_compact(items, counts, args, excluded_ids=None):
    """返回 (reasons, tier)。tier: 'full' 有损全量档 / 'ccr' 无损档 / None 不触发。

    分档响应（对齐 governor 的 deferredByCcr）：体量(c2)/增长(c3) 或紧急兜底命中 -> 全量档；
    仅 token 压力(c1) 命中时走无损档（只做 sidecar 摘录，不删除任何条目；档位由本函数返回，无需额外开关），
    观察下一轮再决定是否升级，避免低压力时把历史原文有损压掉。
    窗口变小预压（--preemptive）只看体量/条数/增长，不要求 token 高占用。
    """
    reasons = []
    state = load_growth_state(state_file_path(Path(getattr(args, '_transcript_path', 'transcript.json')), args))
    # 压缩后 cooldown：刚压完的几十分钟内往往无新增可压量，重复触发只会空转（收益<5% 不写回）。
    # updated_at 只在成功写回后刷新；紧急/显式/预压/手动 force 不受此限（装不下或人工要求时必须压）。
    cooldown_s = max(0, int(getattr(args, 'cooldown_after_compact', 0) or 0))
    if (cooldown_s and not (getattr(args, 'emergency', False) or getattr(args, 'preemptive', False)
                            or getattr(args, 'force', False) or has_trigger_marker(items))
            and isinstance(state, dict)):
        updated = state.get('updated_at')
        if isinstance(updated, (int, float)) and time.time() - updated < cooldown_s:
            return [], None
    pressure_hit = False
    # 参考真实窗口占比：大窗口（如 960K）下，绝对 token 门槛（封顶 200K×15%=30K）
    # 仅占 3%，不应仅因它触发无损/discard；默认 8% 下限，应急/预压/显式仍走原逻辑。
    ccr_window_share = getattr(args, 'ccr_window_share', 0.0)
    window_tokens = getattr(args, 'window_tokens', 0) or 0
    window_floor = int(window_tokens * ccr_window_share) if window_tokens and ccr_window_share > 0 else 0
    effective_floor = max(args.min_context_tokens, window_floor)
    pressure_floor_ok = (window_floor <= 0 or args.context_tokens is None
                         or args.context_tokens >= window_floor
                         or getattr(args, 'emergency', False)
                         or getattr(args, 'preemptive', False))
    if args.context_tokens is not None and args.context_tokens >= args.min_context_tokens and pressure_floor_ok:
        last_tokens = state.get('last_context_tokens') if isinstance(state, dict) else None
        rearm_delta = max(1, int(args.min_context_tokens) // 4)
        rearmed = not isinstance(last_tokens, int) or args.context_tokens >= last_tokens + rearm_delta
        if getattr(args, 'emergency', False):
            reasons.append(f'context tokens {args.context_tokens} >= {args.min_context_tokens}（紧急兜底，无视重武装）')
            pressure_hit = True
        elif rearmed:
            pressure_hit = True
        elif getattr(args, 'preemptive', False):
            reasons.append(f'窗口变小预压：context tokens {args.context_tokens} >= {args.min_context_tokens}（无视重武装，仅压一次）')
            pressure_hit = True
    explicit = has_trigger_marker(items)
    if explicit:
        reasons.append('显式治理触发标记')
    bulk_hit = False
    output_count, output_chars = governable_output_stats(items, excluded_ids, _keep_small_chars(args), _doc_exempt_max_tokens(args))
    # function_call 参数（bash 命令/heredoc）也是可压面，占大上下文里最大一块
    args_count, args_chars = governable_args_stats(items, excluded_ids, _keep_small_chars(args))
    output_count += args_count
    output_chars += args_chars
    output_tokens = chars_to_tokens(output_chars)
    if output_count >= args.max_tool_outputs and output_tokens >= args.min_tool_output_tokens:
        reasons.append(f"未治理 function_call_output {output_count} >= {args.max_tool_outputs} 且输出 {output_tokens} tokens >= {args.min_tool_output_tokens}")
        bulk_hit = True
    elif output_count >= args.max_tool_outputs * 2 and output_tokens >= args.min_tool_output_tokens // 2:
        reasons.append(f"未治理工具输出条数旁路 {output_count} >= {args.max_tool_outputs * 2} 且输出 {output_tokens} tokens >= {args.min_tool_output_tokens // 2}")
        bulk_hit = True
    growth_hit = False
    if isinstance(state, dict):
        baseline = state.get('last_output_tokens')
        if not isinstance(baseline, int) and isinstance(state.get('last_output_chars'), int):
            baseline = chars_to_tokens(state['last_output_chars'])
        growth_tokens = max(1, getattr(args, 'growth_tokens', 14286))
        if isinstance(baseline, int) and output_tokens - baseline >= growth_tokens:
            reasons.append(f"未治理工具输出较上次治理增长 {output_tokens - baseline} tokens >= {growth_tokens}")
            growth_hit = True
    # 无损前移档：体量与条数都只到全量门槛的 mid_ratio 时，先做无损摘录（不删任何条目）。
    mid_ratio = getattr(args, 'ccr_mid_ratio', 0.7)
    mid_count = max(1, int(args.max_tool_outputs * mid_ratio))
    mid_tokens = max(1, int(args.min_tool_output_tokens * mid_ratio))
    mid_hit = output_count >= mid_count and output_tokens >= mid_tokens
    # 可丢弃的 developer 进度 / reasoning 体量：token 压力下这是一条独立可压路径
    # （当前会话这类内容可占上下文 5% 以上），否则无工具输出的长会话永远压不动。
    discardable_chars = sum(item_context_chars(item) for item in items
                            if isinstance(item, dict) and (item.get('type') == 'reasoning' or is_developer_progress(item)))
    # 相对上下文体量的最小收益（插件 shadowFloor 的同源思路）：savings 必须是当前上下文
    # 的显著比例才值得改写 transcript（改写会让 prompt 缓存整个失效）。绝对 16K chars 在
    # 362K chars 的会话里只占 4.5%，此前会反复触发只压 6% 的小改动。
    min_share = getattr(args, 'min_context_share', 0.05)
    total_chars = sum(item_context_chars(item) for item in items)
    share_hit = total_chars <= 0 or output_chars >= total_chars * min_share
    low_hit = mid_hit and share_hit
    # 仅 token 压力时，可丢弃的 developer/reasoning 量也算进可压量
    other_pressure_hit = (pressure_hit and discardable_chars >= max(1, int(total_chars * min_share / 4)))
    full_hit = bulk_hit or growth_hit or explicit or getattr(args, 'emergency', False)
    if not (pressure_hit or full_hit or mid_hit or other_pressure_hit):
        return [], None
    if full_hit:
        # 全量档同样受相对收益闸门约束：可压量（输出+调用参数）不到上下文 min_share 时
        # 改写前缀净亏（实测 313K token 上下文里只压 7%）。显式标记/紧急兜底/窗口变小预压例外。
        if not share_hit and not explicit and not getattr(args, 'emergency', False) and not getattr(args, 'preemptive', False):
            return [f'全量档可压量 {output_tokens} tokens < 上下文 {min_share:.0%}（{chars_to_tokens(total_chars * min_share)} tokens），等攒够再压'], None
        if pressure_hit:
            if bulk_hit or growth_hit or explicit or getattr(args, 'emergency', False):
                reasons.append(f'context tokens {args.context_tokens} >= 有效门槛 {effective_floor}（绝对 {args.min_context_tokens}/窗口占比 {ccr_window_share:.0%}；体量/增长命中全量档，token 压力同步存在）')
            else:
                reasons.append(f'context tokens {args.context_tokens} >= 有效门槛 {effective_floor}（绝对 {args.min_context_tokens}/窗口占比 {ccr_window_share:.0%}；token 压力升级全量档）')
        return reasons, 'full'
    # 无损档最小可摘录量（对齐 governor 的 minShadowTokens）：可摘录量不到无损前移门槛
    # （全量门槛的一半，见 mid_chars）时，摘录收益只有几个百分点（实测 6 条 10.9K chars
    # 收益 6%），不值得写 sidecar + 改 transcript 的开销；等攒够再压。
    # 窗口变小预压例外：那是为避免装不下，允许先压。
    if not low_hit and not other_pressure_hit and not getattr(args, 'preemptive', False):
        if mid_hit and not share_hit:
            reasons = [f'无损前移档可摘录量 {output_tokens} tokens < 上下文 {min_share:.0%}（{chars_to_tokens(total_chars * min_share)} tokens），等攒够再压']
        return [], None
    if other_pressure_hit and not low_hit:
        reasons.append(f'仅 token 压力命中（{args.context_tokens} >= 有效门槛 {effective_floor}，绝对 {args.min_context_tokens}/窗口占比 {ccr_window_share:.0%}），'
                       f'可丢弃 developer 进度/reasoning {discardable_chars} chars 达上下文 {min_share/4:.0%}，只清理可丢弃项')
        return reasons, 'discard'
    # 仅低档命中（token 压力或无损前移）。分档延迟：上一轮已是无损档、且本轮没有新的 mid 命中，
    # 不升级到全量档，让低档先起作用，观察下一轮。
    if isinstance(state, dict) and state.get('last_tier') == 'ccr' and not low_hit and not getattr(args, 'preemptive', False):
        return [], None
    if mid_hit:
        reasons.append(f'无损前移档：未治理 {output_count} 条 / {output_tokens} tokens 达全量门槛的 {mid_ratio:.0%}')
    if pressure_hit and not low_hit:
        reasons.append(f'仅 token 压力命中（{args.context_tokens} >= 有效门槛 {effective_floor}，绝对 {args.min_context_tokens}/窗口占比 {ccr_window_share:.0%}），本轮走无损档，不删除条目')
    return reasons, 'ccr'


def is_user_item(item):
    if not isinstance(item, dict):
        return False
    if item.get('type') == 'message' and item.get('role') == 'user':
        return True
    return item.get('role') == 'user' and isinstance(item.get('content'), (list, str, dict))


def is_assistant_conclusion(item):
    if not isinstance(item, dict):
        return False
    if item.get('role') not in (None, 'assistant'):
        return False
    typ = item.get('type')
    if typ in ('function_call', 'function_call_output', 'reasoning'):
        return False
    if typ == 'message':
        return True
    content = item.get('content')
    return isinstance(content, (str, list, dict)) and bool(content)


def strip_context_block(text):
    if not isinstance(text, str) or '<context>' not in text:
        return text, False
    start = text.find('<context>')
    end = text.find('</context>', start)
    if start == -1 or end == -1:
        return text, False
    replacement = (text[:start] + text[end + len('</context>'):]).strip()
    return replacement, True


def trim_user_context(item):
    changed = False
    content = item.get('content')
    if isinstance(content, list):
        new_content = []
        for part in content:
            if isinstance(part, dict) and part.get('type') in ('text', 'input_text', 'output_text'):
                text, did = strip_context_block(part.get('text'))
                if did:
                    changed = True
                    if not text:
                        continue
                    part['text'] = text
            new_content.append(part)
        if changed:
            item['content'] = new_content
    elif isinstance(content, str):
        text, changed = strip_context_block(content)
        if changed:
            item['content'] = text
    for key in ('text', 'summary'):
        if key in item:
            text, did = strip_context_block(item[key])
            if did:
                changed = True
                item[key] = text
    return changed


def is_developer_progress(item):
    """可丢弃的 developer 进度消息：harness 自动注入的进度/上下文用量提示。

    必须排除检查点快照（context_compaction_snapshot）：它的正文里会出现
    "context tokens ..." 这类文本，用宽泛的 'context ' in blob 会把它误判成
    进度消息而删掉——等于删掉刚写入的工作记忆摘要。
    """
    if not isinstance(item, dict):
        return False
    if item.get('type') != 'message' and item.get('role') != 'developer':
        return False
    if item.get('role') != 'developer':
        return False
    text = item_text(item)
    if 'context_compaction_snapshot' in text or text.lstrip().startswith(('{', '## ')):
        return False
    if is_internal_checkpoint(item):
        return False
    return '[harness]' in text or 'context tokens' in text


def compact_data(data, args, transcript_path=None):
    items = data['items']
    content_chars_before = sum(item_context_chars(item) for item in items)
    if transcript_path is not None:
        args._transcript_path = str(transcript_path)
    pending = set()
    for item in items:
        if not isinstance(item, dict):
            continue
        if item.get('type') == 'function_call' and item.get('call_id'):
            pending.add(item['call_id'])
        elif item.get('type') == 'function_call_output' and item.get('call_id'):
            pending.discard(item['call_id'])
    if pending and not args.force:
        return None, f'末尾有未返回的工具调用：{len(pending)}'
    counts = count_types(items)
    output_ids = set()
    call_order = []
    call_names = {}
    for item in items:
        if not isinstance(item, dict):
            continue
        if item.get('type') == 'function_call_output' and item.get('call_id'):
            output_ids.add(item['call_id'])
        elif item.get('type') == 'function_call' and item.get('call_id'):
            call_id = item['call_id']
            name = item.get('name', '')
            if not name and isinstance(item.get('function'), dict):
                name = item['function'].get('name', '')
            call_order.append(call_id)
            call_names[call_id] = name
    paired_call_ids = [cid for cid in call_order if cid in output_ids]
    keep_recent = max(0, args.keep_recent_tool_pairs)
    recent_tool_ids = set(paired_call_ids[-keep_recent:]) if keep_recent else set()
    protected = protected_tool_names(getattr(args, 'protected_tools', ''))
    protected_ids = {cid for cid, name in call_names.items() if name in protected and cid in output_ids}
    excluded_ids = recent_tool_ids | protected_ids
    reasons, tier = should_compact(items, counts, args, excluded_ids)
    # 观测：名义可压量（未扣最近保留对/小输出等），用于对比触发时的名义份额与实际写回收益
    _obs_out_count, _obs_out_chars = governable_output_stats(items, set(), _keep_small_chars(args), _doc_exempt_max_tokens(args))
    _obs_args_count, _obs_args_chars = governable_args_stats(items, set(), _keep_small_chars(args))
    _obs_nominal_chars = _obs_out_chars + _obs_args_chars
    _obs_total_chars = sum(item_context_chars(item) for item in items)
    _obs_nominal_tokens = chars_to_tokens(_obs_out_chars + _obs_args_chars)
    _obs_total_tokens = chars_to_tokens(_obs_total_chars)
    _obs_share = _obs_nominal_chars / _obs_total_chars if _obs_total_chars else 0.0
    if not args.force and not reasons:
        return None, '未达到自动修剪门槛'
    ccr_only = tier == 'ccr'
    discard_only = tier == 'discard'

    sidecar_ids = set()
    existing_sidecar_ids = set()
    small_ids = set()
    doc_exempt_ids = set()
    dup_target: dict[str, str] = {}
    # 观测：被裁剪/摘录输出的形状分布，供后续判断哪类内容回取价值高（不改任何触发/保留逻辑）
    obs_shape_counts: dict[str, int] = {}
    obs_action_counts: dict[str, int] = {}
    seen_payloads: dict[str, str] = {}
    new_sidecars = []
    if not discard_only and not getattr(args, 'no_sidecar', False) and transcript_path is not None:
        for item in items:
            if not isinstance(item, dict) or item.get('type') != 'function_call_output':
                continue
            call_id = item.get('call_id')
            if not call_id or call_id in recent_tool_ids:
                continue
            payload = output_payload(item)
            if is_doc_exempt_output(payload, _doc_exempt_max_tokens(args)):
                doc_exempt_ids.add(call_id)
            elif len(payload) <= _keep_small_chars(args):
                small_ids.add(call_id)
            elif '[完整工具输出已保存：' in payload:
                existing_sidecar_ids.add(call_id)
            elif len(payload) > _keep_small_chars(args):
                digest = hashlib.sha1(payload.encode('utf-8', 'replace')).hexdigest()
                first = seen_payloads.get(digest)
                if first is not None:
                    dup_target[call_id] = first
                else:
                    seen_payloads[digest] = call_id
                    sidecar_ids.add(call_id)
                    kind = content_kind(payload)
                    obs_shape_counts[kind] = obs_shape_counts.get(kind, 0) + 1
    obs_action_counts['sidecar'] = len(sidecar_ids)
    obs_action_counts['dedup'] = len(dup_target)
    obs_action_counts['small'] = len(small_ids)
    obs_action_counts['doc_exempt'] = len(doc_exempt_ids)
    obs_action_counts['args_shrunk'] = 0
    retained_output_ids = sidecar_ids | existing_sidecar_ids | small_ids | doc_exempt_ids | set(dup_target)

    keep_ids = set()
    for item in items:
        if is_user_item(item) or is_assistant_conclusion(item) or is_internal_checkpoint(item):
            keep_ids.add(id(item))
    tail_start = None
    for index, item in enumerate(items):
        if is_user_item(item):
            tail_start = index
    tail_protected = 0
    if tail_start is not None:
        tail_end = len(items)
        for index in range(tail_start + 1, len(items)):
            item = items[index]
            if isinstance(item, dict) and item.get('type') in ('function_call', 'function_call_output'):
                tail_end = index
                break
        for item in items[tail_start:tail_end]:
            keep_ids.add(id(item))
            tail_protected += 1

    kept = []
    pointer_by_call: dict[str, str] = {}
    deduped = 0
    removed_calls = set()
    removed_outputs = set()
    removed_other = 0
    sidecared = 0
    args_shrunk = 0
    for index, item in enumerate(items):
        if not isinstance(item, dict):
            kept.append(item)
            continue
        if id(item) in keep_ids:
            if is_user_item(item):
                trim_user_context(item)
                if has_trigger_marker([item]):
                    continue
            kept.append(item)
            continue
        typ = item.get('type')
        if typ in ('function_call', 'function_call_output') and item.get('call_id') in recent_tool_ids:
            kept.append(item)
            continue
        if typ == 'function_call':
            call_id = item.get('call_id') or item.get('id')
            if call_id in protected_ids:
                kept.append(item)
                continue
            if call_id in retained_output_ids or ccr_only:
                if not discard_only and shrink_call_arguments(item, index, transcript_path, args, new_sidecars):
                    args_shrunk += 1
                    obs_action_counts['args_shrunk'] += 1
                kept.append(item)
                continue
            if discard_only:
                kept.append(item)
                continue
            removed_calls.add(call_id)
            continue
        if typ == 'function_call_output':
            call_id = item.get('call_id')
            if call_id in protected_ids:
                kept.append(item)
                continue
            if call_id in existing_sidecar_ids:
                kept.append(item)
                continue
            if call_id in dup_target:
                first = dup_target[call_id]
                pointer = pointer_by_call.get(first, '')
                if getattr(args, 'apply', False) and pointer:
                    set_output_payload(item, f'[与 {first} 的输出完全相同：{pointer}；如需原文请按指针回读]')
                    deduped += 1
                kept.append(item)
                continue
            if call_id in sidecar_ids:
                payload = output_payload(item)
                if getattr(args, 'apply', False):
                    pointer = write_tool_sidecar(transcript_path, index, call_id, payload)
                    new_sidecars.append(str(transcript_path.parent / pointer))
                else:
                    pointer = 'tool_sidecars/（dry-run 未写盘）'
                pointer_by_call[call_id] = pointer
                keep_tokens = max(getattr(args, 'keep_min_tokens', KEEP_MIN_TOKENS), int(getattr(args, 'min_tool_output_tokens', 9362) * getattr(args, 'keep_ratio_of_threshold', KEEP_RATIO_OF_THRESHOLD)))
                keep_chars = tokens_to_chars(keep_tokens)
                set_output_payload(item, excerpt_with_pointer(payload, keep_chars, pointer))
                kept.append(item)
                sidecared += 1
                continue
            if call_id in small_ids or call_id in doc_exempt_ids:
                kept.append(item)
                continue
            if ccr_only or discard_only:
                kept.append(item)
                continue
            removed_outputs.add(call_id)
            continue
        if typ == 'reasoning' or is_developer_progress(item):
            if ccr_only:
                kept.append(item)
                continue
            removed_other += 1
            continue
        kept.append(item)

    if removed_calls != removed_outputs:
        print('错误：function_call 与 function_call_output 的 call_id 不成对，拒绝写回', file=sys.stderr)
        print(f"未配对 call: {sorted(removed_calls - removed_outputs, key=str)}", file=sys.stderr)
        print(f"未配对 output: {sorted(removed_outputs - removed_calls, key=str)}", file=sys.stderr)
        raise SystemExit(4)
    if not args.force and len(kept) >= len(items) and sidecared == 0 and deduped == 0 and args_shrunk == 0:
        return None, '修剪未减少条目'

    data['items'] = kept
    return {
        'items_before': len(items),
        'items_after': len(kept),
        'counts_before': counts,
        'counts_after': count_types(kept),
        'removed_calls': len(removed_calls),
        'removed_outputs': len(removed_outputs),
        'removed_other': removed_other,
        'sidecared': sidecared,
        'args_shrunk': args_shrunk,
        'deduped': deduped,
        'kept_small': len(small_ids),
        'doc_exempt': len(doc_exempt_ids),
        'protected_tail': tail_protected,
        'new_sidecars': new_sidecars,
        'reasons': reasons or ['force'],
        'tier': tier or 'full',
        'governable_output_chars_after': (governable_output_stats(kept, excluded_ids, _keep_small_chars(args), _doc_exempt_max_tokens(args))[1]
                                          + governable_args_stats(kept, excluded_ids, _keep_small_chars(args))[1]),
        'content_chars_before': content_chars_before,
        'content_chars_after': sum(item_context_chars(item) for item in kept),
        '_obs_share': _obs_share,
        '_obs_nominal_chars': _obs_nominal_chars,
        '_obs_total_chars': _obs_total_chars,
        '_obs_nominal_tokens': _obs_nominal_tokens,
        '_obs_total_tokens': _obs_total_tokens,
        '_obs_min_context_share': getattr(args, 'min_context_share', 0.05),
        '_obs_shape_counts': obs_shape_counts,
        '_obs_action_counts': obs_action_counts,
    }, None


def _record_governance_observation(path, args, result, reduction, threshold, decision):
    """把治理触发/收益观测写成 JSONL；任何失败都不影响治理流程。"""
    try:
        p = Path(path)
        obs_path = p.parent / 'governance-observations.jsonl'
        rec = {
            'ts': time.time(),
            'session': p.parent.name,
            'tier': result.get('tier', 'full'),
            'reasons': result.get('reasons', []),
            'nominal_chars': result.get('_obs_nominal_chars', 0),
            'total_chars': result.get('_obs_total_chars', 0),
            'nominal_tokens': result.get('_obs_nominal_tokens', 0),
            'total_tokens': result.get('_obs_total_tokens', 0),
            'nominal_share': round(result.get('_obs_share', 0.0), 6),
            'min_context_share': result.get('_obs_min_context_share', 0.05),
            'shape_counts': result.get('_obs_shape_counts', {}),
            'action_counts': result.get('_obs_action_counts', {}),
            'realized_reduction': round(reduction, 6),
            'min_reduction_ratio': round(threshold, 6),
            'base_min_reduction_ratio': round(getattr(args, 'min_reduction_ratio', 0.05), 6),
            'apply': bool(getattr(args, 'apply', False)),
            'decision': decision,
        }
        with obs_path.open('a', encoding='utf-8') as f:
            f.write(json.dumps(rec, ensure_ascii=False) + '\n')
    except Exception:
        pass


def do_compact(path, args, standalone=True):
    signature = transcript_signature(path)
    data = load_transcript(path)
    before_bytes = path.stat().st_size
    result, skip = compact_data(data, args, path)
    if result is None:
        print(f'compact: 无需修剪：{skip}')
        if standalone and not args.force:
            return 3
        return 0
    print(f"compact: 原因: {', '.join(result['reasons'])}")
    print(f"compact: 档位: {result.get('tier', 'full')}")
    print(f"compact: items: {result['items_before']} -> {result['items_after']}")
    print(f"compact: 移除: function_call={result['removed_calls']} function_call_output={result['removed_outputs']} 其他={result['removed_other']}")
    print(f"compact: 保留最近工具对={max(0, args.keep_recent_tool_pairs)}")
    print(f"compact: sidecar 摘录={result.get('sidecared', 0)} 参数压缩={result.get('args_shrunk', 0)} 去重={result.get('deduped', 0)} 小输出保留={result.get('kept_small', 0)} 文档豁免={result.get('doc_exempt', 0)}")
    print(f"compact: 尾部原文保护={result.get('protected_tail', 0)}")
    chars_before = result.get('content_chars_before') or 0
    chars_after = result.get('content_chars_after') or 0
    reduction = 1 - (chars_after / chars_before) if chars_before else 0
    print(f'compact: 内容收益={reduction:.1%}')
    min_reduction = args.min_reduction_ratio
    if result.get('tier') == 'discard':
        # discard 档的触发门槛就是「可丢弃项占上下文 min_share/4」，收益门槛必须与之一致，
        # 否则占 2%-5% 的可丢弃项会被 5% 内容收益门槛拦下——删了又不写回，白干。
        min_reduction = min(min_reduction, getattr(args, 'min_context_share', 0.05) / 4)
    below = (not args.force and not getattr(args, 'emergency', False)
             and reduction < min_reduction)
    _record_governance_observation(path, args, result, reduction, min_reduction,
                                   'below_threshold' if below else 'would_apply')
    if below:
        for sidecar in result.get('new_sidecars', []):
            try:
                Path(sidecar).unlink()
            except OSError:
                pass
        print(f'compact: 无需修剪：内容收益 {reduction:.1%} < 门槛 {min_reduction:.0%}')
        return 3 if standalone else 0
    if not args.apply:
        print('dry-run：未写回；加 --apply 生效')
        return 0
    _record_governance_observation(path, args, result, reduction, min_reduction, 'applied')
    if transcript_signature(path) != signature:
        for sidecar in result.get('new_sidecars', []):
            try:
                Path(sidecar).unlink()
            except OSError:
                pass
        print('compact: 放弃写回：治理期间 transcript 已被追加（检测到排队/插入消息）')
        return 3
    backup = write_data(path, data)
    after_bytes = path.stat().st_size
    compressed_tokens = args.context_tokens
    if compressed_tokens is not None and chars_before > 0:
        compressed_tokens = max(1, int(compressed_tokens * chars_after / chars_before))
    save_growth_state(state_file_path(path, args), result.get('governable_output_chars_after', 0), compressed_tokens,
                   getattr(args, 'window_tokens', None), result.get('tier'), session_model_name(path))
    check = load_transcript(path)
    print(f"compact: 已回读确认 items={len(check['items'])}")
    print(f'备份: {backup}')
    print(f'文件字节: {before_bytes} -> {after_bytes}')
    return 0


def do_digest(path, args, standalone=True):
    """大上下文全量摘要：旧区原文归档到文件后移除，只留最近 N 轮与检查点。

    触发条件由调用方（post_turn）判定：context 达高水位且可压量占比极低。
    本函数做安全校验 + 归档 + 有界保留，避免不可逆丢失。
    """
    signature = transcript_signature(path)
    data = load_transcript(path)
    items = data['items']
    before_bytes = path.stat().st_size
    # 末尾未返回工具调用时拒绝（与 compact 同保护）
    pending = set()
    for it in items:
        if not isinstance(it, dict):
            continue
        if it.get('type') == 'function_call' and it.get('call_id'):
            pending.add(it['call_id'])
        elif it.get('type') == 'function_call_output' and it.get('call_id'):
            pending.discard(it['call_id'])
    force = getattr(args, 'force', False)
    if pending and not force:
        print('digest: 末尾有未返回工具调用，拒绝', file=sys.stderr)
        return 4
    # 找最后一条 user 消息作为切点：其后的尾部原文全部保留
    cut = None
    for i, it in enumerate(items):
        if is_user_item(it):
            cut = i
    keep_recent = max(1, getattr(args, 'keep_recent_pairs', 6))
    # 从最后一次 user 往前数 keep_recent 对工具调用/输出
    call_ids_order = []
    for it in items:
        if isinstance(it, dict) and it.get('type') == 'function_call' and it.get('call_id'):
            call_ids_order.append(it['call_id'])
    recent_ids = set(call_ids_order[-keep_recent:]) if call_ids_order else set()

    # 保留：最后一条 user 起的尾部、检查点、以及最近 N 对工具调用的完整上下文。
    # 用「最后一次 user 的位置」往前反推 N 个 user 轮作为保留边界，避免只留工具骨架丢掉推理链。
    user_positions = [i for i, it in enumerate(items) if is_user_item(it)]
    keep_from = user_positions[-min(len(user_positions), keep_recent + 1)] if user_positions else max(0, len(items) - keep_recent * 6)
    keep = []
    archived = []
    for i, it in enumerate(items):
        if not isinstance(it, dict):
            keep.append(it); continue
        if is_internal_checkpoint(it):
            keep.append(it); continue
        if i >= keep_from:
            keep.append(it); continue
        archived.append(it)
    if not archived:
        print('digest: 无可归档条目')
        return 3
    # 归档原文到文件（无损）
    archive_path = path.parent / 'digests' / f'{path.stem}.{int(time.time())}.json'
    if getattr(args, 'apply', False):
        archive_path.parent.mkdir(parents=True, exist_ok=True)
        archive_path.write_text(json.dumps({'items': archived}, ensure_ascii=False))
    data['items'] = keep
    if getattr(args, 'apply', False):
        if transcript_signature(path) != signature:
            print('digest: 放弃写回：治理期间 transcript 已被追加')
            return 3
        backup = write_data(path, data)
        save_growth_state(state_file_path(path, args), 0,
                          getattr(args, 'context_tokens', None), None, 'digest', session_model_name(path))
        print(f'digest: items {len(items)} -> {len(keep)} 归档 {len(archived)}')
        print(f'digest: 归档文件 {archive_path.relative_to(path.parent)}')
        print(f'digest: 备份 {backup}')
    else:
        print(f'digest: dry-run items {len(items)} -> {len(keep)} 归档 {len(archived)}')
    return 0


def do_verify(path, section_title):
    data = load_transcript(path)
    counts = count_types(data['items'])
    print(f"verify: items={len(data['items'])} counts={counts}")
    if section_title:
        marker = section_marker(section_title)
        found = any(marker in item_text(i) for i in data['items'] if isinstance(i, dict))
        print(f'verify: section {marker} ' + ('已存在' if found else '未找到'))
        return 0 if found else 4
    return 0


def main():
    args = parse_args()
    path = resolve_path(args)
    if args.command == 'summary':
        return do_summary(path, args, read_body(args))
    if args.command == 'compact':
        return do_compact(path, args)
    if args.command == 'digest':
        return do_digest(path, args)
    if args.command == 'verify':
        return do_verify(path, args.section_title)
    if args.command == 'cycle':
        body = read_body(args)
        rc = do_summary(path, args, body, standalone=False)
        if rc != 0:
            return rc
        compact_rc = do_compact(path, args, standalone=False)
        if compact_rc != 0:
            return compact_rc
        if args.apply:
            return do_verify(path, args.section_title)
        print('cycle dry-run：未写回；verify 在 --apply 后执行')
        return 0
    return 2


if __name__ == '__main__':
    raise SystemExit(main())
