//! 共享内核的行为锁定：口径取自 freehand 与 dsh 两侧既有断言。

use crate::config::GovernConfig;
use crate::decide::{
    decide, mark_governed, unmanaged_scan_needed, DecideInput, GovernState, Pressure, Unmanaged,
};
use crate::selection::{select_range, select_range_bounds, Bounds, Node, SelectInput};
use crate::threshold::*;

fn pressure(pressure_tokens: i64, window: i64) -> Pressure {
    Pressure {
        pressure_tokens: Some(pressure_tokens),
        projected_tokens: None,
        context_window: Some(window),
    }
}

#[test]
fn 条件一_压力门槛按真实窗口不封顶() {
    let cfg = GovernConfig::default();
    assert_eq!(pressure_threshold(&cfg, 200000), 30000);
    assert_eq!(pressure_threshold(&cfg, 960000), 76800);
    assert_eq!(pressure_threshold(&cfg, 1000000), 80000);
    assert_eq!(pressure_threshold(&cfg, 100000), 30000);
}

#[test]
fn 条件一_小于门槛不触发_达到门槛触发() {
    let state = GovernState::default();
    let lo = decide(
        &state,
        &DecideInput {
            pressure: Some(Pressure {
                pressure_tokens: Some(28000),
                projected_tokens: None,
                context_window: Some(200000),
            }),
            ..Default::default()
        },
    );
    assert!(!lo.conditions.c1);
    let hi = decide(
        &state,
        &DecideInput {
            pressure: Some(Pressure {
                pressure_tokens: Some(40000),
                projected_tokens: None,
                context_window: Some(200000),
            }),
            ..Default::default()
        },
    );
    assert!(hi.conditions.c1);
    assert!(hi.should_compact);
    assert_eq!(hi.reason, "pressure-ratio");
}

#[test]
fn 条件一_优先用_projected_tokens() {
    let d = decide(
        &GovernState::default(),
        &DecideInput {
            pressure: Some(Pressure {
                pressure_tokens: Some(1000),
                projected_tokens: Some(80000),
                context_window: Some(1_000_000),
            }),
            ..Default::default()
        },
    );
    assert_eq!(d.conditions.pressure_tokens, Some(80000));
    assert_eq!(d.conditions.pressure_threshold, 80000);
    assert!(d.conditions.c1);
    assert_eq!(d.reason, "pressure-ratio");
}

#[test]
fn 开放工具调用时拒绝裁剪() {
    let d = decide(
        &GovernState::default(),
        &DecideInput {
            pressure: Some(pressure(180000, 200000)),
            open_tool_calls: true,
            ..Default::default()
        },
    );
    assert!(!d.should_compact);
    assert_eq!(d.reason, "open-tool-calls");
    assert!(d.blocked.is_some());
}

#[test]
fn 重武装_增量达标才解锁() {
    let mut state = GovernState::default();
    let cfg = GovernConfig {
        min_growth_tokens: 142,
        growth_window_ratio: 0.0,
        ..Default::default()
    };
    mark_governed(&mut state, Some(&pressure(140000, 200000)), 100, None);
    let locked = decide(
        &state,
        &DecideInput {
            pressure: Some(pressure(40000, 200000)),
            total_unmanaged_tokens: 100,
            config: Some(cfg.clone()),
            ..Default::default()
        },
    );
    assert!(!locked.rearmed);
    assert!(!locked.should_compact);
    assert_eq!(locked.reason, "not-rearmed");
    let unlocked = decide(
        &state,
        &DecideInput {
            pressure: Some(pressure(40000, 200000)),
            total_unmanaged_tokens: 700,
            config: Some(cfg),
            ..Default::default()
        },
    );
    assert!(unlocked.rearmed);
}

