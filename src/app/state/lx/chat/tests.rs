//! `LxChat` 上下文占用：单步分帧合并与 `/compact` 边界过滤。

use super::*;
use crate::app::state::CompactNoticeView;
use crate::config::ai::AiSettings;

fn message(sequence: i64, role: &str, input: Option<i64>, output: Option<i64>) -> ChatMessageView {
    ChatMessageView {
        id: format!("m{sequence}"),
        sequence,
        kind: "chat".into(),
        role: role.into(),
        status: "complete".into(),
        turn_index: 0,
        shell: None,
        steps: Vec::new(),
        model_label: None,
        error_code: None,
        input_tokens: input,
        output_tokens: output,
        cache_read_tokens: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    }
}

fn checkpoint(end_sequence: i64, active: bool) -> CompactNoticeView {
    CompactNoticeView {
        id: "c1".into(),
        sequence: end_sequence,
        model_label: "m".into(),
        created_at_ms: 0,
        start_sequence: 0,
        end_sequence,
        summary: "sum".into(),
        active,
        auto: false,
        report: false,
        kind: crate::app::state::CompactNoticeKind::Manual,
        header_meta: None,
        detail_meta: None,
        trim_anchor: None,
    }
}

/// 分帧到达的 input / output 在同一采样步内合并，下一步从空槽重新开始。
#[test]
fn absorb_usage_delta_merges_split_frames() {
    let mut chat = LxChat::new();
    chat.absorb_usage_delta(&Usage {
        input: Some(100),
        cache_read: Some(40),
        ..Default::default()
    });
    assert_eq!(
        chat.context_tokens,
        Some(100),
        "只有 input 时 output 按 0 计"
    );
    chat.absorb_usage_delta(&Usage {
        output: Some(20),
        ..Default::default()
    });
    assert_eq!(chat.context_tokens, Some(120), "同一步 input + output");
    // 下一步只报 input：不得混入上一步 output。
    chat.reset_step_usage();
    chat.absorb_usage_delta(&Usage {
        input: Some(300),
        ..Default::default()
    });
    assert_eq!(chat.context_tokens, Some(300));
}

/// 只取生效压缩边界之后的最后一条带用量 assistant 消息。
#[test]
fn recompute_uses_last_assistant_after_boundary() {
    let mut chat = LxChat::new();
    chat.messages = vec![
        message(0, "user", None, None),
        message(1, "assistant", Some(100), Some(10)),
        message(2, "user", None, None),
        message(3, "assistant", Some(200), Some(20)),
    ];
    let mut compact = crate::app::state::LxCompact::default();
    compact.replace(vec![checkpoint(1, true)]);
    chat.recompute_context_tokens(&compact);
    assert_eq!(chat.context_tokens, Some(220), "边界后最后一条 assistant");
}

