//! 参数解析与帮助文本：等价 govern.py 与 post_turn.py 的 argparse 契约。

/// govern 子命令。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    Summary,
    Compact,
    Cycle,
    Digest,
    Verify,
}

impl Cmd {
    pub fn name(self) -> &'static str {
        match self {
            Cmd::Summary => "summary",
            Cmd::Compact => "compact",
            Cmd::Cycle => "cycle",
            Cmd::Digest => "digest",
            Cmd::Verify => "verify",
        }
    }
}

/// govern 参数（默认值对齐 govern.py 各子命令；未用字段保留默认）。
#[derive(Clone)]
pub struct GovArgs {
    pub cmd: Cmd,
    pub transcript: Option<String>,
    pub apply: bool,
    pub force: bool,
    pub context_tokens: Option<i64>,
    pub min_context_tokens: i64,
    pub max_tool_outputs: i64,
    pub min_tool_output_tokens: i64,
    pub keep_recent_tool_pairs: i64,
    pub sidecar_min_tokens: i64,
    pub keep_small_tokens: i64,
    pub keep_min_tokens: i64,
    pub keep_ratio_of_threshold: f64,
    pub doc_exempt_max_tokens: i64,
    pub args_head_chars: i64,
    pub no_sidecar: bool,
    pub growth_tokens: i64,
    pub protected_tools: String,
    pub min_reduction_ratio: f64,
    pub cooldown_after_compact: i64,
    pub emergency: bool,
    pub window_tokens: Option<i64>,
    pub min_context_share: f64,
    pub ccr_mid_ratio: f64,
    pub ccr_window_share: f64,
    pub preemptive: bool,
    pub state_file: Option<String>,
    pub section_title: String,
    pub text: Option<String>,
    pub file: Option<String>,
    pub replace: bool,
    pub append_only: bool,
    pub max_sections: Option<i64>,
    pub min_share: f64,
    pub keep_recent_pairs: i64,
    pub summary_text: Option<String>,
}

impl GovArgs {
    /// 构造指定子命令的默认参数（公开给 post_turn 内部调用）。
    pub fn empty(cmd: Cmd) -> Self {
        Self::base(cmd)
    }

    fn base(cmd: Cmd) -> Self {
        GovArgs {
            cmd,
            transcript: None,
            apply: false,
            force: false,
            context_tokens: None,
            min_context_tokens: 30000,
            max_tool_outputs: 20,
            min_tool_output_tokens: 9362,
            keep_recent_tool_pairs: 5,
            sidecar_min_tokens: 571,
            keep_small_tokens: 228,
            keep_min_tokens: 114,
            keep_ratio_of_threshold: 0.075,
            doc_exempt_max_tokens: 6857,
            args_head_chars: 300,
            no_sidecar: false,
            growth_tokens: 14286,
            protected_tools: "todo_write".to_string(),
            min_reduction_ratio: 0.05,
            cooldown_after_compact: 700,
            emergency: false,
            window_tokens: None,
            min_context_share: 0.05,
            ccr_mid_ratio: 0.7,
            ccr_window_share: 0.0,
            preemptive: false,
            state_file: None,
            section_title: "阶段摘要".to_string(),
            text: None,
            file: None,
            replace: false,
            append_only: false,
            max_sections: Some(3),
            min_share: 0.6,
            keep_recent_pairs: 6,
            summary_text: None,
        }
    }
}

/// 与 govern.py 一致的 usage 输出（简版，仅退出码 2 时打印）。
pub const GOV_USAGE: &str = "usage: atools govern {summary,compact,cycle,digest,verify} ...";

pub const GOV_HELP: &str = "用法: atools govern <子命令> [参数]

子命令（等价 context-compaction/scripts/govern.py）:
  summary   写入阶段摘要到 transcript（--text/--file 二选一，--apply 写回）
  compact   压缩已消费工具输出与推理块（--force/--context-tokens N，--apply 写回）
  cycle     组合流程：写摘要 -> 压缩 -> 回读验证
  digest    大上下文全量摘要：旧区归档到文件后移除，只留最近 N 轮与检查点
  verify    只读验证 transcript 结构与可选摘要章节

