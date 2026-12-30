//! 撤销交互的纯状态测试：双 Esc、面板确认、成功回填与上下文隔离。

use super::*;
use crate::app::actions::LxInput;
use crate::app::state::{PaneView, PanelWindow, RewindAction, SlashCommand};
use crate::app::update::pane::apply_lx_input;
use crate::db::chat::FileAvailability;

fn user_message(id: &str, text: &str, sequence: i64) -> crate::app::state::ChatMessageView {
    crate::app::state::ChatMessageView {
        sequence,
        id: id.into(),
        kind: "chat".into(),
        shell: None,
        role: "user".into(),
        status: "complete".into(),
        turn_index: 0,
        steps: vec![crate::app::state::AssistantStepView::Part {
            position: 0,
            part: crate::app::state::ChatPartView {
                kind: PartKind::Text,
                content: text.into(),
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

fn assistant_message(id: &str, sequence: i64) -> crate::app::state::ChatMessageView {
    crate::app::state::ChatMessageView {
        sequence,
        id: id.into(),
        kind: "chat".into(),
        shell: None,
        role: "assistant".into(),
        status: "complete".into(),
        turn_index: 0,
        steps: Vec::new(),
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

/// 最小 DB 消息行：只填上下文重算需要的字段。
fn db_message(
    sequence: i64,
    role: &str,
    input: Option<i64>,
    output: Option<i64>,
) -> crate::db::chat::ChatMessage {
    crate::db::chat::ChatMessage {
        external_id: format!("m{sequence}"),
        sequence,
        turn_index: 0,
        kind: "chat".into(),
        user_shell: None,
        subagent_reports: None,
        role: role.into(),
        status: "complete".into(),
        model_provider: Some("p".into()),
        model_id: Some("m".into()),
        variant: None,
        stop_reason: Some("complete".into()),
        error_code: None,
        input_tokens: input,
        output_tokens: output,
        cache_read_tokens: None,
        cache_write_tokens: None,
        created_at_ms: 0,
        completed_at_ms: None,
        parts: Vec::new(),
        tools: Vec::new(),
        attachments: Vec::new(),
        context_injections: Vec::new(),
        context_input_estimate: None,
        turn_stats: Default::default(),
        turn_context: None,
    }
}

fn rewound_state() -> (AppState, PaneId) {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    let target = state.pane_mut_anywhere(pane).expect("pane");
    target.view = PaneView::Lx;
    target.lx.chat.session_id = Some("sess".into());
    target.lx.chat.revision = 1;
    target.lx.chat.messages = vec![user_message("u1", "原文", 0), assistant_message("a1", 1)];
    (state, pane)
}

fn shell_message(
    id: &str,
    command: &str,
    sequence: i64,
    state: crate::app::state::ProcessStateView,
) -> crate::app::state::ChatMessageView {
    let mut message = user_message(id, command, sequence);
    message.kind = "user_shell".into();
    message.shell = Some(crate::app::state::UserShellView {
        command: command.into(),
        cwd: "/tmp".into(),
        shell: "/bin/zsh".into(),
        state,
        exit_code: None,
        duration_ms: None,
        output: String::new(),
        output_start: 0,
        output_end: 0,
        dropped_bytes: 0,
        truncated: false,
        runtime_epoch: None,
        process_id: None,
        revision: 0,
        backgrounded: false,
    });
    message
}

fn prepare_known_empty(state: &mut AppState, pane: PaneId) {
    assert!(crate::app::update::on_rewind_prepared(
        state,
        pane,
        "sess",
        "u1",
        &FileAvailability::KnownEmpty,
        1,
        "原文",
    ));
}

#[test]
fn double_escape_on_empty_input_selects_latest_user_turn() {
    let (mut state, pane) = rewound_state();
    apply_lx_input(&mut state, LxInput::Escape);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .rewind
            .armed_at
            .is_some(),
        "第一次 Esc 只待命"
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .rewind
            .selected
            .is_none()
    );
    apply_lx_input(&mut state, LxInput::Escape);
    let target = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .rewind
        .selected
        .clone()
        .expect("selected");
    assert_eq!(target.user_message_id, "u1");
    assert_eq!(target.session_id, "sess");
    assert!(
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, crate::app::effects::Effect::PrepareRewind { .. })),
        "选中后必须查询快照可用性"
    );
}

#[test]
fn non_empty_draft_never_arms_rewind() {
    let (mut state, pane) = rewound_state();
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "draft".into();
    apply_lx_input(&mut state, LxInput::Escape);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .rewind
            .armed_at
            .is_none(),
        "有草稿时 Esc 不进入撤销"
    );
}

#[test]
fn enter_opens_panel_then_second_enter_executes_once() {
    let (mut state, pane) = rewound_state();
    apply_lx_input(&mut state, LxInput::Escape);
    apply_lx_input(&mut state, LxInput::Escape);
    prepare_known_empty(&mut state, pane);
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(
        matches!(
            state.pane_anywhere(pane).expect("pane").lx.slash,
            Some(SlashPanel::Rewind(_))
        ),
        "第一次 Enter 只打开四项面板"
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .rewind
            .executing
            .is_none()
    );
    apply_lx_input(&mut state, LxInput::Enter);
    let executing = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .rewind
        .executing
        .clone()
        .expect("executing");
    assert_eq!(
        executing.action,
        RewindAction::RevertAndDelete,
        "默认第一项"
    );
    assert_eq!(
        state
            .effects
            .iter()
            .filter(|effect| matches!(effect, crate::app::effects::Effect::ExecuteRewind(_)))
            .count(),
        1,
        "第二次 Enter 只提交一次执行"
    );
}

#[test]
fn escape_in_panel_returns_to_selection_and_second_escape_cancels() {
    let (mut state, pane) = rewound_state();
    apply_lx_input(&mut state, LxInput::Escape);
    apply_lx_input(&mut state, LxInput::Escape);
    prepare_known_empty(&mut state, pane);
    apply_lx_input(&mut state, LxInput::Enter);
    apply_lx_input(&mut state, LxInput::Escape);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.rewind.selected.is_some(), "第一次 Esc 退回选中态");
    assert!(target.lx.slash.is_none());
    apply_lx_input(&mut state, LxInput::Escape);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .rewind
            .selected
            .is_none(),
        "再次 Esc 取消选择"
    );
}

#[test]
fn successful_delete_backfills_text_without_sending() {
    let (mut state, pane) = rewound_state();
    apply_lx_input(&mut state, LxInput::Escape);
    apply_lx_input(&mut state, LxInput::Escape);
    prepare_known_empty(&mut state, pane);
    apply_lx_input(&mut state, LxInput::Enter);
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(crate::app::update::on_rewind_succeeded(
        &mut state,
        pane,
        RewindAction::RevertAndDelete,
        "原始提问\n第二行",
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.input, "原始提问\n第二行");
    assert!(target.lx.rewind.executing.is_none());
    assert!(
        !state
            .effects
            .iter()
            .any(|effect| matches!(effect, crate::app::effects::Effect::BeginChatTurn { .. })),
        "回填不自动发送"
    );
}

#[test]
fn edited_draft_is_not_overwritten_by_backfill() {
    let (mut state, pane) = rewound_state();
    apply_lx_input(&mut state, LxInput::Escape);
    apply_lx_input(&mut state, LxInput::Escape);
    prepare_known_empty(&mut state, pane);
    apply_lx_input(&mut state, LxInput::Enter);
    apply_lx_input(&mut state, LxInput::Enter);
    // 执行期间用户输入了新草稿（执行中吞键；直接写状态模拟迟到编辑）。
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "my draft".into();
    crate::app::update::on_rewind_succeeded(&mut state, pane, RewindAction::DeleteOnly, "原文");
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "my draft",
        "非空/已改草稿不被回填覆盖"
    );
}

#[test]
fn slash_undo_is_the_same_command_without_duplicate_candidates() {
    let matches = SlashPanel::commands_matching("/undo");
    assert_eq!(matches.first(), Some(&SlashCommand::Rewind));
    assert_eq!(
        matches
            .iter()
            .filter(|command| **command == SlashCommand::Rewind)
            .count(),
        1,
        "别名不能产生重复候选"
    );
}

#[test]
fn notices_are_not_part_of_model_assembly() {
    let (mut state, pane) = rewound_state();
    state.pane_mut_anywhere(pane).expect("pane").lx.chat.notices =
        vec![crate::app::state::RewindNoticeView {
            id: "n1".into(),
            sequence: 2,
            kind: "revert_and_delete".into(),
            restored_file_count: 2,
            files_already_restored: false,
        }];
    let target = state.pane_anywhere(pane).expect("pane");
    let frozen = crate::app::state::FrozenModel {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
        transport: "openai".into(),
        base_url: "https://api.example.invalid".into(),
        api_key: "k".into(),
        context_limit: Some(100_000),
        output_limit: Some(4_096),
        variant_params: None,
        idle_timeout_ms: 30_000,
        supports_image_input: true,
    };
    let assembled = crate::event::chat::assemble_turn_request(
        &target.lx.chat.messages,
        &frozen,
        None,
        None,
        None,
        None,
        &[],
    );
    let debug = format!("{:?}", assembled.request.items);
    assert!(debug.contains("原文"));
    assert!(!debug.contains("revert_and_delete"));
    assert!(!debug.contains("Rewind"));
}

#[test]
fn slash_command_accepts_standalone_line_and_opens_panel() {
    let (mut state, pane) = rewound_state();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.input = "/rewind".into();
        target.lx.cursor = target.lx.input.len();
        target.lx.slash = Some(SlashPanel::Commands {
            items: vec![crate::app::state::SlashEntry::Command(SlashCommand::Rewind)],
            window: crate::app::state::PanelWindow::new(0),
            query: "/rewind".into(),
        });
    }
    assert!(crate::app::update::pane::accept_slash_command(
        &mut state, pane
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.input.is_empty(), "命令文本整条消费");
    assert!(matches!(target.lx.slash, Some(SlashPanel::Rewind(_))));
    assert!(
        target.lx.rewind.selected.is_some(),
        "命令采纳直接选定最新轮次"
    );
}

#[test]
fn slash_command_with_other_text_is_rejected_and_draft_kept() {
    let (mut state, pane) = rewound_state();
    let draft = "hello\n/rewind";
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.input = draft.into();
        target.lx.cursor = target.lx.input.len();
        target.lx.slash = Some(SlashPanel::Commands {
            items: vec![crate::app::state::SlashEntry::Command(SlashCommand::Rewind)],
            window: crate::app::state::PanelWindow::new(0),
            query: "/rewind".into(),
        });
    }
    assert!(crate::app::update::pane::accept_slash_command(
        &mut state, pane
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.input, draft, "拒绝时保留草稿");
    assert!(target.lx.rewind.selected.is_none());
}

#[test]
fn busy_escape_keeps_stop_semantics_and_does_not_arm_rewind() {
    let (mut state, pane) = rewound_state();
    state.pane_mut_anywhere(pane).expect("pane").lx.chat.request =
        crate::app::state::RequestState::Streaming {
            key: crate::app::state::RequestKey {
                pane,
                session: "sess".into(),
                generation: 1,
            },
            assistant_id: "a1".into(),
        };
    apply_lx_input(&mut state, LxInput::Escape);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.rewind.armed_at.is_none(), "忙时不得进入撤销");
    assert!(
        target.lx.chat.stop_armed_at.is_some(),
        "忙时第一次 Esc 仍进入停止待命"
    );
}

