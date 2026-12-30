//! 档位判定（freehand `should_compact` 的口径）：三条件 + 冷却 + 重武装 → 档位与原因码。
//!
//! 与 dsh 的 `decide` 共用同一套阈值公式，但输出形状不同：freehand 需要「full / ccr /
//! discard」三档与多条并行的原因说明，dsh 只需要单值 reason 与诊断量。两者共用阈值与
//! 条数/体量/增长/压力/缩窗的判定，差异在返回结构，由宿主各自映射成自己的文案。

use crate::config::GovernConfig;
use serde::{Deserialize, Serialize};

/// 治理档位：决定本轮是删条目（full）、可摘录（ccr）还是只清可丢弃项（discard）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tier {
    Full,
    Ccr,
    Discard,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Full => "full",
            Tier::Ccr => "ccr",
            Tier::Discard => "discard",
        }
    }
}

/// 上一次治理留下的水位（宿主从自己的状态文件读出后传入）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TierState {
    /// 上次治理时的未治理输出 token 数（无 `last_output_tokens` 时的回退基准）。
    pub last_output_tokens: Option<i64>,
    /// 上次治理时的 context tokens（重武装按增量判定）。
    pub last_context_tokens: Option<i64>,
    /// 上次档位（`full` / `ccr` / `discard`）。
    pub last_tier: Option<String>,
    /// 状态写入时刻（秒）；冷却窗口比较用。
    pub updated_at: Option<f64>,
}

/// 判定输入：宿主把会话事实折算成这些量。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TierInput {
    /// 当前 context token 占用；None 表示本轮读不到（条件①不成立）。
    pub context_tokens: Option<i64>,
    /// 压力有效门槛（已含窗口占比与封顶）；缺省回退 `config.min_pressure_tokens`。
    pub effective_floor: i64,
    /// 窗口占比项命中的额外闸门（false 时条件①不成立，除非紧急/预压）。
    pub pressure_floor_ok: bool,
    /// 未治理输出条数。
    pub output_count: i64,
    /// 未治理输出 token 总数。
    pub output_tokens: i64,
    /// 未治理输出字符数（`share_hit` 的字符口径）。
    pub output_chars: i64,
    /// 可丢弃（reasoning / developer 进度）字符数。
    pub discardable_chars: i64,
    /// 上下文总字符数。
    pub total_chars: i64,
    /// 显式治理触发标记是否存在。
    pub explicit: bool,
    /// 紧急兜底。
    pub emergency: bool,
    /// 窗口变小预压。
    pub preemptive: bool,
    /// 窗口占比（已折算成 token 门槛的那一项）；0 表示不适用。
    pub ccr_window_share: f64,
    /// 强制（跳过冷却与收益闸门）。
    pub force: bool,
    /// 当前时刻（秒）；冷却比较用。
    pub now_secs: f64,
    /// 宿主覆盖过的绝对门槛参数（None 时用 `config` 的对应项）。
    pub config: Option<GovernConfig>,
}

/// 原因码：宿主按自己的文案表渲染成中文说明。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TierReason {
    /// 显式治理触发标记。
    Explicit,
    /// 紧急兜底（无视重武装）。
    Emergency,
    /// 窗口变小预压（无视重武装，仅压一次）。
    Preemptive,
    /// 条数 × 体量双门槛。
    Bulk,
    /// 条数旁路（条数极多、体量过半）。
    BulkBypass,
    /// 增长步长达标。
    Growth,
    /// 压力升级全量档（体量/增长已命中，压力同步存在）。
    PressureWithFull,
    /// 仅压力把全量档拉起来（体量/增长未命中）。
    PressureUpgrade,
    /// 仅压力命中走无损档。
    PressureCcr,
    /// 仅压力命中，只清可丢弃项。
    PressureDiscard,
    /// 无损前移档达到全量门槛的一定比例。
    MidTier,
    /// 可压量不足，等攒够再压。
    WaitShare,
    /// 上轮已走 ccr 且本轮仅压力命中，分档延迟。
    DeferCcr,
}

