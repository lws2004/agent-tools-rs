#!/usr/bin/env bun
// ov-recall.mjs — 记忆检索的裁剪封装(走 ov CLI / OpenViking REST, 与 MCP 面同源同序)
// SSOT: <skill-directory>/SKILL.md
// 用法: bun ov-recall.mjs "<query>" [-n 8] [-u viking://…] [-L 0,1,2] [--min-score 0.35] [-a] [--json]
//
// 为什么存在(2026-10-21 实测, limit=8): 裸 `ov find -o json` 约 30 KB, MCP `find` 约 58.7 KB(全量进上下文, 约 15K token),
// 本脚本裁成 "score + uri (+ 摘要)" 清单仅 2.4 KB —— 比 MCP 小 24 倍。需要全文时再 `ov read` 目标 uri。
// 通道定位: DSH 侧 2026-10-20 起不走 MCP, 读检索一律走本脚本; 写入用 `ov write`; 需要 MCP 独有能力(如 remember)时才临时启用 MCP。

import { execFileSync } from "node:child_process";

const argv = process.argv.slice(2);
const opts = { n: 8, uri: "", level: "", minScore: "", abstract: false, json: false, full: false };
const rest = [];
for (let i = 0; i < argv.length; i++) {
  const a = argv[i];
  if (a === "-n" || a === "--limit") opts.n = argv[++i];
  else if (a === "-u" || a === "--uri") opts.uri = argv[++i];
  else if (a === "-L" || a === "--level") opts.level = argv[++i];
  else if (a === "--min-score" || a === "-t") opts.minScore = argv[++i];
  else if (a === "-a" || a === "--abstract") opts.abstract = true;
  else if (a === "--json") opts.json = true;
  else if (a === "-h" || a === "--help") { console.error("用法: bun ov-recall.mjs \"<query>\" [-n 8] [-u viking://…] [-L 0,1,2] [--min-score 0.35] [-a] [--json]"); process.exit(0); }
  else rest.push(a);
}
const query = rest.join(" ").trim();
if (!query) { console.error("缺少查询词。用法: bun ov-recall.mjs \"<query>\" [-n 8] [-a] [--json]"); process.exit(2); }

const args = ["find", query, "-n", String(opts.n), "-o", "json"];
if (opts.uri) args.push("-u", opts.uri);
if (opts.level) args.push("-L", opts.level);
if (opts.minScore) args.push("-t", String(opts.minScore));

let raw = "";
const t0 = Date.now();
try {
  raw = execFileSync("ov", args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
} catch (e) {
  console.error("[ov-recall] ov CLI 调用失败: " + (e && e.message ? e.message : String(e)));
  console.error("[ov-recall] 先跑 bash <skill-directory>/scripts/ov-check.sh 确认服务在跑。");
  process.exit(1);
}
const ms = Date.now() - t0;

// ov 会在 JSON 前打一行 "cmd: ov find ...", 从第一个 { 起解析。
const brace = raw.indexOf("{");
if (brace < 0) { console.error("[ov-recall] 未在输出中找到 JSON。原始输出前 300 字:\n" + raw.slice(0, 300)); process.exit(1); }
let data;
try { data = JSON.parse(raw.slice(brace)); }
catch (e) { console.error("[ov-recall] JSON 解析失败: " + e.message); process.exit(1); }

const result = (data && data.result) || {};
const items = [];
for (const v of Object.values(result)) if (Array.isArray(v)) for (const it of v) items.push(it);
items.sort((a, b) => (b.score || 0) - (a.score || 0));

const shortUri = (u) => String(u || "").replace("viking://user/default/", "");
const oneLine = (s, n) => String(s == null ? "" : s).replace(/\s+/g, " ").trim().slice(0, n);

if (opts.json) {
  console.log(JSON.stringify({ query, ms, count: items.length, hits: items.map((it) => ({ score: Number((it.score || 0).toFixed(4)), uri: it.uri, level: it.level, context_type: it.context_type })) }, null, 1));
} else {
  const lines = [];
  if (!items.length) lines.push("(无命中: " + query + " / " + ms + "ms) 可降低 --min-score 或换措辞");
  for (const it of items) {
    lines.push("[" + (it.score || 0).toFixed(3) + "] " + shortUri(it.uri) + (it.level != null ? " (L" + it.level + ")" : ""));
    if (opts.abstract) lines.push("        " + oneLine(it.abstract, 160));
  }
  const body = lines.join("\n");
  console.log(body);
  console.log("-- " + items.length + " 条 / " + ms + "ms / " + Buffer.byteLength(body, "utf8") + " 字节");
}
