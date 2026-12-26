#!/bin/bash
# OpenViking 记忆链路健康检查
# SSOT: <skill-directory>/SKILL.md
# 用法: bash <skill-directory>/scripts/ov-check.sh
set -u
case "${1:-}" in
  -h|--help) sed -n '2,4p' "$0"; exit 0 ;;
esac
OV="http://127.0.0.1:1933"
LLM="http://127.0.0.1:4000"
fail=0

echo "== 0) 版本 =="
uv tool list 2>/dev/null | grep -i '^openviking' || echo "  [warn] uv tool 未列出 openviking"

echo "== 1) launchd 服务 =="
for s in com.openviking.server com.lanws.litellm-proxy; do
  if launchctl list | grep -q "$s"; then echo "  [ok] $s"; else echo "  [FAIL] $s 未注册"; fail=1; fi
done

echo "== 2) OpenViking health =="
h=$(curl -s --max-time 8 -X POST "$OV/mcp" -H 'Content-Type: application/json' \
  -H 'Accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"ov-check","version":"1.0"}}}' 2>/dev/null)
if echo "$h" | grep -q '"name": *"openviking"'; then
  echo "  [ok] MCP 端点响应: $(echo "$h" | grep -o '"version": *"[^"]*"' | head -1)"
else
  echo "  [FAIL] MCP 端点无响应(检查 1933 端口/服务日志 ~/.openviking/logs/)"; fail=1
fi

echo "== 3) 网关三条模型链路 =="
eval "$(/Users/lanws/.local/bin/ga-keys export)" 2>/dev/null
K="${LITELLM_MASTER_KEY:-}"
if [ -z "$K" ]; then echo "  [FAIL] ga-keys 未取到 LITELLM_MASTER_KEY"; fail=1; fi

emb=$(curl -s --max-time 30 -X POST "$LLM/v1/embeddings" -H "Authorization: Bearer $K" \
  -H 'Content-Type: application/json' -d '{"model":"mlx-community_bge-m3-mlx-8bit","input":["健康检查"]}' 2>/dev/null)
if echo "$emb" | grep -q '"embedding"'; then echo "  [ok] embedding  mlx-community_bge-m3-mlx-8bit"; else echo "  [FAIL] embedding 链路"; fail=1; fi

rr=$(curl -s --max-time 30 -X POST "$LLM/v1/rerank" -H "Authorization: Bearer $K" \
  -H 'Content-Type: application/json' -d '{"model":"local/jina-reranker-v3.5","query":"记忆","documents":["a","b"]}' 2>/dev/null)
if echo "$rr" | grep -q 'relevance_score'; then echo "  [ok] rerank     local/jina-reranker-v3.5"; else echo "  [FAIL] rerank 链路"; fail=1; fi

chat=$(curl -s --max-time 60 -X POST "$LLM/v1/chat/completions" -H "Authorization: Bearer $K" \
  -H 'Content-Type: application/json' -d '{"model":"local/qwen4-35b","reasoning_effort":"none","messages":[{"role":"user","content":"ok"}],"max_tokens":8}' 2>/dev/null)
if echo "$chat" | grep -q '"choices"'; then echo "  [ok] vlm        local/qwen4-35b"; else echo "  [FAIL] vlm 链路"; fail=1; fi


echo "== 4) oMLX 显存占用(应只有 embedding/rerank 常驻) =="
curl -s --max-time 6 -H 'Authorization: Bearer 180180' http://127.0.0.1:8010/v1/models/status 2>/dev/null | python3 -c "
import sys, json
try:
    d = json.load(sys.stdin)
except Exception:
    print('  [skip] oMLX 状态不可读'); raise SystemExit
print('  已加载:', [m['id'] for m in d['models'] if m.get('loaded')])
print('  占用: %.2f GB' % (d.get('current_model_memory', 0)/1073741824))
"

echo
if [ "$fail" -eq 0 ]; then echo "结论: 全部通过"; else echo "结论: 有失败项(见上)"; fi
exit "$fail"
