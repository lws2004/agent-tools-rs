//! 压缩选区计算（纯函数）：保留预算、配对边界对齐、保护区与体量封顶。

use serde::{Deserialize, Serialize};

/// 一个 surface 节点（按 seq 有序，与 tokenMeter 度量同序）。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub seq: i64,
    pub tokens: i64,
}

/// 选区边界：`[first_idx, keep_from_idx)` 为被遮蔽区段。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bounds {
    pub first_idx: usize,
    pub keep_from_idx: usize,
}

/// 选区计算的输入。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SelectInput {
    pub nodes: Vec<Node>,
    pub retain_tokens: i64,
    /// `nodes[0]` 是否为 system/message 节点（永不入选区）。
    pub system_head: bool,
    /// 与 `nodes` 同序：该 seq 处工具调用与结果是否成对（边界对齐依据）。
    pub pairing_balanced: Vec<bool>,
    pub start_after_seq: Option<i64>,
    pub min_shadow_tokens: i64,
    pub max_shadow_ratio: f64,
    pub protected_seq: Vec<i64>,
}

impl Default for SelectInput {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            retain_tokens: 0,
            system_head: false,
            pairing_balanced: Vec::new(),
            start_after_seq: None,
            min_shadow_tokens: 0,
            max_shadow_ratio: 1.0,
            protected_seq: Vec::new(),
        }
    }
}

/// 选区可用的边界规则：由 `SelectInput` 的布尔数组提供。
pub trait SurfaceRules {
    /// 第 `idx` 个节点是否为 system 头（只在 `idx == 0` 时有意义）。
    fn is_system_head(&self, idx: usize) -> bool;
    /// 第 `idx` 个节点是否落在配对平衡边界上。
    fn pairing_balanced(&self, idx: usize) -> bool;
}

/// `SelectInput` 自身的规则视图（未给 `pairingBalanced` 时视为全部平衡）。
impl SurfaceRules for SelectInput {
    fn is_system_head(&self, idx: usize) -> bool {
        idx == 0 && self.system_head
    }

    fn pairing_balanced(&self, idx: usize) -> bool {
        self.pairing_balanced.get(idx).copied().unwrap_or(true)
    }
}

/// 选区边界计算：从尾部累加到 retainTokens，再向前对齐到配对平衡边界。
pub fn select_range_bounds(input: &SelectInput) -> Option<Bounds> {
    if input.nodes.is_empty() {
        return None;
    }
    let mut first_idx = if input.is_system_head(0) { 1 } else { 0 };
    if let Some(start_after) = input.start_after_seq {
        let at = input.nodes.iter().position(|n| n.seq > start_after)?;
        first_idx = first_idx.max(at);
    }
    if first_idx >= input.nodes.len() {
        return None;
    }

    let mut accumulated = 0i64;
    let mut keep_from_idx = input.nodes.len();
    for i in (0..input.nodes.len()).rev() {
        accumulated += input.nodes[i].tokens;
        keep_from_idx = i;
        if accumulated >= input.retain_tokens {
            break;
        }
    }
    if keep_from_idx <= first_idx {
        return None;
    }

    if let Some((p_start, p_end)) = protected_span(&input.nodes, &input.protected_seq) {
        if first_idx < p_end && keep_from_idx > p_start {
            if first_idx < p_start {
                keep_from_idx = p_start;
                while keep_from_idx > first_idx && !input.pairing_balanced(keep_from_idx) {
                    keep_from_idx -= 1;
                }
            } else {
                first_idx = p_end;
                while first_idx < keep_from_idx && !input.pairing_balanced(first_idx) {
                    first_idx += 1;
                }
            }
            if keep_from_idx <= first_idx {
                return None;
            }
        }
    }

    while keep_from_idx > first_idx && !input.pairing_balanced(keep_from_idx) {
        keep_from_idx -= 1;
    }
    if keep_from_idx <= first_idx {
        return None;
    }

    if input.max_shadow_ratio > 0.0 && input.max_shadow_ratio < 1.0 {
        let surface: i64 = input.nodes.iter().map(|n| n.tokens.max(0)).sum();
        let cap = surface as f64 * input.max_shadow_ratio;
        while first_idx < keep_from_idx - 1 {
            let shadow: i64 = input.nodes[first_idx..keep_from_idx]
                .iter()
                .map(|n| n.tokens.max(0))
                .sum();
            if (shadow as f64) <= cap {
                break;
            }
            first_idx += 1;
            while first_idx < keep_from_idx && !input.pairing_balanced(first_idx) {
                first_idx += 1;
            }
        }
    }
    if keep_from_idx <= first_idx {
        return None;
    }
    Some(Bounds {
        first_idx,
        keep_from_idx,
    })
}

