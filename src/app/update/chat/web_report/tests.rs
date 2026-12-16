//! AI Web `/report [note]` 状态机测试：预检、目标选择、切页填芯片、失败留原页与过期丢弃。

use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::paste::{FoldedKind, folded_tokens};
use crate::app::state::lx::slash::{SlashCommand, SlashPanel};
use crate::app::state::{
    AiWebSite, AppState, AssistantStepView, ChatMessageView, ChatPartView, LxEntry, PaneView,
    WebReportTarget,
};
use crate::app::update::{
    advance_lx_loading, apply_lx_input, apply_slash_command, on_ai_web_session_bound,
    on_web_report_finished, set_ai_web_site, set_lx_entry, try_send,
};
use crate::chat::events::PartKind;
use crate::tiling::PaneId;
use crate::ui::text;

fn web_pane_with_turn() -> (AppState, PaneId) {
    let mut state = AppState::demo();
    let pane = state.active_pane_ids()[0];
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.view = PaneView::Lx;
        target.lx.entry = LxEntry::AiWeb;
        target.lx.ai_web_site = AiWebSite::Deepseek;
        target.lx.chat.session_id = Some("ai-web-ds-abc".into());
        target
            .lx
            .chat
            .set_session_title(Some("Release Check".into()));
        target.lx.chat.messages = vec![
            ChatMessageView {
                id: "m1".into(),
                sequence: 1,
                kind: "chat".into(),
                role: "user".into(),
                status: "complete".into(),
                turn_index: 0,
                shell: None,
                steps: vec![AssistantStepView::Part {
                    position: 0,
                    part: ChatPartView {
                        kind: PartKind::Text,
                        content: "What changed?".into(),
                        provider_metadata_json: None,
                        started_at_ms: None,
                        ended_at_ms: None,
                        completed_at_ms: None,
                    },
                }],
                model_label: None,
                error_code: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                turn_output_tokens: None,
                decode_ms: None,
                duration_ms: None,
                reports: Vec::new(),
                attachments: Vec::new(),
                turn_context: None,
            },
            ChatMessageView {
                id: "m2".into(),
                sequence: 2,
                kind: "chat".into(),
                role: "assistant".into(),
                status: "complete".into(),
                turn_index: 0,
                shell: None,
                steps: vec![AssistantStepView::Part {
                    position: 0,
                    part: ChatPartView {
                        kind: PartKind::Text,
                        content: "Fixed DeepSeek rewind.".into(),
                        provider_metadata_json: None,
                        started_at_ms: None,
                        ended_at_ms: None,
                        completed_at_ms: None,
                    },
                }],
                model_label: Some("DeepSeek".into()),
                error_code: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                turn_output_tokens: None,
                decode_ms: None,
                duration_ms: None,
                reports: Vec::new(),
                attachments: Vec::new(),
                turn_context: None,
            },
        ];
    }
    state.effects.clear();
    (state, pane)
}

#[test]
fn web_report_accept_echoes_prefix_with_note_hint() {
    let (mut state, pane) = web_pane_with_turn();
    assert!(apply_slash_command(&mut state, pane, SlashCommand::Report));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, "/report ");
    assert!(lx.slash.is_none());
    assert_eq!(
        crate::app::state::lx::slash::active_argument_hint(&lx.input),
        Some(text::detail::LX_REPORT_ARG_HINT)
    );
}