/// 压缩边界覆盖全部消息：按检查点摘要 + 上一步系统/工具基线估算压缩后占用（不再清空消失）。
#[test]
fn recompute_estimates_post_compact_when_boundary_covers_every_message() {
    let mut chat = LxChat::new();
    chat.messages = vec![
        message(0, "user", None, None),
        message(1, "assistant", Some(100), Some(10)),
    ];
    chat.message_context_estimates.insert(
        "m1".into(),
        crate::db::chat::ContextInputEstimate::v1(
            4_000, 6_000, 0, 5_000, 7_000, 1_000, 8_000, false,
        ),
    );
    let mut cp = checkpoint(1, true);
    cp.summary = "a".repeat(800); // 800 / 4 = 200 tokens
    let mut compact = crate::app::state::LxCompact::default();
    compact.replace(vec![cp]);
    chat.recompute_context_tokens(&compact);
    assert_eq!(
        chat.context_tokens,
        Some(10_200),
        "system(4000) + tool_definitions(6000) + summary(200)"
    );
    assert_eq!(chat.context_usage.input, None);
    assert_eq!(chat.context_usage.output, None);
    let est = chat.context_usage.estimate.expect("post-compact estimate");
    assert_eq!(est.system, 4_000);
    assert_eq!(est.tool_definitions, 6_000);
    assert_eq!(est.summary, 200);
    assert_eq!(est.user_context, 0);
    assert_eq!(est.assistant, 0);

    // 刷新状态行必须保留估算构成（不得用 input: Some(total), estimate: None 覆盖）。
    chat.refresh_status(&ModelsSnapshot::default());
    assert_eq!(chat.status.input_tokens, Some(10_200));
    let status_usage = chat.status.context_usage.expect("status context_usage");
    assert_eq!(status_usage.input, None);
    assert_eq!(status_usage.estimate, Some(est));

    // 无旧估算基线（如历史老会话 context_input_estimate_json = NULL）时：
    // 从最早同模型 assistant 实测 input_tokens (100) 反推基线 + 摘要 (200) = 300，不虚构七类拆分。
    chat.message_context_estimates.clear();
    chat.context_usage = crate::db::chat::ContextUsageView::default();
    chat.recompute_context_tokens(&compact);
    assert_eq!(chat.context_tokens, Some(300));
    assert_eq!(chat.context_usage.estimate, None);

    // 真实老会话场景：首轮 18_402 input（含 8 字符用户问句=2 tok）+ 1944 字符摘要(486 tok) = 18_886。
    let mut legacy = LxChat::new();
    let mut u0 = message(0, "user", None, None);
    u0.steps.push(crate::app::state::AssistantStepView::Part {
        position: 0,
        part: crate::app::state::ChatPartView {
            kind: crate::chat::events::PartKind::Text,
            content: "你有什么功能？".into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        },
    });
    legacy.messages = vec![u0, message(1, "assistant", Some(18_402), Some(244))];
    let mut cp_legacy = checkpoint(1, true);
    cp_legacy.summary = "x".repeat(1_944); // 486 tokens
    let mut compact_legacy = crate::app::state::LxCompact::default();
    compact_legacy.replace(vec![cp_legacy]);
    legacy.recompute_context_tokens(&compact_legacy);
    assert_eq!(legacy.context_tokens, Some(18_886));
    assert_eq!(legacy.context_usage.estimate, None);
    assert!(legacy.context_is_estimated);
    // 刷新状态行不得把反推估算冒充为实测 Input。
    legacy.refresh_status(&ModelsSnapshot::default());
    assert_eq!(legacy.status.input_tokens, Some(18_886));
    let legacy_usage = legacy.status.context_usage.expect("legacy context_usage");
    assert_eq!(legacy_usage.input, None);
    assert_eq!(legacy_usage.output, None);
    assert_eq!(legacy_usage.estimate, None);
}

/// 已撤销的检查点不构成边界：撤销后恢复压缩前的最后一条回复。
#[test]
fn recompute_ignores_reverted_checkpoint() {
    let mut chat = LxChat::new();
    chat.messages = vec![
        message(0, "user", None, None),
        message(1, "assistant", Some(100), Some(10)),
    ];
    let mut compact = crate::app::state::LxCompact::default();
    compact.replace(vec![checkpoint(1, false)]);
    chat.recompute_context_tokens(&compact);
    assert_eq!(chat.context_tokens, Some(110));
}

/// 无生效检查点时按全部消息重算。
#[test]
fn recompute_without_checkpoint_uses_latest_assistant() {
    let mut chat = LxChat::new();
    chat.messages = vec![
        message(0, "user", None, None),
        message(1, "assistant", Some(100), Some(10)),
    ];
    chat.recompute_context_tokens(&crate::app::state::LxCompact::default());
    assert_eq!(chat.context_tokens, Some(110));
}

/// 取消发生在 usage 之前：保留最后已知上下文，不写成 0/None。
#[test]
fn close_stream_without_usage_keeps_known_context() {
    let mut chat = LxChat::new();
    chat.context_tokens = Some(500);
    chat.close_stream(&crate::chat::events::StopReason::Cancelled);
    assert_eq!(chat.context_tokens, Some(500));
}

/// `refresh_status` 同步模型、思考等级与上下文占用（不计算/保留底部缓存命中）。
#[test]
fn refresh_status_updates_model_variant_and_context_tokens() {
    let mut settings = settings_with(&[("p1", &["m1"])]);
    if let Some(model) = settings
        .providers
        .get_mut("p1")
        .and_then(|provider| provider.models.get_mut("m1"))
    {
        model
            .variants
            .insert("high".into(), serde_json::json!({"reasoning": "high"}));
    }
    settings.default_model = Some(ModelSelection {
        provider: "p1".into(),
        model: "m1".into(),
        variant: Some("high".into()),
    });
    let models = ModelsSnapshot { settings };
    let mut chat = LxChat::new();
    let mut assistant = message(1, "assistant", Some(1_000), Some(200));
    assistant.cache_read_tokens = Some(500);
    chat.messages = vec![message(0, "user", None, None), assistant];
    chat.recompute_context_tokens(&crate::app::state::LxCompact::default());
    chat.refresh_status(&models);
    assert_eq!(chat.status.model_name.as_deref(), Some("m1 display"));
    assert_eq!(chat.status.provider_name.as_deref(), Some("p1"));
    assert_eq!(chat.status.variant.as_deref(), Some("high"));
    assert_eq!(chat.status.input_tokens, Some(1_200));
}