/// 判定结果。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TierVerdict {
    /// 命中的档位；None 表示本轮不治理。
    pub tier: Option<Tier>,
    /// 命中的原因（可多条，顺序与宿主文案顺序一致）。
    pub reasons: Vec<TierReason>,
    /// 冷却中（不触发且无原因）。
    pub cooling_down: bool,
    /// 各条件的原始命中，供宿主诊断/状态展示。
    pub pressure_hit: bool,
    pub bulk_hit: bool,
    pub growth_hit: bool,
    pub share_hit: bool,
    pub mid_hit: bool,
    /// 是否重武装（条件① 的增长解锁）。
    pub rearmed: bool,
}

/// 档位判定：与 freehand `should_compact_with` 同口径。
pub fn decide_tier(state: &TierState, input: &TierInput) -> TierVerdict {
    let cfg = input.config.clone().unwrap_or_default();
    let min_share = cfg.min_context_share;
    if in_cooldown(state, input, &cfg) {
        return TierVerdict {
            cooling_down: true,
            ..Default::default()
        };
    }

    let (pressure_hit, rearmed, emergency_reason, preemptive_reason) =
        pressure_state(state, input, &cfg);
    let mut reasons: Vec<TierReason> = Vec::new();
    if input.explicit {
        reasons.push(TierReason::Explicit);
    }
    if emergency_reason {
        reasons.push(TierReason::Emergency);
    }
    if preemptive_reason {
        reasons.push(TierReason::Preemptive);
    }

    let bulk_reason = bulk_hit(input, &cfg);
    let bulk = bulk_reason.is_some();
    let growth = growth_hit(state, input, &cfg);
    if let Some(r) = bulk_reason {
        reasons.push(r);
    }
    if growth {
        reasons.push(TierReason::Growth);
    }

    let mid_count = (cfg.min_unmanaged_count as f64 * cfg.ccr_mid_ratio).floor() as i64;
    let mid_tokens = (cfg.min_unmanaged_tokens as f64 * cfg.ccr_mid_ratio).floor() as i64;
    let mid_hit =
        input.output_count >= mid_count.max(1) && input.output_tokens >= mid_tokens.max(1);
    let share_hit = input.total_chars <= 0
        || (input.output_chars as f64) >= (input.total_chars as f64) * min_share;
    let low_hit = mid_hit && share_hit;
    let other_pressure_hit = pressure_hit
        && (input.discardable_chars as f64)
            >= ((input.total_chars as f64 * min_share / 4.0) as i64).max(1) as f64;
    let full_hit = bulk || growth || input.explicit || input.emergency;

    let base = TierVerdict {
        pressure_hit,
        bulk_hit: bulk,
        growth_hit: growth,
        share_hit,
        mid_hit,
        rearmed,
        ..Default::default()
    };

    if !(pressure_hit || full_hit || mid_hit || other_pressure_hit) {
        return base;
    }
    if full_hit {
        return full_tier(base, input, &reasons, share_hit);
    }
    ccr_tier(base, state, input, reasons, low_hit, other_pressure_hit)
}

/// 冷却期：非紧急/预压/强制且未命中显式标记时，刚治理过就跳过。
fn in_cooldown(state: &TierState, input: &TierInput, cfg: &GovernConfig) -> bool {
    let cooldown_s = cfg.cooldown_after_compact.max(0);
    if cooldown_s <= 0 || input.emergency || input.preemptive || input.force || input.explicit {
        return false;
    }
    let Some(updated) = state.updated_at else {
        return false;
    };
    input.now_secs - updated < cooldown_s as f64
}

/// 条件① 的压力状态：返回 (命中, 重武装, 紧急, 预压)。
fn pressure_state(
    state: &TierState,
    input: &TierInput,
    cfg: &GovernConfig,
) -> (bool, bool, bool, bool) {
    let Some(ct) = input.context_tokens else {
        return (false, false, false, false);
    };
    if ct < cfg.min_pressure_tokens || !input.pressure_floor_ok {
        return (false, false, false, false);
    }
    let rearm_delta = (cfg.min_pressure_tokens / 4).max(1);
    let rearmed = match state.last_context_tokens {
        None => true,
        Some(lt) => ct >= lt + rearm_delta,
    };
    if input.emergency {
        return (true, rearmed, true, false);
    }
    if rearmed {
        return (true, true, false, false);
    }
    if input.preemptive {
        return (true, false, false, true);
    }
    (false, false, false, false)
}