#[test]
fn 条件二_体量为主_条数旁路() {
    let cfg = GovernConfig {
        min_pressure_tokens: 1_000_000_000_000,
        pressure_window_ratio: 0.0,
        min_unmanaged_count: 3,
        min_unmanaged_tokens: 285,
        count_divisor: 1_000_000_000,
        unmanaged_window_ratio: 0.0,
        min_growth_tokens: 1_000_000_000_000,
        growth_window_ratio: 0.0,
        ..Default::default()
    };
    let low = decide(
        &GovernState::default(),
        &DecideInput {
            pressure: Some(pressure(20000, 200000)),
            unmanaged: vec![
                Unmanaged {
                    tokens: 50,
                    seq: None
                };
                2
            ],
            total_unmanaged_tokens: 100,
            config: Some(cfg.clone()),
            ..Default::default()
        },
    );
    assert!(!low.conditions.c2);
    let volume = decide(
        &GovernState::default(),
        &DecideInput {
            pressure: Some(pressure(20000, 200000)),
            unmanaged: vec![
                Unmanaged {
                    tokens: 500,
                    seq: None
                };
                2
            ],
            total_unmanaged_tokens: 1000,
            config: Some(cfg.clone()),
            ..Default::default()
        },
    );
    assert!(volume.conditions.c2);
    assert!(volume.should_compact);
    assert_eq!(volume.reason, "unmanaged-bulk");
    let bypass = decide(
        &GovernState::default(),
        &DecideInput {
            pressure: Some(pressure(20000, 200000)),
            unmanaged: vec![
                Unmanaged {
                    tokens: 30,
                    seq: None
                };
                6
            ],
            total_unmanaged_tokens: 180,
            config: Some(cfg),
            ..Default::default()
        },
    );
    assert!(bypass.conditions.c2);
    assert_eq!(bypass.reason, "unmanaged-bulk");
}

#[test]
fn 条件三_增长步长触发() {
    let mut state = GovernState::default();
    mark_governed(&mut state, Some(&pressure(40000, 200000)), 100, None);
    let cfg = GovernConfig {
        min_pressure_tokens: 1_000_000_000_000,
        pressure_window_ratio: 0.0,
        min_unmanaged_count: 999,
        count_divisor: 1_000_000_000,
        min_unmanaged_tokens: 1_000_000_000_000,
        unmanaged_window_ratio: 0.0,
        min_growth_tokens: 142,
        growth_window_ratio: 0.0,
        ..Default::default()
    };
    let d = decide(
        &state,
        &DecideInput {
            pressure: Some(pressure(20000, 200000)),
            total_unmanaged_tokens: 700,
            config: Some(cfg),
            ..Default::default()
        },
    );
    assert!(d.conditions.c3);
    assert!(d.should_compact);
    assert_eq!(d.reason, "growth-step");
}

#[test]
fn 相对收益闸门压制所有常规路径() {
    let cfg = GovernConfig {
        min_unmanaged_count: 3,
        min_unmanaged_tokens: 285,
        count_divisor: 1_000_000_000,
        unmanaged_window_ratio: 0.0,
        ..Default::default()
    };
    let d = decide(
        &GovernState::default(),
        &DecideInput {
            pressure: Some(pressure(140000, 200000)),
            unmanaged: vec![
                Unmanaged {
                    tokens: 100,
                    seq: None
                };
                40
            ],
            total_unmanaged_tokens: 4000,
            shadowable_tokens: Some(4000),
            surface_tokens: Some(200000),
            config: Some(cfg),
            ..Default::default()
        },
    );
    assert!(d.conditions.c2);
    assert!(!d.conditions.share_gate);
    assert!(d.conditions.suppressed_by_share);
    assert!(!d.should_compact);
    assert_eq!(d.reason, "too-small-share");
}

#[test]
fn 相对收益闸门缺_surface_时不生效() {
    let d = decide(
        &GovernState::default(),
        &DecideInput {
            pressure: Some(pressure(140000, 200000)),
            total_unmanaged_tokens: 4000,
            shadowable_tokens: Some(4000),
            ..Default::default()
        },
    );
    assert!(d.conditions.share_gate);
    assert!(d.should_compact);
}

