//! 三条件触发判定（纯函数 + 显式状态入出参，无 IO）。

use crate::config::GovernConfig;
use crate::threshold::*;
use serde::{Deserialize, Serialize};

/// 宿主传入的压力读数。`projected_tokens` 面向下一次请求，优先取它。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Pressure {
    pub pressure_tokens: Option<i64>,
    pub projected_tokens: Option<i64>,
    pub context_window: Option<i64>,
}

impl Pressure {
    /// 面向下一次请求的 token 占用；缺失返回 None。
    pub fn token_count(&self) -> Option<i64> {
        if let Some(p) = self.projected_tokens {
            if p >= 0 {
                return Some(p);
            }
        }
        self.pressure_tokens.filter(|p| *p >= 0)
    }

    /// 压力比例；缺字段返回 None。
    pub fn ratio(&self) -> Option<f64> {
        let p = self.token_count()?;
        let w = self.context_window?;
        if w <= 0 {
            return None;
        }
        Some(p as f64 / w as f64)
    }
}

/// 会话级治理状态（按 session 保存，宿主决定持久化）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GovernState {
    pub governed_pressure: f64,
    pub governed_tokens: i64,
    pub governed: bool,
    pub last_context_window: i64,
}

/// 一条未治理工具输出（判定只看 token 数）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Unmanaged {
    pub tokens: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seq: Option<i64>,
}

/// 判定输入。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DecideInput {
    pub pressure: Option<Pressure>,
    pub unmanaged: Vec<Unmanaged>,
    pub total_unmanaged_tokens: i64,
    pub open_tool_calls: bool,
    pub ccr_folded: i64,
    pub shadowable_tokens: Option<i64>,
    pub surface_tokens: Option<i64>,
    pub config: Option<GovernConfig>,
}

/// 诊断条件明细。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conditions {
    pub ratio: Option<f64>,
    pub pressure_tokens: Option<i64>,
    pub pressure_threshold: i64,
    pub capped_ratio: Option<f64>,
    pub count: usize,
    pub tokens: i64,
    pub shadowable: i64,
    pub shadowable_raw: Option<i64>,
    pub count_threshold: i64,
    pub tokens_threshold: i64,
    pub growth: i64,
    pub growth_threshold: i64,
    pub c1: bool,
    pub c2: bool,
    pub c3: bool,
    pub deferred_by_ccr: bool,
    pub emergency: bool,
    pub emergency_ratio: f64,
    pub window_shrunk: bool,
    pub window_shrink: bool,
    pub window_shrink_threshold: i64,
    pub window: i64,
    pub previous_window: i64,
    pub compressible: i64,
    pub surface_tokens: Option<i64>,
    pub min_context_share: f64,
    pub share_gate: bool,
    pub suppressed_by_share: bool,
}

/// 判定结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Verdict {
    pub should_compact: bool,
    pub reason: String,
    pub conditions: Conditions,
    pub rearmed: bool,
    pub blocked: Option<String>,
    pub state: GovernState,
}

/// 治理后记录水位：进入「已治理」状态，直到未治理输出增长到门槛才重武装。
pub fn mark_governed(
    state: &mut GovernState,
    pressure: Option<&Pressure>,
    total_unmanaged_tokens: i64,
    context_window: Option<i64>,
) {
    state.governed = true;
    state.governed_pressure = pressure.and_then(Pressure::ratio).unwrap_or(0.0);
    state.governed_tokens = total_unmanaged_tokens;
    let seen = context_window
        .filter(|w| *w > 0)
        .or_else(|| pressure.and_then(|p| p.context_window))
        .filter(|w| *w > 0);
    if let Some(w) = seen {
        state.last_context_window = w;
    }
}

