//! hook-ctx-route — Freehand pre_bash hook: 把可能造成上下文洪水的 Bash 命令路由到 context-mode。
//!
//! 替代已退役的 context-mode/route.py（见 ADR 0008）：契约：
//!   - pre_bash hook 从 stdin 读 JSON 事件；exit 0 放行，exit 2 拦截（stderr 为模型可见建议）
//!   - --check COMMAND 直接判定一条命令（打印 ALLOW / BLOCK: ...，exit 0）
//!   - 仅高置信只读、输出无界的命令才拦；写操作、精确搜索、管道/重定向、范围读取放行

mod ledger;
pub mod observe;
mod py_verdict;
mod scripts;
mod ts_guard;

use at_core::{pathutil, re, shlex};
use fancy_regex::Regex;
use ledger::{ledger_verdict, policy, script_allows, shape_probe_allow};
use scripts::{
    ast_clears_wrapped, cd_target_for, curl_wget_match, find_block_reason, grep_block_reason,
    heredoc_body, is_safe_curl_wget, is_small_file_dump, lang_of, leading_cwd, mask_quoted,
    safe_find_segment, safe_grep_segment, script_risk, segments, INLINE_SCRIPT,
};
use shell_compat::{
    find_has_path, has_meta_option, FIND_LONG_WITH_ARG, FIND_SEMANTIC_DIFF_FLAGS,
    FIND_SHORT_WITH_ARG, FIND_UNSUPPORTED_HELP_FLAGS, GREP_LONG_WITH_ARG, GREP_SHORT_WITH_ARG,
    GREP_UNSAFE_SHORT, GREP_UNSUPPORTED_HELP_FLAGS,
};
use std::sync::LazyLock;

pub const CTX_CMD: &str = "fhctx";
pub const PH_CTX: &str = "⟦CTX⟧";

pub const USAGE: &str = "用法: atools fh hook ctx-route [--check COMMAND] [--session SESSION]

作为 Freehand pre_bash 钩子时从 stdin 读 JSON 事件；
--check COMMAND 直接判定一条命令，便于人工验证。

退出码:
  0  命令可运行，或打印 --check 判定结果
  1  参数错误
  2  命令应改走 ⟦CTX⟧（stderr 为模型可见的改写建议）
";

static BLOCKED_HTTP: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        re::compile(r"\bfetch\s*\("),
        re::compile(r"\brequests\.(get|post|put)\s*\("),
        re::compile(r"\bhttp\.(get|request)\s*\("),
    ]
});

/// 默认策略：未知命令放行；只有已知噪声命令族被拦。
static FLOOD_COMMAND: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        re::compile(r"^(npm|pnpm|yarn|bun)\s+(run\s+)?(test|tests|lint|typecheck|coverage)\b"),
        re::compile(
            r"^(jest|vitest|mocha|ava|pytest|tox|nose|go\s+test|cargo\s+(test|check|clippy)|mvn|gradle|make|eslint|ruff|mypy|flake8)\b",
        ),
        re::compile(r"^(cat|bat|nl|tac|xxd|od|strings|wc)\b"),
        re::compile(r"^(tree|du|df)\b"),
        re::compile(r"^(journalctl|dmesg|log\s+show|syslog)\b"),
        re::compile(
            r"^git\s+(log|diff|show|blame|shortlog|reflog|whatchanged|describe|ls-files|ls-tree|grep)\b",
        ),
        re::compile(r"^(psql|mysql|sqlite3|mongosh|redis-cli|clickhouse-client)\b"),
        re::compile(
            r"^(gh|aws|gcloud|az|kubectl|helm|terraform|docker|docker-compose|podman|nerdctl|fly|flyctl|heroku|wrangler|vault|doctl|vercel|netlify)\b",
        ),
        re::compile(r"^(dig|nslookup|host|traceroute|netstat|ss|lsof|nmap|ping)\b"),
    ]
});

static LEGACY_SEARCH_TOOLS: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"^\s*(?:/[^\s|;&]*/)?(grep|egrep|fgrep)\b"));
static FIND_HEAD: LazyLock<Regex> = LazyLock::new(|| re::compile(r"^\s*find(?:\s|$)"));
static ABS_FIND: LazyLock<Regex> = LazyLock::new(|| re::compile(r"(?:^|\s)/usr/bin/find(?:\s|$)"));

