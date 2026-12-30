//! 治理配置：跨宿主共用的默认阈值与窗口换算公式。
//!
//! 字段名沿用 JSON 侧契约（camelCase，dsh `DEFAULT_CONFIG` 的键），
//! 供 freehand（serde_json 直接读）与 dsh（wasm 传 JSON）共用同一份口径。

use serde::{Deserialize, Serialize};

/// 统一 chars/token 换算常数（freehand 与 dsh 同源）。
pub const CHARS_PER_TOKEN: f64 = 3.5;
/// 小输出豁免（token）：tool/result 计价不超过该值时不记为未治理输出。
pub const KEEP_SMALL_TOKENS: i64 = 228;
/// 比例门槛的参考窗口：c2/c3 的「窗口×比例」项按 min(实际窗口, 该值) 计算。
pub const REFERENCE_WINDOW: i64 = 200000;
/// 窗口变小预压阈值比例（对齐 freehand `min_context_ratio`）。
/// 保留最近工具对数量（两侧默认都是 5）。
pub const KEEP_RECENT_TOOL_PAIRS: i64 = 5;

pub const WINDOW_SHRINK_RATIO: f64 = 0.15;

/// 治理配置（全部字段可被宿主 Config 覆盖）。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GovernConfig {
    pub enabled: bool,
    /// 条件①：token 压力门槛（token）= max(minPressureTokens, 真实窗口 × pressureWindowRatio)。
    pub min_pressure_tokens: i64,
    pub pressure_window_ratio: f64,
    /// 紧急兜底：真实窗口占比达到该比例时无视重武装与收益闸门；0 = 关闭。
    pub emergency_ratio: f64,
    /// 条件②：未治理工具输出条数门槛 = max(minUnmanagedCount, window/countDivisor)。
    pub min_unmanaged_count: i64,
    pub count_divisor: i64,
    pub keep_small_tokens: i64,
    /// 条数旁路：条数极多且体量过半时也触发。
    pub count_bypass_count: i64,
    pub count_bypass_tokens_ratio: f64,
    /// 条件②：体量门槛 tokens = max(minUnmanagedTokens, 有效窗口 * unmanagedWindowRatio)。
    pub min_unmanaged_tokens: i64,
    pub unmanaged_window_ratio: f64,
    /// 条件③：增长步长 tokens = max(minGrowthTokens, 有效窗口 * growthWindowRatio)。
    pub min_growth_tokens: i64,
    pub growth_window_ratio: f64,
    /// 比例门槛的参考窗口（c2/c3 与缩窗按 min(实际窗口, 该值) 计算）。
    pub reference_window: i64,
    /// 相对收益下限：可压量必须达到整个上下文体量的该比例；0 = 关闭。
    pub min_context_share: f64,
    /// 收益门槛：摘要最多占被压内容的该比例（0.4 = 至少削减 60%）。
    pub min_reduction_ratio: f64,
    pub framed_overhead_tokens: i64,
    pub min_shadow_tokens: i64,
    /// 选区：保留最近 contextWindow × retainRatio 的原文。
    pub retain_ratio: f64,
    pub min_retain_tokens: i64,
    /// 保留预算不超过当前 surface 用量的该比例。
    pub max_retain_surface_ratio: f64,
    /// c1 触发时的单次选区封顶（占 surface 总量的比例）。
    pub c1_max_shadow_ratio: f64,
    /// 末尾存在未返回工具调用时拒绝裁剪（保 call/result 配对）。
    pub refuse_open_tool_calls: bool,
    pub chars_per_token: f64,
    pub ccr_enabled: bool,
    pub ccr_mid_ratio: f64,
    pub ccr_excerpt_chars: i64,
    pub ccr_exempt_tools: Vec<String>,
    pub protected_tools: Vec<String>,
    pub ccr_keep_min_tokens: i64,
    pub ccr_keep_ratio: f64,
    pub ccr_doc_exempt: bool,
    pub ccr_doc_keep_tokens: i64,
    pub model_switch_enabled: bool,
    pub model_switch_threshold_ratio: f64,
    /// 治理后冷却秒数：刚治理过就跳过（紧急/预压/强制/显式标记除外）。
    pub cooldown_after_compact: i64,
}

impl Default for GovernConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            min_pressure_tokens: 30000,
            pressure_window_ratio: 0.08,
            emergency_ratio: 0.90,
            min_unmanaged_count: 20,
            count_divisor: 25000,
            keep_small_tokens: KEEP_SMALL_TOKENS,
            count_bypass_count: 2,
            count_bypass_tokens_ratio: 0.5,
            min_unmanaged_tokens: 9362,
            unmanaged_window_ratio: 0.10,
            min_growth_tokens: 71428,
            growth_window_ratio: 0.5,
            reference_window: REFERENCE_WINDOW,
            min_context_share: 0.05,
            min_reduction_ratio: 0.4,
            framed_overhead_tokens: 1600,
            min_shadow_tokens: 3000,
            retain_ratio: 0.16,
            min_retain_tokens: 65536,
            max_retain_surface_ratio: 0.5,
            c1_max_shadow_ratio: 0.5,
            refuse_open_tool_calls: true,
            chars_per_token: CHARS_PER_TOKEN,
            ccr_enabled: true,
            ccr_mid_ratio: 0.7,
            ccr_excerpt_chars: 0,
            ccr_exempt_tools: vec![
                "snap_retrieve".to_string(),
                "read".to_string(),
                "ctx_execute".to_string(),
                "ctx_search".to_string(),
            ],
            protected_tools: vec!["todo_write".to_string()],
            ccr_keep_min_tokens: 114,
            ccr_keep_ratio: 0.075,
            ccr_doc_exempt: true,
            ccr_doc_keep_tokens: 6857,
            model_switch_enabled: true,
            model_switch_threshold_ratio: 0.5,
            cooldown_after_compact: 700,
        }
    }
}

impl GovernConfig {
    /// 按 JSON 覆盖已知键（未知键忽略），缺省回落默认。
    pub fn resolve(patch: Option<&serde_json::Value>) -> Self {
        let cfg = Self::default();
        let Some(obj) = patch.and_then(serde_json::Value::as_object) else {
            return cfg;
        };
        let Ok(serde_json::Value::Object(mut map)) = serde_json::to_value(&cfg) else {
            return cfg;
        };
        for (key, value) in obj {
            if !value.is_null() && map.contains_key(key) {
                map.insert(key.clone(), value.clone());
            }
        }
        serde_json::from_value(serde_json::Value::Object(map)).unwrap_or(cfg)
    }
}
