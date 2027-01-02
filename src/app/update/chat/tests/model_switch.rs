//! 会话模型切换状态机测试：空会话不留痕、非空会话产生时间线条目与点击展开切换。

use super::*;
use crate::app::effects::Effect;

#[test]
fn empty_session_model_switch_does_not_add_timeline_notice() {
    let mut state = ready_state("hello");
    let pane = focus_pane(&state);

    super::super::session::finish_model_selection(
        &mut state,
        pane,
        ModelSelection {
            provider: "q".into(),
            model: "n".into(),
            variant: None,
        },
    );

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(
        lx.model_switch.is_empty(),
        "未发送消息的空会话切模型不应产生时间线卡片"
    );
}

#[test]
fn active_session_model_switch_records_notice_and_toggles_card() {
    let mut state = ready_state("first message");
    let pane = focus_pane(&state);
    assert!(try_send(&mut state, pane));
    on_turn_committed(
        &mut state,
        pane,
        1,
        &TurnCommitted {
            session_id: "sess-switch".into(),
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

    // 结束第一轮进入 Idle 后，切换模型立即落卡。
    let key = RequestKey {
        pane,
        session: "sess-switch".into(),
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

    super::super::session::finish_model_selection(
        &mut state,
        pane,
        ModelSelection {
            provider: "q".into(),
            model: "n".into(),
            variant: Some("max".into()),
        },
    );

    // D6/D7：仅选择模型时更新会话选择并派发 SetChatSessionModel(commit: None)，绝不立即插卡。
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.chat.selection.as_ref().expect("sel").provider, "q");
    assert_eq!(lx.chat.selection.as_ref().expect("sel").model, "n");
    assert_eq!(
        lx.chat.selection.as_ref().expect("sel").variant.as_deref(),
        Some("max")
    );
    assert!(
        lx.model_switch.switches.is_empty(),
        "仅选模型在用户再次发送前不得生成更新卡"
    );
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SetChatSessionModel { commit: None, .. })),
        "应只持久化选择而不生成即时切换记录"
    );

    // 模拟下一次真人开轮原子提交返回锚定记录后，卡片可独立展开/折叠。
    let sw = crate::db::chat::ModelSwitchRecord {
        id: "msw-anchored-1".into(),
        sequence: 4,
        after_user_sequence: Some(2),
        from_provider: Some("p".into()),
        from_model: Some("m".into()),
        from_variant: None,
        to_provider: "q".into(),
        to_model: "n".into(),
        to_variant: Some("max".into()),
        from_label: Some("M".into()),
        to_label: "Model N".into(),
        updated_sources: vec!["core/model".into()],
        injected_prompt: "# Your Model".into(),
        created_at_ms: 100,
    };
    let switch_id = sw.id.clone();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .model_switch
        .switches
        .push(crate::app::state::ModelSwitchNoticeView::from_record(&sw));

    assert!(toggle_lx_card(
        &mut state,
        pane,
        CardTarget::ModelSwitch {
            switch_id: switch_id.clone()
        }
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .model_switch
            .is_expanded(&switch_id)
    );
    assert!(toggle_lx_card(
        &mut state,
        pane,
        CardTarget::ModelSwitch {
            switch_id: switch_id.clone()
        }
    ));
    assert!(
        !state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .model_switch
            .is_expanded(&switch_id)
    );
}

/// 辅助：向 `state.models` 注册第二个/第三个可选模型供流中连续切换测试使用。
fn add_provider_model(
    state: &mut AppState,
    provider: &str,
    provider_name: &str,
    model_id: &str,
    model_name: &str,
    variants: &[&str],
) {
    let mut variant_map = std::collections::BTreeMap::new();
    for key in variants {
        variant_map.insert(
            (*key).to_string(),
            serde_json::json!({"reasoningEffort": key}),
        );
    }
    let entry = state
        .models
        .settings
        .providers
        .entry(provider.to_string())
        .or_insert_with(|| ProviderConfig {
            id: provider.to_string(),
            kind: ProviderTransport::OpenaiCompatible,
            name: provider_name.to_string(),
            options: ProviderOptions {
                api_key: Some(format!("key-{provider}")),
                base_url: format!("https://api.{provider}.invalid/v1"),
            },
            models: std::collections::BTreeMap::new(),
            extra: serde_json::Map::new(),
        });
    entry.models.insert(
        model_id.to_string(),
        ModelConfig {
            id: model_id.to_string(),
            name: model_name.to_string(),
            transport: None,
            limit: None,
            modalities: None,
            variants: variant_map,
            variant: variants.first().map(|v| (*v).to_string()),
            pricing: None,
            extra: serde_json::Map::new(),
        },
    );
    if !state
        .models
        .settings
        .enabled_providers
        .iter()
        .any(|id| id == provider)
    {
        state
            .models
            .settings
            .enabled_providers
            .push(provider.to_string());
    }
}