/// 保护区内连续节点的下标区间 `[start, end)`。
fn protected_span(nodes: &[Node], protected_seq: &[i64]) -> Option<(usize, usize)> {
    if protected_seq.is_empty() {
        return None;
    }
    let is_protected = |seq: i64| protected_seq.contains(&seq);
    let p_start = nodes.iter().position(|n| is_protected(n.seq))?;
    let mut p_end = p_start;
    while p_end < nodes.len() && is_protected(nodes[p_end].seq) {
        p_end += 1;
    }
    Some((p_start, p_end))
}

/// 选区内被遮蔽的 token 总量。
pub fn shadow_tokens(nodes: &[Node], bounds: &Bounds) -> i64 {
    nodes[bounds.first_idx..bounds.keep_from_idx]
        .iter()
        .map(|n| n.tokens.max(0))
        .sum()
}

/// 落在选区 `[first_seq, end_seq]` 内的未治理输出 token 之和。
/// 一条 seq 都没配上时返回 None，调用方回退到全量。
pub fn shadowable_unmanaged_tokens(
    unmanaged: &[(Option<i64>, i64)],
    bounds: &Bounds,
    nodes: &[Node],
) -> Option<i64> {
    let start_seq = nodes.get(bounds.first_idx)?.seq;
    let end_seq = nodes.get(bounds.keep_from_idx.checked_sub(1)?)?.seq;
    let mut total = 0i64;
    let mut with_seq = 0usize;
    for (seq, tokens) in unmanaged {
        let Some(seq) = seq else { continue };
        with_seq += 1;
        if *seq >= start_seq && *seq <= end_seq {
            total += (*tokens).max(0);
        }
    }
    if with_seq > 0 {
        Some(total)
    } else {
        None
    }
}

/// 选区：在边界之上再施加被遮蔽体量下限，返回 `(start_seq, end_seq)`。
pub fn select_range(input: &SelectInput) -> Option<(i64, i64)> {
    let bounds = select_range_bounds(input)?;
    if shadow_tokens(&input.nodes, &bounds) < input.min_shadow_tokens {
        return None;
    }
    Some((
        input.nodes[bounds.first_idx].seq,
        input.nodes[bounds.keep_from_idx - 1].seq,
    ))
}

/// 尾部保护的判定类型（与两侧宿主的事件/条目类型对齐）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    /// 一条用户消息（保护区间的起点）。
    User,
    /// 工具调用或工具结果（保护区间的右边界）。
    Tool,
    /// 其它条目。
    Other,
}

/// 尾部保护区间：最后一条用户消息起，到其后首个工具调用/结果之前。
///
/// 返回闭开的 `[start, end)` 下标区间（按调用方给的顺序，可为 seq 顺序或条目顺序）。
/// 没有用户消息时返回 `None`；其后没有工具条目时 `end = kinds.len()`。
pub fn tail_protection(kinds: &[EntryKind]) -> Option<(usize, usize)> {
    let start = kinds.iter().rposition(|k| *k == EntryKind::User)?;
    let end = kinds[start + 1..]
        .iter()
        .position(|k| *k == EntryKind::Tool)
        .map(|off| start + 1 + off)
        .unwrap_or(kinds.len());
    Some((start, end))
}

/// 保留最近 N 个配对调用（尾部保底）：返回 `call_ids` 里最后 `keep_recent` 个。
///
/// 两侧同口径（freehand `keep_recent_tool_pairs` / dsh `keepRecent = 5`）：
/// 保持尾部原文完整，避免刚产生的工具输出立刻被折叠。
pub fn recent_call_ids(call_ids: &[String], keep_recent: i64) -> Vec<String> {
    let start = older_split(call_ids.len(), keep_recent);
    call_ids[start..].to_vec()
}

/// 保留最近 N 项的切分点：返回「较旧部分」的长度（尾部 N 项之外的都算旧）。
///
/// 与 `recent_call_ids` 同一规则的另一面：dsh 的 `scanSurface` 取「除最后 N 个之外」
/// 的全部去统计未治理体量，freehand 取尾部 N 个作为保留集。
pub fn older_split(total: usize, keep_recent: i64) -> usize {
    let keep = keep_recent.max(0) as usize;
    total.saturating_sub(keep)
}