/// 流式/跟随命令永不自行结束、输出无界；必须在 NARROWING/PRECISE 白名单之前判定。
static STREAM_FOLLOW: LazyLock<Regex> = LazyLock::new(|| {
    re::compile(
        r"^(?:tail\s+(?:[^\s-]|-(?!f\b)[^\s]|\s)*-[a-zA-Z]*f\b|journalctl\s+(?:[^\s-]|-(?!f\b)[^\s]|\s)*-f\b|dmesg\s+-w\b)",
    )
});
/// 聚合计数/汇总输出：输出量由参数个数或固定摘要决定，不随目标体积线性膨胀。
static AGGREGATE_CMDS: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"^du\s+-s(?:h)?\b|^df\s+-h\b"));
static GIT_SUMMARY_FLAGS: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"--(?:stat|shortstat|numstat|summary)\b"));
static GIT_BOUNDED_STATUS: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"^git\s+diff\b[^|]*(?:--check|--quiet|-q\b|--exit-code)\b"));
static GIT_SHOW_DIFF: LazyLock<Regex> = LazyLock::new(|| re::compile(r"^git\s+(?:show|diff)\b"));
static BOUNDED_COMMANDS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        re::compile(r"^git\s+describe\b"),
        re::compile(r"^ping\s+(?:[^\s|]+\s+)*-c\s+\d+\b"),
        re::compile(r"^dig\s+(?:[^\s|]+\s+)*\+short\b"),
        re::compile(r"^git\s+ls-files\b[^|]*\s--\s+\S+"),
    ]
});
static NARROWING: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        re::compile(r"\|\s*(head|tail|less|more)\b"),
        re::compile(r"\|\s*sed\s+-n\s+[0-9]+(?:,[0-9]+)?p\b"),
        re::compile(r"\|\s*wc\b[^|]*$"),
        re::compile(r"(--jq|--query|\|\s*jq)\b(?!.*?(?:content|body|base64|tostring|@json))"),
        re::compile(r"(^|\s|&&|;)\s*wc\s+-[lwc]"),
        re::compile(r"(^|[^>])>\s*[^\s|&]+"),
        re::compile(r">>\s*[^\s|&]+"),
        re::compile(r"^git\s+\S+(?:\s+\S+)*\s--\s+(?:\S+)?(\s|$)"),
        re::compile(r"(^|\s)(-n|--lines|line)\s+\d+(?::\d+)?(\s|$)"),
        re::compile(r"(^|\s)-\d+(?::\d+)?(\s|$)"),
        re::compile(
            r"(^|\s)(--max-count|--max-results|--limit|max_count|max_results|limit)=\d+(\s|$)",
        ),
        re::compile(r"^(git\s+status|git\s+diff\s+--stat)\b"),
        re::compile(r"^(npm|pnpm|yarn|bun)\s+view\b"),
    ]
});
static PRECISE_COMMAND: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        re::compile(r"^(rg|ripgrep|ag|ack|grep|egrep|fgrep|fd)\b"),
        re::compile(r"^(head|tail|sed|awk|cut|sort|uniq|jq|yq)\b[^|]*\s+/?[\w.\/-]+(\s|$)"),
        re::compile(
            r"^(cat|bat)\b[^|]*\s+\.?/?(?:README|readme|LICENSE|license|CHANGELOG|changelog)[\w.\/-]*(\s|$)",
        ),
        re::compile(r"^git\s+log\s+--oneline\s+-\d+\b"),
    ]
});

static BAK_PAT: LazyLock<Regex> = LazyLock::new(|| re::compile(r"(?i)\.bak(?:\.|$)"));
static DBG_NAME: LazyLock<Regex> = LazyLock::new(|| {
    re::compile(
        r"(?i)(?:^|/)(?:debug_|test_|verify_|fix_|probe_|check_|adversarial_|rewrite_|integrate_)[^/]*\.(?:py|sh|txt|mjs|js)$",
    )
});
static WRITE_TARGET: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"(?:\btee\s+|(?:>|>>)\s*|(?:\b(?:cp|mv)\s+\S+\s+))([^\s;|&]+)"));
static CURL_WGET_WORD: LazyLock<Regex> = LazyLock::new(|| re::compile(r"(?i)\bcurl\b|\bwget\b"));
static GIT_LOG_HEAD: LazyLock<Regex> = LazyLock::new(|| re::compile(r"^git\s+log\b"));
static GIT_HISTORY: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"^git\s+(diff|show|blame|shortlog|reflog|whatchanged)\b"));
static TREE_DU_DF: LazyLock<Regex> = LazyLock::new(|| re::compile(r"^(tree|du|df)\b"));
static GIT_HISTORY_ANY: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"^git\s+(log|diff|show|blame|shortlog|reflog|whatchanged)\b"));
static LOG_STREAM: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"^(journalctl|dmesg|log\s+show|syslog)\b"));
static NET_CHECK: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"^(dig|nslookup|host|traceroute|netstat|ss|lsof|nmap|ping)\b"));
static EVAL_HEAD: LazyLock<Regex> = LazyLock::new(|| re::compile(r"^eval\s+"));
static SHELL_C_HEAD: LazyLock<Regex> =
    LazyLock::new(|| re::compile(r"^(?:bash|sh|zsh|fish|ash|ksh)\s+-[a-z]*c\s+"));