/// 判定核心：输入状态与读数，输出裁决与更新后的状态。
/// 三条件的原始命中与诊断量（不含重武装/收益闸门）。
struct Hits {
    ratio: Option<f64>,
    window: i64,
    tokens_now: Option<i64>,
    pressure_threshold: i64,
    capped_ratio: Option<f64>,
    count_threshold: i64,
    tokens_threshold: i64,
    effective_unmanaged: i64,
    growth: i64,
    growth_threshold: i64,
    c1: bool,
    c2: bool,
    c3: bool,
    emergency: bool,
    window_shrunk: bool,
    window_shrink: bool,
    window_shrink_threshold: i64,
    current_window: i64,
    previous_window: i64,
}

pub fn decide(state: &GovernState, input: &DecideInput) -> Verdict {
    let cfg = input.config.clone().unwrap_or_default();
    let mut s = state.clone();
    let hits = evaluate(input, &cfg, &s);
    // 重武装只依赖未治理输出的增长；在开放工具调用短路之前先生效（原实现同序）。
    if s.governed && hits.growth >= hits.growth_threshold {
        s.governed = false;
    }
    let rearmed = !s.governed;

    if cfg.refuse_open_tool_calls && input.open_tool_calls {
        return blocked_verdict(blocked_conditions(&hits, input, &cfg), rearmed, &s);
    }
    // 窗口水位写回：未缩窗/变大（含首次观察）或缩窗已触发预压时才更新；
    // 缩窗未达门槛时保留旧记录，占用涨上来仍可触发。
    if hits.current_window > 0
        && (hits.previous_window == 0
            || hits.current_window >= hits.previous_window
            || hits.window_shrink)
    {
        s.last_context_window = hits.current_window;
    }

    let compressible = hits.effective_unmanaged;
    let share_gate = share_gate(&cfg, compressible, input.surface_tokens);
    let suppressed_by_share = !share_gate && (hits.c1 || hits.c2 || hits.c3);
    let c1e = hits.c1 && share_gate;
    let c2e = hits.c2 && share_gate;
    let c3e = hits.c3 && share_gate;
    let hit = c1e || c2e || c3e;
    let deferred_by_ccr = input.ccr_folded > 0 && c1e && !c2e && !c3e;
    let should_compact =
        hits.emergency || hits.window_shrink || (hit && rearmed && !deferred_by_ccr);
    let reason = pick_reason(
        &hits,
        rearmed,
        suppressed_by_share,
        deferred_by_ccr,
        c1e,
        c2e,
        c3e,
    );

    let conditions = Conditions {
        ratio: hits.ratio,
        pressure_tokens: hits.tokens_now,
        pressure_threshold: hits.pressure_threshold,
        capped_ratio: hits.capped_ratio,
        count: input.unmanaged.len(),
        tokens: input.total_unmanaged_tokens,
        shadowable: hits.effective_unmanaged,
        shadowable_raw: input.shadowable_tokens,
        count_threshold: hits.count_threshold,
        tokens_threshold: hits.tokens_threshold,
        growth: hits.growth,
        growth_threshold: hits.growth_threshold,
        c1: hits.c1,
        c2: hits.c2,
        c3: hits.c3,
        deferred_by_ccr,
        emergency: hits.emergency,
        emergency_ratio: cfg.emergency_ratio,
        window_shrunk: hits.window_shrunk,
        window_shrink: hits.window_shrink,
        window_shrink_threshold: hits.window_shrink_threshold,
        window: hits.current_window,
        previous_window: hits.previous_window,
        compressible,
        surface_tokens: input.surface_tokens,
        min_context_share: cfg.min_context_share,
        share_gate,
        suppressed_by_share,
    };

    Verdict {
        should_compact,
        reason: reason.to_string(),
        conditions,
        rearmed,
        blocked: None,
        state: s,
    }
}