fn start_streaming_turn(state: &mut AppState, pane: PaneId, session_id: &str) -> RequestKey {
    assert!(try_send(state, pane));
    let generation = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .generation_counter;
    on_turn_committed(
        state,
        pane,
        generation,
        &TurnCommitted {
            session_id: session_id.into(),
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
    state.effects.clear();
    RequestKey {
        pane,
        session: session_id.into(),
        generation,
    }
}

#[test]
fn streaming_model_switch_defers_coalesces_and_flushes_at_turn_end() {
    let mut state = ready_state("first message");
    add_provider_model(&mut state, "q", "Q", "n", "Model N", &[]);
    add_provider_model(&mut state, "r", "R", "z", "Model Z", &[]);
    let pane = focus_pane(&state);
    let key = start_streaming_turn(&mut state, pane, "sess-defer");

    // 流中首次切到 q/n：暂存 pending、窗格内弹 Toast、不改 selection、不落卡、不发 SetChatSessionModel。
    super::super::session::finish_model_selection(
        &mut state,
        pane,
        ModelSelection {
            provider: "q".into(),
            model: "n".into(),
            variant: None,
        },
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SetChatSessionModel { .. })),
        "流中暂存不应提前发 SetChatSessionModel"
    );
    assert!(state.toast.is_none(), "不得写全局 AppState.toast");
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.chat.selection.as_ref().expect("sel").provider, "p");
        assert!(lx.model_switch.switches.is_empty());
        let pending = lx.pending_model_switch().expect("pending");
        assert_eq!(pending.from_selection.as_ref().expect("from").provider, "p");
        assert_eq!(pending.to_selection.provider, "q");
        assert_eq!(pending.to_label, "Model N");
        let toast = lx.toast.as_ref().expect("lx toast");
        assert_eq!(
            toast.message,
            crate::ui::text::lx_model_switch_queued("Model N")
        );
    }

    // 再次打开 `/model` 应以待生效目标 q/n 为当前高亮基准。
    assert!(open_model_picker(&mut state, pane));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        let Some(SlashPanel::Model(picker)) = lx.slash.as_ref() else {
            panic!("expected model picker");
        };
        assert_eq!(
            picker
                .active_candidate()
                .expect("active")
                .selection
                .provider,
            "q"
        );
    }

    // 流中第二次切到 r/z：保留最初 from=p，覆盖 to=r/z。
    super::super::session::finish_model_selection(
        &mut state,
        pane,
        ModelSelection {
            provider: "r".into(),
            model: "z".into(),
            variant: None,
        },
    );
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        let pending = lx.pending_model_switch().expect("pending");
        assert_eq!(
            pending.from_selection.as_ref().expect("from").provider,
            "p",
            "连续切换必须保留本轮冻结起点"
        );
        assert_eq!(pending.to_selection.provider, "r");
        assert_eq!(pending.to_label, "Model Z");
        assert!(lx.model_switch.switches.is_empty());
    }

    // 轮次正常结束：一次性落地单跳 p -> r 卡片并写入 DB。
    on_stream_finished(
        &mut state,
        &key,
        &StopReason::Complete,
        Usage::default(),
        Usage::default(),
        Default::default(),
    );
    on_finish_ack(&mut state, &key, true);

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.pending_model_switch().is_none());
    assert_eq!(lx.chat.selection.as_ref().expect("sel").provider, "r");
    assert_eq!(lx.chat.selection.as_ref().expect("sel").model, "z");
    assert!(
        lx.model_switch.switches.is_empty(),
        "D7：轮末 flush 仅更新选择，开轮前不得生成模型更新卡"
    );
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SetChatSessionModel { commit: None, .. })),
        "轮末必须发 SetChatSessionModel(commit: None) 持久化选择"
    );
}

#[test]
fn streaming_model_switch_revert_to_active_clears_pending_silently() {
    let mut state = ready_state("first message");
    add_provider_model(&mut state, "q", "Q", "n", "Model N", &[]);
    let pane = focus_pane(&state);
    let key = start_streaming_turn(&mut state, pane, "sess-revert");

    super::super::session::finish_model_selection(
        &mut state,
        pane,
        ModelSelection {
            provider: "q".into(),
            model: "n".into(),
            variant: None,
        },
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .pending_model_switch()
            .is_some()
    );

    // 切回本轮冻结原模型 p/m：清除 pending 并弹窗格内回退 Toast。
    super::super::session::finish_model_selection(
        &mut state,
        pane,
        ModelSelection {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
    );
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(lx.pending_model_switch().is_none());
        assert_eq!(
            lx.toast.as_ref().expect("revert toast").message,
            crate::ui::text::LX_MODEL_SWITCH_REVERTED
        );
    }

    // 轮末不应产生任何卡片或 SetChatSessionModel。
    on_stream_finished(
        &mut state,
        &key,
        &StopReason::Complete,
        Usage::default(),
        Usage::default(),
        Default::default(),
    );
    on_finish_ack(&mut state, &key, true);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.model_switch.switches.is_empty());
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SetChatSessionModel { .. }))
    );
}