/// 条件② 条数 × 体量：先看双门槛，再看条数旁路（条数极多且体量过半）。
fn bulk_hit(input: &TierInput, cfg: &GovernConfig) -> Option<TierReason> {
    if input.output_count >= cfg.min_unmanaged_count
        && input.output_tokens >= cfg.min_unmanaged_tokens
    {
        return Some(TierReason::Bulk);
    }
    if input.output_count >= cfg.min_unmanaged_count * cfg.count_bypass_count
        && input.output_tokens >= cfg.min_unmanaged_tokens / 2
    {
        return Some(TierReason::BulkBypass);
    }
    None
}

/// 条件③ 增长步长：相对上次治理的未治理输出增量。
fn growth_hit(state: &TierState, input: &TierInput, cfg: &GovernConfig) -> bool {
    let Some(baseline) = state.last_output_tokens else {
        return false;
    };
    let growth = cfg.min_growth_tokens.max(1);
    input.output_tokens - baseline >= growth
}

fn full_tier(
    mut base: TierVerdict,
    input: &TierInput,
    reasons: &[TierReason],
    share_hit: bool,
) -> TierVerdict {
    if !share_hit && !input.explicit && !input.emergency && !input.preemptive {
        base.reasons = vec![TierReason::WaitShare];
        return base;
    }
    let mut out = reasons.to_vec();
    if base.pressure_hit {
        // 体量/增长已命中时压力只是同步存在；仅压力升级全量档时是另一句文案（宿主区分）。
        // 体量/增长已命中时压力只是同步存在；仅压力升级全量档是另一句文案（宿主区分）。
        out.push(
            if base.bulk_hit || base.growth_hit || input.explicit || input.emergency {
                TierReason::PressureWithFull
            } else {
                TierReason::PressureUpgrade
            },
        );
    }
    base.tier = Some(Tier::Full);
    base.reasons = out;
    base
}

