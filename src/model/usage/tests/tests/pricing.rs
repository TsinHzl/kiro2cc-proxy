//! 计价：k_ref、haiku 5.5 定价与 credits 反推缓存命中（自 tests.rs 拆分，纯代码搬移）。

use super::*;

#[test]
fn test_get_k_ref_opus_5() {
    assert_eq!(get_k_ref("claude-opus-5"), 2.36);
    assert_eq!(get_k_ref("claude-opus-5-thinking"), 2.36);
    assert_eq!(get_k_ref("Claude-Opus-5"), 2.36);

    // 回归：其他档位不变
    assert_eq!(get_k_ref("claude-opus-4-7"), 2.36);
    assert_eq!(get_k_ref("claude-opus-4-8"), 2.36);
    assert_eq!(get_k_ref("claude-opus-4-6"), 1.90);
    assert_eq!(get_k_ref("claude-opus-4-5"), 1.90);
    assert_eq!(get_k_ref("claude-sonnet-5"), 1.43);
    assert_eq!(get_k_ref("claude-sonnet-4.6"), 1.43);
    assert_eq!(get_k_ref("claude-haiku-4.5"), 1.43);
}

#[test]
fn test_get_k_ref_haiku_5_5() {
    // haiku 5.5 沿用 haiku 默认档（暂无 credits 实测系数）
    assert_eq!(get_k_ref("claude-haiku-5.5"), 1.43);
    assert_eq!(get_k_ref("claude-haiku-5-5"), 1.43);
    assert_eq!(get_k_ref("claude-haiku-5-5-thinking"), 1.43);
}

#[test]
fn test_pricing_haiku_5_5() {
    // 低档（≤100K）：1M output 单独不触发跳档（阈值只判 input）
    assert!((calculate_cost("claude-haiku-5.5", 0, 1_000_000) - 0.50).abs() < 1e-9);

    // 回归：haiku 4.5 定价不变（1 + 5 = 6.0）
    assert!((calculate_cost("claude-haiku-4.5", 1_000_000, 1_000_000) - 6.0).abs() < 1e-9);

    // 回归：连字符别名与映射层口径一致（曾按 4.5 定价高估 10 倍）
    // 取 50K 输入以留在低档，避免与跳档测试混淆
    assert!((calculate_cost("claude-haiku-5-5", 50_000, 0) - 0.005).abs() < 1e-9);
}

#[test]
fn test_pricing_haiku_5_5_long_context_tier() {
    // 整档跳价：超 100K 时**整个请求**按高档，非超出部分累进
    // 200_000 input + 1_000 output = 0.5*0.2 + 2.5*0.001 = 0.1025
    assert!(
        (calculate_cost("claude-haiku-5.5", 200_000, 1_000) - 0.1025).abs() < 1e-9,
        "超阈值应整档跳价至 $0.50/$2.50"
    );

    // 边界：100_000 走低档，100_001 跳高档
    assert!(
        (calculate_cost("claude-haiku-5.5", 100_000, 0) - 0.01).abs() < 1e-9,
        "恰好 100K 仍属低档"
    );
    assert!(
        (calculate_cost("claude-haiku-5.5", 100_001, 0) - 0.0500005).abs() < 1e-9,
        "超过 100K 即整档跳价"
    );

    // 别名口径一致
    assert!(
        (calculate_cost("Claude Haiku 5.5", 200_000, 0) - 0.10).abs() < 1e-9,
        "空格别名同样跳档"
    );
    // 点号变体（回归：谓词改写曾丢失点号写法，会回退 4.5 定价高估 10 倍）
    assert!(
        (calculate_cost("claude-haiku.5.5", 200_000, 0) - 0.10).abs() < 1e-9,
        "点号别名同样跳档"
    );

    // 回归：haiku 4.5 无分档，1M 输入仍按低档单档计价
    assert!((calculate_cost("claude-haiku-4.5", 1_000_000, 0) - 1.0).abs() < 1e-9);
}