#[test]
fn streaming_esc_recalls_steer_first_then_pending_model_switch_and_interrupted_turn_flushes_remaining()
 {
    let mut state = ready_state("first message");
    add_provider_model(&mut state, "q", "Q", "n", "Model N", &[]);
    let pane = focus_pane(&state);
    let key = start_streaming_turn(&mut state, pane, "sess-esc");

    super::super::session::finish_model_selection(
        &mut state,
        pane,
        ModelSelection {
            provider: "q".into(),
            model: "n".into(),
            variant: None,
        },
    );
    // 流中提交一条 steer，第一次 Esc 优先按 LIFO 回退 steer，不动 pending_actions。
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "midway steer".into();
    assert!(try_send(&mut state, pane));
    assert!(escape_stop(&mut state, pane));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(lx.chat.pending_steers.is_empty());
        assert_eq!(lx.input, "midway steer");
        assert!(
            lx.pending_model_switch().is_some(),
            "第一次 Esc 优先撤销 steer，暂不撤销待生效模型切换"
        );
    }
    // 第二次 Esc 撤销队尾 pending model switch，并弹 Cancelled Toast，暂不进入停止待命。
    assert!(escape_stop(&mut state, pane));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(lx.pending_model_switch().is_none());
        assert!(lx.chat.stop_armed_at.is_none());
        assert_eq!(
            lx.toast.as_ref().expect("cancel toast").message,
            crate::ui::text::LX_CANCELLED_MODEL_SWITCH
        );
    }
    // 第三次 Esc 在双队列清空后进入停止待命。
    assert!(escape_stop(&mut state, pane));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .stop_armed_at
            .is_some()
    );

    // 重新入队一个待生效模型切换，验证轮次 Cancelled（Interrupted）结束时仍落地。
    super::super::session::finish_model_selection(
        &mut state,
        pane,
        ModelSelection {
            provider: "q".into(),
            model: "n".into(),
            variant: None,
        },
    );

    // 轮次 Cancelled（Interrupted）结束时仍把待生效模型切换正式落地。
    on_stream_finished(
        &mut state,
        &key,
        &StopReason::Cancelled,
        Usage::default(),
        Usage::default(),
        Default::default(),
    );
    on_finish_ack(&mut state, &key, true);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.pending_model_switch().is_none());
    assert_eq!(lx.chat.selection.as_ref().expect("sel").provider, "q");
    assert!(lx.model_switch.switches.is_empty());
}

#[test]
fn pending_model_switch_flushes_before_steer_promotion() {
    let mut state = ready_state("first message");
    add_provider_model(&mut state, "q", "Q", "n", "Model N", &[]);
    let pane = focus_pane(&state);
    let key = start_streaming_turn(&mut state, pane, "sess-promote");

    super::super::session::finish_model_selection(
        &mut state,
        pane,
        ModelSelection {
            provider: "q".into(),
            model: "n".into(),
            variant: None,
        },
    );
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "queued followup".into();
    assert!(try_send(&mut state, pane));
    state.effects.clear();

    on_stream_finished(
        &mut state,
        &key,
        &StopReason::Complete,
        Usage::default(),
        Usage::default(),
        Default::default(),
    );
    on_finish_ack(&mut state, &key, true);

    // 提升为下一轮的 BeginChatTurn 必须立即使用新模型 q/n。
    let begin_model = state
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::BeginChatTurn { model, .. } => Some(model.clone()),
            _ => None,
        })
        .expect("promoted BeginChatTurn");
    assert_eq!(begin_model.provider, "q");
    assert_eq!(begin_model.model, "n");
}

#[test]
fn pending_model_switch_flushes_on_turn_failed() {
    let mut state = ready_state("first message");
    add_provider_model(&mut state, "q", "Q", "n", "Model N", &[]);
    let pane = focus_pane(&state);
    // 先构造已有消息与 session_id，再进入第二轮 Committing。
    let key = start_streaming_turn(&mut state, pane, "sess-fail");
    on_stream_finished(
        &mut state,
        &key,
        &StopReason::Complete,
        Usage::default(),
        Usage::default(),
        Default::default(),
    );
    on_finish_ack(&mut state, &key, true);

    state.pane_mut_anywhere(pane).expect("pane").lx.input = "second".into();
    assert!(try_send(&mut state, pane));
    let gen2 = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .generation_counter;

    // Committing 期间切换模型同样进入 pending。
    super::super::session::finish_model_selection(
        &mut state,
        pane,
        ModelSelection {
            provider: "q".into(),
            model: "n".into(),
            variant: None,
        },
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .pending_model_switch()
            .is_some()
    );

    // begin_turn 失败回 Idle 时应一并提交待生效选择，但仍不生成注入卡（M08）。
    assert!(on_turn_failed(&mut state, pane, gen2));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.pending_model_switch().is_none());
    assert_eq!(lx.chat.selection.as_ref().expect("sel").provider, "q");
    assert!(lx.model_switch.switches.is_empty());
}
