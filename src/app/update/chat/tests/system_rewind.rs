//! 系统事件（模型切换 / recap）作为 rewind 目标的交互测试。

use super::*;
use crate::app::actions::LxInput;
use crate::app::state::lx::MessageRecapView;
use crate::app::state::{
    AssistantStepView, ChatMessageView, ChatPartView, LxEntry, ModelSwitchNoticeView, PaneView,
    RewindAction, RewindTargetKind,
};
use crate::app::update::pane::apply_lx_input;

fn text_message(id: &str, role: &str, sequence: i64, turn_index: i64) -> ChatMessageView {
    ChatMessageView {
        id: id.into(),
        sequence,
        kind: "chat".into(),
        role: role.into(),
        status: "complete".into(),
        turn_index,
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: format!("{role} text"),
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
    }
}

fn system_state() -> (AppState, PaneId) {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    let target = state.pane_mut_anywhere(pane).expect("pane");
    target.view = PaneView::Lx;
    target.lx.entry = LxEntry::Native;
    target.lx.chat.session_id = Some("sess".into());
    target.lx.chat.revision = 1;
    target.lx.chat.messages = vec![
        text_message("u1", "user", 0, 0),
        text_message("a1", "assistant", 1, 0),
    ];
    (state, pane)
}

fn switch_record(id: &str, sequence: i64) -> crate::db::chat::ModelSwitchRecord {
    crate::db::chat::ModelSwitchRecord {
        id: id.into(),
        sequence,
        from_provider: Some("p".into()),
        from_model: Some("m".into()),
        from_variant: None,
        to_provider: "p".into(),
        to_model: "m2".into(),
        to_variant: None,
        from_label: Some("M".into()),
        to_label: "M2".into(),
        updated_sources: Vec::new(),
        injected_prompt: String::new(),
        created_at_ms: 0,
    }
}

fn recap_view() -> MessageRecapView {
    MessageRecapView {
        id: "recap-1".into(),
        summary: "summary".into(),
        next_action: String::new(),
        model_label: "M".into(),
        end_turn: 0,
        end_sequence: 1,
        created_at_ms: 0,
    }
}

#[test]
fn latest_model_switch_is_selected_and_opens_model_panel() {
    let (mut state, pane) = system_state();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .model_switch
        .switches = vec![ModelSwitchNoticeView::from_record(&switch_record("s1", 2))];

    crate::app::update::chat::rewind::select_latest(&mut state, pane).expect("selection");
    let selected = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .rewind
        .selected
        .clone()
        .expect("selected");
    assert_eq!(selected.kind, RewindTargetKind::ModelSwitch);
    assert_eq!(selected.user_message_id, "s1");

    apply_lx_input(&mut state, LxInput::Enter);
    let Some(SlashPanel::Rewind(panel)) = state.pane_anywhere(pane).expect("pane").lx.slash.clone()
    else {
        panic!("expected rewind panel");
    };
    assert_eq!(
        panel.actions,
        vec![RewindAction::RestoreModel, RewindAction::Cancel]
    );
    assert_eq!(panel.scope(), crate::app::state::RewindScope::ModelSwitch);

    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::RevertModelSwitch(request)
            if request.switch_id == "s1"
    )));
}

#[test]
fn latest_recap_is_selected_and_opens_recap_panel() {
    let (mut state, pane) = system_state();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .recap
        .entries
        .insert("a1".into(), recap_view());

    crate::app::update::chat::rewind::select_latest(&mut state, pane).expect("selection");
    let selected = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .rewind
        .selected
        .clone()
        .expect("selected");
    assert_eq!(selected.kind, RewindTargetKind::Recap);
    assert_eq!(selected.user_message_id, "a1");

    apply_lx_input(&mut state, LxInput::Enter);
    let Some(SlashPanel::Rewind(panel)) = state.pane_anywhere(pane).expect("pane").lx.slash.clone()
    else {
        panic!("expected rewind panel");
    };
    assert_eq!(
        panel.actions,
        vec![RewindAction::DeleteRecap, RewindAction::Cancel]
    );
    assert_eq!(panel.scope(), crate::app::state::RewindScope::Recap);

    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::DeleteRecap(request)
            if request.message_id == "a1"
    )));
}

