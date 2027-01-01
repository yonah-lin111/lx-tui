//! 流式期间统一有序待生效队列（`PendingTurnAction`）的完整行为测试：
//! 四类动作入队、原位合并与反悔出队、连续 `Esc` LIFO 依次撤销、轮末 FIFO 执行与
//! `Shell` 串行阻塞续推、会话重置清空与草稿保护。

use crate::app::effects::Effect;
use crate::app::state::{PendingTurnAction, ProcessStateView, RequestKey, SlashPanel};
use crate::app::update::chat::{
    escape_stop, on_finish_ack, on_stream_finished, on_turn_committed, permission_switch, slash,
    try_send, usage, user_shell,
};
use crate::chat::events::StopReason;
use crate::config::ai::{
    ModelConfig, ModelSelection, ProviderConfig, ProviderOptions, ProviderTransport,
};
use crate::config::sandbox::SandboxMode;
use crate::db::chat::{TurnCommitted, Usage};
use crate::tiling::PaneId;
use crate::ui::text;

use super::{focus_pane, ready_state};

fn add_model(state: &mut crate::app::state::AppState, provider: &str, model: &str, display: &str) {
    state
        .models
        .settings
        .enabled_providers
        .push(provider.into());
    state.models.settings.providers.insert(
        provider.into(),
        ProviderConfig {
            id: provider.into(),
            kind: ProviderTransport::OpenaiCompatible,
            name: provider.to_uppercase(),
            options: ProviderOptions {
                api_key: Some("k".into()),
                base_url: "https://api.example.invalid/v1".into(),
            },
            models: std::iter::once((
                model.into(),
                ModelConfig {
                    id: model.into(),
                    name: display.into(),
                    transport: None,
                    limit: None,
                    variant: None,
                    variants: Default::default(),
                    modalities: None,
                    pricing: None,
                    extra: Default::default(),
                },
            ))
            .collect(),
            extra: Default::default(),
        },
    );
}

fn start_stream(
    state: &mut crate::app::state::AppState,
    pane: PaneId,
    session_id: &str,
) -> RequestKey {
    assert!(try_send(state, pane));
    on_turn_committed(
        state,
        pane,
        1,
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
        generation: 1,
    }
}

#[test]
fn streaming_permission_defers_updates_in_place_highlights_picker_and_reverts() {
    let mut state = ready_state("hello");
    let pane = focus_pane(&state);
    state.sandbox.mode = SandboxMode::WorkspaceWrite;
    let key = start_stream(&mut state, pane, "sess-perm");

    // 1. 流中切权限到 ReadOnly：不改 sandbox_mode、不写库、不插卡，只进 pending_actions。
    assert!(permission_switch::apply_permission_selection(
        &mut state,
        pane,
        SandboxMode::ReadOnly
    ));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::PersistSandboxMode { .. })),
        "流式期间不得提前持久化权限切换"
    );
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.sandbox_mode, None);
        assert!(lx.permission_switch.switches.is_empty());
        assert_eq!(
            lx.pending_actions,
            vec![PendingTurnAction::Permission {
                from_mode: SandboxMode::WorkspaceWrite,
                to_mode: SandboxMode::ReadOnly,
            }]
        );
        assert_eq!(
            lx.toast.as_ref().expect("queued toast").message,
            text::lx_permission_switch_queued(SandboxMode::ReadOnly.short_label())
        );
    }

    // 2. 打开 `/permission` 面板应优先高亮待生效目标 ReadOnly。
    assert!(slash::open_permission_picker(&mut state, pane));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        let Some(SlashPanel::Permission(picker)) = lx.slash.as_ref() else {
            panic!("expected permission picker");
        };
        assert_eq!(picker.active_mode(), Some(SandboxMode::ReadOnly));
    }

    // 3. 在队列末尾追加 Usage，再将 Permission 改为 FullAccess：必须原位更新（保持在索引 0），from 保持 WorkspaceWrite。
    assert!(usage::usage_command(&mut state, pane));
    assert!(permission_switch::apply_permission_selection(
        &mut state,
        pane,
        SandboxMode::DangerFullAccess
    ));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(
            lx.pending_actions,
            vec![
                PendingTurnAction::Permission {
                    from_mode: SandboxMode::WorkspaceWrite,
                    to_mode: SandboxMode::DangerFullAccess,
                },
                PendingTurnAction::Usage,
            ]
        );
    }

    // 4. 切回当前原权限 WorkspaceWrite：仅移除 Permission，保留 Usage，并弹回退 Toast。
    assert!(permission_switch::apply_permission_selection(
        &mut state,
        pane,
        SandboxMode::WorkspaceWrite
    ));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.pending_actions, vec![PendingTurnAction::Usage]);
        assert_eq!(
            lx.toast.as_ref().expect("revert toast").message,
            text::LX_PERMISSION_SWITCH_REVERTED
        );
    }

    // 5. 无 pending Permission 但 `sandbox_allow_all` 为真时，重选原权限仍照旧关闭 `allow_all`。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .sandbox_allow_all = true;
    assert!(permission_switch::apply_permission_selection(
        &mut state,
        pane,
        SandboxMode::WorkspaceWrite
    ));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(!lx.sandbox_allow_all);
        assert_eq!(
            lx.toast.as_ref().expect("allow_all disabled toast").message,
            text::LX_APPROVAL_ALLOW_ALL_DISABLED_TOAST
        );
    }

    let _ = key;
}