/// 等价于 `str.isidentifier()`（POSIX/Unicode 近似）。
fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_alphanumeric() || c == '_')
}

fn is_native_passthrough_segment(segment: &str) -> bool {
    let tokens = match shlex::split(segment) {
        Ok(t) => t,
        Err(_) => return false,
    };
    let mut i = 0usize;
    while i < tokens.len() {
        let tok = &tokens[i];
        if tok == "command" || tok == "time" {
            i += 1;
            continue;
        }
        if let Some(idx) = tok.find('=') {
            let head = &tok[..idx];
            if is_identifier(head) {
                i += 1;
                continue;
            }
        }
        break;
    }
    if i >= tokens.len() {
        return false;
    }
    let rest = &tokens[i..];
    let name = pathutil::basename(&rest[0]);
    if name == "find" {
        if has_meta_option(rest, FIND_LONG_WITH_ARG, FIND_SHORT_WITH_ARG, "") {
            return true;
        }
        if rest[1..]
            .iter()
            .any(|t| FIND_UNSUPPORTED_HELP_FLAGS.contains(&t.as_str()))
        {
            return true;
        }
        if !find_has_path(rest) {
            return true;
        }
        if rest[1..]
            .iter()
            .any(|t| FIND_SEMANTIC_DIFF_FLAGS.contains(&t.as_str()))
        {
            return true;
        }
    } else if matches!(name.as_str(), "grep" | "egrep" | "fgrep") {
        if has_meta_option(
            rest,
            GREP_LONG_WITH_ARG,
            GREP_SHORT_WITH_ARG,
            GREP_UNSAFE_SHORT,
        ) {
            return true;
        }
        if rest[1..]
            .iter()
            .any(|t| GREP_UNSUPPORTED_HELP_FLAGS.contains(&t.as_str()))
        {
            return true;
        }
    } else {
        return false;
    }
    rest[1..].iter().any(|t| t.starts_with("--") && t != "--")
}

fn is_inline_script_flooding(segment: &str) -> bool {
    let caps = match re::captures(&INLINE_SCRIPT, segment) {
        Some(c) => c,
        None => return false,
    };
    let Some(m) = caps.get(0) else { return false };
    let interp = caps.get(1).map(|c| c.as_str()).unwrap_or("");
    let body = &segment[m.end()..];
    if script_risk(body, None, lang_of(interp)).is_none() {
        return false;
    }
    !ast_clears_wrapped(body, None, lang_of(interp))
}

pub fn is_flooding(segment: &str, cwd: Option<&str>, session: Option<&str>) -> bool {
    // --help/--version 输出有界且交回原生，先放行（避免被下面的兼容层判定拦下）。
    if is_native_passthrough_segment(segment) {
        return false;
    }
    // find 在会话中由 find-to-bfs 兼容层改写为 bfs；安全场景放行。
    if re::is_match(&FIND_HEAD, segment) || re::is_match(&ABS_FIND, segment) {
        return !safe_find_segment(segment);
    }
    if re::is_match(&STREAM_FOLLOW, segment) {
        return true;
    }
    if re::is_match(&AGGREGATE_CMDS, segment) {
        return false;
    }
    if re::is_match(&GIT_BOUNDED_STATUS, segment) {
        return false;
    }
    if BOUNDED_COMMANDS.iter().any(|p| re::is_match(p, segment)) {
        return false;
    }
    if re::is_match(&GIT_SHOW_DIFF, segment) && re::is_match(&GIT_SUMMARY_FLAGS, segment) {
        return false;
    }
    if re::is_match(&LEGACY_SEARCH_TOOLS, segment) {
        return !safe_grep_segment(segment);
    }
    if NARROWING.iter().any(|p| re::is_match(p, segment)) {
        return false;
    }
    if PRECISE_COMMAND.iter().any(|p| re::is_match(p, segment)) {
        return false;
    }
    if is_small_file_dump(segment, cwd) {
        return false;
    }
    if is_inline_script_flooding(segment) {
        return !script_allows(segment, session);
    }
    if FLOOD_COMMAND.iter().any(|p| re::is_match(p, segment)) {
        // 普通命令族：台账三态 + 独立试探；实测小放行 / 大拦截 / 无样本试探。
        if let Some(v) = ledger_verdict(segment) {
            return !v;
        }
        return !shape_probe_allow(segment, session, policy().3);
    }
    false
}