#[test]
fn double_escape_requests_centering_latest_user_message() {
    let (mut state, pane) = rewound_state();
    apply_lx_input(&mut state, LxInput::Escape);
    apply_lx_input(&mut state, LxInput::Escape);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .rewind
            .center_target
            .as_deref(),
        Some("u1")
    );
}

#[test]
fn resolver_scrolls_center_request_and_consumes_it() {
    let (mut state, pane) = rewound_state();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        let mut messages = Vec::new();
        for index in 0..30 {
            let role = if index % 2 == 0 { "user" } else { "assistant" };
            let mut message = if role == "user" {
                user_message(&format!("u{index}"), "history line", index as i64)
            } else {
                assistant_message(&format!("a{index}"), index as i64)
            };
            message.id = format!("m{index}");
            messages.push(message);
        }
        target.lx.chat.messages = messages;
        target.lx.rewind.center_target = Some("m10".into());
    }
    let changed = crate::app::update::resolve_lx_rewind_center(
        &mut state,
        &[(pane, ratatui::layout::Rect::new(0, 0, 80, 24))],
        &mut crate::ui::RenderCache::default(),
    );
    assert!(changed, "居中请求应改变视口");
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.rewind.center_target.is_none(), "请求只消费一次");
    assert!(!target.lx.chat.follow_bottom);
    assert!(target.lx.chat.history_scroll > 0);
}