/// 计算三条件原始命中与诊断量（只读状态，不写回）。
fn evaluate(input: &DecideInput, cfg: &GovernConfig, s: &GovernState) -> Hits {
    let pressure = input.pressure.as_ref();
    let ratio = pressure.and_then(Pressure::ratio);
    let window = pressure.and_then(|p| p.context_window).unwrap_or(0);

    let growth_threshold_value = growth_threshold(cfg, window);
    let growth = growth_status(input.total_unmanaged_tokens, s.governed_tokens, 0).0;
    let current_window = window.max(0);
    let previous_window = s.last_context_window.max(0);
    let window_shrunk =
        current_window > 0 && previous_window > 0 && current_window < previous_window;
    let shrink_threshold = window_shrink_threshold(cfg, current_window);
    let tokens_now = pressure.and_then(Pressure::token_count);
    let window_shrink = window_shrunk && tokens_now.map(|t| t >= shrink_threshold).unwrap_or(false);

    let pressure_threshold_value = pressure_threshold(cfg, window);
    let c1 = tokens_now
        .map(|t| t >= pressure_threshold_value)
        .unwrap_or(false);
    let emergency =
        cfg.emergency_ratio > 0.0 && ratio.map(|r| r >= cfg.emergency_ratio).unwrap_or(false);

    let count_threshold_value = count_threshold(cfg, window);
    let tokens_threshold_value = unmanaged_tokens_threshold(cfg, window);
    let effective_unmanaged = input
        .shadowable_tokens
        .unwrap_or(input.total_unmanaged_tokens);
    let volume_hit = effective_unmanaged >= tokens_threshold_value;
    let count_bypass = (input.unmanaged.len() as i64)
        >= count_threshold_value * cfg.count_bypass_count
        && (effective_unmanaged as f64)
            >= (tokens_threshold_value as f64) * cfg.count_bypass_tokens_ratio;
    let c3 = growth >= growth_threshold_value;

    Hits {
        ratio,
        window,
        tokens_now,
        pressure_threshold: pressure_threshold_value,
        capped_ratio: capped_ratio(pressure, cfg),
        count_threshold: count_threshold_value,
        tokens_threshold: tokens_threshold_value,
        effective_unmanaged,
        growth,
        growth_threshold: growth_threshold_value,
        c1,
        c2: volume_hit || count_bypass,
        c3,
        emergency,
        window_shrunk,
        window_shrink,
        window_shrink_threshold: shrink_threshold,
        current_window,
        previous_window,
    }
}

/// 触发原因（单值，按优先级取第一个命中）。
fn pick_reason(
    hits: &Hits,
    rearmed: bool,
    suppressed_by_share: bool,
    deferred_by_ccr: bool,
    c1e: bool,
    c2e: bool,
    c3e: bool,
) -> &'static str {
    if hits.emergency {
        "emergency"
    } else if hits.window_shrink {
        "window-shrink"
    } else if !rearmed {
        "not-rearmed"
    } else if suppressed_by_share {
        "too-small-share"
    } else if deferred_by_ccr {
        "ccr-deferred"
    } else if c1e {
        "pressure-ratio"
    } else if c2e {
        "unmanaged-bulk"
    } else if c3e {
        "growth-step"
    } else {
        "none"
    }
}

/// 开放工具调用短路时的诊断条件（未进入条件计算）。
fn blocked_conditions(hits: &Hits, input: &DecideInput, cfg: &GovernConfig) -> Conditions {
    Conditions {
        ratio: hits.ratio,
        pressure_tokens: hits.tokens_now,
        pressure_threshold: hits.pressure_threshold,
        capped_ratio: None,
        count: input.unmanaged.len(),
        tokens: input.total_unmanaged_tokens,
        shadowable: input
            .shadowable_tokens
            .unwrap_or(input.total_unmanaged_tokens),
        shadowable_raw: input.shadowable_tokens,
        count_threshold: hits.count_threshold,
        tokens_threshold: hits.tokens_threshold,
        growth: 0,
        growth_threshold: hits.growth_threshold,
        c1: false,
        c2: false,
        c3: false,
        deferred_by_ccr: false,
        emergency: false,
        emergency_ratio: cfg.emergency_ratio,
        window_shrunk: false,
        window_shrink: false,
        window_shrink_threshold: hits.window_shrink_threshold,
        window: hits.window,
        previous_window: 0,
        compressible: input.total_unmanaged_tokens,
        surface_tokens: input.surface_tokens,
        min_context_share: cfg.min_context_share,
        share_gate: true,
        suppressed_by_share: false,
    }
}