// ===== 工作区模型记忆与全局最近使用回退 =====

fn selection(provider: &str, model: &str) -> ModelSelection {
    ModelSelection {
        provider: provider.into(),
        model: model.into(),
        variant: None,
    }
}

fn model_config(id: &str) -> crate::config::ai::ModelConfig {
    crate::config::ai::ModelConfig {
        id: id.into(),
        name: format!("{id} display"),
        transport: None,
        limit: None,
        modalities: None,
        variants: std::collections::BTreeMap::new(),
        variant: None,
        pricing: None,
        extra: serde_json::Map::new(),
    }
}

/// 构造启用且有 Key 的供应商；每个供应商的模型按 BTreeMap 顺序（传入顺序无关）。
fn settings_with(providers: &[(&str, &[&str])]) -> AiSettings {
    let mut settings = AiSettings::empty();
    for (provider_id, models) in providers {
        settings.enabled_providers.push((*provider_id).into());
        settings.providers.insert(
            (*provider_id).into(),
            crate::config::ai::ProviderConfig {
                id: (*provider_id).into(),
                kind: crate::config::ai::ProviderTransport::OpenaiCompatible,
                name: (*provider_id).into(),
                options: crate::config::ai::ProviderOptions {
                    api_key: Some("test-key".into()),
                    base_url: "https://api.example.invalid/v1".into(),
                },
                models: models
                    .iter()
                    .map(|model| ((*model).into(), model_config(model)))
                    .collect(),
                extra: serde_json::Map::new(),
            },
        );
    }
    settings
}

#[test]
fn fallback_selection_prefers_valid_default_model() {
    let mut settings = settings_with(&[("p1", &["m1"]), ("p2", &["m2"])]);
    settings.default_model = Some(selection("p2", "m2"));
    settings.recent_models = vec![selection("p1", "m1")];
    let models = ModelsSnapshot { settings };
    assert_eq!(
        models.fallback_selection(),
        Some(selection("p2", "m2")),
        "defaultModel 有效时优先"
    );
    assert!(models.title_selection().is_none(), "标题模型语义不变");
    assert!(models.recap_selection().is_none(), "recap 模型语义不变");
}

#[test]
fn fallback_selection_uses_first_valid_recent_when_default_missing_or_stale() {
    let mut settings = settings_with(&[("p1", &["m1"]), ("p2", &["m2"])]);
    settings.recent_models = vec![selection("deleted", "gone"), selection("p1", "m1")];
    let models = ModelsSnapshot { settings };
    assert_eq!(
        models.fallback_selection(),
        Some(selection("p1", "m1")),
        "跳过失效的 recent，取第一个有效项"
    );

    let mut settings = models.settings;
    settings.default_model = Some(selection("deleted", "gone"));
    let models = ModelsSnapshot { settings };
    assert_eq!(
        models.fallback_selection(),
        Some(selection("p1", "m1")),
        "defaultModel 失效时同样回退 recent"
    );
}

#[test]
fn fallback_selection_falls_back_to_first_available_model() {
    let mut settings = settings_with(&[("p1", &["m2", "m1"]), ("p2", &["m3"])]);
    settings.recent_models = vec![selection("deleted", "gone")];
    let models = ModelsSnapshot { settings };
    assert_eq!(
        models.fallback_selection(),
        Some(selection("p1", "m1")),
        "recent 全失效时按候选顺序取第一个可用模型"
    );
}

#[test]
fn fallback_selection_is_none_without_usable_model() {
    assert_eq!(ModelsSnapshot::default().fallback_selection(), None);
    let mut settings = settings_with(&[("p1", &["m1"])]);
    settings.enabled_providers.clear();
    assert_eq!(
        ModelsSnapshot { settings }.fallback_selection(),
        None,
        "未启用供应商不可用"
    );
    let mut settings = settings_with(&[("p1", &["m1"])]);
    settings.providers.get_mut("p1").unwrap().options.api_key = None;
    assert_eq!(
        ModelsSnapshot { settings }.fallback_selection(),
        None,
        "无 Key 不可用"
    );
}

