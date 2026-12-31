//! 候选输出分类：一条工具结果该「不折 / 折成侧车 / 去重 / 保留」的判定次序。
//!
//! 两侧判定次序相同（已折叠 → 过小 → 低收益 → 文档豁免 → 重复去重 → 折叠），
//! 差别只在事实来源：freehand 读 transcript item 并换算字符，dsh 读 message 并用
//! tokenMeter 计价。本模块只收录「次序与阈值比较」，事实由宿主折成 `CandidateFacts`。

use serde::{Deserialize, Serialize};

/// 分类结果：决定这条输出怎么处理。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    /// 已折叠过（含历史格式），保持原样。
    AlreadyFolded,
    /// 未达到候选阈值（或宿主判定不可折叠），不计入未治理体量。
    NotCandidate,
    /// 输出太小，保留原文。
    KeepSmall,
    /// 折叠省不到一半，保留原文。
    KeepLowPayoff,
    /// 规范正文且在体积上限内，保留原文。
    KeepDocument,
    /// 与已落盘原文重复，折成短引用。
    Dedupe,
    /// 值得折叠（写侧车 / 落盘 + 摘录）。
    Fold,
}

/// 判定所需的事实（宿主按各自口径折算）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CandidateFacts {
    /// 原文字符数。
    pub chars: i64,
    /// 宿主计价的 token 数（dsh 用 tokenMeter，freehand 用字符换算）。
    pub tokens: i64,
    /// 是否已被折叠（含历史格式标记）。
    pub folded: bool,
    /// 是否命中已落盘原文（重复内容，可折成短引用）。
    pub duplicate: bool,
    /// 是否规范正文（文档形态）。
    pub looks_document: bool,
    /// 是否达到 CCR 候选阈值（低于则不进入折叠流程）。
    pub over_threshold: bool,
    /// 宿主是否拒绝对该输出折叠（豁免工具、非法估价等）。
    pub ineligible: bool,
}

/// 判定所需的阈值（来自 `GovernConfig`，由宿主换算成同一单位）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CandidateLimits {
    /// 小输出豁免上限（字符）：不超过它保留原文。
    pub keep_small_chars: i64,
    /// 摘录保留量（字符）：不超过它的 2 倍就认为折叠不划算。
    pub keep_chars: i64,
    /// 文档豁免体积上限（token）：0 关闭豁免。
    pub doc_exempt_tokens: i64,
}

/// 分类次序的唯一实现。
///
/// 次序对齐两侧原有行为：宿主拒绝/未达阈值 → 低收益 → 文档豁免 → 小输出 →
/// 已折叠 → 去重 → 折叠。freehand 传 `keep_chars = 0`（低收益档不参与），
/// dsh 传 `keep_small_chars = 0`（小输出档不参与），两条路径因此各保原样。
pub fn classify(facts: &CandidateFacts, limits: &CandidateLimits) -> Action {
    if facts.ineligible {
        return Action::AlreadyFolded;
    }
    if !facts.over_threshold {
        return Action::NotCandidate;
    }
    if crate::excerpt::below_fold_payoff(facts.chars, limits.keep_chars) {
        return Action::KeepLowPayoff;
    }
    if limits.doc_exempt_tokens > 0
        && facts.looks_document
        && facts.tokens <= limits.doc_exempt_tokens
    {
        return Action::KeepDocument;
    }
    if facts.chars <= limits.keep_small_chars {
        return Action::KeepSmall;
    }
    if facts.folded {
        return Action::AlreadyFolded;
    }
    if facts.duplicate {
        return Action::Dedupe;
    }
    Action::Fold
}

/// 未治理输出判定：计入治理体量的输出须过「非豁免工具 + 超过小输出门槛」。
///
/// 与 dsh `isUnmanaged` 同口径：`tokens <= 0` 不计；受保护/豁免工具不计；
/// 计价后不超过小输出门槛的不计（`keep_small_tokens <= 0` 关闭小输出豁免）。
pub fn is_unmanaged(
    tokens: i64,
    tool: &str,
    protected_tools: &[String],
    ccr_exempt_tools: &[String],
    keep_small_tokens: i64,
) -> bool {
    if tokens <= 0 {
        return false;
    }
    if keep_small_tokens > 0 && tokens <= keep_small_tokens {
        return false;
    }
    if !tool.is_empty() && is_exempt_tool(tool, protected_tools, ccr_exempt_tools) {
        return false;
    }
    true
}

