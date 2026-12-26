#!/usr/bin/env node
// 记忆写入健壮通道(2026-10-27 沉淀): 带退避重试的 ov write 包装。
//
// 存在理由(实测证据, 2026-10-27 18:45–18:54):
//   服务端 content_write.py:2605 用 pathlock_acquire_exact() 的默认 timeout_secs=0.0 —— 抢不到路径锁
//   就**立即**抛 ResourceBusyError, 不等待、不排队, HTTP 409。同一批文件的 9 次写入在 10 分钟内
//   全部 409, 而服务端同时刻的持锁任务在跑 300 秒级锁等待 —— 单次裸调用命中锁的概率很高。
//   服务端在 409 响应里已经明确标注 "retryable":true, 但 ov CLI 只会以退出码 1 收场。
//
// 实测对照(12 路并发写同一 URI):
//   裸调用     → 3/12 失败(exit 1, code=CONFLICT, conflict_type=path_busy)
//   本脚本重试 → 12/12 成功, 多数第 1 次即成功, 最差第 4 次
//
// 用法:
//   ov-write-retry.mjs <uri> --content <text>|--from-file <path> --mode <create|replace|append> [--wait]
//   ov-write-retry.mjs <uri> --from-file <path> --mode create --wait --retries 8 --json
//
// 语义约定:
//   - **默认异步**(不给 --wait): 内容同步落盘, 向量/摘要转后台队列。实测比 --wait 快约 3 倍
//     (0.23s vs 0.65s), 锁冲突少约 36%(20 路并发: 重试 7 次 vs 11 次)。写完仍可立即 read/grep/find。
//   - --wait(强一致)仅在这三种场合需要: ①写完立刻要**语义**检索 ②马上 merge 并入既有条目
//     ③写完即重启服务或全库重建(queued 状态的向量可能来不及落)。
//   - 异步**不等于免冲突**: 20 路并发下异步仍有 7 次命中 path_busy, 重试是必需的兜底。
//   - 2026-12-26 (v0.5.9+): replace 默认 CAS 条件写 —— 先 ov read --with-meta -o json
//     取 meta.timestamp_version, 再写时带 --expected-timestamp-version; 版本冲突时重新读最新版本
//     并按退避重试, 防并发改写互相静默覆盖。create/append 不加 CAS。
//   - 仅对 conflict_type=path_busy / timestamp_version_mismatch / retryable=true 重试
//     (其余错误立即透传, 不掩盖真问题)
//   - 指数退避 0.2s → 上限 3.2s, 默认 6 次; 全部耗尽才失败(exit 1 并打印服务端原文)
//   - --mode create 遇到已存在文件时服务端报 INVALID, 属确定性失败, 不重试
import { execFile } from "node:child_process";
import { readFileSync } from "node:fs";

const USAGE = "用法: ovm replace <uri> --content <text>|--from-file <path> --mode <create|replace|append> [--wait] [--retries N] [--json]";

const argv = process.argv.slice(2);
const opt = { uri: "", content: "", fromFile: "", mode: "create", wait: false, json: false, cas: true, retries: 6, baseDelay: 200 };
const positional = [];
for (let i = 0; i < argv.length; i += 1) {
  const a = argv[i];
  if (a === "--content") opt.content = argv[++i];
  else if (a === "--from-file") opt.fromFile = argv[++i];
  else if (a === "--mode") opt.mode = argv[++i];
  else if (a === "--wait") opt.wait = true;
  else if (a === "--json") opt.json = true;
  else if (a === "--retries") opt.retries = Number(argv[++i]);
  else if (a === "--base-delay") opt.baseDelay = Number(argv[++i]);
  else if (a === "--no-cas") opt.cas = false;
  else if (a === "--help" || a === "-h") { console.log(USAGE); process.exit(0); }
  else if (a.startsWith("-")) { console.error("未知参数: " + a); process.exit(2); }
  else positional.push(a);
}
opt.uri = positional[0] || "";
if (!opt.uri || (!opt.content && !opt.fromFile)) {
  console.error(USAGE);
  process.exit(2);
}
if (opt.content && opt.fromFile) { console.error("--content 与 --from-file 只能二选一"); process.exit(2); }

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function runOv(expectedVersion) {
  const args = ["write", opt.uri, "-o", "json"];
  if (opt.fromFile) args.push("--from-file", opt.fromFile);
  else args.push("--content", opt.content);
  args.push("--mode", opt.mode);
  if (opt.wait) args.push("--wait");
  if (expectedVersion !== null && expectedVersion !== undefined) {
    args.push("--expected-timestamp-version", String(expectedVersion));
  }
  return new Promise((resolve) => {
    execFile("ov", args, { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 }, (err, stdout, stderr) => {
      resolve({ code: err ? err.code ?? 1 : 0, stdout: stdout || "", stderr: stderr || "" });
    });
  });
}

