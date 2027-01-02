//! `Ctrl+T` 思考档位循环切换与语义排序单元测试。

use super::*;
use crate::app::actions::LxInput;
use crate::app::state::{AiWebSite, DeepseekThinkingMode, GeminiThinkingLevel, LxEntry};
use crate::app::update::apply_lx_input;

fn models_with_variants(variants: &[&str], default_variant: Option<&str>) -> ModelsSnapshot {
    let mut variant_map = std::collections::BTreeMap::new();
    for key in variants {
        variant_map.insert(
            (*key).to_string(),
            serde_json::json!({"reasoningEffort": key}),
        );
    }
    let mut settings = AiSettings::empty();
    settings.enabled_providers = vec!["p".into()];
    settings.default_model = Some(ModelSelection {
        provider: "p".into(),
        model: "m".into(),
        variant: default_variant.map(str::to_string),
    });
    settings.providers.insert(
        "p".into(),
        ProviderConfig {
            id: "p".into(),
            kind: ProviderTransport::OpenaiCompatible,
            name: "P".into(),
            options: ProviderOptions {
                api_key: Some("test-key".into()),
                base_url: "https://api.example.invalid/v1".into(),
            },
            models: std::iter::once((
                "m".into(),
                ModelConfig {
                    id: "m".into(),
                    name: "M".into(),
                    transport: None,
                    limit: Some(crate::config::ai::ModelLimit {
                        context: 100_000,
                        output: 4_096,
                    }),
                    modalities: None,
                    variants: variant_map,
                    variant: default_variant.map(str::to_string),
                    pricing: None,
                    extra: serde_json::Map::new(),
                },
            ))
            .collect(),
            extra: serde_json::Map::new(),
        },
    );
    ModelsSnapshot { settings }
}

#[test]
fn native_variants_cycle_in_semantic_depth_order_and_wrap() {
    let mut state = ready_state("");
    // 故意用逆序插入 BTreeMap，验证按语义深度排序而非字母序（high -> low -> max -> medium -> minimal）。
    state.models = models_with_variants(
        &[
            "high", "low", "medium", "max", "minimal", "none", "xhigh", "custom",
        ],
        Some("none"),
    );
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .selection = None;

    let expected = [
        "minimal", "low", "medium", "high", "xhigh", "max", "custom", "none",
    ];
    for variant in expected {
        apply_lx_input(&mut state, LxInput::CycleThinking);
        let current = state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .selection
            .as_ref()
            .and_then(|s| s.variant.as_deref());
        assert_eq!(current, Some(variant));
        assert_eq!(
            state
                .models
                .settings
                .default_model
                .as_ref()
                .and_then(|s| s.variant.as_deref()),
            Some(variant),
            "应同步持久化 defaultModel"
        );
    }
    // 不弹出任何 toast。
    assert!(state.toast.is_none());
    assert!(state.pane_anywhere(pane).expect("pane").lx.toast.is_none());
}

#[test]
fn native_model_without_variants_is_silent_noop() {
    let mut state = ready_state("");
    state.models = models_with_variants(&[], None);
    let pane = focus_pane(&state);
    state.effects.clear();

    assert!(!cycle_thinking_variant(&mut state, pane));
    assert!(state.effects.is_empty());
    assert!(state.toast.is_none());
}