#[test]
fn web_report_rejects_empty_history_busy_and_reentry() {
    let (mut state, pane) = web_pane_with_turn();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .clear();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report".into();
    assert!(try_send(&mut state, pane));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.slash.is_none());
    assert_eq!(
        target.lx.toast.as_ref().map(|t| t.message.as_str()),
        Some(text::detail::LX_WEB_REPORT_EMPTY)
    );

    // 会话加载中拦截。
    let (mut state, pane) = web_pane_with_turn();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .loading_session = true;
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report".into();
    assert!(try_send(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .toast
            .as_ref()
            .map(|t| t.message.as_str()),
        Some(text::LX_CHAT_SESSION_BUSY)
    );

    // 生成中（request busy）拦截。
    let (mut state, pane) = web_pane_with_turn();
    state.pane_mut_anywhere(pane).expect("pane").lx.chat.request =
        crate::app::state::RequestState::Committing {
            generation: 1,
            draft: String::new(),
            record_history: true,
        };
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report".into();
    assert!(try_send(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .toast
            .as_ref()
            .map(|t| t.message.as_str()),
        Some(text::detail::LX_WEB_REPORT_BUSY)
    );
}

#[test]
fn web_report_opens_target_picker_and_cancel_closes_without_effect() {
    let (mut state, pane) = web_pane_with_turn();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report keep key metrics".into();
    assert!(try_send(&mut state, pane));

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.input.is_empty());
    let Some(SlashPanel::WebReport(panel)) = lx.slash.as_ref() else {
        panic!("expected WebReport target picker");
    };
    assert_eq!(panel.note, "keep key metrics");
    assert_eq!(panel.active_target(), WebReportTarget::Native);

    // 移到 Cancel 后回车：关闭面板且不入队效应。
    apply_lx_input(&mut state, LxInput::Down);
    apply_lx_input(&mut state, LxInput::Down);
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.pane_anywhere(pane).expect("pane").lx.slash.is_none());
    assert!(state.effects.is_empty());
}

#[test]
fn web_report_confirm_native_and_hybrid_emits_effect_and_switches_on_ok() {
    for (downs, expected_entry) in [(0, LxEntry::Native), (1, LxEntry::Hybrid)] {
        let (mut state, pane) = web_pane_with_turn();
        state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report focus\nnext line".into();
        assert!(try_send(&mut state, pane));
        for _ in 0..downs {
            apply_lx_input(&mut state, LxInput::Down);
        }
        apply_lx_input(&mut state, LxInput::Enter);

        // 生成期间留在 Web 页面并驱动心跳。
        assert_eq!(
            state.pane_anywhere(pane).expect("pane").lx.entry,
            LxEntry::AiWeb
        );
        assert!(state.has_streaming_lx());
        assert!(advance_lx_loading(&mut state));

        // 生成中再次 `/report` 被重入拦截。
        state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report".into();
        assert!(try_send(&mut state, pane));
        assert_eq!(
            state
                .pane_anywhere(pane)
                .expect("pane")
                .lx
                .toast
                .as_ref()
                .map(|t| t.message.as_str()),
            Some(text::detail::LX_WEB_REPORT_RUNNING)
        );

        let op_id = match state.effects.pop() {
            Some(Effect::GenerateWebReport {
                operation_id,
                note,
                site,
                session_title,
                ..
            }) => {
                assert_eq!(note, "focus\nnext line");
                assert_eq!(site, AiWebSite::Deepseek);
                assert_eq!(session_title.as_deref(), Some("Release Check"));
                operation_id
            }
            other => panic!("expected GenerateWebReport, got {other:?}"),
        };

        assert!(on_web_report_finished(
            &mut state,
            pane,
            &op_id,
            Ok("[Web report] DeepSeek · Release Check\nSummary line".into()),
        ));

        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.entry, expected_entry);
        assert!(lx.web_report.is_none());
        let chips = folded_tokens(&lx.input);
        assert_eq!(chips.len(), 1);
        assert_eq!(chips[0].kind, FoldedKind::WebReport);
        assert_eq!(chips[0].label(), "[Pasted web report 2 lines]");
        assert_eq!(
            lx.toast.as_ref().map(|t| t.message.as_str()),
            Some(text::detail::LX_REPORT_FILLED)
        );
    }
}