#[test]
fn model_display_name_prefers_configured_name_and_falls_back_to_id() {
    let models = ModelsSnapshot {
        settings: settings_with(&[("p1", &["m1"])]),
    };
    assert_eq!(models.model_display_name("p1", "m1"), "m1 display");
    assert_eq!(
        models.model_display_name("p1", "unknown"),
        "unknown",
        "未知模型回退模型 id"
    );
    assert_eq!(
        ModelsSnapshot::default().model_display_name("p0", "m0"),
        "m0",
        "空快照回退模型 id"
    );
}

#[test]
fn remember_model_prepends_dedupes_overrides_variant_and_caps() {
    let mut models = ModelsSnapshot::default();
    assert!(models.remember_model(&selection("p", "a")));
    assert_eq!(models.settings.recent_models, vec![selection("p", "a")]);
    assert!(models.remember_model(&selection("p", "b")));
    assert_eq!(
        models.settings.recent_models,
        vec![selection("p", "b"), selection("p", "a")]
    );

    let mut variant_high = selection("p", "a");
    variant_high.variant = Some("high".into());
    assert!(models.remember_model(&variant_high), "variant 变化也算变化");
    assert_eq!(
        models.settings.recent_models,
        vec![variant_high.clone(), selection("p", "b")],
        "同 provider/model 去重前置，并覆盖最新 variant"
    );
    assert!(
        !models.remember_model(&variant_high),
        "同 provider/model/variant 不产生变化"
    );

    for index in 0..12 {
        let mut next = selection("p", &format!("m{index}"));
        next.variant = Some("low".into());
        models.remember_model(&next);
    }
    assert_eq!(
        models.settings.recent_models.len(),
        MODEL_RECENT_LIMIT,
        "保留上限"
    );
    assert_eq!(
        models.settings.recent_models.first(),
        Some(&{
            let mut newest = selection("p", "m11");
            newest.variant = Some("low".into());
            newest
        }),
        "最近使用在最前"
    );
    assert!(
        !models
            .settings
            .recent_models
            .iter()
            .any(|item| item.model == "m0" || item.model == "m1"),
        "最旧条目被截断"
    );

    let mut oldest_kept = selection("p", "m2");
    oldest_kept.variant = Some("low".into());
    assert!(models.remember_model(&oldest_kept));
    assert_eq!(
        models.settings.recent_models.first(),
        Some(&{
            let mut promoted = selection("p", "m2");
            promoted.variant = Some("low".into());
            promoted
        }),
        "已存在条目重新使用后移到队首"
    );
    assert_eq!(models.settings.recent_models.len(), MODEL_RECENT_LIMIT);
}

#[test]
fn effective_selection_falls_back_when_pane_provider_disabled_or_key_missing() {
    let mut settings = settings_with(&[("p1", &["m1"]), ("p2", &["m2"])]);
    settings.default_model = Some(selection("p2", "m2"));
    let mut models = ModelsSnapshot { settings };
    let mut chat = LxChat::new();
    chat.selection = Some(selection("p1", "m1"));

    models.settings.enabled_providers.retain(|id| id != "p1");
    assert_eq!(
        chat.effective_selection(&models),
        Some(selection("p2", "m2")),
        "窗格选择的供应商被停用时必须回落 fallback"
    );

    models.settings.enabled_providers.push("p1".into());
    models
        .settings
        .providers
        .get_mut("p1")
        .expect("provider")
        .options
        .api_key = None;
    assert_eq!(
        chat.effective_selection(&models),
        Some(selection("p2", "m2")),
        "窗格选择无 Key 时不得压住可用模型"
    );
}