#[test]
fn compact_at_bottom_is_selected_before_recap_or_user_turn() {
    let (mut state, pane) = system_state();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.recap.entries.insert("a1".into(), recap_view());
        target
            .lx
            .compact
            .replace(vec![crate::app::state::CompactNoticeView {
                id: "c1".into(),
                sequence: 2,
                model_label: "M".into(),
                created_at_ms: 0,
                start_sequence: 0,
                end_sequence: 1,
                summary: "sum".into(),
                active: true,
                auto: false,
                report: false,
            }]);
    }

    crate::app::update::chat::rewind::select_latest(&mut state, pane).expect("selection");
    let selected = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .rewind
        .selected
        .clone()
        .expect("selected");
    assert_eq!(selected.kind, RewindTargetKind::Compact);
    assert_eq!(selected.user_message_id, "c1");
}

#[test]
fn rewind_selects_latest_completed_user_shell_and_blocks_running_shell() {
    use crate::app::state::{
        ChatMessageView, ProcessStateView, RewindAction, RewindScope, UserShellView,
    };

    let (mut state, pane) = system_state();
    let mut running_shell = UserShellView {
        command: "sleep 10".into(),
        cwd: "/repo".into(),
        shell: "/bin/sh".into(),
        state: ProcessStateView::Running,
        exit_code: None,
        duration_ms: None,
        output: String::new(),
        output_start: 0,
        output_end: 0,
        dropped_bytes: 0,
        truncated: false,
        runtime_epoch: None,
        process_id: Some(9),
        revision: 1,
        backgrounded: true,
    };
    let shell_msg = |id: &str, seq: i64, shell: UserShellView| ChatMessageView {
        id: id.into(),
        sequence: seq,
        turn_index: 2,
        kind: "user_shell".into(),
        role: "user".into(),
        status: if shell.is_running() {
            "streaming".into()
        } else {
            "complete".into()
        },
        steps: Vec::new(),
        shell: Some(shell),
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
    };

    // 1. 最新 `!cmd` 仍在运行中（即使已转后台）：不得对其 `/rewind`。
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target
            .lx
            .chat
            .messages
            .push(shell_msg("sh-run", 10, running_shell.clone()));
    }
    assert!(crate::app::update::chat::rewind::select_latest(&mut state, pane).is_none());

    // 2. 该 `!cmd` 结束后：按最新 sequence 选中 `RewindTargetKind::UserShell`，面板仅提供 Delete command / Cancel。
    running_shell.state = ProcessStateView::Exited { code: Some(0) };
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.messages.last_mut().expect("msg").shell = Some(running_shell);
        target.lx.chat.messages.last_mut().expect("msg").status = "complete".into();
    }
    crate::app::update::chat::rewind::select_latest(&mut state, pane).expect("select user_shell");
    let selected = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .rewind
        .selected
        .clone()
        .expect("selected");
    assert_eq!(selected.kind, RewindTargetKind::UserShell);
    assert_eq!(selected.user_message_id, "sh-run");

    apply_lx_input(&mut state, LxInput::Enter);
    let Some(SlashPanel::Rewind(panel)) = state.pane_anywhere(pane).expect("pane").lx.slash.clone()
    else {
        panic!("expected rewind panel");
    };
    assert_eq!(panel.scope(), RewindScope::UserShell);
    assert_eq!(
        panel.actions,
        vec![RewindAction::DeleteUserShell, RewindAction::Cancel]
    );

    apply_lx_input(&mut state, LxInput::Enter);
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::DeleteUserShell(req) if req.message_id == "sh-run"
    )));
}