#[test]
fn web_report_finished_error_stays_on_web_and_stale_after_switch_is_dropped() {
    let (mut state, pane) = web_pane_with_turn();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report".into();
    assert!(try_send(&mut state, pane));
    apply_lx_input(&mut state, LxInput::Enter);
    let op_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .web_report
        .as_ref()
        .expect("running")
        .operation_id
        .clone();

    assert!(on_web_report_finished(
        &mut state,
        pane,
        &op_id,
        Err(text::LX_CHAT_NO_MODEL.to_string()),
    ));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.entry, LxEntry::AiWeb);
    assert_eq!(lx.chat.messages.len(), 2, "失败必须保留原 Web 对话");
    assert_eq!(
        lx.toast.as_ref().map(|t| t.message.as_str()),
        Some(text::LX_CHAT_NO_MODEL)
    );

    // 切站点或切入口后，迟到的回执必须被静默丢弃。
    let (mut state, pane) = web_pane_with_turn();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report".into();
    assert!(try_send(&mut state, pane));
    apply_lx_input(&mut state, LxInput::Enter);
    let op_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .web_report
        .as_ref()
        .expect("running")
        .operation_id
        .clone();

    set_ai_web_site(&mut state, pane, AiWebSite::Gemini);
    assert!(!on_web_report_finished(
        &mut state,
        pane,
        &op_id,
        Ok("stale".into()),
    ));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.entry,
        LxEntry::AiWeb
    );

    let (mut state, pane) = web_pane_with_turn();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report".into();
    assert!(try_send(&mut state, pane));
    apply_lx_input(&mut state, LxInput::Enter);
    let op_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .web_report
        .as_ref()
        .expect("running")
        .operation_id
        .clone();
    set_lx_entry(&mut state, pane, LxEntry::Hybrid);
    assert!(!on_web_report_finished(
        &mut state,
        pane,
        &op_id,
        Ok("stale".into()),
    ));
    assert!(state.pane_anywhere(pane).expect("pane").lx.input.is_empty());
}

#[test]
fn web_report_blocks_rewind_and_clears_on_resume_delete_and_paste() {
    use crate::app::state::Lx;
    use crate::app::update::{on_session_deleted, resume_session, rewind_ai_web};

    // 1. 生成报告期间 `/rewind` 被拦截，不截断历史也不被迟到回执劫持。
    let (mut state, pane) = web_pane_with_turn();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report".into();
    assert!(try_send(&mut state, pane));
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(rewind_ai_web(&mut state, pane));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.chat.messages.len(), 2);
    assert_eq!(
        lx.toast.as_ref().map(|t| t.message.as_str()),
        Some(text::detail::LX_WEB_REPORT_RUNNING)
    );

    // 2. `/resume` 切换会话与删除当前会话均会清理 `web_report`，防止心跳空转或竞态抢占。
    assert!(resume_session(&mut state, pane, "ai-web-ds-other"));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .web_report
            .is_none()
    );

    let (mut state, pane) = web_pane_with_turn();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report".into();
    assert!(try_send(&mut state, pane));
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(on_session_deleted(&mut state, pane, "ai-web-ds-abc"));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .web_report
            .is_none()
    );

    // 3. `/report ` 灰色参数提示只对 AI Web 主输入框与详情 composer 生效，不泄漏到 Native/Hybrid/Automation。
    for entry in [LxEntry::Native, LxEntry::Hybrid, LxEntry::Automation] {
        let mut lx = Lx::new();
        lx.entry = entry;
        lx.input = "/report ".into();
        assert_eq!(
            lx.active_argument_hint(),
            None,
            "{entry:?} 不得显示 /report 提示"
        );
    }
    let mut web_lx = Lx::new();
    web_lx.entry = LxEntry::AiWeb;
    web_lx.input = "/REPORT ".into();
    assert_eq!(
        web_lx.active_argument_hint(),
        Some(text::detail::LX_REPORT_ARG_HINT)
    );
    let mut composer = Lx::composer();
    composer.input = "/report ".into();
    assert_eq!(
        composer.active_argument_hint(),
        Some(text::detail::LX_REPORT_ARG_HINT)
    );

    // 5. `"web-report"` 必须在配置保留名中，禁止同名自定义折叠项。
    assert!(!crate::config::paste::is_valid_custom_paste_item_name(
        "web-report"
    ));

    // 6. 切入无 Shell 入口时撤销栈中的 Shell 模式快照被归一化，防止 Ctrl+Z 恢复 Shell 模式阻止报告芯片写入。
    let mut lx = Lx::new();
    lx.insert_str("!ls");
    assert!(lx.shell_mode());
    lx.clear();
    lx.exit_shell_mode();
    lx.undo();
    assert!(!lx.shell_mode());
}