/// 预检：是否必须扫描/逐条计价未治理输出才能判定本轮触发。
pub fn unmanaged_scan_needed(
    state: Option<&GovernState>,
    pressure: Option<&Pressure>,
    upper_bound_tokens: Option<i64>,
    cfg: &GovernConfig,
) -> bool {
    let bound = upper_bound_tokens.filter(|b| *b >= 0).unwrap_or(i64::MAX);
    let ratio = pressure.and_then(Pressure::ratio);
    let window = pressure.and_then(|p| p.context_window).unwrap_or(0);
    let current_window = if window > 0 { window } else { 0 };

    if cfg.emergency_ratio > 0.0 && ratio.map(|r| r >= cfg.emergency_ratio).unwrap_or(false) {
        return true;
    }

    let previous_window = state.map(|s| s.last_context_window).unwrap_or(0).max(0);
    if current_window > 0 && previous_window > 0 && current_window < previous_window {
        let threshold = window_shrink_threshold(cfg, current_window);
        if pressure
            .and_then(Pressure::token_count)
            .map(|t| t >= threshold)
            .unwrap_or(false)
        {
            return true;
        }
    }

    if bound == i64::MAX {
        return true;
    }
    let governed = state.map(|s| s.governed).unwrap_or(false);
    let governed_tokens = state.map(|s| s.governed_tokens).unwrap_or(0).max(0);
    let growth_upper = if governed && governed_tokens > 0 {
        (bound - governed_tokens).max(0)
    } else {
        bound
    };
    if growth_upper >= growth_threshold(cfg, window) {
        return true;
    }
    if governed {
        return false;
    }
    if pressure
        .and_then(Pressure::token_count)
        .map(|t| t >= pressure_threshold(cfg, window))
        .unwrap_or(false)
    {
        return true;
    }
    let count_threshold_value = count_threshold(cfg, window);
    let tokens_threshold_value = unmanaged_tokens_threshold(cfg, window);
    let bypass_count = count_threshold_value * cfg.count_bypass_count;
    let bypass_ratio = cfg.count_bypass_tokens_ratio;
    let c2_min_tokens = if bypass_count <= 0 || bypass_ratio.is_nan() || bypass_ratio <= 0.0 {
        0
    } else {
        tokens_threshold_value.min((tokens_threshold_value as f64 * bypass_ratio).floor() as i64)
    };
    bound >= c2_min_tokens
}

/// 封顶窗口压力比例（仅诊断用）。
fn capped_ratio(pressure: Option<&Pressure>, cfg: &GovernConfig) -> Option<f64> {
    let p = pressure?;
    let raw = p.ratio()?;
    let _ = raw;
    let eff = effective_window(p.context_window.unwrap_or(0), cfg);
    if eff <= 0 {
        return None;
    }
    let tokens = p.token_count()?;
    Some(tokens as f64 / eff as f64)
}

fn share_gate(cfg: &GovernConfig, compressible: i64, surface_tokens: Option<i64>) -> bool {
    let share = cfg.min_context_share;
    if share.is_nan() || share <= 0.0 {
        return true;
    }
    let Some(surface) = surface_tokens.filter(|s| *s > 0) else {
        return true;
    };
    (compressible as f64) >= (surface as f64) * share
}

fn blocked_verdict(conditions: Conditions, rearmed: bool, state: &GovernState) -> Verdict {
    Verdict {
        should_compact: false,
        reason: "open-tool-calls".to_string(),
        conditions,
        rearmed,
        blocked: Some("末尾存在未返回的工具调用，跳过压缩以保护配对".to_string()),
        state: state.clone(),
    }
}