#[test]
fn expired_arm_is_restarted_instead_of_selecting_target() {
    let (mut state, pane) = rewound_state();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .rewind
        .armed_at = Some(
        std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(4))
            .expect("past"),
    );
    apply_lx_input(&mut state, LxInput::Escape);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(
        target.lx.rewind.selected.is_none(),
        "超过 3 秒的旧待命不得直接选中"
    );
    assert!(
        target
            .lx
            .rewind
            .armed_at
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(1)),
        "本次 Esc 重新开始 3 秒计时"
    );
}

#[test]
fn history_scroll_exits_rewind_selection_and_panel() {
    let (mut state, pane) = rewound_state();
    apply_lx_input(&mut state, LxInput::Escape);
    apply_lx_input(&mut state, LxInput::Escape);
    prepare_known_empty(&mut state, pane);
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(matches!(
        state.pane_anywhere(pane).expect("pane").lx.slash,
        Some(SlashPanel::Rewind(_))
    ));
    let changed = crate::app::update::scroll_lx_history(&mut state, pane, 1, 60, 10);
    assert!(changed, "滚轮事件应被消费");
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.rewind.selected.is_none(), "滚动退出高亮选中");
    assert!(target.lx.rewind.panel.is_none());
    assert!(target.lx.slash.is_none(), "动作面板随选中一起关闭");
}