/// 给一条精简、可直接复制的 fhctx 改写建议。⟦CTX⟧ 会在出口替换成真实路径。
pub fn suggestion_for(segment: &str) -> String {
    let first_line = segment.split('\n').next().unwrap_or("").trim();
    let first = first_line.replace('\'', "'\"'\"'");
    if re::is_match(&LEGACY_SEARCH_TOOLS, segment) {
        return grep_block_reason(segment);
    }
    if re::is_match(&FIND_HEAD, segment) {
        return find_block_reason(segment);
    }
    if re::is_match(&CURL_WGET_WORD, segment) {
        return format!(
            "读网页正文用 web-tools fetch / webfetch；仅 API/JSON/协议控制用 curl：⟦CTX⟧ exec '{}' '只提取需要的字段'",
            first
        );
    }
    if re::is_match(&GIT_LOG_HEAD, segment) {
        return format!("⟦CTX⟧ exec '{} -n 20' '列出关键信息'", first);
    }
    if re::is_match(&GIT_HISTORY, segment) {
        return format!("⟦CTX⟧ exec '{} | head -200' '提取相关内容'", first);
    }
    if re::is_match(&FLOOD_COMMAND[2], segment) {
        return format!("⟦CTX⟧ exec '{} | head -200' '提取相关内容'", first);
    }
    if re::is_match(&FLOOD_COMMAND[0], segment) || re::is_match(&FLOOD_COMMAND[1], segment) {
        return format!("⟦CTX⟧ exec '{}' '只列失败和错误'", first);
    }
    if re::is_match(&TREE_DU_DF, segment) {
        return format!("⟦CTX⟧ exec '{} | head -100' '概括结果'", first);
    }
    if re::is_match(&FLOOD_COMMAND[6], segment) || re::is_match(&FLOOD_COMMAND[7], segment) {
        return format!("⟦CTX⟧ exec '{} --limit 20' '回答问题'", first);
    }
    format!("⟦CTX⟧ exec '{}' '只输出答案'", first)
}

pub fn flood_category(segment: &str) -> &'static str {
    if re::is_match(&GIT_HISTORY_ANY, segment) {
        return "git 历史输出";
    }
    if re::is_match(&FLOOD_COMMAND[2], segment) {
        return "文件全文输出";
    }
    if re::is_match(&FLOOD_COMMAND[3], segment) {
        return "目录遍历";
    }
    if re::is_match(&LOG_STREAM, segment) {
        return "日志流";
    }
    if re::is_match(&FLOOD_COMMAND[0], segment) || re::is_match(&FLOOD_COMMAND[1], segment) {
        return "测试/检查结果";
    }
    if re::is_match(&FLOOD_COMMAND[6], segment) {
        return "查询结果集";
    }
    if re::is_match(&FLOOD_COMMAND[7], segment) {
        return "云/容器列表";
    }
    if re::is_match(&NET_CHECK, segment) {
        return "网络检查输出";
    }
    "命令输出"
}

pub fn shell_payload(segment: &str) -> Option<String> {
    let m = match re::captures(&EVAL_HEAD, segment).and_then(|c| c.get(0).map(|m| m.end())) {
        Some(end) => end,
        None => re::captures(&SHELL_C_HEAD, segment)?.get(0)?.end(),
    };
    let mut payload = segment[m..].trim().to_string();
    let chars: Vec<char> = payload.chars().collect();
    if chars.len() >= 2
        && chars[0] == chars[chars.len() - 1]
        && (chars[0] == '\'' || chars[0] == '"')
    {
        payload = chars[1..chars.len() - 1].iter().collect();
    }
    Some(payload)
}