公共参数: --transcript <path>（默认最近修改的会话）
帮助: 各子命令 -h 查看完整参数

退出码:
  0  成功（含 dry-run 与无需写回）
  2  参数错误
  3  未写回（无需修剪/无可归档/治理期间 transcript 变更）
  4  transcript 读写失败、安全检查拒绝或 verify 未找到摘要章节
";

const COMPACT_HELP: &str = "用法: atools govern compact [参数]

  --transcript PATH             transcript.json 路径（默认最近修改的会话）
  --apply                       实际写回；默认 dry-run
  --force                       忽略自动触发门槛
  --context-tokens N            当前 harness context token 数
  --min-context-tokens N        触发 token 门槛（默认 30000）
  --max-tool-outputs N          触发工具输出数门槛（默认 20）
  --min-tool-output-tokens N    触发工具输出体量门槛（token，默认 9362）
  --keep-recent-tool-pairs N    保留最近几对工具调用/输出（默认 5）
  --keep-small-tokens N         旧工具输出不超过此体量时原样保留（默认 228）
  --keep-min-tokens N           摘录保留量 token 下限（默认 114）
  --keep-ratio-of-threshold F   摘录保留量占触发阈值比例（默认 0.075）
  --doc-exempt-max-tokens N     文档类豁免上限（默认 6857；0 关闭）
  --args-head-chars N           function_call 参数压缩头部字符数（默认 300）
  --no-sidecar                  禁用 sidecar 摘录
  --growth-tokens N             增长触发体量（默认 14286）
  --protected-tools LIST        受保护工具名，逗号分隔（默认 todo_write）
  --min-reduction-ratio F       最小内容收益比例（默认 0.05）
  --cooldown-after-compact N    压缩后冷却秒数（默认 700；0 关闭）
  --emergency                   紧急兜底
  --window-tokens N             当前窗口 token
  --min-context-share F         相对上下文最小收益（默认 0.05）
  --ccr-mid-ratio F             无损前移档系数（默认 0.7）
  --ccr-window-share F          token 压力档窗口占比下限（默认 0.0）
  --preemptive                  窗口变小预压
  --state-file PATH             治理状态文件路径

退出码: 0 成功；2 参数错误；3 未写回；4 transcript 读写失败
";

const SUMMARY_HELP: &str = "用法: atools govern summary --text <正文>|--file <路径> [参数]

  --transcript PATH       transcript.json 路径（默认最近修改的会话）
  --section-title TITLE   摘要标题（默认 阶段摘要）
  --text TEXT             摘要正文；用 - 表示从标准输入读取
  --file PATH             从文件读取摘要正文
  --apply                 实际写回；默认 dry-run
  --replace               同名章节已存在时替换正文
  --append-only           始终在尾部新增摘要章节
  --max-sections N        append-only 时同名章节最多保留数（默认 3）

退出码: 0 成功；2 参数错误；3 未写回（治理期间 transcript 变更）；4 读写失败
";

const CYCLE_HELP: &str = "用法: atools govern cycle --text <正文>|--file <路径> [参数]

组合流程：写摘要 -> 压缩 -> 回读验证（参数同 summary/compact，--force 等透传）。

退出码: 0 成功；2 参数错误；3 未写回；4 transcript 读写失败
";

const DIGEST_HELP: &str = "用法: atools govern digest [参数]

  --transcript PATH       transcript.json 路径
  --apply                 实际写回；默认 dry-run
  --context-tokens N      当前 context token 数
  --min-context-tokens N  digest token 门槛（默认 384000）
  --min-share F           可压量占比门槛（默认 0.6）
  --keep-recent-pairs N   保留最近几对工具调用/输出（默认 6）
  --summary-text TEXT     语义摘要正文
  --state-file PATH       治理状态文件路径