#[test]
fn 紧急兜底绕过重武装与收益闸门() {
    let state = GovernState {
        governed: true,
        governed_tokens: 100000,
        last_context_window: 200000,
        governed_pressure: 0.7,
    };
    let d = decide(
        &state,
        &DecideInput {
            pressure: Some(pressure(180000, 200000)),
            total_unmanaged_tokens: 100,
            ..Default::default()
        },
    );
    assert!(d.conditions.emergency);
    assert!(d.should_compact);
    assert_eq!(d.reason, "emergency");
}

#[test]
fn 窗口变小预压无视重武装() {
    let state = GovernState {
        governed: true,
        governed_tokens: 500000,
        last_context_window: 960000,
        governed_pressure: 0.7,
    };
    let d = decide(
        &state,
        &DecideInput {
            pressure: Some(pressure(40000, 200000)),
            total_unmanaged_tokens: 100,
            ..Default::default()
        },
    );
    assert!(d.conditions.window_shrunk);
    assert!(d.conditions.window_shrink);
    assert_eq!(d.reason, "window-shrink");
    assert!(d.should_compact);
}

#[test]
fn ccr_已折叠时仅_c1_命中则本轮延后() {
    let base = DecideInput {
        pressure: Some(pressure(140000, 200000)),
        ..Default::default()
    };
    let raw = decide(&GovernState::default(), &base);
    assert!(raw.should_compact);
    let folded = decide(
        &GovernState::default(),
        &DecideInput {
            ccr_folded: 3,
            ..base
        },
    );
    assert!(!folded.should_compact);
    assert_eq!(folded.reason, "ccr-deferred");
}

#[test]
fn 无压力读数时不误触发() {
    let d = decide(&GovernState::default(), &DecideInput::default());
    assert!(!d.should_compact);
    assert!(d.conditions.ratio.is_none());
}

#[test]
fn 预检_边界够不到时跳过扫描() {
    let cfg = GovernConfig::default();
    let needed = unmanaged_scan_needed(None, Some(&pressure(10000, 200000)), Some(100), &cfg);
    assert!(!needed);
    let needed_hi = unmanaged_scan_needed(None, Some(&pressure(40000, 200000)), Some(100), &cfg);
    assert!(needed_hi);
    // 上界缺失时保守扫描。
    assert!(unmanaged_scan_needed(None, None, None, &cfg));
}

#[test]
fn 预检_已治理且增长上界不足时不扫描() {
    let cfg = GovernConfig::default();
    let state = GovernState {
        governed: true,
        governed_tokens: 20000,
        last_context_window: 200000,
        governed_pressure: 0.2,
    };
    let needed = unmanaged_scan_needed(
        Some(&state),
        Some(&pressure(20000, 200000)),
        Some(20000),
        &cfg,
    );
    assert!(!needed);
}

#[test]
fn 保留预算按窗口比例且不低于下限() {
    let cfg = GovernConfig::default();
    assert_eq!(retain_budget(1000000, &cfg, None), 160000);
    assert_eq!(retain_budget(100000, &cfg, None), 65536);
    assert_eq!(retain_budget(0, &cfg, None), 65536);
}

#[test]
fn 保留预算按_surface_封顶() {
    let cfg = GovernConfig::default();
    assert_eq!(retain_budget(960000, &cfg, Some(160000)), 80000);
    assert_eq!(retain_budget(960000, &cfg, Some(1000000)), 153600);
    assert_eq!(retain_budget(960000, &cfg, Some(1000)), 999);
    assert_eq!(retain_budget(960000, &cfg, Some(66194)), 62194);
}

#[test]
fn 选区体量下限() {
    let cfg = GovernConfig::default();
    assert_eq!(shadow_floor(&cfg), 4000);
}

