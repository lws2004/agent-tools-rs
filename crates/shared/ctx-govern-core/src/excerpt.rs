//! 内容裁剪：成型判定 → 按形态挑行 → 按字符上限截断；跨宿主共用的唯一裁剪算法。
//!
//! 形态判定在 `sketch`，通知文案在 `notice`；本模块只决定「正文留哪几段」。
//! 两侧的裁剪策略在此统一：`Document` 给结构骨架（frontmatter + 标题 + 首段），
//! `Code` 优先取前四分之一里的声明行，`Log` 头尾各留一段（报错/结论常在尾部）。

use crate::notice::FoldMode;
use crate::sketch::ContentKind;
use regex_lite::Regex;
use std::sync::LazyLock;

fn rx(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap_or_else(|e| panic!("invalid regex {pattern:?}: {e}"))
}

static RE_DOC_HEADING: LazyLock<Regex> = LazyLock::new(|| rx(r"^#{1,6}\s+\S"));
static RE_CODE_LINE: LazyLock<Regex> = LazyLock::new(|| {
    rx(r"^\s*(?:import\s|from\s|def\s|class\s|function\s|const\s|#\[|#include\s)")
});

/// Python `str.splitlines` 的等价实现（`\n` / `\r\n` / `\r`），零分配切片版本。
pub fn splitlines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                out.push(&text[start..i]);
                i += 1;
                start = i;
            }
            b'\r' => {
                out.push(&text[start..i]);
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    i += 2;
                } else {
                    i += 1;
                }
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < bytes.len() {
        out.push(&text[start..]);
    }
    out
}

fn take_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn take_chars_end(s: &str, n: usize) -> String {
    let total = s.chars().count();
    s.chars().skip(total.saturating_sub(n)).collect()
}

/// 字符数（ASCII 快路径），与字面看到的长度一致。
pub fn char_len(s: &str) -> i64 {
    if s.is_ascii() {
        s.len() as i64
    } else {
        s.chars().count() as i64
    }
}

/// 按形态裁剪正文，返回 (head, tail)；`keep` 为 head 的字符上限。
///
/// `Document` 给结构骨架（frontmatter + 标题清单 + 首段），`Code` 取前四分之一中的
/// 声明行（为空则退回前若干行），`Log` 头尾各留一段（尾部常含报错/结论）。
pub fn excerpt_content(text: &str, kind: ContentKind, keep: i64) -> (String, Option<String>) {
    let keep = keep.max(0) as usize;
    let lines = splitlines(text);
    match kind {
        ContentKind::Document => (document_skeleton(text, keep), None),
        ContentKind::Code => {
            let quarter = (lines.len() / 4).max(3);
            let mut head_lines: Vec<&str> = lines
                .iter()
                .take(quarter)
                .filter(|l| RE_CODE_LINE.is_match(l))
                .cloned()
                .collect();
            if head_lines.is_empty() {
                head_lines = lines.iter().take(quarter).cloned().collect();
            }
            (take_chars(&head_lines.join("\n"), keep), None)
        }
        ContentKind::Log => {
            let head_keep = (keep / 2).max(1);
            let tail_keep = (keep as i64 - head_keep as i64).max(1) as usize;
            let window = 8usize;
            let head_str = lines
                .iter()
                .take(window)
                .cloned()
                .collect::<Vec<&str>>()
                .join("\n");
            let head = take_chars(&head_str, head_keep);
            let start = lines.len().saturating_sub(window);
            let tail_str = lines[start..].join("\n");
            let tail = take_chars_end(&tail_str, tail_keep);
            (head, Some(tail))
        }
    }
}

/// 文档骨架：frontmatter（若有）+ 一行标题清单 + 一行首段。
///
/// 让模型看清单就知道该回取哪一节，而不是整篇回取；带标签而非原样拼接，省行也省 token。
/// 总长不超过 `budget`（不足时按标题→首段的顺序收缩）。
pub fn document_skeleton(text: &str, budget: usize) -> String {
    let (head_lines, first_para) = document_head(&splitlines(text));
    let mut parts: Vec<String> = Vec::new();
    let front: Vec<&str> = head_lines
        .iter()
        .take_while(|l| !RE_DOC_HEADING.is_match(l.trim()))
        .copied()
        .collect();
    if !front.is_empty() {
        parts.push(front.join("\n"));
    }
    let titles: Vec<String> = head_lines
        .iter()
        .filter(|l| RE_DOC_HEADING.is_match(l.trim()))
        .map(|l| l.trim().chars().take(80).collect::<String>())
        .collect();
    if !titles.is_empty() {
        parts.push(format!("标题: {}", titles.join(" | ")));
    }
    if let Some(p) = first_para.iter().find(|l| !l.trim().is_empty()) {
        let p: String = p.trim().chars().take(240).collect();
        if !p.is_empty() {
            parts.push(format!("首段: {p}"));
        }
    }
    let joined = parts.join("\n");
    take_chars(&joined, budget)
}