#[test]
fn right_web_report_emits_launch_tab_effect_and_keeps_web_chat_untouched() {
    use crate::app::state::{FocusedContainer, RightTab};
    use crate::app::update::select_right_tab;

    let mut state = AppState::demo();
    let web_id = state.right_web_id;
    select_right_tab(&mut state, RightTab::Web);
    {
        let lx = &mut state.right_web.lx;
        lx.ai_web_site = AiWebSite::Deepseek;
        lx.chat.session_id = Some("ai-web-ds-right".into());
        lx.chat.session_title = Some("Right Panel Chat".into());
        lx.chat.messages = vec![
            ChatMessageView {
                sequence: 0,
                id: "u1".into(),
                role: "user".into(),
                status: "complete".into(),
                turn_index: 0,
                kind: "chat".into(),
                shell: None,
                steps: vec![AssistantStepView::Part {
                    position: 0,
                    part: ChatPartView {
                        kind: PartKind::Text,
                        content: "inspect right web".into(),
                        provider_metadata_json: None,
                        started_at_ms: None,
                        ended_at_ms: None,
                        completed_at_ms: None,
                    },
                }],
                model_label: None,
                error_code: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                duration_ms: None,
                reports: Vec::new(),
                attachments: Vec::new(),
                turn_output_tokens: None,
                decode_ms: None,
                turn_context: None,
            },
            ChatMessageView {
                sequence: 1,
                id: "a1".into(),
                role: "assistant".into(),
                status: "complete".into(),
                turn_index: 0,
                kind: "chat".into(),
                shell: None,
                steps: vec![AssistantStepView::Part {
                    position: 0,
                    part: ChatPartView {
                        kind: PartKind::Text,
                        content: "findings".into(),
                        provider_metadata_json: None,
                        started_at_ms: None,
                        ended_at_ms: None,
                        completed_at_ms: None,
                    },
                }],
                model_label: None,
                error_code: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                duration_ms: None,
                reports: Vec::new(),
                attachments: Vec::new(),
                turn_output_tokens: None,
                decode_ms: None,
                turn_context: None,
            },
        ];
        lx.input = "/report check auth".into();
    }

    assert!(try_send(&mut state, web_id));
    apply_lx_input(&mut state, LxInput::Down); // Hybrid Agent
    apply_lx_input(&mut state, LxInput::Enter);

    let op_id = match state.effects.pop() {
        Some(Effect::GenerateWebReport { operation_id, .. }) => operation_id,
        other => panic!("expected GenerateWebReport, got {other:?}"),
    };

    // 即使生成期间用户临时切去 Prompt Tab，完成后依然触发跨容器交接而不误丢弃
    select_right_tab(&mut state, RightTab::Prompt);
    assert_eq!(state.focus(), FocusedContainer::Prompt);

    assert!(on_web_report_finished(
        &mut state,
        web_id,
        &op_id,
        Ok("Summary line 1\nSummary line 2".into()),
    ));

    // 原右侧 Web 对话必须原样保留、不写入芯片、不改 entry
    assert_eq!(state.right_web.lx.entry, LxEntry::AiWeb);
    assert_eq!(state.right_web.lx.chat.messages.len(), 2);
    assert!(state.right_web.lx.input.is_empty());
    assert!(state.right_web.lx.web_report.is_none());

    match state.effects.pop() {
        Some(Effect::LaunchWebReportTab {
            pane,
            workspace,
            target_entry,
            source,
            body,
        }) => {
            assert_eq!(pane, web_id);
            assert_eq!(workspace, state.active_workspace);
            assert_eq!(target_entry, LxEntry::Hybrid);
            assert_eq!(source, "deepseek:ai-web-ds-right");
            assert_eq!(body, "Summary line 1\nSummary line 2");
        }
        other => panic!("expected LaunchWebReportTab, got {other:?}"),
    }
}

#[test]
fn web_report_migrates_source_session_id_on_late_session_bound() {
    let (mut state, pane) = web_pane_with_turn();
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some("ai-web-1-1".into());
        target.lx.chat.session_title = None;
        target.lx.input = "/report".into();
    }
    assert!(try_send(&mut state, pane));
    apply_lx_input(&mut state, LxInput::Down); // Hybrid Agent
    apply_lx_input(&mut state, LxInput::Enter);

    let op_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .web_report
        .as_ref()
        .expect("running")
        .operation_id
        .clone();

    assert!(on_ai_web_session_bound(
        &mut state,
        pane,
        "ai-web-1-1",
        "ai-web-ds-cloud-9".into(),
        Some("News".into()),
    ));
    assert!(on_web_report_finished(
        &mut state,
        pane,
        &op_id,
        Ok("Summary body".into()),
    ));

    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.entry, LxEntry::Hybrid);
    assert!(lx.web_report.is_none());
    let tokens = folded_tokens(&lx.input);
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].kind, FoldedKind::WebReport);
    assert_eq!(
        tokens[0].source.as_deref(),
        Some("deepseek:ai-web-ds-cloud-9")
    );
    assert_eq!(tokens[0].body, "Summary body");
}