fn under_git_worktree(path: &str) -> bool {
    let abs = pathutil::abspath(path, None);
    let mut d = pathutil::dirname(&abs);
    for _ in 0..32 {
        if std::path::Path::new(&format!("{}/.git", d)).exists() {
            return true;
        }
        let nd = pathutil::dirname(&d);
        if nd == d {
            break;
        }
        d = nd;
    }
    false
}

fn heredoc_delimiter(body: &str) -> &'static str {
    let delimiters = ["PY", "PY_CTX", "PY_CTX_2", "PY_CTX_3"];
    let used: Vec<String> = body.lines().map(|l| l.trim().to_string()).collect();
    for d in delimiters {
        if !used.iter().any(|u| u == d) {
            return d;
        }
    }
    "PY_CTX"
}

/// 把原脚本改成一条可复制的 ⟦CTX⟧ 命令。
pub fn fhctx_rewrite(body: &str, language: &str) -> String {
    let mut stripped = body.trim().to_string();
    let chars: Vec<char> = stripped.chars().collect();
    if chars.len() >= 2
        && chars[0] == chars[chars.len() - 1]
        && (chars[0] == '\'' || chars[0] == '"')
    {
        let inner: String = chars[1..chars.len() - 1].iter().collect();
        if matches!(language, "python" | "javascript" | "typescript") && inner.contains('\n') {
            stripped = inner;
        }
    }
    if !stripped.contains('\n') && language == "shell" {
        let mut code = stripped.replace('\'', "'\"'\"'");
        if code.chars().count() > 200 {
            code = code.chars().take(200).collect::<String>() + "…";
        }
        return format!("⟦CTX⟧ exec '{}' '只输出答案'", code);
    }
    let lang = if language == "python" {
        "python"
    } else {
        language
    };
    let mut prefix = format!("⟦CTX⟧ exec -l {} '只输出答案' <<'PY' ... PY", lang);
    if stripped.contains('\n') && lang == "python" {
        let delim = heredoc_delimiter(&stripped);
        prefix = format!(
            "⟦CTX⟧ exec -l python '只输出答案' <<'{}'\n{}\n{}",
            delim, stripped, delim
        );
    }
    prefix
}

/// 对 cat/head/tail/less/more 的目标做 8 字节魔数探测，禁止把可执行文件/归档等二进制直接打印进上下文。
/// 只拦「未限长且无管道/重定向」的无界输出；带管道或重定向时输出已被下游消化，放行。
static BINARY_DUMP: LazyLock<Regex> = LazyLock::new(|| {
    re::compile(r#"(?m)(?:^|[|;&]\s*|\b\(\s*)(?:cat|head|tail|less|more)\s+((?:[^\s|;&<>()"']+))"#)
});

fn binary_dump_reason(command: &str, cwd: &str) -> Option<String> {
    use std::io::Read;
    for (segment, sep) in shell_compat::split_segments(command) {
        // 后接管道时输出由下游消化；段内重定向时写入文件，均不直进上下文。
        let masked = shell_compat::strip_quoted(&segment);
        if sep.contains('|') || masked.contains('>') || masked.contains('<') {
            continue;
        }
        let Some(caps) = re::captures(&BINARY_DUMP, &masked) else {
            continue;
        };
        let raw = caps.get(1)?.as_str();
        let target = raw.trim_matches(|c| c == '"' || c == '\'');
        if target.is_empty() || target.starts_with('-') {
            continue;
        }
        let mut path = pathutil::expanduser(target);
        if !pathutil::isabs(&path) {
            path = pathutil::join(cwd, &path);
        }
        if !std::fs::metadata(&path).is_ok_and(|m| m.is_file()) {
            continue; // 设备/管道/FIFO 由既有 flooding 规则处理，不按二进制文件判
        }
        let file = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(_) => continue,
        };
        let mut buf = [0u8; 8];
        let n = match file.take(8).read(&mut buf) {
            Ok(n) => n,
            Err(_) => continue,
        };
        let head = &buf[..n];
        let is_binary = head.starts_with(b"\x7fELF")
            || head.starts_with(b"\xfe\xed\xfa\xce")
            || head.starts_with(b"\xfe\xed\xfa\xcf")
            || head.starts_with(b"\xcf\xfa\xed\xfe")
            || head.starts_with(b"\xce\xfa\xed\xfe")
            || head.starts_with(b"PK\x03\x04")
            || head.starts_with(b"\x1f\x8b")
            || head.starts_with(b"BZh")
            || head.starts_with(b"\xfd7zXZ\x00")
            || head.contains(&0);
        if is_binary {
            return Some(format!(
                "二进制文件内容无界（{}），禁止直接打印；先 file 判断类型，用 strings/xxd 限长查看，不可用再用 ⟦CTX⟧ exec",
                pathutil::basename(&path)
            ));
        }
    }
    None
}