#[test]
fn test_pricing_infer_cache_read_haiku_5_5_standard_and_long_context() {
    let model = "claude-haiku-5-5";
    // 常态档（<= 100K）部分失效：按实测费率构造命中 21000，反推应还原
    let credits = credits_for_cache_read(model, 53_776, 346, 21_000);
    assert_eq!(
        refine_prefix_cache_read(model, 53_650, 53_776, 346, Some(credits)),
        21_000
    );
    // 高命中：反推值超过静态前缀时被 prefix_estimated_tokens 截断
    let credits = credits_for_cache_read(model, 53_776, 100, 53_000);
    assert_eq!(
        refine_prefix_cache_read(model, 52_000, 53_776, 100, Some(credits)),
        52_000
    );
    // 长上下文档（> 100K）：整档 5 倍，半截命中如实还原
    let credits = credits_for_cache_read(model, 122_222, 857, 32_000);
    assert_eq!(
        refine_prefix_cache_read(model, 121_100, 122_222, 857, Some(credits)),
        32_000
    );
    // 长上下文档全量未命中 → 0
    let credits = credits_for_cache_read(model, 122_222, 319, 0);
    assert_eq!(
        refine_prefix_cache_read(model, 121_100, 122_222, 319, Some(credits)),
        0
    );
    // 2026-11-01 受控实验原始样本（同会话冷启动 / 原样重发），允许 ±10% 内容波动
    let cold = infer_cache_read_from_credits(model, 54_681, 1, 0.095_612_05).unwrap();
    assert!(cold < 5_500, "冷启动应判为未命中，实际 {cold}");
    let warm = infer_cache_read_from_credits(model, 54_681, 1, 0.009_781_74).unwrap();
    assert!(warm > 49_000, "重发应近乎全量命中，实际 {warm}");
    let warm_long = infer_cache_read_from_credits(model, 124_520, 1, 0.110_140_56).unwrap();
    assert!(
        warm_long > 112_000,
        "长上下文重发应近乎全量命中，实际 {warm_long}"
    );
    let cold_long = infer_cache_read_from_credits(model, 124_520, 1, 1.090_378_65).unwrap();
    assert!(
        cold_long < 12_500,
        "长上下文冷启动应判为未命中，实际 {cold_long}"
    );
}

#[test]
fn test_pricing_infer_cache_read_other_claude_and_boundaries() {
    // Sonnet / Opus / Haiku 4.5 全量未命中（高 credits）→ 下修为 0
    for model in [
        "claude-sonnet-4-6",
        "claude-opus-4-6",
        "claude-opus-5-5",
        "claude-haiku-4-5",
    ] {
        let miss = refine_prefix_cache_read(model, 45_000, 50_000, 500, Some(9.99));
        assert_eq!(miss, 0, "{} 全量未命中应下修为 0", model);
        // 正常高命中受 prefix_estimated_tokens 上界保护
        let hit = refine_prefix_cache_read(model, 45_000, 50_000, 500, Some(0.01));
        assert_eq!(hit, 45_000, "{} 正常命中应受静态前缀上界约束", model);
    }

    // 首轮 / history[0] 重置门控（prefix_estimated == 0）→ 无论 credits 多低均锁定为 0
    assert_eq!(
        refine_prefix_cache_read("claude-haiku-5-5", 0, 50_000, 100, Some(0.001)),
        0
    );
    // 短输入（< 4096）跳过反推，保留静态前缀估算
    assert_eq!(
        refine_prefix_cache_read("claude-haiku-5-5", 300, 500, 100, Some(0.5)),
        300
    );
    // 非 Claude 模型跳过反推，保留静态前缀估算
    assert_eq!(
        infer_cache_read_from_credits("gpt-5.6-luna", 50_000, 100, 0.01),
        None
    );
    assert_eq!(
        refine_prefix_cache_read("gpt-5.6-luna", 40_000, 50_000, 100, Some(9.9)),
        40_000
    );
    // 无 meteringEvent 时保留静态前缀估算
    assert_eq!(
        refine_prefix_cache_read("claude-haiku-5-5", 40_000, 50_000, 100, None),
        40_000
    );
}

#[test]
fn test_pricing_infer_cache_read_exact_thresholds_and_standard_miss() {
    let model = "claude-haiku-5-5";
    assert_eq!(
        refine_prefix_cache_read(model, 4_000, 4_095, 0, Some(9.99)),
        4_000
    );
    assert_eq!(
        refine_prefix_cache_read(model, 4_000, 4_096, 0, Some(9.99)),
        0
    );
    // 100_000 走常态档、100_001 走长上下文档，两档都能还原命中量
    for input in [100_000, 100_001] {
        let credits = credits_for_cache_read(model, input, 100, 20_000);
        assert_eq!(
            infer_cache_read_from_credits(model, input, 100, credits),
            Some(20_000)
        );
    }
    let low = get_claude_credit_rates(model, 100_000).unwrap();
    let high = get_claude_credit_rates(model, 100_001).unwrap();
    assert!(high.r_miss > 4.0 * low.r_miss, "长上下文档应为整档加价");
    let full_price = credits_for_cache_read(model, 53_776, 346, 0);
    assert_eq!(
        refine_prefix_cache_read(model, 53_650, 53_776, 346, Some(full_price)),
        0
    );
}