#[test]
fn active_session_cycle_records_mergeable_model_switch_notice() {
    let mut state = ready_state("first");
    state.models = models_with_variants(&["low", "medium", "high"], Some("low"));
    let pane = focus_pane(&state);
    assert!(try_send(&mut state, pane));
    on_turn_committed(
        &mut state,
        pane,
        1,
        &TurnCommitted {
            session_id: "sess-cycle".into(),
            user_message_id: "u-1".into(),
            assistant_message_id: "a-1".into(),
            turn_index: 0,
            user_sequence: 0,
            assistant_sequence: 1,
            created_at_ms: 1000,
            revision: 0,
            attachments: Vec::new(),
            model_switch: None,
        },
    );

    // 结束首轮回到 Idle 后，连续两次 Ctrl+T 立刻写入两条相邻切换事件。
    let key = RequestKey {
        pane,
        session: "sess-cycle".into(),
        generation: 1,
    };
    on_stream_finished(
        &mut state,
        &key,
        &StopReason::Complete,
        Usage::default(),
        Usage::default(),
        Default::default(),
    );
    on_finish_ack(&mut state, &key, true);

    assert!(cycle_thinking_variant(&mut state, pane));
    assert!(cycle_thinking_variant(&mut state, pane));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(
        lx.chat
            .selection
            .as_ref()
            .and_then(|s| s.variant.as_deref()),
        Some("high")
    );
    // D6/D7：Ctrl+T 连续切换思考等级仅更新当前选择并持久化偏好，不立即写入模型更新卡；
    // 真正的净变化卡片推迟到用户下一次提交独立提示词时原子生成。
    assert!(
        lx.model_switch.switches.is_empty(),
        "选择阶段不得立即生成模型更新卡"
    );
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            crate::app::effects::Effect::SetChatSessionModel {
                session_id,
                model,
                commit: None,
                ..
            } if session_id == "sess-cycle" && model.variant.as_deref() == Some("high")
        )),
        "应派发仅持久化选择的 SetChatSessionModel(commit: None)"
    );
}