#[test]
fn escape_closes_command_panel_without_arming_rewind() {
    let (mut state, pane) = rewound_state();
    state.pane_mut_anywhere(pane).expect("pane").lx.slash = Some(SlashPanel::Commands {
        items: Vec::new(),
        window: PanelWindow::new(0),
        query: "/".into(),
    });
    apply_lx_input(&mut state, LxInput::Escape);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.slash.is_none(), "Esc 应关闭面板");
    assert!(
        target.lx.rewind.armed_at.is_none(),
        "关闭高优先级面板的 Esc 不能算作撤销待命"
    );
}

#[test]
fn empty_session_does_not_arm_rewind() {
    let (mut state, pane) = rewound_state();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .clear();
    apply_lx_input(&mut state, LxInput::Escape);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .rewind
            .armed_at
            .is_none(),
        "没有用户轮次时不应提示可撤销"
    );
}

#[test]
fn already_restored_keeps_file_actions_enabled() {
    let panel = crate::app::state::RewindPanel::new(crate::app::state::SnapshotState::from_db(
        &FileAvailability::AlreadyRestored,
    ));
    assert!(panel.enabled(RewindAction::RevertAndDelete));
    assert!(panel.enabled(RewindAction::RevertOnly));
}

#[test]
fn escape_in_empty_shell_mode_exits_mode_instead_of_arming_rewind() {
    let (mut state, pane) = rewound_state();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .import_full_text("!");
    apply_lx_input(&mut state, LxInput::Escape);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(
        target.lx.rewind.armed_at.is_none(),
        "空 shell 模式的 Esc 不进入撤销待命"
    );
    assert_eq!(
        target.lx.input_mode(),
        crate::app::state::LxInputMode::Chat,
        "Esc 优先退出 shell 模式"
    );
}