#[test]
fn 选区从尾部累加到保留预算() {
    let input = SelectInput {
        nodes: vec![
            crate::selection::Node {
                seq: 1,
                tokens: 100,
            },
            crate::selection::Node {
                seq: 2,
                tokens: 200,
            },
            crate::selection::Node {
                seq: 3,
                tokens: 300,
            },
            crate::selection::Node {
                seq: 4,
                tokens: 400,
            },
        ],
        retain_tokens: 500,
        ..Default::default()
    };
    let got = select_range(&input);
    assert_eq!(got, Some((1, 2)));
}

#[test]
fn 选区封顶后前移起点() {
    let nodes = vec![
        crate::selection::Node {
            seq: 1,
            tokens: 100,
        },
        crate::selection::Node {
            seq: 2,
            tokens: 200,
        },
        crate::selection::Node {
            seq: 3,
            tokens: 300,
        },
        crate::selection::Node {
            seq: 4,
            tokens: 400,
        },
    ];
    let base = SelectInput {
        nodes: nodes.clone(),
        retain_tokens: 100,
        ..Default::default()
    };
    assert_eq!(select_range(&base), Some((1, 3)));
    let capped = SelectInput {
        max_shadow_ratio: 0.3,
        ..base.clone()
    };
    assert_eq!(select_range(&capped), Some((3, 3)));
    let too_small = SelectInput {
        max_shadow_ratio: 0.1,
        min_shadow_tokens: 500,
        ..base
    };
    assert_eq!(select_range(&too_small), None);
}

#[test]
fn 选区跳过系统头() {
    let input = SelectInput {
        nodes: vec![
            Node {
                seq: 1,
                tokens: 100,
            },
            Node {
                seq: 2,
                tokens: 200,
            },
            Node {
                seq: 3,
                tokens: 300,
            },
        ],
        retain_tokens: 100,
        system_head: true,
        ..Default::default()
    };
    assert_eq!(select_range(&input), Some((2, 2)));
}

#[test]
fn 选区配对不平衡时向前对齐() {
    let input = SelectInput {
        nodes: vec![
            Node {
                seq: 1,
                tokens: 100,
            },
            Node {
                seq: 2,
                tokens: 200,
            },
            Node {
                seq: 3,
                tokens: 300,
            },
            Node {
                seq: 4,
                tokens: 400,
            },
        ],
        retain_tokens: 500,
        pairing_balanced: vec![true, true, false, true],
        ..Default::default()
    };
    assert_eq!(select_range(&input), Some((1, 1)));
}

#[test]
fn 选区边界可单独取() {
    let input = SelectInput {
        nodes: vec![
            Node {
                seq: 1,
                tokens: 100,
            },
            Node {
                seq: 2,
                tokens: 300,
            },
        ],
        retain_tokens: 100,
        ..Default::default()
    };
    assert_eq!(
        select_range_bounds(&input),
        Some(Bounds {
            first_idx: 0,
            keep_from_idx: 1
        })
    );
}

#[test]
fn 选区增量起点只压检查点之后() {
    let input = SelectInput {
        nodes: vec![
            crate::selection::Node {
                seq: 1,
                tokens: 100,
            },
            crate::selection::Node {
                seq: 2,
                tokens: 100,
            },
            crate::selection::Node {
                seq: 3,
                tokens: 300,
            },
            crate::selection::Node {
                seq: 4,
                tokens: 400,
            },
        ],
        retain_tokens: 100,
        start_after_seq: Some(2),
        ..Default::default()
    };
    assert_eq!(select_range(&input), Some((3, 3)));
}