/// 文档骨架：frontmatter 整块 + 去重标题，另返回标题前的首段（无标题时收集）。
fn document_head<'a>(lines: &[&'a str]) -> (Vec<&'a str>, Vec<&'a str>) {
    let mut head_lines: Vec<&str> = Vec::new();
    let mut in_front = false;
    let mut seen_titles: Vec<&str> = Vec::new();
    let mut first_para: Vec<&str> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let line = *line;
        let stripped = line.trim();
        if i == 0 && stripped == "---" {
            in_front = true;
            head_lines.push(stripped);
            continue;
        }
        if in_front {
            head_lines.push(line);
            if stripped == "---" {
                in_front = false;
            }
            if head_lines.len() >= 12 {
                break;
            }
            continue;
        }
        if RE_DOC_HEADING.is_match(stripped) {
            if !seen_titles.contains(&stripped) {
                seen_titles.push(stripped);
                head_lines.push(line);
            }
        } else if seen_titles.is_empty() && !stripped.is_empty() {
            first_para.push(line);
        }
    }
    (head_lines, first_para)
}

/// 尾部是否有需要保留的信号（报错/结论/JSON 闭合）。
static TAIL_SIGNALS: LazyLock<Regex> = LazyLock::new(|| {
    rx(
        r"(?i)\b(error|exception|traceback|failed|failure|fatal|warning|summary|total|result|conclusion)\b|[}\]>]\s*$",
    )
});

/// 尾部 600 字符内是否命中信号。
pub fn tail_important(text: &str) -> bool {
    let tail_start = text
        .char_indices()
        .rev()
        .nth(600)
        .map(|(i, _)| i)
        .unwrap_or(0);
    TAIL_SIGNALS.is_match(&text[tail_start..])
}

/// 摘录正文的最小预算（字符）：再小的预算折出来不值得读，宿主无需各自设下限。
pub const MIN_EXCERPT_BUDGET: i64 = 200;

/// 折叠正文：按形态裁剪，正文总长不超过 `budget`（不低于 `MIN_EXCERPT_BUDGET`）。
///
/// 形态决定裁剪方式：`Document` 给结构骨架，`Code` 给头部，`Log` 与尾部命中信号
/// （报错/结论/JSON 闭合）给头尾各一段，其余只留头部。
pub fn fold_body(text: &str, kind: ContentKind, budget: i64) -> (String, FoldMode) {
    let budget = budget.max(MIN_EXCERPT_BUDGET) as usize;
    match kind {
        ContentKind::Document => {
            let (head, _) = excerpt_content(text, ContentKind::Document, budget as i64);
            (head, FoldMode::Skeleton)
        }
        ContentKind::Code => {
            let (head, _) = excerpt_content(text, ContentKind::Code, budget as i64);
            (head, FoldMode::Head)
        }
        ContentKind::Log => {
            // 日志总按「头 8 行 + 尾 8 行」取窗口：中间的重复行才是要省的，预算
            // 给的是行窗口内的字符上限，不是「原文不超过预算就整段保留」。
            let (body, omitted) = window_head_tail(text, budget);
            if omitted == 0 {
                return (text.to_string(), FoldMode::Head);
            }
            (
                format!("{}\n...[中间省略]...\n{}", body.head, body.tail),
                FoldMode::HeadTail,
            )
        }
    }
}

/// 头尾各留一段，返回 (头尾, 被省略的字符数)；总长 ≤ budget。
struct HeadTail {
    head: String,
    tail: String,
}

/// 按行窗口取头 8 行 / 尾 8 行，正文（含省略标记）总长恰为 `budget`。
///
/// 标记也算上下文成本，所以和正文一起计入预算；头尾各分一半（尾部常含报错/结论）。
fn window_head_tail(text: &str, budget: usize) -> (HeadTail, usize) {
    let lines = splitlines(text);
    let window = 8usize;
    let head_str = lines
        .iter()
        .take(window)
        .cloned()
        .collect::<Vec<&str>>()
        .join("\n");
    let start = lines.len().saturating_sub(window);
    let tail_str = lines[start..].join("\n");
    let marker = MARKER_CHARS;
    let avail = budget.saturating_sub(marker);
    let head_keep = (avail / 2).max(1);
    let tail_keep = (avail - avail / 2).max(1);
    let head = take_chars(&head_str, head_keep);
    let tail = take_chars_end(&tail_str, tail_keep);
    let total = char_len(text) as usize;
    let kept = char_len(&head) as usize + char_len(&tail) as usize;
    (HeadTail { head, tail }, total.saturating_sub(kept))
}