pub fn reason_for(command: &str, depth: usize, session: Option<&str>) -> Option<String> {
    if depth > 4 {
        return None;
    }
    // 绝对路径 find 是兼容层的显式绕过通道，直接拦截（fail-safe）。
    if re::is_match(&ABS_FIND, command) {
        return Some(format!(
            "find 绝对路径绕过兼容层，请改用 bfs 并收窄输出；不可用再用 {} exec",
            PH_CTX
        ));
    }
    // -- 纪律机械护栏(仅拦写入目标, 不碰读取/查看) --
    let fh = format!("{}/.freehand", pathutil::home());
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| ".".to_string());
    if let Some(r) = write_target_reason(command, &cwd, &fh) {
        return Some(r);
    }
    // 二进制文件直读护栏：先于 flooding 判定，避免 Mach-O/ELF 等进入上下文。
    if let Some(r) = binary_dump_reason(command, &cwd) {
        return Some(r);
    }
    if let Some(r) = inline_script_reason(command, session) {
        return Some(r);
    }
    if let Some(r) = heredoc_reason(command, session) {
        return Some(r);
    }
    let masked = mask_quoted(command);
    for pattern in BLOCKED_HTTP.iter() {
        if re::is_match(pattern, &masked) {
            return Some(
                "网络响应体无界（读网页正文用 web-tools fetch / webfetch，仅 API/JSON/协议控制才用 curl）。⟦CTX⟧ exec 'curl ...' '只提取需要的字段'".to_string(),
            );
        }
    }
    segment_reason(command, depth, session)
}

/// 纪律护栏：.bak 备份（仅 git 工作区内）与 ~/.freehand 下的调试脚本落点。
fn write_target_reason(command: &str, cwd: &str, fh: &str) -> Option<String> {
    for caps in re::captures_iter(&WRITE_TARGET, command) {
        let target = match caps.get(1) {
            Some(m) => m.as_str(),
            None => continue,
        };
        let mut t = target.trim_matches(|c| c == '"' || c == '\'').to_string();
        t = pathutil::expanduser(&t);
        // .bak 规则: 仅当目标处于 git 工作区内才拦(那里历史由 git 承接)
        if re::is_match(&BAK_PAT, &pathutil::basename(&t)) {
            let abs = if pathutil::isabs(&t) {
                t.clone()
            } else {
                pathutil::join(cwd, &t)
            };
            if under_git_worktree(&abs) {
                return Some(
                    "纪律: 禁止生成 .bak 备份, 历史由 git 承接; 回滚用 git commit/revert"
                        .to_string(),
                );
            }
        }
        if !pathutil::isabs(&t) {
            t = pathutil::join(cwd, &t);
        }
        if (t.starts_with(&format!("{}/", fh)) || t == fh) && re::is_match(&DBG_NAME, &t) {
            return Some(
                "纪律: 调试/验证脚本须落 /tmp/<topic>/, 不落 ~/.freehand; 用完当轮删除".to_string(),
            );
        }
    }
    None
}

/// 内联脚本护栏：含无界风险的脚本给出改道建议。
fn inline_script_reason(command: &str, session: Option<&str>) -> Option<String> {
    let caps = re::captures(&INLINE_SCRIPT, command)?;
    let m = caps.get(0)?;
    let interp = caps.get(1).map(|c| c.as_str()).unwrap_or("");
    let body = &command[m.end()..];
    let lcwd = leading_cwd(command);
    let mut risk = script_risk(body, lcwd.as_deref(), lang_of(interp));
    if risk.is_some() && ast_clears_wrapped(body, lcwd.as_deref(), lang_of(interp)) {
        risk = None;
    }
    let r = risk.filter(|_| !script_allows(command, session))?;
    Some(format!(
        "内联脚本含{}，输出无界。{}",
        r,
        fhctx_rewrite(body, lang_of(interp).unwrap_or("shell"))
    ))
}