#[test]
fn streaming_esc_recalls_steer_then_pending_actions_lifo_and_echoes_shell_before_arming_stop() {
    let mut state = ready_state("hello");
    add_model(&mut state, "q", "n", "Model N");
    let pane = focus_pane(&state);
    state.sandbox.mode = SandboxMode::WorkspaceWrite;
    let _key = start_stream(&mut state, pane, "sess-lifo");

    // 依次入队 4 类待生效动作：1. Model, 2. Permission, 3. Usage, 4. Shell
    super::super::session::finish_model_selection(
        &mut state,
        pane,
        ModelSelection {
            provider: "q".into(),
            model: "n".into(),
            variant: None,
        },
    );
    assert!(permission_switch::apply_permission_selection(
        &mut state,
        pane,
        SandboxMode::DangerFullAccess
    ));
    assert!(usage::usage_command(&mut state, pane));
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .import_full_text("!git status");
    assert!(try_send(&mut state, pane));
    assert!(
        state.pane_anywhere(pane).expect("pane").lx.input.is_empty(),
        "流中 !cmd 入队后应清空输入框"
    );

    // 另排一条 Steering（独立队列）。
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "steer note".into();
    assert!(try_send(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .pending_actions
            .len(),
        4
    );

    // Esc #1：优先撤销 Steering。
    assert!(escape_stop(&mut state, pane));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(lx.chat.pending_steers.is_empty());
        assert_eq!(lx.input, "steer note");
        assert_eq!(lx.pending_actions.len(), 4);
        assert!(lx.chat.stop_armed_at.is_none());
    }

    // Esc #2：LIFO 撤销 Shell 并回显 `!git status` 到输入框。
    assert!(escape_stop(&mut state, pane));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.pending_actions.len(), 3);
        assert!(lx.shell_mode());
        assert_eq!(lx.input, "git status");
        assert_eq!(
            lx.toast.as_ref().expect("shell cancel toast").message,
            text::LX_CANCELLED_QUEUED_SHELL
        );
        assert!(lx.chat.stop_armed_at.is_none());
    }

    // Esc #3：LIFO 撤销 Usage。
    assert!(escape_stop(&mut state, pane));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.pending_actions.len(), 2);
        assert_eq!(
            lx.toast.as_ref().expect("usage cancel toast").message,
            text::LX_CANCELLED_QUEUED_USAGE
        );
    }

    // Esc #4：LIFO 撤销 Permission。
    assert!(escape_stop(&mut state, pane));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.pending_actions.len(), 1);
        assert_eq!(
            lx.toast.as_ref().expect("perm cancel toast").message,
            text::LX_CANCELLED_PERMISSION_SWITCH
        );
    }

    // Esc #5：LIFO 撤销 Model。
    assert!(escape_stop(&mut state, pane));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(lx.pending_actions.is_empty());
        assert_eq!(
            lx.toast.as_ref().expect("model cancel toast").message,
            text::LX_CANCELLED_MODEL_SWITCH
        );
        assert!(lx.chat.stop_armed_at.is_none());
    }

    // Esc #6：双队列全部清空后进入停止待命窗口。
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
}