#[test]
fn task_model_resolution_prefers_dedicated_then_default_then_session() {
    let mut settings = settings_with(&[(
        "p",
        &[
            "default-m",
            "session-m",
            "title-m",
            "recap-m",
            "compact-m",
            "report-m",
        ],
    )]);
    settings.default_model = Some(selection("p", "default-m"));
    settings.title_summary = Some(selection("p", "title-m"));
    settings.recap_summary = Some(selection("p", "recap-m"));
    settings.compact_summary = Some(selection("p", "compact-m"));
    settings.report_summary = Some(selection("p", "report-m"));
    let session_sel = selection("p", "session-m");

    // 1. 专用槽位优先。
    let models = ModelsSnapshot {
        settings: settings.clone(),
    };
    assert_eq!(
        models
            .resolve_prompt_title_model()
            .expect("prompt title")
            .model,
        "title-m"
    );
    assert_eq!(
        models
            .resolve_session_title_model(Some(&session_sel))
            .expect("session title")
            .model,
        "title-m"
    );
    assert_eq!(
        models
            .resolve_recap_model(Some(&session_sel))
            .expect("recap")
            .model,
        "recap-m"
    );
    assert_eq!(
        models
            .resolve_compact_model(Some(&session_sel))
            .expect("compact")
            .model,
        "compact-m"
    );
    assert_eq!(
        models
            .resolve_report_model(Some(&session_sel))
            .expect("report")
            .model,
        "report-m"
    );

    // 2. 清空专用槽位后优先回退 defaultModel（压过当前会话模型）。
    let mut default_only = settings.clone();
    default_only.title_summary = None;
    default_only.recap_summary = None;
    default_only.compact_summary = None;
    default_only.report_summary = None;
    let models = ModelsSnapshot {
        settings: default_only,
    };
    assert_eq!(
        models
            .resolve_prompt_title_model()
            .expect("prompt title")
            .model,
        "default-m"
    );
    assert_eq!(
        models
            .resolve_session_title_model(Some(&session_sel))
            .expect("session title")
            .model,
        "default-m"
    );
    assert_eq!(
        models
            .resolve_recap_model(Some(&session_sel))
            .expect("recap")
            .model,
        "default-m"
    );
    assert_eq!(
        models
            .resolve_compact_model(Some(&session_sel))
            .expect("compact")
            .model,
        "default-m"
    );
    assert_eq!(
        models
            .resolve_report_model(Some(&session_sel))
            .expect("report")
            .model,
        "default-m"
    );

    // 3. 专用槽位与 defaultModel 均未配置时，回退当前会话模型；Prompt /title 无会话返回 None。
    let mut session_only = settings;
    session_only.default_model = None;
    session_only.title_summary = None;
    session_only.recap_summary = None;
    session_only.compact_summary = None;
    session_only.report_summary = None;
    let models = ModelsSnapshot {
        settings: session_only,
    };
    assert!(models.resolve_prompt_title_model().is_none());
    assert_eq!(
        models
            .resolve_session_title_model(Some(&session_sel))
            .expect("session title")
            .model,
        "session-m"
    );
    assert_eq!(
        models
            .resolve_recap_model(Some(&session_sel))
            .expect("recap")
            .model,
        "session-m"
    );
    assert_eq!(
        models
            .resolve_compact_model(Some(&session_sel))
            .expect("compact")
            .model,
        "session-m"
    );
    assert_eq!(
        models
            .resolve_report_model(Some(&session_sel))
            .expect("report")
            .model,
        "session-m"
    );
}

#[test]
fn fallback_selection_normalizes_stale_recent_variant() {
    let mut settings = settings_with(&[("p", &["m"])]);
    let model = settings
        .providers
        .get_mut("p")
        .expect("provider")
        .models
        .get_mut("m")
        .expect("model");
    model
        .variants
        .insert("high".into(), serde_json::json!({"reasoning": "high"}));
    model.variant = Some("high".into());
    let mut stale = selection("p", "m");
    stale.variant = Some("gone".into());
    settings.recent_models = vec![stale];
    let models = ModelsSnapshot { settings };
    let mut expected = selection("p", "m");
    expected.variant = Some("high".into());
    assert_eq!(
        models.fallback_selection(),
        Some(expected),
        "recent 的 variant 失效时回落到模型默认等级，而不是丢弃整个模型"
    );
}

#[test]
fn effective_selection_prefers_valid_pane_selection() {
    let mut settings = settings_with(&[("p1", &["m1"]), ("p2", &["m2"])]);
    settings.default_model = Some(selection("p1", "m1"));
    settings.recent_models = vec![selection("p1", "m1")];
    let models = ModelsSnapshot { settings };
    let mut chat = LxChat::new();
    chat.selection = Some(selection("p2", "m2"));
    assert_eq!(
        chat.effective_selection(&models),
        Some(selection("p2", "m2")),
        "窗格选择有效时优先于 default/recent"
    );

    chat.selection = Some(selection("deleted", "gone"));
    assert_eq!(
        chat.effective_selection(&models),
        Some(selection("p1", "m1")),
        "窗格选择失效时走 fallback 链"
    );
}