// 只在「可重试的锁冲突」上重试: 服务端在 details.conflict_type 里给了明确判据。
// 坑(2026-10-27 实测): ov 成功时 JSON 走 stdout, **409 冲突 JSON 走 stderr** ——
// 只解析 stdout 会把可重试冲突误判成不可重试, 实测 12 路并发因此 5 次误报失败。
function combined(res) {
  return (res.stdout || "") + "\n" + (res.stderr || "");
}
function isOk(res) {
  return /"ok"\s*:\s*true/.test(combined(res));
}
function isRetryable(res) {
  const text = combined(res);
  if (/"conflict_type"\s*:\s*"timestamp_version_mismatch"/.test(text)) return true;
  if (/"conflict_type"\s*:\s*"path_busy"/.test(text)) return true;
  if (/"retryable"\s*:\s*true/.test(text)) return true;
  if (/resource is busy/.test(text)) return true;
  return false;
}

function readVersion() {
  return new Promise((resolve) => {
    execFile("ov", ["read", opt.uri, "--with-meta", "-o", "json"],
      { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 }, (err, stdout) => {
        if (err) { resolve(null); return; }
        try {
          const j = JSON.parse(stdout.trim());
          const v = j?.result?.meta?.timestamp_version;
          resolve(typeof v === "number" || typeof v === "string" ? v : null);
        } catch { resolve(null); }
      });
  });
}

const useCas = opt.cas && opt.mode === "replace";
let delay = opt.baseDelay;
for (let attempt = 1; attempt <= opt.retries; attempt += 1) {
  let expectedVersion = null;
  if (useCas) {
    expectedVersion = await readVersion();
    if (expectedVersion === null) {
      console.error("[CAS 预读失败] " + opt.uri + " (回退为无 CAS 写入)");
    }
  }
  const res = await runOv(expectedVersion);
  const text = combined(res);
  if (isOk(res)) {
    if (opt.json) process.stdout.write(res.stdout || res.stderr);
    else {
      console.log("[写入成功] " + opt.uri + " (第 " + attempt + " 次尝试)");
      try {
        const j = JSON.parse((res.stdout || res.stderr).trim());
        const r = j.result || {};
        console.log("  written_bytes=" + r.written_bytes + " vector_status=" + r.vector_status + " overview_status=" + r.overview_status);
      } catch { process.stdout.write(res.stdout); }
    }
    process.exit(0);
  }
  if (!isRetryable(res)) {
    console.error("[写入失败·不可重试] " + opt.uri);
    console.error(combined(res).slice(0, 1200));
    process.exit(1);
  }
  const isCas = /"conflict_type"\s*:\s*"timestamp_version_mismatch"/.test(text);
  if (attempt === opt.retries) {
    console.error("[写入失败·重试耗尽] " + opt.uri + " 共 " + opt.retries + " 次全部 " + (isCas ? "CAS 版本冲突/锁冲突" : "path_busy"));
    console.error(combined(res).slice(0, 800));
    process.exit(1);
  }
  const wait = Math.min(delay, 3200);
  const label = /"conflict_type"\s*:\s*"timestamp_version_mismatch"/.test(text) ? "CAS timestamp_version_mismatch" : "path_busy";
  console.error("[冲突] 第 " + attempt + "/" + opt.retries + " 次命中 " + label + ", " + wait + "ms 后重试 (" + opt.uri + ")");
  await sleep(wait);
  delay *= 2;
}