#[test]
fn web_report_finished_clears_loading_when_same_op_context_drifted() {
    let (mut state, pane) = web_pane_with_turn();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report".into();
    assert!(try_send(&mut state, pane));
    apply_lx_input(&mut state, LxInput::Enter);
    state.effects.clear();

    let op_id = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .web_report
        .as_ref()
        .expect("running")
        .operation_id
        .clone();

    // 人为制造上下文漂移（仍在同一 operation_id 下），验证回投时至少清除 loading，不留死状态。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .loading_session = true;

    assert!(on_web_report_finished(
        &mut state,
        pane,
        &op_id,
        Ok("late body".into()),
    ));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(
        lx.web_report.is_none(),
        "命中同 operation_id 但上下文漂移时必须解除 web_report loading"
    );
    assert_eq!(lx.entry, LxEntry::AiWeb);
    assert!(lx.input.is_empty());
    assert!(lx.toast.is_none());
    assert!(state.effects.is_empty());
}

#[test]
fn sending_message_while_web_report_running_is_blocked_and_preserves_report() {
    let (mut state, pane) = web_pane_with_turn();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report".into();
    assert!(try_send(&mut state, pane));
    apply_lx_input(&mut state, LxInput::Enter);
    let op_id = match state.effects.pop() {
        Some(Effect::GenerateWebReport { operation_id, .. }) => operation_id,
        other => panic!("expected GenerateWebReport, got {other:?}"),
    };

    state.pane_mut_anywhere(pane).expect("pane").lx.input = "follow-up question".into();
    assert!(try_send(&mut state, pane));
    assert!(
        state.effects.is_empty(),
        "报告生成期间发送普通消息不得启动并行网页流"
    );
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, "follow-up question", "草稿必须原样保留");
    assert!(lx.web_report.is_some(), "在途报告不能被普通发送静默抹除");
    assert_eq!(
        lx.toast.as_ref().map(|t| t.message.as_str()),
        Some(text::detail::LX_WEB_REPORT_RUNNING)
    );

    // 之后报告完成仍应正常切页并保留原草稿在芯片下方。
    assert!(on_web_report_finished(
        &mut state,
        pane,
        &op_id,
        Ok("Report ready".into()),
    ));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.entry, LxEntry::Native);
    assert!(lx.web_report.is_none());
    let tokens = folded_tokens(&lx.input);
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].body, "Report ready");
    assert!(lx.input.ends_with("follow-up question"));
}