fn ccr_tier(
    mut base: TierVerdict,
    state: &TierState,
    input: &TierInput,
    mut reasons: Vec<TierReason>,
    low_hit: bool,
    other_pressure_hit: bool,
) -> TierVerdict {
    if !low_hit && !other_pressure_hit && !input.preemptive {
        if base.mid_hit && !base.share_hit {
            base.reasons = vec![TierReason::WaitShare];
        }
        return base;
    }
    if other_pressure_hit && !low_hit {
        reasons.push(TierReason::PressureDiscard);
        base.tier = Some(Tier::Discard);
        base.reasons = reasons;
        return base;
    }
    if state.last_tier.as_deref() == Some("ccr") && !low_hit && !input.preemptive {
        base.reasons = vec![TierReason::DeferCcr];
        return base;
    }
    if base.mid_hit {
        reasons.push(TierReason::MidTier);
    }
    if base.pressure_hit && !low_hit {
        reasons.push(TierReason::PressureCcr);
    }
    base.tier = Some(Tier::Ccr);
    base.reasons = reasons;
    base
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(tokens: i64) -> TierInput {
        TierInput {
            context_tokens: Some(tokens),
            effective_floor: 30000,
            pressure_floor_ok: true,
            output_count: 1,
            output_tokens: 10000,
            output_chars: 10000,
            discardable_chars: 0,
            total_chars: 100000,
            explicit: false,
            emergency: false,
            preemptive: false,
            force: false,
            now_secs: 1_000_000.0,
            ccr_window_share: 0.0,
            config: None,
        }
    }

    #[test]
    fn bulk_double_gate_and_count_bypass() {
        let mut i = input(1000);
        i.output_count = 20;
        i.output_tokens = 9362;
        i.output_chars = 32767;
        i.total_chars = 100000;
        let v = decide_tier(&TierState::default(), &i);
        assert_eq!(
            v.tier,
            Some(Tier::Full),
            "reasons={:?} share_hit={} mid_hit={}",
            v.reasons,
            v.share_hit,
            v.mid_hit
        );
        assert!(v.reasons.contains(&TierReason::Bulk), "{:?}", v.reasons);

        // 条数旁路：2× 条数 + 过半体量
        let mut b = input(1000);
        b.output_count = 40;
        b.output_tokens = 4681;
        b.output_chars = 32767;
        b.total_chars = 100000;
        let v = decide_tier(&TierState::default(), &b);
        assert_eq!(
            v.tier,
            Some(Tier::Full),
            "bypass reasons={:?} share={} mid={} bulk={} growth={}",
            v.reasons,
            v.share_hit,
            v.mid_hit,
            v.bulk_hit,
            v.growth_hit
        );
        assert!(
            v.reasons.contains(&TierReason::BulkBypass),
            "{:?}",
            v.reasons
        );

        // 39 条不够旁路
        let mut e = input(1000);
        e.output_count = 39;
        e.output_tokens = 9362;
        e.output_chars = 32767;
        e.total_chars = 100000;
        let v = decide_tier(&TierState::default(), &e);
        assert!(v.reasons != vec![TierReason::BulkBypass]);
    }

    #[test]
    fn pressure_rearm_and_preemptive() {
        let cfg = GovernConfig {
            min_context_share: 0.0,
            ..GovernConfig::default()
        };
        let mut i = input(100000);
        i.config = Some(cfg.clone());
        i.discardable_chars = 50000;
        let v = decide_tier(&TierState::default(), &i);
        assert!(v.pressure_hit && v.rearmed);
        assert_eq!(v.tier, Some(Tier::Discard), "reasons={:?}", v.reasons);
        // 未达条数/体量门槛、仅压力命中且无可丢弃项时不触发
        i.discardable_chars = 0;
        let v = decide_tier(&TierState::default(), &i);
        assert!(v.tier.is_none(), "{:?}", v.reasons);

        // 已治理且未增长到重武装门槛 → 不触发
        let st = TierState {
            last_context_tokens: Some(100000),
            ..TierState::default()
        };
        let v = decide_tier(&st, &i);
        assert!(v.tier.is_none(), "{:?}", v.reasons);

        // 预压无视重武装
        let mut p = i.clone();
        p.preemptive = true;
        let v = decide_tier(&st, &p);
        assert!(v.reasons.contains(&TierReason::Preemptive));
        assert!(v.tier.is_some());

        // 紧急兜底
        let mut em = i.clone();
        em.emergency = true;
        let v = decide_tier(&st, &em);
        assert!(v.reasons.contains(&TierReason::Emergency));
        assert_eq!(v.tier, Some(Tier::Full));
    }

    #[test]
    fn cooldown_skips_unless_forced() {
        let st = TierState {
            updated_at: Some(1_000_000.0),
            ..TierState::default()
        };
        let mut i = input(100000);
        i.now_secs = 1_000_100.0;
        i.config = Some(GovernConfig {
            min_context_share: 0.0,
            ..GovernConfig::default()
        });
        let v = decide_tier(&st, &i);
        assert!(v.cooling_down && v.tier.is_none());

        i.force = true;
        i.discardable_chars = 50000;
        let v = decide_tier(&st, &i);
        assert!(!v.cooling_down);
        assert!(v.tier.is_some(), "reasons={:?}", v.reasons);
    }

    #[test]
    fn growth_step_unlocks() {
        let st = TierState {
            last_output_tokens: Some(0),
            ..TierState::default()
        };
        let mut i = input(1000);
        i.output_tokens = 72000;
        i.output_chars = 252000;
        i.total_chars = 1000000;
        let v = decide_tier(&st, &i);
        assert!(v.growth_hit, "{:?}", v.reasons);
        assert_eq!(v.tier, Some(Tier::Full));
    }
}