#[test]
fn fifo_flush_pauses_at_shell_preserves_user_draft_and_resumes_after_shell_terminal() {
    let mut state = ready_state("hello");
    add_model(&mut state, "q", "n", "Model N");
    let pane = focus_pane(&state);
    state.sandbox.mode = SandboxMode::WorkspaceWrite;
    let key = start_stream(&mut state, pane, "sess-fifo");

    // 排布顺序：1. Model -> 2. Shell(!echo one) -> 3. Permission -> 4. Shell(!echo two) -> 5. Usage
    super::super::session::finish_model_selection(
        &mut state,
        pane,
        ModelSelection {
            provider: "q".into(),
            model: "n".into(),
            variant: None,
        },
    );
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .import_full_text("!echo one");
    assert!(try_send(&mut state, pane));
    assert!(permission_switch::apply_permission_selection(
        &mut state,
        pane,
        SandboxMode::DangerFullAccess
    ));
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .import_full_text("!echo two");
    assert!(user_shell::queue_shell(&mut state, pane));
    assert!(usage::usage_command(&mut state, pane));

    // 用户在流结束前开始输入新草稿：轮末执行 Shell 绝不能覆盖草稿。
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "keep my draft".into();
    state.effects.clear();

    // 轮次完成：应执行 Model（#1）并启动 Shell #1（#2），然后暂停，Permission/Shell#2/Usage 留在队列中。
    on_stream_finished(
        &mut state,
        &key,
        &StopReason::Complete,
        Usage::default(),
        Usage::default(),
        Default::default(),
    );
    on_finish_ack(&mut state, &key, true);

    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.chat.selection.as_ref().expect("sel").provider, "q");
        assert!(
            lx.model_switch.switches.is_empty(),
            "D7：轮末 Model flush 仅更新选择，不提前生成注入卡"
        );
        assert_eq!(lx.input, "keep my draft", "轮末启动 Shell 不得覆盖用户草稿");
        assert_eq!(lx.sandbox_mode, None, "排在 Shell 后的 Permission 尚未执行");
        assert_eq!(lx.pending_actions.len(), 3);
        assert!(matches!(
            lx.pending_actions[0],
            PendingTurnAction::Permission { .. }
        ));
    }
    let first_shell_gen = state
        .effects
        .iter()
        .find_map(|e| match e {
            Effect::BeginUserShell {
                generation,
                command,
                ..
            } if command == "echo one" => Some(*generation),
            _ => None,
        })
        .expect("first shell BeginUserShell emitted");
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::RequestUsageSnapshot(_))),
        "排在 Shell 后的 Usage 尚未执行"
    );

    // 模拟 Shell #1 预登记、spawn ACK（绝不清空草稿）并进入终态退出。
    user_shell::on_user_shell_begun(
        &mut state,
        pane,
        first_shell_gen,
        "sess-fifo",
        "sh-1",
        1,
        "echo one",
        "/tmp",
        "/bin/zsh",
    );
    user_shell::on_user_shell_spawned(&mut state, pane, first_shell_gen, "sh-1", 101, None);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "keep my draft",
        "spawn ACK 也不得清空用户草稿"
    );
    let mut sh1_view = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .last()
        .and_then(|m| m.shell.clone())
        .expect("sh1");
    sh1_view.state = ProcessStateView::Exited { code: Some(0) };
    sh1_view.revision = 1;
    user_shell::apply_user_shell_snapshot(&mut state, pane, "sh-1", sh1_view);
    state.effects.clear();

    // Shell #1 终态回调：自动续推 Permission（#3）并启动 Shell #2（#4），再次暂停留住 Usage（#5）。
    assert!(user_shell::on_user_shell_terminal(&mut state, pane));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.sandbox_mode, Some(SandboxMode::DangerFullAccess));
        assert_eq!(lx.permission_switch.switches.len(), 1);
        assert_eq!(lx.pending_actions, vec![PendingTurnAction::Usage]);
        assert_eq!(lx.input, "keep my draft");
    }
    let second_shell_gen = state
        .effects
        .iter()
        .find_map(|e| match e {
            Effect::BeginUserShell {
                generation,
                command,
                ..
            } if command == "echo two" => Some(*generation),
            _ => None,
        })
        .expect("second shell BeginUserShell emitted");
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::RequestUsageSnapshot(_)))
    );

    // 模拟 Shell #2 完成退出：最终续推 Usage（#5）。
    user_shell::on_user_shell_begun(
        &mut state,
        pane,
        second_shell_gen,
        "sess-fifo",
        "sh-2",
        2,
        "echo two",
        "/tmp",
        "/bin/zsh",
    );
    user_shell::on_user_shell_spawned(&mut state, pane, second_shell_gen, "sh-2", 102, None);
    let mut sh2_view = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .last()
        .and_then(|m| m.shell.clone())
        .expect("sh2");
    sh2_view.state = ProcessStateView::Exited { code: Some(0) };
    sh2_view.revision = 1;
    user_shell::apply_user_shell_snapshot(&mut state, pane, "sh-2", sh2_view);
    state.effects.clear();

    assert!(user_shell::on_user_shell_terminal(&mut state, pane));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .pending_actions
            .is_empty()
    );
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::RequestUsageSnapshot(_))),
        "Shell #2 终态后自动推进队尾 Usage"
    );
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "keep my draft"
    );
}