#[test]
fn right_web_report_targets_source_workspace_even_after_workspace_switch() {
    use crate::app::state::{RightTab, Workspace};
    use crate::app::update::select_right_tab;

    let mut state = AppState::demo();
    state
        .workspaces
        .push(Workspace::single_terminal("ws1".into(), None));
    assert_eq!(state.active_workspace, 0);
    let web_id = state.right_web_id;
    select_right_tab(&mut state, RightTab::Web);
    {
        let lx = &mut state.right_web.lx;
        lx.ai_web_site = AiWebSite::Deepseek;
        lx.chat.session_id = Some("ai-web-ds-ws0".into());
        lx.chat.messages = vec![
            ChatMessageView {
                id: "u1".into(),
                sequence: 0,
                kind: "chat".into(),
                role: "user".into(),
                status: "complete".into(),
                turn_index: 0,
                shell: None,
                steps: vec![AssistantStepView::Part {
                    position: 0,
                    part: ChatPartView {
                        kind: PartKind::Text,
                        content: "ws0 question".into(),
                        provider_metadata_json: None,
                        started_at_ms: None,
                        ended_at_ms: None,
                        completed_at_ms: None,
                    },
                }],
                model_label: None,
                error_code: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                turn_output_tokens: None,
                decode_ms: None,
                duration_ms: None,
                reports: Vec::new(),
                attachments: Vec::new(),
                turn_context: None,
            },
            ChatMessageView {
                id: "a1".into(),
                sequence: 1,
                kind: "chat".into(),
                role: "assistant".into(),
                status: "complete".into(),
                turn_index: 0,
                shell: None,
                steps: vec![AssistantStepView::Part {
                    position: 0,
                    part: ChatPartView {
                        kind: PartKind::Text,
                        content: "ws0 answer".into(),
                        provider_metadata_json: None,
                        started_at_ms: None,
                        ended_at_ms: None,
                        completed_at_ms: None,
                    },
                }],
                model_label: None,
                error_code: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                turn_output_tokens: None,
                decode_ms: None,
                duration_ms: None,
                reports: Vec::new(),
                attachments: Vec::new(),
                turn_context: None,
            },
        ];
        lx.input = "/report".into();
    }
    assert!(try_send(&mut state, web_id));
    apply_lx_input(&mut state, LxInput::Enter); // Native
    let op_id = match state.effects.pop() {
        Some(Effect::GenerateWebReport { operation_id, .. }) => operation_id,
        other => panic!("expected GenerateWebReport, got {other:?}"),
    };

    // 等待报告期间切去工作区 1，完成后 LaunchWebReportTab 仍应落回发起时的工作区 0。
    state.active_workspace = 1;
    assert!(on_web_report_finished(
        &mut state,
        web_id,
        &op_id,
        Ok("Summary from ws0".into()),
    ));
    match state.effects.pop() {
        Some(Effect::LaunchWebReportTab { workspace, .. }) => assert_eq!(workspace, 0),
        other => panic!("expected LaunchWebReportTab, got {other:?}"),
    }
}

#[test]
fn main_web_report_skips_entry_switch_when_pane_is_plain() {
    use crate::app::state::Lx;

    let (mut state, pane) = web_pane_with_turn();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report".into();
    assert!(try_send(&mut state, pane));
    apply_lx_input(&mut state, LxInput::Enter);
    let op_id = match state.effects.pop() {
        Some(Effect::GenerateWebReport { operation_id, .. }) => operation_id,
        other => panic!("expected GenerateWebReport, got {other:?}"),
    };
    let target = state.pane_mut_anywhere(pane).expect("pane");
    let running = target.lx.web_report.take();
    let messages = std::mem::take(&mut target.lx.chat.messages);
    let session_id = target.lx.chat.session_id.take();
    let site = target.lx.ai_web_site;
    target.lx = Lx::plain();
    target.lx.entry = LxEntry::AiWeb;
    target.lx.ai_web_site = site;
    target.lx.chat.session_id = session_id;
    target.lx.chat.messages = messages;
    target.lx.web_report = running;

    assert!(on_web_report_finished(
        &mut state,
        pane,
        &op_id,
        Ok("Summary".into()),
    ));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(
        lx.entry,
        LxEntry::AiWeb,
        "不可写入芯片时不得清空原 Web 对话"
    );
    assert_eq!(lx.chat.messages.len(), 2);
    assert_eq!(
        lx.toast.as_ref().map(|t| t.message.as_str()),
        Some(text::detail::LX_REPORT_UNAVAILABLE)
    );
}

#[test]
fn stale_operation_id_does_not_clear_active_web_report() {
    let (mut state, pane) = web_pane_with_turn();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report".into();
    assert!(try_send(&mut state, pane));
    apply_lx_input(&mut state, LxInput::Enter);
    let current_op = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .web_report
        .as_ref()
        .expect("running")
        .operation_id
        .clone();

    assert!(!on_web_report_finished(
        &mut state,
        pane,
        "web-report-stale-op",
        Ok("stale".into()),
    ));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(
        lx.web_report.as_ref().map(|r| r.operation_id.as_str()),
        Some(current_op.as_str())
    );
    assert_eq!(lx.entry, LxEntry::AiWeb);
}