#[test]
fn escape_while_shell_runs_arms_stop_not_rewind() {
    let (mut state, pane) = rewound_state();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .push(shell_message(
            "s1",
            "sleep 60",
            2,
            crate::app::state::ProcessStateView::Running,
        ));
    apply_lx_input(&mut state, LxInput::Escape);
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(
        target.lx.rewind.armed_at.is_none(),
        "命令在跑时 Esc 不得被撤销路由消费"
    );
    assert!(
        target.lx.chat.stop_armed_at.is_some(),
        "第一次 Esc 应进入停止待命"
    );
    apply_lx_input(&mut state, LxInput::Escape);
    assert!(
        matches!(
            state.pane_anywhere(pane).unwrap().lx.slash,
            Some(crate::app::state::SlashPanel::Stop(_))
        ),
        "第二次 Esc 打开停止面板，由用户选择停止范围"
    );
}

#[test]
fn rewind_never_selects_shell_command() {
    let (mut state, pane) = rewound_state();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .push(shell_message(
            "s1",
            "pwd",
            2,
            crate::app::state::ProcessStateView::Exited { code: Some(0) },
        ));
    apply_lx_input(&mut state, LxInput::Escape);
    apply_lx_input(&mut state, LxInput::Escape);
    let selected = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .rewind
        .selected
        .clone()
        .expect("selected");
    assert_eq!(
        selected.user_message_id, "s1",
        "已完成的最新命令卡片应与 compact 同类按 sequence 被优先选中"
    );
    assert_eq!(
        selected.kind,
        crate::app::state::RewindTargetKind::UserShell
    );
}

#[test]
fn shell_only_session_arms_rewind_only_when_completed() {
    let (mut state, pane) = rewound_state();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .messages = vec![shell_message(
        "s1",
        "pwd",
        0,
        crate::app::state::ProcessStateView::Running,
    )];
    apply_lx_input(&mut state, LxInput::Escape);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .rewind
            .armed_at
            .is_none(),
        "仅存在运行中命令记录时不可进入 rewind 待命"
    );

    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .messages = vec![shell_message(
        "s1",
        "pwd",
        0,
        crate::app::state::ProcessStateView::Exited { code: Some(0) },
    )];
    apply_lx_input(&mut state, LxInput::Escape);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .rewind
            .armed_at
            .is_some(),
        "仅存在已完成命令记录时应允许进入 rewind 待命"
    );
}

/// 撤销后的历史重载：上下文只取生效压缩边界之后的最后一条 assistant。
#[test]
fn reload_after_rewind_respects_compact_boundary() {
    let (mut state, pane) = rewound_state();
    let messages = vec![
        db_message(0, "user", None, None),
        db_message(1, "assistant", Some(100), Some(10)),
        db_message(2, "user", None, None),
        db_message(3, "assistant", Some(200), Some(20)),
    ];
    let checkpoint = |end_sequence: i64| crate::db::chat::CompactCheckpoint {
        id: "c1".into(),
        sequence: end_sequence + 1,
        operation_id: "op".into(),
        base_checkpoint_id: None,
        start_sequence: 0,
        end_sequence,
        summary_text: "sum".into(),
        model_label: "m".into(),
        kind: crate::db::chat::CompactKind::Compact,
        state: crate::db::chat::COMPACT_ACTIVE.into(),
        created_at_ms: 0,
    };
    let view = |end_sequence: i64| {
        crate::app::state::CompactNoticeView::from_record(&checkpoint(end_sequence))
    };
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.compact.replace(vec![view(1)]);
    }
    assert!(on_rewind_session_reloaded(
        &mut state,
        pane,
        "sess",
        &messages,
        &[],
        2
    ));
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.chat.context_tokens,
        Some(220),
        "边界只覆盖 seq 1，seq 3 的 assistant 仍有效"
    );
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.compact.replace(vec![view(3)]);
    }
    assert!(on_rewind_session_reloaded(
        &mut state,
        pane,
        "sess",
        &messages,
        &[],
        3
    ));
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.chat.context_tokens,
        Some(101),
        "边界覆盖全部消息且无估算基线时反推首轮实测基线(100) + 摘要(\"sum\" -> 1) = 101"
    );
}