#[test]
fn test_pricing_infer_cache_read_skips_unmeasured_models() {
    // 未实测的模型不反推，保留静态前缀估算（fable 上游不可用，sonnet-4 未测）
    for model in [
        "claude-fable-5",
        "claude-sonnet-4-20250514",
        "gpt-5.6-luna",
        "kimi-k3",
    ] {
        assert_eq!(
            infer_cache_read_from_credits(model, 50_000, 500, 0.4),
            None,
            "{model}"
        );
        assert_eq!(
            refine_prefix_cache_read(model, 40_000, 50_000, 500, Some(9.9)),
            40_000,
            "{model}"
        );
    }
}

#[test]
fn test_pricing_infer_cache_read_round_trips_every_measured_model() {
    // 每个实测模型（含客户端常见的别名写法）按自身费率构造的 credits 都能还原命中量
    for model in [
        "claude-haiku-4-5",
        "claude-haiku-4-5-20251001",
        "claude-haiku-5-5",
        "claude-sonnet-4-5",
        "claude-sonnet-4-5-20250929",
        "claude-sonnet-4-6",
        "claude-sonnet-4.6",
        "claude-sonnet-5",
        "claude-sonnet-5-5",
        "claude-sonnet-5.5",
        "claude-opus-4-5",
        "claude-opus-4-6",
        "claude-opus-4-7",
        "claude-opus-4.8",
        "claude-opus-5",
        "claude-opus-5-5",
    ] {
        for read in [0, 12_345, 59_000] {
            let credits = credits_for_cache_read(model, 60_000, 700, read);
            assert_eq!(
                infer_cache_read_from_credits(model, 60_000, 700, credits),
                Some(read),
                "{model} read={read}"
            );
        }
    }
}

#[test]
fn test_pricing_infer_cache_read_matches_controlled_experiment_samples() {
    // 2026-11-01 受控实验原始数据：(模型, 输入, 冷启动 credits, 原样重发 credits)
    // 冷启动应判为基本未命中，重发应判为基本全量命中（单价随内容有 ±3–6% 波动，折算到命中量约 ±15%）
    let samples = [
        ("claude-haiku-4-5", 53_932, 0.090_723_90, 0.047_851_06),
        ("claude-sonnet-4-5", 23_995, 0.141_430_04, 0.074_767_20),
        ("claude-sonnet-5", 56_940, 0.356_135_71, 0.187_750_78),
        ("claude-sonnet-5-5", 56_151, 0.681_799_72, 0.184_767_04),
        ("claude-sonnet-5-5", 249_721, 2.998_775_92, 0.810_976_82),
        ("claude-opus-4-5", 62_905, 0.569_036_31, 0.300_051_83),
        ("claude-opus-4-6", 50_858, 0.474_483_74, 0.250_287_32),
        ("claude-opus-4-7", 62_529, 0.671_422_92, 0.354_268_29),
        ("claude-opus-4-8", 61_391, 0.629_462_61, 0.331_822_31),
        ("claude-opus-5", 55_126, 0.595_377_93, 0.313_883_01),
        ("claude-opus-5-5", 23_530, 0.476_655_98, 0.129_590_31),
    ];
    for (model, input, cold, warm) in samples {
        let cold_read = infer_cache_read_from_credits(model, input, 1, cold).unwrap();
        assert!(
            f64::from(cold_read) < 0.15 * f64::from(input),
            "{model} 冷启动应判为未命中，实际 {cold_read}/{input}"
        );
        let warm_read = infer_cache_read_from_credits(model, input, 1, warm).unwrap();
        assert!(
            f64::from(warm_read) > 0.85 * f64::from(input),
            "{model} 重发应判为全量命中，实际 {warm_read}/{input}"
        );
    }
}

#[test]
fn test_pricing_infer_cache_read_sonnet_55_server_log_samples() {
    // 2026-10-31 服务端日志真实样本：旧的派生费率下全部反推为 0（回归点）
    for model in ["claude-sonnet-5-5", "claude-sonnet-5.5"] {
        // 23:00:56 热续请求：I=113615 O=85 credits=0.4630，上一轮 4 秒前 → 约 91% 命中
        let warm = infer_cache_read_from_credits(model, 113_615, 85, 0.463_0).unwrap();
        assert!(
            (95_000..=110_000).contains(&warm),
            "{model} 热请求应判为大部分命中，实际 {warm}"
        );
        // 21:53:41 冷启动（新基线首个请求）：I=13069 O=19 credits=0.1659
        let cold = infer_cache_read_from_credits(model, 13_069, 19, 0.165_9).unwrap();
        assert!(cold < 1_300, "{model} 冷启动应判为未命中，实际 {cold}");
        // 22:27:47 冷启动长上下文：I=112025 O=193 credits=1.3200
        let cold_long = infer_cache_read_from_credits(model, 112_025, 193, 1.320_0).unwrap();
        assert!(
            cold_long < 16_800,
            "{model} 长上下文冷启动应判为基本未命中，实际 {cold_long}"
        );
    }
}
