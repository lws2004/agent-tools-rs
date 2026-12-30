//! 阈值换算（纯函数）：所有宿主与状态展示共用同一份口径。

use crate::config::{GovernConfig, WINDOW_SHRINK_RATIO};

/// chars → tokens：向下取整，负值归零（对齐 freehand `chars_to_tokens`）。
pub fn chars_to_tokens(chars: i64) -> i64 {
    if chars <= 0 {
        return 0;
    }
    (chars as f64 / crate::config::CHARS_PER_TOKEN) as i64
}

/// tokens → chars：四舍六入五成双，对齐 Rust `round_ties_even`。
pub fn tokens_to_chars(tokens: i64) -> i64 {
    if tokens <= 0 {
        return 0;
    }
    (tokens as f64 * crate::config::CHARS_PER_TOKEN).round_ties_even() as i64
}

/// 比例门槛用的有效窗口：实际窗口封顶到 `referenceWindow`。
pub fn effective_window(window: i64, cfg: &GovernConfig) -> i64 {
    let w = if window > 0 { window } else { 0 };
    let reference = if cfg.reference_window > 0 {
        cfg.reference_window
    } else {
        i64::MAX
    };
    w.min(reference)
}

/// 条件①压力门槛（token）：max(绝对下限, 真实窗口 × 比例)，窗口不封顶。
pub fn pressure_threshold(cfg: &GovernConfig, window: i64) -> i64 {
    let w = if window > 0 { window } else { 0 };
    let scaled = (w as f64 * cfg.pressure_window_ratio).floor() as i64;
    cfg.min_pressure_tokens.max(scaled)
}

/// 条件②条数门槛 = max(minUnmanagedCount, 有效窗口 / countDivisor)。
pub fn count_threshold(cfg: &GovernConfig, window: i64) -> i64 {
    cfg.min_unmanaged_count
        .max(effective_window(window, cfg) / cfg.count_divisor.max(1))
}

/// 条件②体量门槛（token）= max(minUnmanagedTokens, 有效窗口 × unmanagedWindowRatio)。
pub fn unmanaged_tokens_threshold(cfg: &GovernConfig, window: i64) -> i64 {
    let scaled = (effective_window(window, cfg) as f64 * cfg.unmanaged_window_ratio).floor() as i64;
    cfg.min_unmanaged_tokens.max(scaled)
}

/// 条件③增长门槛（token）= max(minGrowthTokens, 有效窗口 × growthWindowRatio)。
pub fn growth_threshold(cfg: &GovernConfig, window: i64) -> i64 {
    let scaled = (effective_window(window, cfg) as f64 * cfg.growth_window_ratio).floor() as i64;
    cfg.min_growth_tokens.max(scaled)
}

/// 窗口缺省时的回退值（freehand 在事件与配置都取不到窗口时按 200K 估算）。
pub fn fallback_window() -> i64 {
    crate::config::REFERENCE_WINDOW
}

/// 比例型压力门槛：min(窗口或回退值, referenceWindow) × ratio，至少 1。
/// freehand `resolve_min_tokens_with` 的 `min_context_ratio` 路径即此公式。
pub fn ratio_floor(window: i64, reference_window: i64, ratio: f64) -> i64 {
    let base = if window > 0 {
        window
    } else {
        fallback_window()
    };
    let reference = if reference_window > 0 {
        reference_window
    } else {
        crate::config::REFERENCE_WINDOW
    };
    let capped = base.min(reference);
    ((capped as f64 * ratio) as i64).max(1)
}

/// 窗口变小预压门槛（token）：有效窗口 × 0.15，至少 1。
pub fn window_shrink_threshold(cfg: &GovernConfig, window: i64) -> i64 {
    let base = effective_window(window, cfg);
    if base <= 0 {
        return 0;
    }
    ((base as f64 * WINDOW_SHRINK_RATIO).floor() as i64).max(1)
}

/// 选区 token 下限：摘要框架固定开销 / 最小削减比例，与绝对下限取大。
pub fn shadow_floor(cfg: &GovernConfig) -> i64 {
    let ratio = if cfg.min_reduction_ratio > 0.0 {
        cfg.min_reduction_ratio
    } else {
        1.0
    };
    let framed = (cfg.framed_overhead_tokens as f64 / ratio).ceil() as i64;
    cfg.min_shadow_tokens.max(framed)
}

/// 从窗口算保留 token 预算，并按当前 surface 实际用量封顶。
pub fn retain_budget(window: i64, cfg: &GovernConfig, surface_tokens: Option<i64>) -> i64 {
    let w = if window > 0 { window } else { 0 };
    let mut budget = cfg
        .min_retain_tokens
        .max((w as f64 * cfg.retain_ratio).floor() as i64);
    if let Some(surface) = surface_tokens {
        if surface > 0 {
            let capped = (surface as f64 * cfg.max_retain_surface_ratio).floor() as i64;
            let hard_floor = cfg.min_retain_tokens.min((surface - 1).max(0));
            let room = surface - shadow_floor(cfg);
            let floor = if room > 0 {
                hard_floor.min(room)
            } else {
                hard_floor
            };
            budget = floor.max(budget.min(capped));
        }
    }
    budget
}

/// 模型切换压缩阈值：surface 达到目标窗口（封顶 referenceWindow）水位时返回阈值。
pub fn switch_compact_threshold(
    cfg: &GovernConfig,
    target_window: i64,
    surface_tokens: i64,
    rearmed: bool,
) -> Option<i64> {
    if !cfg.model_switch_enabled || !rearmed || target_window <= 0 || surface_tokens < 0 {
        return None;
    }
    let eff = effective_window(target_window, cfg);
    let threshold = (eff as f64 * cfg.model_switch_threshold_ratio).floor() as i64;
    if surface_tokens >= threshold {
        Some(threshold)
    } else {
        None
    }
}

/// CCR 摘录保留量（字符）：0 配置时按 c2 体量阈值 token × 比例自适应。
pub fn ccr_excerpt_chars(cfg: &GovernConfig, window: i64) -> i64 {
    if cfg.ccr_excerpt_chars > 0 {
        return cfg.ccr_excerpt_chars;
    }
    let base = unmanaged_tokens_threshold(cfg, window);
    let keep_tokens = cfg
        .ccr_keep_min_tokens
        .max((base as f64 * cfg.ccr_keep_ratio).floor() as i64);
    tokens_to_chars(keep_tokens)
}

/// 增长余量：`(growth, remaining)`。
///
/// `growth` = 未治理量相对上次治理的增量（未治理过则取全部）；`remaining` = 还差多少到门槛。
/// 状态展示与判定同口径（`decide` 的 c3 用同一个 growth）。
pub fn growth_status(unmanaged_tokens: i64, governed_tokens: i64, threshold: i64) -> (i64, i64) {
    let growth = if governed_tokens > 0 {
        (unmanaged_tokens - governed_tokens).max(0)
    } else {
        unmanaged_tokens
    };
    (growth, (threshold - growth).max(0))
}

/// 节省的 token 估算：`max(1, ceil(chars / charsPerToken))`。
///
/// 参数压缩、摘录折叠都用它把字符差折算成 token，保证「至少记 1」。
pub fn tokens_saved(saved_chars: i64, chars_per_token: f64) -> i64 {
    if saved_chars <= 0 {
        return 0;
    }
    let per = if chars_per_token > 0.0 {
        chars_per_token
    } else {
        crate::config::CHARS_PER_TOKEN
    };
    ((saved_chars as f64) / per).ceil().max(1.0) as i64
}
