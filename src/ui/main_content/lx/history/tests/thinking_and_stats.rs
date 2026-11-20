use super::*;
use crate::ui::main_content::lx::history::paint::thinking_header_label;

#[test]
fn thinking_header_label_hides_zero_or_missing_duration() {
    // 缺少起止时间：只显示 `Thought`，不带 `0ms`。
    let missing = reasoning_part("思考");
    assert_eq!(thinking_header_label(&missing, false), "Thought");

    let only_start = ChatPartView {
        started_at_ms: Some(1_000),
        ..reasoning_part("思考")
    };
    assert_eq!(thinking_header_label(&only_start, false), "Thought");

    let only_end = ChatPartView {
        ended_at_ms: Some(1_000),
        ..reasoning_part("思考")
    };
    assert_eq!(thinking_header_label(&only_end, false), "Thought");

    // `ended_at_ms == started_at_ms`：不显示 `0ms`。
    let same_ts = timed_reasoning_part("思考", 5_000, 5_000);
    assert_eq!(thinking_header_label(&same_ts, false), "Thought");

    // `ended_at_ms < started_at_ms`：不显示 `0ms`。
    let reversed_ts = timed_reasoning_part("思考", 5_000, 4_000);
    assert_eq!(thinking_header_label(&reversed_ts, false), "Thought");

    // 流式阶段仍显示 `Thinking`。
    assert_eq!(thinking_header_label(&same_ts, true), "Thinking");
}

#[test]
fn thinking_header_label_shows_positive_duration() {
    let one_ms = timed_reasoning_part("思考", 1_000, 1_001);
    assert_eq!(thinking_header_label(&one_ms, false), "Thought · 1ms");

    let seconds = timed_reasoning_part("思考", 1_000, 7_300);
    assert_eq!(thinking_header_label(&seconds, false), "Thought · 6.3s");
}

#[test]
fn stats_line_renders_openclaw_footer_with_and_without_usage_or_duration() {
    // 1. 完整 OpenClaw 页脚：agent + model + usage + duration。
    let mut full = message("assistant", "complete", vec![text_part("done")]);
    full.model_label = Some("Lucy · google/gemini-3.8-flash".into());
    full.input_tokens = Some(3_700);
    full.output_tokens = Some(721);
    full.duration_ms = Some(7_500);
    assert_eq!(
        stats_line(&full, 120).as_deref(),
        Some("Lucy · google/gemini-3.8-flash · 3.7k in · 721 out · 7.5s")
    );

    // 2. 重载历史无耗时：保留 agent + model + usage。
    let mut reloaded = message("assistant", "complete", vec![text_part("done")]);
    reloaded.model_label = Some("Lucy · google/gemini-3.8-flash".into());
    reloaded.input_tokens = Some(33_700);
    reloaded.output_tokens = Some(721);
    assert_eq!(
        stats_line(&reloaded, 120).as_deref(),
        Some("Lucy · google/gemini-3.8-flash · 34k in · 721 out")
    );

    // 3. 历史 OpenClaw 消息无用量/耗时：因含 ` · `，仍渲染 agent + model。
    let mut legacy_openclaw = message("assistant", "complete", vec![text_part("done")]);
    legacy_openclaw.model_label = Some("Lucy · google/gemini-3.8-flash".into());
    assert_eq!(
        stats_line(&legacy_openclaw, 120).as_deref(),
        Some("Lucy · google/gemini-3.8-flash")
    );

    // 4. 极窄窗格下仅含复合模型名时做尾部截断，而不是返回 None。
    let narrow = stats_line(&legacy_openclaw, 10).expect("narrow openclaw footer");
    assert_eq!(narrow, "Lucy · go…");
}

#[test]
fn stats_line_keeps_plain_native_model_without_usage_hidden() {
    let mut plain = message("assistant", "complete", vec![text_part("done")]);
    plain.model_label = Some("deepseek-v4.1-flash".into());
    assert_eq!(stats_line(&plain, 120), None);

    let mut provider_slash = message("assistant", "complete", vec![text_part("done")]);
    provider_slash.model_label = Some("Provider / Model".into());
    assert_eq!(stats_line(&provider_slash, 120), None);
}