/// 解析逗号分隔的工具名列表（freehand 的 `--protected-tools todo_write,...` 形态）。
pub fn parse_tool_names(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

/// 工具名是否命中受保护/豁免列表：精确相等或带 MCP 前缀（`server__name`）。
pub fn is_protected_tool(name: &str, protected: &[String]) -> bool {
    if name.is_empty() {
        return false;
    }
    protected
        .iter()
        .any(|raw| name == raw || name.ends_with(&format!("__{raw}")))
}

/// 治理豁免工具判定（唯一实现）：受保护工具 ∪ CCR 豁免工具。
///
/// 命中者不计未治理体量、不折叠（含 MCP 前缀匹配）。各宿主（freehand/pi/dsh）
/// 统一走这一处，不各自拼名单。
pub fn is_exempt_tool(name: &str, protected_tools: &[String], ccr_exempt_tools: &[String]) -> bool {
    is_protected_tool(name, protected_tools) || is_protected_tool(name, ccr_exempt_tools)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exempt_tool_covers_protected_and_ccr_lists_with_mcp_prefix() {
        let protected = vec!["todo_write".to_string()];
        let exempt = vec!["ctx_search".to_string(), "snap_retrieve".to_string()];
        assert!(is_exempt_tool("todo_write", &protected, &exempt));
        assert!(is_exempt_tool(
            "mcp__context-mode__ctx_search",
            &protected,
            &exempt
        ));
        assert!(is_exempt_tool("snap_retrieve", &protected, &exempt));
        assert!(!is_exempt_tool("bash", &protected, &exempt));
        assert!(!is_exempt_tool("", &protected, &exempt));
        // 未治理判定同样豁免
        assert!(!is_unmanaged(5000, "ctx_search", &protected, &exempt, 228));
        assert!(!is_unmanaged(5000, "todo_write", &protected, &exempt, 228));
        assert!(is_unmanaged(5000, "bash", &protected, &exempt, 228));
        assert!(!is_unmanaged(100, "bash", &protected, &exempt, 228));
    }

    fn limits() -> CandidateLimits {
        CandidateLimits {
            keep_small_chars: 798,
            keep_chars: 399,
            doc_exempt_tokens: 6857,
        }
    }

    #[test]
    fn folded_is_terminal_when_nothing_else_hits() {
        let f = CandidateFacts {
            folded: true,
            chars: 99999,
            over_threshold: true,
            ..Default::default()
        };
        let wide = CandidateLimits {
            keep_chars: 0,
            ..limits()
        };
        assert_eq!(classify(&f, &wide), Action::AlreadyFolded);
    }

    #[test]
    fn not_over_threshold_is_not_candidate() {
        let f = CandidateFacts {
            chars: 9000,
            tokens: 2571,
            over_threshold: false,
            ..Default::default()
        };
        assert_eq!(classify(&f, &limits()), Action::NotCandidate);
    }

    #[test]
    fn payoff_gate_runs_before_small_output() {
        // 与 dsh 同序：低收益守卫先于小输出判定（freehand 传 keep_chars = 0 时不触发）。
        let f = CandidateFacts {
            chars: 500,
            tokens: 143,
            over_threshold: true,
            ..Default::default()
        };
        assert_eq!(classify(&f, &limits()), Action::KeepLowPayoff);
        let no_gate = CandidateLimits {
            keep_chars: 0,
            ..limits()
        };
        assert_eq!(classify(&f, &no_gate), Action::KeepSmall);
    }

    #[test]
    fn low_payoff_before_document_exemption() {
        let f = CandidateFacts {
            chars: 2000,
            tokens: 571,
            looks_document: true,
            over_threshold: true,
            ..Default::default()
        };
        let wide = CandidateLimits {
            keep_chars: 1500,
            ..limits()
        };
        assert_eq!(classify(&f, &wide), Action::KeepLowPayoff);
    }

    #[test]
    fn document_exempt_only_within_token_cap() {
        let within = CandidateFacts {
            chars: 20000,
            tokens: 6000,
            looks_document: true,
            over_threshold: true,
            ..Default::default()
        };
        assert_eq!(classify(&within, &limits()), Action::KeepDocument);
        let over = CandidateFacts {
            tokens: 6858,
            ..within.clone()
        };
        assert_eq!(classify(&over, &limits()), Action::Fold);
    }

    #[test]
    fn duplicate_folds_to_short_reference() {
        let f = CandidateFacts {
            chars: 20000,
            tokens: 6000,
            duplicate: true,
            over_threshold: true,
            ..Default::default()
        };
        assert_eq!(classify(&f, &limits()), Action::Dedupe);
    }

    #[test]
    fn ineligible_is_treated_as_untouched() {
        let f = CandidateFacts {
            chars: 20000,
            tokens: 6000,
            over_threshold: true,
            ineligible: true,
            ..Default::default()
        };
        assert_eq!(classify(&f, &limits()), Action::AlreadyFolded);
    }
}