/// heredoc 脚本护栏。
fn heredoc_reason(command: &str, session: Option<&str>) -> Option<String> {
    let body = heredoc_body(command)?;
    let lcwd = leading_cwd(command);
    let risk = script_risk(&body, lcwd.as_deref(), None)?;
    if script_allows(command, session) {
        return None;
    }
    Some(format!(
        "stdin 脚本含{}，输出无界。{}",
        risk,
        fhctx_rewrite(&body, "python")
    ))
}

/// 逐段检查：cd 追踪、嵌套 shell payload、curl/wget 与 flooding 判定。
fn segment_reason(command: &str, depth: usize, session: Option<&str>) -> Option<String> {
    let mut cwd_opt: Option<String> = None;
    for segment in segments(command) {
        if let Some(next_cwd) = cd_target_for(&segment, cwd_opt.as_deref()) {
            cwd_opt = Some(next_cwd);
        }
        if let Some(payload) = shell_payload(&segment) {
            if let Some(nested) = reason_for(&payload, depth + 1, session) {
                return Some(nested);
            }
        }
        let bounded_pipe = NARROWING.iter().any(|p| re::is_match(p, &segment));
        if curl_wget_match(&segment) && !bounded_pipe && !is_safe_curl_wget(&segment) {
            return Some(format!("网络响应体无界。{}", suggestion_for(&segment)));
        }
        if is_flooding(&segment, cwd_opt.as_deref(), session) {
            let sample: String = segment
                .split('\n')
                .next()
                .unwrap_or("")
                .chars()
                .take(120)
                .collect();
            let category = flood_category(&segment);
            let hint = if sample.is_empty() {
                String::new()
            } else {
                format!("（触发段: {}）", sample)
            };
            return Some(format!(
                "{}，输出无界。{}{}",
                category,
                hint,
                suggestion_for(&segment)
            ));
        }
    }
    None
}

fn event_from_stdin() -> (String, Option<String>) {
    let mut raw = String::new();
    if std::io::Read::read_to_string(&mut std::io::stdin(), &mut raw).is_err() {
        return (String::new(), None);
    }
    let ev: serde_json::Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return (String::new(), None),
    };
    let obj = match ev.as_object() {
        Some(o) => o,
        None => return (String::new(), None),
    };
    let command = obj
        .get("command")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let session = obj
        .get("session")
        .and_then(|v| v.as_str())
        .filter(|s| pathutil::valid_session_id(s))
        .map(|s| s.to_string());
    (command, session)
}

pub fn run(args: &[String]) -> i32 {
    let mut check: Option<String> = None;
    let mut session: Option<String> = None;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                print!("{}", USAGE);
                return 0;
            }
            "--check" => {
                if i + 1 >= args.len() {
                    eprintln!("ctx-route: error: argument --check: expected one argument");
                    return 2;
                }
                check = Some(args[i + 1].clone());
                i += 2;
            }
            "--session" => {
                if i + 1 >= args.len() {
                    eprintln!("ctx-route: error: argument --session: expected one argument");
                    return 2;
                }
                let sid = &args[i + 1];
                if !pathutil::valid_session_id(sid) {
                    eprintln!("ctx-route: error: invalid session id {sid:?}");
                    return 2;
                }
                session = Some(sid.clone());
                i += 2;
            }
            other => {
                eprintln!("ctx-route: error: unrecognized arguments: {}", other);
                return 2;
            }
        }
    }
    let is_check = check.is_some();
    let (command, session) = if let Some(c) = check {
        (c, session)
    } else {
        event_from_stdin()
    };
    if command.trim().is_empty() {
        return 0;
    }
    // --check 是人工只读判定，不写真实会话台账/试探计数。
    let session = if is_check { None } else { session.as_deref() };
    match verdict(&command, session) {
        None => {
            if is_check {
                println!("ALLOW");
            }
            0
        }
        Some(r) => {
            if is_check {
                println!("BLOCK: {}", r);
                0
            } else {
                eprintln!("{}", r);
                2
            }
        }
    }
}

/// hook 判定：给定命令与会话，返回模型可见的拦截理由（已把占位符替换为 fhctx）。
/// 合并入口（atools fh hook pre-bash）与 `run()` 共用，保证台账/试探语义一致。
pub fn verdict(command: &str, session: Option<&str>) -> Option<String> {
    if command.trim().is_empty() {
        return None;
    }
    reason_for(command, 0, session).map(|r| r.replace(PH_CTX, CTX_CMD))
}