#[test]
fn rewind_still_selects_newer_system_event_when_earlier_background_shell_is_running() {
    use crate::app::state::{ChatMessageView, ProcessStateView, UserShellView};

    let (mut state, pane) = system_state();
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.messages.push(ChatMessageView {
            id: "sh-bg".into(),
            sequence: 5,
            turn_index: 2,
            kind: "user_shell".into(),
            role: "user".into(),
            status: "streaming".into(),
            steps: Vec::new(),
            shell: Some(UserShellView {
                command: "sleep 30".into(),
                cwd: "/repo".into(),
                shell: "/bin/sh".into(),
                state: ProcessStateView::Running,
                exit_code: None,
                duration_ms: None,
                output: String::new(),
                output_start: 0,
                output_end: 0,
                dropped_bytes: 0,
                truncated: false,
                runtime_epoch: None,
                process_id: Some(11),
                revision: 1,
                backgrounded: true,
            }),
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
        });
        target
            .lx
            .compact
            .replace(vec![crate::app::state::CompactNoticeView {
                id: "c-newer".into(),
                sequence: 8,
                model_label: "M".into(),
                created_at_ms: 0,
                start_sequence: 0,
                end_sequence: 7,
                summary: "sum".into(),
                active: true,
                auto: false,
                report: false,
            }]);
    }

    crate::app::update::chat::rewind::select_latest(&mut state, pane)
        .expect("更晚的 compact 不得被早先运行中的后台 shell 屏蔽");
    let selected = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .rewind
        .selected
        .clone()
        .expect("selected");
    assert_eq!(selected.kind, RewindTargetKind::Compact);
    assert_eq!(selected.user_message_id, "c-newer");
}

#[test]
fn inactive_compact_checkpoint_is_ignored_when_selecting_latest() {
    let (mut state, pane) = system_state();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.recap.entries.insert("a1".into(), recap_view());
        target
            .lx
            .compact
            .replace(vec![crate::app::state::CompactNoticeView {
                id: "c1".into(),
                sequence: 2,
                model_label: "M".into(),
                created_at_ms: 0,
                start_sequence: 0,
                end_sequence: 1,
                summary: "sum".into(),
                active: false,
                auto: false,
                report: false,
            }]);
    }

    crate::app::update::chat::rewind::select_latest(&mut state, pane).expect("selection");
    let selected = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .rewind
        .selected
        .clone()
        .expect("selected");
    assert_eq!(selected.kind, RewindTargetKind::Recap);
}

#[test]
fn rewind_selects_preview_report_with_two_action_panel_and_empty_draft() {
    use crate::app::state::ChatMessageView;

    let (mut state, pane) = system_state();
    let preview_report = crate::chat::agent::SubagentReportView::preview_report(
        1,
        "Round 1",
        1,
        "1. **Q1**\n   ✓ Yes".to_string(),
        1000,
    );
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.messages.push(ChatMessageView {
            id: "pr-1".into(),
            sequence: 10,
            turn_index: 3,
            kind: "text".into(),
            role: "user".into(),
            status: "completed".into(),
            steps: Vec::new(),
            shell: None,
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            duration_ms: None,
            reports: vec![preview_report],
            attachments: Vec::new(),
            turn_output_tokens: None,
            decode_ms: None,
            turn_context: None,
        });
    }

    crate::app::update::chat::rewind::select_latest(&mut state, pane)
        .expect("select preview report");
    let selected = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .rewind
        .selected
        .clone()
        .expect("selected");
    assert_eq!(selected.kind, RewindTargetKind::PreviewReport);
    assert_eq!(selected.user_message_id, "pr-1");
    assert!(
        selected.user_text.is_empty(),
        "Preview report 撤回不得把 raw XML 回填进输入框"
    );
    assert!(!RewindAction::RestorePreviewReport.fills_draft());
    assert!(RewindAction::RestorePreviewReport.deletes_conversation());

    apply_lx_input(&mut state, LxInput::Enter);
    let Some(SlashPanel::Rewind(panel)) = state.pane_anywhere(pane).expect("pane").lx.slash.clone()
    else {
        panic!("expected rewind panel");
    };
    assert_eq!(panel.scope(), crate::app::state::RewindScope::PreviewReport);
    assert_eq!(
        panel.actions,
        vec![RewindAction::RestorePreviewReport, RewindAction::Cancel]
    );
    assert!(
        panel.enabled(RewindAction::RestorePreviewReport),
        "Preview report 撤回对齐 /compact 必须立即可用，不依赖文件快照预检"
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, crate::app::effects::Effect::PrepareRewind { .. })),
        "Preview report 撤回无需发送 PrepareRewind"
    );
}
