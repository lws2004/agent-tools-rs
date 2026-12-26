#!/usr/bin/env node
// 记忆写入一次到位(2026-10-21 沉淀): 正文 → 落点判定 → 按判定写入 → 回读, 一条命令走完。
// 存在理由: agent 此前把「查落点规则 → 查脚本用法 → 跑判定 → 写入」拆成多轮工具调用;
// 规则与参数本就固定, 拆开只是白费往返。本脚本把它封成一次调用。
//
// 用法:
//   ov-write.mjs --file <正文.md> --title "<事件标题>" [--kind events] [--repo <peers 段>]
//                [--candidate '<uri>|<摘要>']... [--dry-run] [--wait]
//
// 同步/异步(2026-10-27 实测定档, 默认异步):
//   默认**不加 --wait**: 内容同步落盘(可立即 read/grep/find), 向量与摘要转后台队列构建。
//   实测代价对比(20 路并发写同一 URI):
//     不加 --wait → 0.23s, 触发锁重试 7 次, 失败 0
//     加   --wait → 0.65s, 触发锁重试 11 次, 失败 0
//   即异步写入快约 3 倍、锁冲突少约 36%(锁提前释放)。注意**异步不等于免冲突**, 重试仍在兜底。
//   需要 --wait(强一致)的三种场合:
//     1. 写完立刻要**语义**检索(靠向量相似度而非关键词命中)
//     2. 写完马上 merge 并入既有条目, 需确认旧内容已就位
//     3. 写完即重启服务或做全库重建(queued 状态可能来不及落向量)
//
// 判定分支(落点判定 memory_route.py 的输出):
//   new      → 新建 <kind>/YYYY/MM/DD/<标题>.md 并回读
//   merge    → 打印应并入的既有 URI; **不自动覆盖**既有结论, 由调用方决定怎么改
//   curator  → 交人工(退出码 2)
//
// 落点判定读同一份 GIT_OPS 之外的记忆专用口径; 写入豁免 irreversible_gate 门控(用户 2026-09-21 授权)。
import { readFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROUTE = "/Users/lanws/.agents/skills/typed-decide/scripts/memory_route.py";
// 写入一律经 ov-write-retry.mjs: 服务端 content_write.py 的路径锁 timeout_secs=0.0,
// 抢不到锁立即 409(code=CONFLICT, conflict_type=path_busy, retryable=true), 单次裸调用命中率不低。
// 本脚本与 retry 脚本同在 skill 的 scripts/ 下, 按自身目录推导, 不钉用户技能根路径。
const RETRY_WRITER = join(dirname(fileURLToPath(import.meta.url)), "ov-write-retry.mjs");

// NEW 分支 URI 计算（原 ov-route.py 内联, 2026-12-19）：
// 仅为字符串拼装, 不必跨进程起 python; 三分支与旧脚本逐字对齐。
function newUri(kind, title, scope, repo) {
  if (!title) throw new Error("missing --title");
  if (/\s/.test(title)) throw new Error("title must not contain whitespace: " + JSON.stringify(title));
  const d = new Date();
  const ymd = [d.getFullYear(), String(d.getMonth()+1).padStart(2,"0"), String(d.getDate()).padStart(2,"0")].join("/");
  if (scope === "repo") {
    if (!repo) throw new Error("missing --repo for scope=repo");
    return "viking://user/default/peers/" + repo + "/memories/" + kind + "/" + ymd + "/" + title + ".md";
  }
  if (scope === "agent") return "viking://agent/memories/" + kind + "/" + ymd + "/" + title + ".md";
  return "viking://user/default/memories/" + kind + "/" + ymd + "/" + title + ".md";
}


const USAGE = "用法: ovm write --file <正文.md> --title <标题> [--kind events] [--scope user|repo] [--repo <名>] [--candidate '<uri>|<摘要>'] [--dry-run] [--wait]";

const opt = { file: "", title: "", kind: "events", scope: "user", repo: "", dry: false, wait: false, candidates: [] };
const argv = process.argv.slice(2);
for (let i = 0; i < argv.length; i += 1) {
  const a = argv[i];
  if (a === "--file") opt.file = argv[++i];
  else if (a === "--title") opt.title = argv[++i];
  else if (a === "--kind") opt.kind = argv[++i];
  else if (a === "--scope") opt.scope = argv[++i];
  else if (a === "--repo") opt.repo = argv[++i];
  else if (a === "--candidate") opt.candidates.push(argv[++i]);
  else if (a === "--dry-run") opt.dry = true;
  else if (a === "--wait" || a === "--sync") opt.wait = true;
  else if (a === "--help" || a === "-h") { console.log(USAGE); process.exit(0); }
  else { console.error("未知参数: " + a); process.exit(2); }
}
if (!opt.file || !opt.title) {
  console.error(USAGE);
  process.exit(2);
}

const body = readFileSync(opt.file, "utf8");
const routeArgs = ["--new", body, "--json"];
for (const c of opt.candidates) routeArgs.push("--candidate", c);

let verdict;
try {
  verdict = JSON.parse(execFileSync("python3", [ROUTE, ...routeArgs], { encoding: "utf8" }));
} catch (e) {
  console.error("落点判定失败:\n" + String(e.stdout || "") + String(e.stderr || ""));
  process.exit(3);
}
console.log("[落点判定] action=" + verdict.action + " | " + (verdict.why || ""));

if (verdict.action === "new") {
  let uri;
  try {
    uri = newUri(opt.kind, opt.title, opt.scope, opt.repo);
  } catch (e) {
    console.error("URI 计算失败: " + String(e.message || e));
    process.exit(3);
  }
  console.log("[将新建] " + uri + "  (通道 viking)");
  if (opt.dry) { process.exit(0); }
  const writeArgs = ["node", RETRY_WRITER, uri, "--from-file", opt.file, "--mode", "create"];
  if (opt.wait) writeArgs.push("--wait");
  execFileSync(writeArgs[0], writeArgs.slice(1), { stdio: "inherit" });
  console.log("[回读] " + uri);
  console.log(execFileSync("ov", ["read", uri], { encoding: "utf8" }).split("\n").slice(0, 6).join("\n"));
  process.exit(0);
}

if (verdict.action === "merge") {
  const cands = verdict.candidates || [];
  console.log("[应并入] " + (cands[verdict.position] || cands[0] || "(判定未给出目标)"));
  console.log("并入请显式执行: node scripts/ov-write-retry.mjs <uri> --from-file <正文.md> --mode replace  (要强一致再补 --wait)");
  console.log("脚本不自动改写既有条目 —— 覆盖既有结论要先看清楚。");
  process.exit(0);
}

console.error("[交人工] 落点判定为 curator: " + (verdict.why || ""));
process.exit(2);