#[test]
fn drifted_error_clears_loading_without_error_toast() {
    let (mut state, pane) = web_pane_with_turn();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report".into();
    assert!(try_send(&mut state, pane));
    apply_lx_input(&mut state, LxInput::Enter);
    let op_id = match state.effects.pop() {
        Some(Effect::GenerateWebReport { operation_id, .. }) => operation_id,
        other => panic!("expected GenerateWebReport, got {other:?}"),
    };
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("ai-web-ds-other".into());

    assert!(on_web_report_finished(
        &mut state,
        pane,
        &op_id,
        Err("boom".into()),
    ));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.web_report.is_none());
    assert!(lx.toast.is_none());
}

#[test]
fn right_web_report_migrates_source_session_id_on_late_session_bound() {
    use crate::app::state::RightTab;
    use crate::app::update::select_right_tab;

    let mut state = AppState::demo();
    let web_id = state.right_web_id;
    select_right_tab(&mut state, RightTab::Web);
    {
        let lx = &mut state.right_web.lx;
        lx.ai_web_site = AiWebSite::Deepseek;
        lx.chat.session_id = Some("ai-web-4-1".into());
        lx.chat.messages = vec![
            ChatMessageView {
                id: "u1".into(),
                sequence: 0,
                kind: "chat".into(),
                role: "user".into(),
                status: "complete".into(),
                turn_index: 0,
                shell: None,
                steps: vec![AssistantStepView::Part {
                    position: 0,
                    part: ChatPartView {
                        kind: PartKind::Text,
                        content: "right q".into(),
                        provider_metadata_json: None,
                        started_at_ms: None,
                        ended_at_ms: None,
                        completed_at_ms: None,
                    },
                }],
                model_label: None,
                error_code: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                turn_output_tokens: None,
                decode_ms: None,
                duration_ms: None,
                reports: Vec::new(),
                attachments: Vec::new(),
                turn_context: None,
            },
            ChatMessageView {
                id: "a1".into(),
                sequence: 1,
                kind: "chat".into(),
                role: "assistant".into(),
                status: "complete".into(),
                turn_index: 0,
                shell: None,
                steps: vec![AssistantStepView::Part {
                    position: 0,
                    part: ChatPartView {
                        kind: PartKind::Text,
                        content: "right a".into(),
                        provider_metadata_json: None,
                        started_at_ms: None,
                        ended_at_ms: None,
                        completed_at_ms: None,
                    },
                }],
                model_label: None,
                error_code: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                turn_output_tokens: None,
                decode_ms: None,
                duration_ms: None,
                reports: Vec::new(),
                attachments: Vec::new(),
                turn_context: None,
            },
        ];
        lx.input = "/report".into();
    }
    assert!(try_send(&mut state, web_id));
    apply_lx_input(&mut state, LxInput::Down); // Hybrid
    apply_lx_input(&mut state, LxInput::Enter);
    let op_id = match state.effects.pop() {
        Some(Effect::GenerateWebReport { operation_id, .. }) => operation_id,
        other => panic!("expected GenerateWebReport, got {other:?}"),
    };

    assert!(on_ai_web_session_bound(
        &mut state,
        web_id,
        "ai-web-4-1",
        "ai-web-ds-right-bound".into(),
        Some("Right Title".into()),
    ));
    assert!(on_web_report_finished(
        &mut state,
        web_id,
        &op_id,
        Ok("Right bound summary".into()),
    ));
    match state.effects.pop() {
        Some(Effect::LaunchWebReportTab {
            target_entry,
            source,
            ..
        }) => {
            assert_eq!(target_entry, LxEntry::Hybrid);
            assert_eq!(source, "deepseek:ai-web-ds-right-bound");
        }
        other => panic!("expected LaunchWebReportTab, got {other:?}"),
    }
}

#[test]
fn web_report_skips_user_xml_prompt_injection() {
    let (mut state, pane) = web_pane_with_turn();
    state.ai_web_prompts.deepseek.enabled = true;
    state.ai_web_prompts.deepseek.prompt = "Injected user XML rule".into();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/report focus".into();

    assert!(try_send(&mut state, pane));
    apply_lx_input(&mut state, LxInput::Enter);

    match state.effects.pop() {
        Some(Effect::GenerateWebReport {
            note, transcript, ..
        }) => {
            assert_eq!(note, "focus");
            assert!(!transcript.transcript.contains("<system_prompt"));
            assert!(!transcript.transcript.contains("Injected user XML rule"));
        }
        other => panic!("expected GenerateWebReport, got {other:?}"),
    }
}