#[test]
fn 选区体量不足或起点越界时放弃() {
    let nodes = vec![
        crate::selection::Node {
            seq: 1,
            tokens: 100,
        },
        crate::selection::Node {
            seq: 2,
            tokens: 200,
        },
    ];
    let small = SelectInput {
        nodes: nodes.clone(),
        retain_tokens: 100,
        min_shadow_tokens: 8000,
        ..Default::default()
    };
    assert_eq!(select_range(&small), None);
    let past = SelectInput {
        nodes,
        retain_tokens: 100,
        start_after_seq: Some(2),
        ..Default::default()
    };
    assert_eq!(select_range(&past), None);
}

#[test]
fn 保护区切分选区() {
    let input = SelectInput {
        nodes: vec![
            crate::selection::Node {
                seq: 1,
                tokens: 100,
            },
            crate::selection::Node {
                seq: 2,
                tokens: 200,
            },
            crate::selection::Node {
                seq: 3,
                tokens: 300,
            },
            crate::selection::Node {
                seq: 4,
                tokens: 400,
            },
        ],
        retain_tokens: 100,
        protected_seq: vec![3],
        ..Default::default()
    };
    // 保护区在末尾保留区之前：选区截到保护区起点之前。
    assert_eq!(select_range(&input), Some((1, 2)));
}

#[test]
fn 可压未治理量只算选区内() {
    let nodes = vec![
        crate::selection::Node {
            seq: 1,
            tokens: 100,
        },
        crate::selection::Node {
            seq: 2,
            tokens: 200,
        },
        crate::selection::Node {
            seq: 3,
            tokens: 300,
        },
        crate::selection::Node {
            seq: 4,
            tokens: 400,
        },
    ];
    let bounds = Bounds {
        first_idx: 0,
        keep_from_idx: 2,
    };
    let unmanaged = vec![(Some(1), 50), (Some(2), 70), (Some(4), 90)];
    assert_eq!(
        crate::selection::shadowable_unmanaged_tokens(&unmanaged, &bounds, &nodes),
        Some(120)
    );
    // 全无 seq 时返回 None，让调用方回退全量。
    assert_eq!(
        crate::selection::shadowable_unmanaged_tokens(&[(None, 50)], &bounds, &nodes),
        None
    );
}

#[test]
fn 模型切换阈值按封顶目标窗口() {
    let cfg = GovernConfig::default();
    assert_eq!(
        switch_compact_threshold(&cfg, 100000, 70000, true),
        Some(50000)
    );
    assert_eq!(switch_compact_threshold(&cfg, 100000, 40000, true), None);
    assert_eq!(
        switch_compact_threshold(&cfg, 1000000, 150000, true),
        Some(100000)
    );
    assert_eq!(switch_compact_threshold(&cfg, 100000, 70000, false), None);
    assert_eq!(switch_compact_threshold(&cfg, 0, 70000, true), None);
}

#[test]
fn 配置解析只接受已知键() {
    let cfg = GovernConfig::resolve(Some(&serde_json::json!({
        "minPressureTokens": 5000,
        "unknownKey": 1,
        "minUnmanagedTokens": 5000,
    })));
    assert_eq!(cfg.min_pressure_tokens, 5000);
    assert_eq!(cfg.min_unmanaged_tokens, 5000);
    assert_eq!(cfg.retain_ratio, 0.16);
}

#[test]
fn 换算常数与阈值一致() {
    assert_eq!(chars_to_tokens(32768), 9362);
    assert_eq!(chars_to_tokens(250000), 71428);
    assert_eq!(tokens_to_chars(228), 798);
    assert_eq!(ccr_excerpt_chars(&GovernConfig::default(), 200000), 5250);
}

#[test]
fn 各阈值公式在多个窗口下取值() {
    let cfg = GovernConfig::default();
    assert_eq!(count_threshold(&cfg, 200000), 20);
    assert_eq!(unmanaged_tokens_threshold(&cfg, 200000), 20000);
    assert_eq!(growth_threshold(&cfg, 200000), 100000);
    assert_eq!(unmanaged_tokens_threshold(&cfg, 128000), 12800);
    assert_eq!(growth_threshold(&cfg, 50000), 71428);
}