退出码: 0 成功；2 参数错误；3 无可归档；4 transcript 读写失败或安全检查拒绝
";

const VERIFY_HELP: &str = "用法: atools govern verify [--transcript PATH] [--section-title TITLE]

退出码: 0 成功；2 参数错误；4 transcript 读写失败或未找到摘要章节
";

pub const POST_TURN_HELP: &str = "用法: atools hook ctx-govern [--apply] [参数]

Freehand post_turn hook：按缓存友好门槛自动执行上下文治理（等价 post_turn.py）。
从 stdin 读 JSON 事件（含 session/cwd/status/elapsed_s，可选 token 字段）。

  --apply                         允许治理写回；默认 dry-run
  --context-tokens N              覆盖 context token 数
  --min-context-tokens N          token 触发门槛
  --min-context-ratio F           token 触发比例（默认 0.15）
  --max-tool-outputs N            工具输出条数门槛
  --min-tool-output-tokens N      工具输出体量门槛（token）
  --keep-recent-tool-pairs N      保留最近几对工具调用/输出（默认 5）
  --growth-tokens N               增长触发体量（token）
  --keep-small-tokens N           小输出保留阈值（token）
  --keep-min-tokens N             摘录保留量 token 下限（默认 114）
  --keep-ratio-of-threshold F     摘录保留量占触发阈值比例（默认 0.075）
  --doc-exempt-max-tokens N       文档类豁免上限（默认 6857）
  --protected-tools LIST          受保护工具名（默认 todo_write）
  --min-reduction-ratio F         最小内容收益比例（默认 0.05）
  --emergency-ratio F             紧急兜底比例（默认 0.90）
  --reference-window N            边缘门槛参考窗口上限（默认 200000）
  --min-context-share F           相对上下文最小收益（默认 0.05）
  --ccr-mid-ratio F               无损前移档系数（默认 0.7）
  --ccr-window-share F            窗口占比下限（默认 0.08）
  --no-semantic-checkpoint        关闭语义检查点
  --semantic-timeout F            语义模型调用超时（默认 20）
  --no-digest                     关闭 digest 全量摘要
  --digest-tokens N               digest token 高水位（默认 384000）
  --digest-min-share F            可压量占比门槛（默认 0.6）
  --digest-keep-pairs N           digest 保留最近轮数（默认 6）
  --debug-log PATH                追加调试日志

退出码:
  0  观察式流程，始终 0（异常不阻断会话；含帮助）
  2  参数错误
";

fn need_val(cmd: Cmd, argv: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    *i += 1;
    let _ = cmd;
    argv.get(*i)
        .cloned()
        .ok_or_else(|| format!("argument {flag}: expected one argument"))
}

fn parse_num_i64(v: &str, flag: &str) -> Result<i64, String> {
    v.parse::<i64>()
        .map_err(|_| format!("argument {flag}: invalid int value: '{v}'"))
}

fn parse_num_f64(v: &str, flag: &str) -> Result<f64, String> {
    v.parse::<f64>()
        .map_err(|_| format!("argument {flag}: invalid float value: '{v}'"))
}