#[test]
fn session_reset_and_load_clear_pending_actions() {
    let mut state = ready_state("hello");
    let pane = focus_pane(&state);
    let _key = start_stream(&mut state, pane, "sess-clear");
    assert!(usage::usage_command(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .pending_actions
            .len(),
        1
    );

    assert!(crate::app::update::chat::new_session(&mut state, pane));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .pending_actions
            .is_empty()
    );
}

#[test]
fn queued_model_does_not_persist_default_until_commit_and_esc_leaves_default_unchanged() {
    let mut state = ready_state("hello");
    add_model(&mut state, "p2", "m2", "Model Two");
    let pane = focus_pane(&state);
    let _key = start_stream(&mut state, pane, "sess-model-persist");
    let original_default = state.models.settings.default_model.clone();

    slash::finish_model_selection(
        &mut state,
        pane,
        ModelSelection {
            provider: "p2".into(),
            model: "m2".into(),
            variant: None,
        },
    );
    assert_eq!(
        state.models.settings.default_model, original_default,
        "流中入队模型切换不得提前篡改全局 default_model"
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SaveModelChoice { .. })),
        "流中入队模型切换不得提前写盘 ai.json"
    );

    assert!(escape_stop(&mut state, pane));
    assert_eq!(state.models.settings.default_model, original_default);
}

#[test]
fn shell_rejected_continues_flushing_remaining_pending_actions() {
    let mut state = ready_state("hello");
    let pane = focus_pane(&state);
    let key = start_stream(&mut state, pane, "sess-shell-reject");

    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.import_full_text("!echo will_fail");
    }
    assert!(try_send(&mut state, pane));
    assert!(permission_switch::apply_permission_selection(
        &mut state,
        pane,
        SandboxMode::ReadOnly
    ));

    on_stream_finished(
        &mut state,
        &key,
        &StopReason::Complete,
        Usage::default(),
        Usage::default(),
        Default::default(),
    );
    on_finish_ack(&mut state, &key, true);
    let generation = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .pending_shells
        .first()
        .expect("shell submitted")
        .generation;
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .pending_actions
            .len(),
        1
    );

    assert!(user_shell::on_user_shell_rejected(
        &mut state, pane, generation
    ));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.pending_actions.is_empty(), "拒发后必须继续推进后续队列");
    assert_eq!(lx.sandbox_mode, Some(SandboxMode::ReadOnly));
}

