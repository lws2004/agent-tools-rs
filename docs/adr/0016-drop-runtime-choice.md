# 0016: 移除顺手内联 Python 改道与 ctx-route 有界管道误伤

状态: Accepted
日期: 2026-12-26

## 背景

本会话 6 次 pre_bash 拦截中，1 次来自 `hook-runtime-choice` 的「顺手内联 Python 改道 bun」，
5 次来自 `hook-ctx-route`。逐条复核：

- Python 改道：拦的是 `python3 - <<'PY'` 做精确文本替换，符合纪律但收益有限。
  ADR 0007 的全库回放显示 16,280 条 bash 中真实拦截仅 11 次、集中在 3 个会话，
  改道省 14.2ms 却要重想重跑一轮；且 Python 内联本身已被 `hook-ctx-route`
  的 `py_verdict` / `ts_guard` 覆盖，改道并不增加输出保护。
- `curl -s --max-time 2 http://127.0.0.1:10300/v1/systemone/health | head -c 300` 被拦：
  `lib.rs::reason_for` 中 `curl_wget_match && !is_safe_curl_wget` 在 `NARROWING` 之前判定，
  而 `is_safe_curl_wget` 只认「静默 + 重定向落文件」，不认 `| head` 管道收窄。
  输出已硬有界却被当成无界，提示语还建议「只提取需要的字段」，自相矛盾。
- `nl -ba README.md | sed -n '44,65p' | head -30` 被拦：`NARROWING` 只认 `| head/tail/less/more`、
  `| wc`、`| jq` 等，不认 `| sed -n 'A,Bp'` 行范围。

## 决策

1. `atools hook pre-bash` 只保留 `hook_ctx_route::verdict`，移除 `hook_runtime_choice::verdict` 调用；
   `atools hook runtime-choice` 单入口与 `scripts/diff-runtime-choice.py` 保留为诊断/回归用途，不进活跃链。
2. `lib.rs::reason_for` 的 curl 判定先检查 `NARROWING` 命中：已由 `| head` 等收窄的 curl/wget 段放行；
   保留无收窄裸 curl 与 `-o -` / `-v` 等拦截。
3. `NARROWING` 增加 `\|\s*sed\s+-n\s+[0-9]+(?:,[0-9]+)?p\b`，识别行范围收窄。
4. 纪律 SSOT 删除「顺手脚本默认 bun 跑 .ts」的强制改道，改为按任务选运行时；
   `hook-ctx-route` 对内联脚本的无界输出护栏不变（Python/Bun/Node 同口径）。

## 后果

- 活跃 pre-bash 少一次无效改道拦截，Python/Bun 内联仍受输出无界护栏保护；
- 有界 curl 管道与 `sed -n` 行范围放行，减少与实际输出量不符的误拦；
- `scripts/diff-ctx-route.py` 新增 3 条 ALLOW 用例（157 条）；`scripts/diff-hooks.py` 更新 pre-bash 断言；
- `./scripts/check.sh` 全量门禁通过。