#[test]
fn context_usage_pending_split_frame_retry_and_same_total_refresh() {
    use crate::db::chat::{ContextInputEstimate, ContextUsageView, Usage};

    let mut chat = LxChat::new();
    let est_a = ContextInputEstimate::v1(40, 20, 10, 15, 10, 5, 8, false);
    chat.begin_step(est_a);
    // 开始新采样步时不立即改变已显示快照。
    assert_eq!(chat.context_tokens, None);
    assert_eq!(chat.context_usage, ContextUsageView::default());

    // 步 A：先到 input=100，后到 output=8（分帧合并，同属 est_a）。
    chat.absorb_usage_delta(&Usage {
        input: Some(100),
        ..Default::default()
    });
    assert_eq!(chat.context_tokens, Some(100));
    assert_eq!(chat.context_usage.input, Some(100));
    assert_eq!(chat.context_usage.output, None);
    assert_eq!(chat.context_usage.estimate, Some(est_a));

    chat.absorb_usage_delta(&Usage {
        output: Some(8),
        cache_read: Some(80),
        reasoning: Some(30),
        ..Default::default()
    });
    // 缓存命中与 reasoning 不额外加到 context_tokens。
    assert_eq!(chat.context_tokens, Some(108));
    assert_eq!(chat.context_usage.input, Some(100));
    assert_eq!(chat.context_usage.output, Some(8));
    assert_eq!(chat.context_usage.estimate, Some(est_a));

    // A 结束，步 B 估算 est_b 但没有 usage：上次有效显示仍为 108 和 est_a。
    chat.reset_step_usage();
    let est_b = ContextInputEstimate::v1(40, 20, 0, 30, 10, 5, 5, false);
    chat.begin_step(est_b);
    chat.reset_step_usage();
    assert_eq!(chat.context_tokens, Some(108));
    assert_eq!(chat.context_usage.estimate, Some(est_a));

    // 步 C：同请求重试只清临时 step_usage、保留 est_c；收到 106+2=108 时刷新到 C。
    let est_c = ContextInputEstimate::v1(40, 20, 0, 25, 10, 5, 6, true);
    chat.begin_step(est_c);
    chat.step_usage.input = Some(999);
    chat.on_retry_attempt();
    assert_eq!(chat.step_usage, Usage::default());
    assert_eq!(chat.pending_step_estimate, Some(est_c));
    chat.absorb_usage_delta(&Usage {
        input: Some(106),
        output: Some(2),
        ..Default::default()
    });
    assert_eq!(chat.context_tokens, Some(108));
    assert_eq!(chat.context_usage.input, Some(106));
    assert_eq!(chat.context_usage.output, Some(2));
    assert_eq!(chat.context_usage.estimate, Some(est_c));

    // 切模型/正式压缩清空。
    chat.input_tokens_reset();
    assert_eq!(chat.context_tokens, None);
    assert_eq!(chat.context_usage, ContextUsageView::default());
    assert_eq!(chat.pending_step_estimate, None);
}

#[test]
fn response_finished_before_trailing_usage_preserves_step_estimate() {
    use crate::chat::events::{ModelStepStop, StopReason};
    use crate::db::chat::{ContextInputEstimate, Usage};

    let mut chat = LxChat::new();
    chat.stream_assistant = Some("a1".into());
    let est = ContextInputEstimate::v1(7_500, 10_000, 356, 400, 0, 0, 0, false);

    // 模拟 OpenAI include_usage / Google 协议：StepStarted -> ResponseFinished -> 尾帧 Usage。
    chat.begin_step(est);
    chat.finish_response(ModelStepStop::Final);
    assert_eq!(
        chat.pending_step_estimate,
        Some(est),
        "ResponseFinished 不得提前清空 pending_step_estimate"
    );

    chat.absorb_usage_delta(&Usage {
        input: Some(18_319),
        output: Some(108),
        cache_read: Some(15_360),
        ..Default::default()
    });
    assert_eq!(chat.context_tokens, Some(18_427));
    assert_eq!(chat.context_usage.input, Some(18_319));
    assert_eq!(chat.context_usage.output, Some(108));
    assert_eq!(chat.context_usage.estimate, Some(est));
    assert_eq!(
        chat.message_context_estimates.get("a1").copied(),
        Some(est),
        "尾帧 usage 到达时必须成功写入 message_context_estimates 供落库与压缩后基线复用"
    );

    // 整轮结束时再清理 pending_step_estimate，同时保留已绑定的消息估算。
    chat.close_stream(&StopReason::Complete);
    assert_eq!(chat.pending_step_estimate, None);
    assert_eq!(chat.message_context_estimates.get("a1").copied(), Some(est));
}