#[test]
fn ai_web_cycles_deepseek_and_gemini_while_grok_is_noop() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.entry = LxEntry::AiWeb;
        target.lx.ai_web_site = AiWebSite::Deepseek;
        target.lx.ai_web_config.deepseek_thinking = DeepseekThinkingMode::DeepThink;
    }

    assert!(cycle_thinking_variant(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .ai_web_config
            .deepseek_thinking,
        DeepseekThinkingMode::Off
    );
    assert!(cycle_thinking_variant(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .ai_web_config
            .deepseek_thinking,
        DeepseekThinkingMode::DeepThink
    );

    state.pane_mut_anywhere(pane).expect("pane").lx.ai_web_site = AiWebSite::Gemini;
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .ai_web_config
        .gemini_thinking = GeminiThinkingLevel::Low;
    assert!(cycle_thinking_variant(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .ai_web_config
            .gemini_thinking,
        GeminiThinkingLevel::Medium
    );
    assert!(cycle_thinking_variant(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .ai_web_config
            .gemini_thinking,
        GeminiThinkingLevel::High
    );
    assert!(cycle_thinking_variant(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .ai_web_config
            .gemini_thinking,
        GeminiThinkingLevel::Low
    );

    state.pane_mut_anywhere(pane).expect("pane").lx.ai_web_site = AiWebSite::Grok;
    assert!(!cycle_thinking_variant(&mut state, pane));
}

#[test]
fn non_main_modes_and_panels_block_ctrl_t() {
    let mut state = ready_state("");
    state.models = models_with_variants(&["low", "high"], Some("low"));
    let pane = focus_pane(&state);
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .selection = None;

    // `/` 命令面板打开时不触发。
    apply_lx_input(&mut state, LxInput::Char('/'));
    assert!(state.pane_anywhere(pane).expect("pane").lx.slash.is_some());
    apply_lx_input(&mut state, LxInput::CycleThinking);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .effective_selection(&state.models)
            .and_then(|s| s.variant),
        Some("low".to_string())
    );
    apply_lx_input(&mut state, LxInput::Escape);

    // TaskPage 打开时不触发。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-task".into());
    assert!(open_task_page(&mut state, pane));
    apply_lx_input(&mut state, LxInput::CycleThinking);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .effective_selection(&state.models)
            .and_then(|s| s.variant),
        Some("low".to_string())
    );
    assert!(close_task_page(&mut state, pane));

    // Hybrid 已启用本地模型思考切换；Automation 入口保持禁止。
    state.pane_mut_anywhere(pane).expect("pane").lx.entry = LxEntry::Hybrid;
    assert!(cycle_thinking_variant(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .effective_selection(&state.models)
            .and_then(|s| s.variant),
        Some("high".to_string())
    );
    state.pane_mut_anywhere(pane).expect("pane").lx.entry = LxEntry::Automation;
    assert!(!cycle_thinking_variant(&mut state, pane));

    // 终端视图不触发。
    state.pane_mut_anywhere(pane).expect("pane").view = crate::app::state::PaneView::Terminal;
    assert!(!cycle_thinking_variant(&mut state, pane));
}

#[test]
fn rewind_selected_blocks_ctrl_t() {
    use crate::app::state::{RewindTarget, RewindTargetKind};

    let mut state = ready_state("");
    state.models = models_with_variants(&["low", "high"], Some("low"));
    let pane = focus_pane(&state);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.selection = None;
        target.lx.rewind.selected = Some(RewindTarget {
            session_id: "sess-1".into(),
            user_message_id: "u-1".into(),
            expected_revision: 0,
            pane,
            input_at_open: String::new(),
            user_text: "hi".into(),
            kind: RewindTargetKind::Turn,
        });
    }

    assert!(!cycle_thinking_variant(&mut state, pane));
    apply_lx_input(&mut state, LxInput::CycleThinking);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .effective_selection(&state.models)
            .and_then(|s| s.variant),
        Some("low".to_string())
    );
}

#[test]
fn ordered_variant_keys_sorts_unknown_keys_case_insensitively() {
    let ordered = crate::app::update::chat::thinking::ordered_variant_keys([
        "gamma".to_string(),
        "Beta".to_string(),
        "alpha".to_string(),
        "foo".to_string(),
        "Foo".to_string(),
        "high".to_string(),
        "low".to_string(),
    ]);
    assert_eq!(
        ordered,
        vec!["low", "high", "alpha", "Beta", "Foo", "foo", "gamma"]
    );
}

#[test]
fn streaming_ctrl_t_cycles_from_pending_and_reverts_when_wrapping_back() {
    let mut state = ready_state("first");
    state.models = models_with_variants(&["low", "medium", "high"], Some("low"));
    let pane = focus_pane(&state);
    assert!(try_send(&mut state, pane));
    on_turn_committed(
        &mut state,
        pane,
        1,
        &TurnCommitted {
            session_id: "sess-stream-cycle".into(),
            user_message_id: "u-1".into(),
            assistant_message_id: "a-1".into(),
            turn_index: 0,
            user_sequence: 0,
            assistant_sequence: 1,
            created_at_ms: 1000,
            revision: 0,
            attachments: Vec::new(),
            model_switch: None,
        },
    );

    // 第一次 Ctrl+T：low -> medium（暂存 pending，不改本轮 selection）。
    assert!(cycle_thinking_variant(&mut state, pane));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(
            lx.chat
                .selection
                .as_ref()
                .and_then(|s| s.variant.as_deref()),
            Some("low")
        );
        assert_eq!(
            lx.pending_model_switch()
                .and_then(|p| p.to_selection.variant.as_deref()),
            Some("medium")
        );
    }

    // 第二次 Ctrl+T：必须基于 pending(medium) 递进到 high，保留 from=low。
    assert!(cycle_thinking_variant(&mut state, pane));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        let pending = lx.pending_model_switch().expect("pending");
        assert_eq!(
            pending
                .from_selection
                .as_ref()
                .and_then(|s| s.variant.as_deref()),
            Some("low")
        );
        assert_eq!(pending.to_selection.variant.as_deref(), Some("high"));
        assert!(lx.model_switch.switches.is_empty());
    }

    // 第三次 Ctrl+T：high 回绕到 low（即当前冻结模型），无痕清除 pending。
    assert!(cycle_thinking_variant(&mut state, pane));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.pending_model_switch().is_none());
    assert_eq!(
        lx.toast.as_ref().expect("revert toast").message,
        crate::ui::text::LX_MODEL_SWITCH_REVERTED
    );
}