/// 头尾之间的省略标记字符数（`\n...[中间省略]...\n`）。
const MARKER_CHARS: usize = 14;

/// 折叠结果：替换文本、是否值得折叠（省得够多）、模式。
#[derive(Clone, Debug)]
pub struct FoldOutcome {
    /// 折叠后的完整文本（通知 + 正文）。
    pub text: String,
    /// 正文裁剪模式。
    pub mode: FoldMode,
    /// 折叠后是否真的省下足够多（`min_saving_ratio` 由宿主定）。
    pub worth_folding: bool,
}

/// 一次折叠：通知（`[已折叠：…]`）+ 正文。
///
/// 两侧共用：freehand（侧车文件指针 + 中文原样文案）与 dsh（`snap_retrieve` 句柄）
/// 只差 `retrieve` 那一段的写法，其余裁剪、模式、省够不够的判断都在这里。
///
/// `min_saving_ratio`：折叠后必须省下原文的这个比例才值得折叠（freehand 用 0.5）。
pub fn fold_notice_and_body(
    text: &str,
    tokens: i64,
    kind: ContentKind,
    budget: i64,
    retrieve: String,
    min_saving_ratio: f64,
) -> FoldOutcome {
    use crate::notice::FoldNotice;
    let (body, mode) = fold_body(text, kind, budget);
    let notice = FoldNotice {
        tokens,
        chars: char_len(text),
        mode: Some(mode),
        retrieve,
        duplicate: false,
        sketch: None,
    };
    let text_out = format!("{}\n{}", notice.render(text), body);
    let tlen = char_len(text) as f64;
    let olen = char_len(&text_out) as f64;
    let worth_folding = olen < tlen && tlen - olen >= tlen * min_saving_ratio;
    FoldOutcome {
        text: text_out,
        mode,
        worth_folding,
    }
}

/// 文档豁免：规范正文（文档形态）且在体积上限内时不折叠。
///
/// `tokens` 由宿主给：dsh 用 tokenMeter 的逐条计价、freehand 用字符换算，
/// 两边计价口径不同但判据一致（`max_tokens <= 0` 关闭豁免）。
pub fn is_doc_exempt(text: &str, tokens: i64, max_tokens: i64) -> bool {
    max_tokens > 0 && tokens <= max_tokens && crate::sketch::looks_like_document(text)
}

/// 低收益守卫：原文不超过「保留量 × 2」时折叠只会制造回取，不如原样留着。
///
/// 与 dsh `full.length <= keepChars * 2` 同口径（省不到一半就不折）。
pub fn below_fold_payoff(text_len: i64, keep_chars: i64) -> bool {
    text_len <= keep_chars.saturating_mul(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_excerpt_keeps_head_and_tail() {
        let text = (0..300)
            .map(|i| format!("line {i}: payload text"))
            .collect::<Vec<_>>()
            .join("\n");
        let (head, tail) = excerpt_content(&text, ContentKind::Log, 60);
        assert!(!head.is_empty());
        assert!(tail.is_some());
        assert!(tail.unwrap().contains("line 299"));
    }

    #[test]
    fn document_excerpt_gives_skeleton() {
        let doc = "# 标题\n\n## 一\n\n## 二\n\n正文段落。\n";
        let (head, tail) = excerpt_content(doc, ContentKind::Document, 500);
        assert!(head.contains("# 标题"), "{head}");
        assert!(head.contains("## 一"), "{head}");
        assert!(tail.is_none());
    }

    #[test]
    fn code_excerpt_prefers_declaration_lines() {
        let code =
            "import os\nconst a = 1\nplain line\nplain line\nplain line\nplain line\nplain line";
        let (head, _) = excerpt_content(code, ContentKind::Code, 500);
        assert!(head.contains("import os"), "{head}");
    }

    #[test]
    fn tail_signals_detect_error_and_json_close() {
        assert!(tail_important("some text\nerror: boom\n"));
        assert!(tail_important("{\"a\": 1}"));
        assert!(!tail_important("all good here\n"));
    }

    #[test]
    fn splitlines_handles_crlf_and_cr() {
        assert_eq!(splitlines("a\r\nb\rc\n"), vec!["a", "b", "c"]);
    }
}
