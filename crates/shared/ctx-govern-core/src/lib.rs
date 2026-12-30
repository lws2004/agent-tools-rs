//! 跨 agent 的上下文治理判定核心（纯函数，无 IO、无宿主依赖）。
//!
//! 把 freehand `post_turn` 与 dsh `dsh-compact-governor` 共用的触发纪律抽成一份实体：
//! 阈值换算（`threshold`）、三条件判定与重武装（`decide`）、压缩选区（`selection`）。
//! 各宿主只负责读取自己的会话/压力/未治理输出、持久化自己的状态、执行自己的压缩。
//!
//! 入口：
//! - Rust 宿主直接调用 `decide` / `select_range` / `threshold::*`；
//! - JS 宿主（dsh）经 `wasm` 模块的 JSON 接口同步内嵌调用同名语义。

pub mod args;
pub mod classify;
pub mod config;
pub mod content;
pub mod decide;
pub mod excerpt;
pub mod notice;
pub mod selection;
pub mod sketch;
pub mod threshold;
pub mod tier;

#[cfg(target_arch = "wasm32")]
pub mod wasm;

#[cfg(test)]
mod tests;

pub use config::GovernConfig;
pub use decide::{
    decide, mark_governed, unmanaged_scan_needed, DecideInput, GovernState, Pressure, Unmanaged,
    Verdict,
};
pub use selection::{
    select_range, select_range_bounds, shadow_tokens, shadowable_unmanaged_tokens, Bounds, Node,
    SelectInput,
};
pub use threshold::{
    ccr_excerpt_chars, chars_to_tokens, count_threshold, effective_window, growth_threshold,
    pressure_threshold, ratio_floor, retain_budget, shadow_floor, switch_compact_threshold,
    tokens_to_chars, unmanaged_tokens_threshold, window_shrink_threshold,
};
