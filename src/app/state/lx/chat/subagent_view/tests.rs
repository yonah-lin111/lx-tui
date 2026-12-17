//! 单元测试；仅测试构建编译。
use super::*;

#[test]
fn format_spawn_model_label_strips_provider_and_uses_hash_effort() {
    assert_eq!(
        format_spawn_model_label(Some("google/gemini-4-hydrogen"), Some("low")).as_deref(),
        Some("gemini-4-hydrogen#low")
    );
    assert_eq!(
        format_spawn_model_label(
            Some("provider-alq374/cbcn/deepseek-v4.1-flash"),
            Some("low")
        )
        .as_deref(),
        Some("deepseek-v4.1-flash#low")
    );
    assert_eq!(
        format_spawn_model_label(Some("google/gemini-4-hydrogen"), None).as_deref(),
        Some("gemini-4-hydrogen")
    );
    assert_eq!(
        normalize_spawn_model_label("openai/gpt-4.1-mini (low)").as_deref(),
        Some("gpt-4.1-mini#low")
    );
    assert_eq!(
        format_spawn_model_label(None, Some("low")).as_deref(),
        Some("#low")
    );
    assert_eq!(format_spawn_model_label(None, None), None);
}