/// 解析 govern 子命令参数；返回 (args, 是否请求帮助) 或 usage 错误文本。
// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(clippy::too_many_lines)]
pub fn parse_gov(argv: &[String]) -> Result<(GovArgs, bool), String> {
    if argv.is_empty() {
        return Err("the following arguments are required: command".to_string());
    }
    let cmd = match argv[0].as_str() {
        "summary" => Cmd::Summary,
        "compact" => Cmd::Compact,
        "cycle" => Cmd::Cycle,
        "digest" => Cmd::Digest,
        "verify" => Cmd::Verify,
        "-h" | "--help" => return Ok((GovArgs::base(Cmd::Compact), true)),
        other => return Err(format!("invalid choice: '{other}' (choose from 'summary', 'compact', 'cycle', 'digest', 'verify')")),
    };
    let mut args = GovArgs::base(cmd);
    if cmd == Cmd::Compact || cmd == Cmd::Cycle {
        args.min_context_tokens = 30000;
        args.max_sections = Some(3);
    }
    if cmd == Cmd::Verify {
        args.section_title = String::new();
    }
    let mut i = 1usize;
    while i < argv.len() {
        let a = argv[i].as_str();
        match a {
            "-h" | "--help" => return Ok((args, true)),
            "--transcript" => args.transcript = Some(need_val(cmd, argv, &mut i, a)?),
            "--apply" => args.apply = true,
            "--force" => args.force = true,
            "--replace" => args.replace = true,
            "--append-only" => args.append_only = true,
            "--no-sidecar" => args.no_sidecar = true,
            "--emergency" => args.emergency = true,
            "--preemptive" => args.preemptive = true,
            "--section-title" => args.section_title = need_val(cmd, argv, &mut i, a)?,
            "--text" => args.text = Some(need_val(cmd, argv, &mut i, a)?),
            "--file" => args.file = Some(need_val(cmd, argv, &mut i, a)?),
            "--protected-tools" => args.protected_tools = need_val(cmd, argv, &mut i, a)?,
            "--state-file" => args.state_file = Some(need_val(cmd, argv, &mut i, a)?),
            "--summary-text" => args.summary_text = Some(need_val(cmd, argv, &mut i, a)?),
            "--context-tokens" => {
                args.context_tokens = Some(parse_num_i64(&need_val(cmd, argv, &mut i, a)?, a)?)
            }
            "--min-context-tokens" => {
                args.min_context_tokens = parse_num_i64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            "--max-tool-outputs" => {
                args.max_tool_outputs = parse_num_i64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            "--min-tool-output-tokens" => {
                args.min_tool_output_tokens = parse_num_i64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            "--keep-recent-tool-pairs" => {
                args.keep_recent_tool_pairs = parse_num_i64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            "--sidecar-min-tokens" => {
                args.sidecar_min_tokens = parse_num_i64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            "--keep-small-tokens" => {
                args.keep_small_tokens = parse_num_i64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            "--keep-min-tokens" => {
                args.keep_min_tokens = parse_num_i64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            "--keep-ratio-of-threshold" => {
                args.keep_ratio_of_threshold = parse_num_f64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            "--doc-exempt-max-tokens" => {
                args.doc_exempt_max_tokens = parse_num_i64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            "--args-head-chars" => {
                args.args_head_chars = parse_num_i64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            "--growth-tokens" => {
                args.growth_tokens = parse_num_i64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            "--min-reduction-ratio" => {
                args.min_reduction_ratio = parse_num_f64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            "--cooldown-after-compact" => {
                args.cooldown_after_compact = parse_num_i64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            "--window-tokens" => {
                args.window_tokens = Some(parse_num_i64(&need_val(cmd, argv, &mut i, a)?, a)?)
            }
            "--min-context-share" => {
                args.min_context_share = parse_num_f64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            "--ccr-mid-ratio" => {
                args.ccr_mid_ratio = parse_num_f64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            "--ccr-window-share" => {
                args.ccr_window_share = parse_num_f64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            "--max-sections" => {
                args.max_sections = Some(parse_num_i64(&need_val(cmd, argv, &mut i, a)?, a)?)
            }
            "--min-share" => args.min_share = parse_num_f64(&need_val(cmd, argv, &mut i, a)?, a)?,
            "--keep-recent-pairs" => {
                args.keep_recent_pairs = parse_num_i64(&need_val(cmd, argv, &mut i, a)?, a)?
            }
            other => return Err(format!("unrecognized arguments: {other}")),
        }
        i += 1;
    }
    // 与 govern.py 一致：summary/cycle 必须二选一指定 --text 与 --file。
    if (cmd == Cmd::Summary || cmd == Cmd::Cycle) && args.text.is_some() == args.file.is_some() {
        return Err("summary/cycle 必须在 --text 与 --file 中指定一个".to_string());
    }
    // 负数校验（align govern.py 的数字参数集合）。
    let neg_check: &[(&str, Option<i64>)] = &[
        ("context_tokens", args.context_tokens),
        ("min_context_tokens", Some(args.min_context_tokens)),
        ("max_tool_outputs", Some(args.max_tool_outputs)),
        ("min_tool_output_tokens", Some(args.min_tool_output_tokens)),
        ("keep_recent_tool_pairs", Some(args.keep_recent_tool_pairs)),
        ("sidecar_min_tokens", Some(args.sidecar_min_tokens)),
        ("keep_min_tokens", Some(args.keep_min_tokens)),
        ("max_sections", args.max_sections),
        ("growth_tokens", Some(args.growth_tokens)),
        ("min_reduction_ratio", None),
        ("window_tokens", args.window_tokens),
        ("min_context_share", None),
        ("ccr_mid_ratio", None),
        ("doc_exempt_max_tokens", Some(args.doc_exempt_max_tokens)),
    ];
    for (name, v) in neg_check {
        if let Some(n) = v {
            if *n < 0 {
                let _ = name;
                return Err("数字参数不能为负数".to_string());
            }
        }
    }
    Ok((args, false))
}

pub fn gov_sub_help(cmd: Cmd) -> &'static str {
    match cmd {
        Cmd::Summary => SUMMARY_HELP,
        Cmd::Compact => COMPACT_HELP,
        Cmd::Cycle => CYCLE_HELP,
        Cmd::Digest => DIGEST_HELP,
        Cmd::Verify => VERIFY_HELP,
    }
}

/// post_turn hook 参数。
#[derive(Clone)]
pub struct PostTurnArgs {
    pub apply: bool,
    pub context_tokens: Option<i64>,
    pub min_context_tokens: Option<i64>,
    pub min_context_ratio: f64,
    pub max_tool_outputs: Option<i64>,
    pub min_tool_output_tokens: Option<i64>,
    pub keep_recent_tool_pairs: i64,
    pub growth_tokens: Option<i64>,
    pub sidecar_min_tokens: Option<i64>,
    pub keep_small_tokens: Option<i64>,
    pub keep_min_tokens: i64,
    pub keep_ratio_of_threshold: f64,
    pub doc_exempt_max_tokens: i64,
    pub protected_tools: String,
    pub min_reduction_ratio: f64,
    pub emergency_ratio: f64,
    pub timeout_s: f64,
    pub reference_window: i64,
    pub min_context_share: f64,
    pub ccr_mid_ratio: f64,
    pub ccr_window_share: f64,
    pub semantic_checkpoint: bool,
    pub semantic_timeout: f64,
    pub digest: bool,
    pub digest_tokens: i64,
    pub digest_min_share: f64,
    pub digest_keep_pairs: i64,
    pub debug_log: Option<String>,
}

impl Default for PostTurnArgs {
    fn default() -> Self {
        PostTurnArgs {
            apply: false,
            context_tokens: None,
            min_context_tokens: None,
            min_context_ratio: 0.15,
            max_tool_outputs: None,
            min_tool_output_tokens: None,
            keep_recent_tool_pairs: 5,
            growth_tokens: None,
            sidecar_min_tokens: None,
            keep_small_tokens: None,
            keep_min_tokens: 114,
            keep_ratio_of_threshold: 0.075,
            doc_exempt_max_tokens: 6857,
            protected_tools: "todo_write".to_string(),
            min_reduction_ratio: 0.05,
            emergency_ratio: 0.90,
            timeout_s: 15.0,
            reference_window: 200000,
            min_context_share: 0.05,
            ccr_mid_ratio: 0.7,
            ccr_window_share: 0.08,
            semantic_checkpoint: true,
            semantic_timeout: 20.0,
            digest: true,
            digest_tokens: 384000,
            digest_min_share: 0.6,
            digest_keep_pairs: 6,
            debug_log: None,
        }
    }
}

/// 解析 post_turn 参数；Ok((args, help)) 或 Err(错误文本)。
// 存量规模豁免：见 docs/adr/0019-code-size-debt.md，拆分后移除
#[allow(clippy::too_many_lines)]
pub fn parse_post_turn(argv: &[String]) -> Result<(PostTurnArgs, bool), String> {
    let mut args = PostTurnArgs::default();
    let mut i = 0usize;
    while i < argv.len() {
        let a = argv[i].as_str();
        match a {
            "-h" | "--help" => return Ok((args, true)),
            "--apply" => args.apply = true,
            "--semantic-checkpoint" => args.semantic_checkpoint = true,
            "--no-semantic-checkpoint" => args.semantic_checkpoint = false,
            "--digest" => args.digest = true,
            "--no-digest" => args.digest = false,
            "--context-tokens" => {
                args.context_tokens =
                    Some(parse_num_i64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?)
            }
            "--min-context-tokens" => {
                args.min_context_tokens =
                    Some(parse_num_i64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?)
            }
            "--min-context-ratio" => {
                args.min_context_ratio =
                    parse_num_f64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?
            }
            "--max-tool-outputs" => {
                args.max_tool_outputs =
                    Some(parse_num_i64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?)
            }
            "--min-tool-output-tokens" => {
                args.min_tool_output_tokens =
                    Some(parse_num_i64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?)
            }
            "--keep-recent-tool-pairs" => {
                args.keep_recent_tool_pairs =
                    parse_num_i64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?
            }
            "--growth-tokens" => {
                args.growth_tokens =
                    Some(parse_num_i64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?)
            }
            "--sidecar-min-tokens" => {
                args.sidecar_min_tokens =
                    Some(parse_num_i64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?)
            }
            "--keep-small-tokens" => {
                args.keep_small_tokens =
                    Some(parse_num_i64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?)
            }
            "--keep-min-tokens" => {
                args.keep_min_tokens = parse_num_i64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?
            }
            "--keep-ratio-of-threshold" => {
                args.keep_ratio_of_threshold =
                    parse_num_f64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?
            }
            "--doc-exempt-max-tokens" => {
                args.doc_exempt_max_tokens =
                    parse_num_i64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?
            }
            "--protected-tools" => args.protected_tools = need_val(Cmd::Compact, argv, &mut i, a)?,
            "--min-reduction-ratio" => {
                args.min_reduction_ratio =
                    parse_num_f64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?
            }
            "--emergency-ratio" => {
                args.emergency_ratio = parse_num_f64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?
            }
            "--timeout-s" => {
                args.timeout_s = parse_num_f64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?
            }
            "--reference-window" => {
                args.reference_window = parse_num_i64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?
            }
            "--min-context-share" => {
                args.min_context_share =
                    parse_num_f64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?
            }
            "--ccr-mid-ratio" => {
                args.ccr_mid_ratio = parse_num_f64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?
            }
            "--ccr-window-share" => {
                args.ccr_window_share = parse_num_f64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?
            }
            "--semantic-timeout" => {
                args.semantic_timeout = parse_num_f64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?
            }
            "--digest-tokens" => {
                args.digest_tokens = parse_num_i64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?
            }
            "--digest-min-share" => {
                args.digest_min_share = parse_num_f64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?
            }
            "--digest-keep-pairs" => {
                args.digest_keep_pairs =
                    parse_num_i64(&need_val(Cmd::Compact, argv, &mut i, a)?, a)?
            }
            "--debug-log" => args.debug_log = Some(need_val(Cmd::Compact, argv, &mut i, a)?),
            other => return Err(format!("unrecognized arguments: {other}")),
        }
        i += 1;
    }
    if !(args.emergency_ratio > 0.0 && args.emergency_ratio <= 1.0) {
        return Err("--emergency-ratio 必须在 (0, 1] 内".to_string());
    }
    Ok((args, false))
}