#[test]
fn flush_model_then_usage_preserves_pre_switch_context_snapshot() {
    let mut state = ready_state("hello");
    add_model(&mut state, "p2", "m2", "Model Two");
    let pane = focus_pane(&state);
    let key = start_stream(&mut state, pane, "sess-model-usage");
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.status.input_tokens = Some(12_345);
        target.lx.chat.status.context_limit = Some(128_000);
    }

    slash::finish_model_selection(
        &mut state,
        pane,
        ModelSelection {
            provider: "p2".into(),
            model: "m2".into(),
            variant: None,
        },
    );
    assert!(usage::usage_command(&mut state, pane));
    state.effects.clear();

    on_stream_finished(
        &mut state,
        &key,
        &StopReason::Complete,
        Usage {
            input: Some(12_345),
            ..Usage::default()
        },
        Usage {
            input: Some(12_345),
            ..Usage::default()
        },
        Default::default(),
    );
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.status.input_tokens = Some(12_345);
        target.lx.chat.status.context_limit = Some(128_000);
    }
    on_finish_ack(&mut state, &key, true);
    let snapshot = state
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::RequestUsageSnapshot(req) => Some(req),
            _ => None,
        })
        .expect("usage snapshot effect");
    assert_eq!(snapshot.context_tokens, Some(12_345));
    assert_eq!(snapshot.context_limit, Some(128_000));
}

#[test]
fn report_drain_blocked_while_shell_running_or_pending_actions_queued() {
    let mut state = ready_state("hello");
    let pane = focus_pane(&state);
    let key = start_stream(&mut state, pane, "sess-drain-guard");

    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.import_full_text("!echo busy");
    }
    assert!(try_send(&mut state, pane));
    assert!(usage::usage_command(&mut state, pane));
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
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::DrainSubagentReports { .. })),
        "队列 Shell 尚在运行时不得抢跑后台报告 drain"
    );
}

#[test]
fn manual_compact_defers_model_thinking_permission_and_usage_until_finished() {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-compact-order".into());
        target.lx.chat.request = crate::app::state::RequestState::Idle;
        target.lx.compact.running = Some("op-compact-1".into());
        target
            .lx
            .chat
            .messages
            .push(crate::app::state::ChatMessageView {
                id: "m-1".into(),
                sequence: 1,
                kind: "chat".into(),
                role: "user".into(),
                status: "complete".into(),
                turn_index: 0,
                shell: None,
                steps: Vec::new(),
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
            });
        target.lx.chat.selection = Some(ModelSelection {
            provider: "p1".into(),
            model: "m1".into(),
            variant: None,
        });
    }
    state.effects.clear();

    // 手动 compact 运行中：chat.request 为 Idle，但 model / usage 仍必须入队而不立即生效。
    assert!(super::super::pending_actions::should_defer_session_action(
        &state, pane
    ));
    assert!(super::super::pending_actions::should_defer_shell_action(
        &state, pane
    ));
    let next_model = ModelSelection {
        provider: "p1".into(),
        model: "m1".into(),
        variant: Some("high".into()),
    };
    let models = state.models.clone();
    super::super::pending_actions::queue_model(&mut state, pane, &models, &next_model);
    assert!(usage::usage_command(&mut state, pane));

    // compact 未结束前，selection 不变、无提前 SetChatSessionModel/SaveModelChoice、flush 不推进。
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .selection
            .as_ref()
            .and_then(|s| s.variant.as_deref()),
        None
    );
    assert!(!state.effects.iter().any(|e| matches!(
        e,
        Effect::SetChatSessionModel { .. } | Effect::SaveModelChoice { .. }
    )));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .pending_actions
            .len(),
        2
    );
    assert!(
        !super::super::pending_actions::flush_pending_actions(&mut state, pane),
        "compact 仍在运行时 flush_pending_actions 不得推进"
    );

    // compact 结束（running 清零）后，flush 按 FIFO 应用模型与 Usage。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .compact
        .running = None;
    assert!(super::super::pending_actions::flush_pending_actions(
        &mut state, pane
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .pending_actions
            .is_empty()
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .selection
            .as_ref()
            .and_then(|s| s.variant.as_deref()),
        Some("high")
    );
}

#[test]
fn cross_process_compact_lock_blocks_concurrent_holder_and_releases_on_drop() {
    let sid = format!("sess-compact-lock-{}", std::process::id());
    let first = crate::platform::try_lock_compact(&sid)
        .expect("lock 1")
        .expect("first holder succeeds");
    assert!(
        crate::platform::try_lock_compact(&sid)
            .expect("lock 2")
            .is_none(),
        "同一会话 compact 屏障持有期间，另一持有者必须非阻塞返回 None"
    );
    drop(first);
    assert!(
        crate::platform::try_lock_compact(&sid)
            .expect("lock 3")
            .is_some(),
        "释放后下一次应能重新取得 compact 屏障"
    );
}
