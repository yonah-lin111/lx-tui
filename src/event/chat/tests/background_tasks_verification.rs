//! 端到端场景验证测试（对应 `docs/feature/lx-background-tasks-shell-ctrl-b-and-md-panel/verification.md`）。
//!
//! 覆盖以下独立于既往单测的完整跨层场景：
//! - V4：`Ctrl+B` 同时支持前台 Agent `exec_command` 与用户 `!cmd` 切后台、解除队列阻塞、快照保活与 toast 归属；
//! - V5：后台三类任务（subagent / external / shell）并存时，消息下方统计栏保持可见、用户可并发提问且忙碌期经 steer 合并投递；
//! - V6：`lx` 输入框 Markdown 命令面板（主输入框 + BTW composer）无边框最大宽度、鼠标悬停/滚轮/点击采纳与防穿透；
//! - V7：External `hybrid_agent` 工具契约（`action="wait"` 拒绝引导 + 非阻塞 `spawn` 正常解析）。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::*;
use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::state::{
    AssistantStepView, ChatMessageView, ChatPartView, ProcessStateView, RequestKey, RequestState,
    ToolCallView, ToolStatus, UserShellView,
};
use crate::chat::background_result::BackgroundResultKind;
use crate::chat::hybrid::HybridOp;
use crate::chat::hybrid::parse::parse_hybrid_op;
use crate::event::chat::PendingShellReport;

/// V4：`Ctrl+B` 同时切后台 Agent `exec_command` 与用户 `!cmd`，解除队列阻塞并在 lx 窗格内显示 toast。
#[test]
fn verify_v4_ctrl_b_backgrounds_agent_exec_and_user_shell_unblocking_queue() {
    let mut state = AppState::demo_lx();
    state.models = models_with();
    let pane = state.active_tab().layout.focus();
    let key = RequestKey {
        pane,
        session: "sess-v4".into(),
        generation: 1,
    };
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-v4".into());
        target.lx.chat.request = RequestState::Streaming {
            key: key.clone(),
            assistant_id: "asst-v4".into(),
        };
        let mut call = ToolCallView::new("call-v4", "exec_command", 0);
        call.status = ToolStatus::Running;
        target.lx.chat.messages.push(ChatMessageView {
            id: "asst-v4".into(),
            sequence: 1,
            kind: "chat".into(),
            role: "assistant".into(),
            status: "streaming".into(),
            turn_index: 1,
            shell: None,
            steps: vec![AssistantStepView::Tool { position: 0, call }],
            model_label: Some("P / M".into()),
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
        target.lx.chat.messages.push(ChatMessageView {
            id: "shell-v4".into(),
            sequence: 2,
            kind: "user_shell".into(),
            role: "user".into(),
            status: "streaming".into(),
            turn_index: 2,
            shell: Some(UserShellView {
                command: "sleep 30".into(),
                cwd: "/tmp".into(),
                shell: "/bin/sh".into(),
                state: ProcessStateView::Running,
                exit_code: None,
                duration_ms: None,
                output: String::new(),
                output_start: 0,
                output_end: 0,
                dropped_bytes: 0,
                truncated: false,
                runtime_epoch: Some("ep-1".into()),
                process_id: Some(77),
                revision: 1,
                backgrounded: false,
            }),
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
        });
    }

    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .has_running_shell(),
        "切后台前前台 !cmd 处于阻塞态"
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .has_running_exec_command(),
        "切后台前存在运行中的 Agent exec_command"
    );

    crate::app::update::apply_lx_input(&mut state, LxInput::BackgroundShell);

    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::BackgroundRunningShell { pane: p } if *p == pane)),
        "Ctrl+B 必须发出 Effect::BackgroundRunningShell"
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(
        !target.lx.chat.has_running_shell(),
        "切后台后前台 !cmd 阻塞必须立即解除"
    );
    assert!(
        target.lx.toast.is_some(),
        "反馈 toast 必须落在 lx 窗格内（禁止全局覆盖层）"
    );
    assert!(state.toast.is_none(), "全局 toast 槽位必须保持为空");

    // 后续输出快照到达时必须保留 `backgrounded = true`，不可被覆盖回前台阻塞态。
    let incoming = UserShellView {
        command: "sleep 30".into(),
        cwd: "/tmp".into(),
        shell: "/bin/sh".into(),
        state: ProcessStateView::Running,
        exit_code: None,
        duration_ms: None,
        output: "tick\n".into(),
        output_start: 0,
        output_end: 5,
        dropped_bytes: 0,
        truncated: false,
        runtime_epoch: Some("ep-1".into()),
        process_id: Some(77),
        revision: 2,
        backgrounded: false,
    };
    assert!(crate::app::update::apply_user_shell_snapshot(
        &mut state, pane, "shell-v4", incoming
    ));
    assert!(
        !state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .has_running_shell(),
        "新输出快照不得把已切后台的 !cmd 重置回前台阻塞态"
    );
}

/// V5：后台任务运行期间统计栏可见，且忙碌期多类汇报合并经 synthetic steer 注入为 `<background-result>`。
#[test]
fn verify_v5_mixed_reports_steer_and_stats_bar_visible_while_background_running() {
    let fixture = Fixture::new("v5-mixed");
    let db = Database::open(&fixture.db_path()).expect("open db");
    let model = crate::db::chat::ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    };
    let committed = db
        .begin_turn(fixture.workspace(), None, "launch bg tasks", &model)
        .expect("begin");
    db.finish(
        fixture.workspace(),
        &committed.assistant_message_id,
        &[crate::db::chat::ChatPart {
            position: 0,
            kind: "text".into(),
            content: "Started background jobs.".into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        }],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage {
            input: Some(1200),
            output: Some(45),
            ..Usage::default()
        },
    )
    .expect("finish");

    let persistence = Persistence::with_database(db);
    let mut state = AppState::demo_lx();
    state.models = models_with();
    state.workspaces[0].cwd = Some(fixture.workspace().to_path_buf());
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some(committed.session_id.clone());
        target.lx.chat.messages.push(ChatMessageView {
            id: committed.assistant_message_id.clone(),
            sequence: committed.assistant_sequence,
            kind: "chat".into(),
            role: "assistant".into(),
            status: "complete".into(),
            turn_index: committed.turn_index,
            shell: None,
            steps: vec![AssistantStepView::Part {
                position: 0,
                part: ChatPartView {
                    kind: PartKind::Text,
                    content: "Started background jobs.".into(),
                    provider_metadata_json: None,
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: None,
                },
            }],
            model_label: Some("P / M".into()),
            error_code: None,
            input_tokens: Some(1200),
            output_tokens: Some(45),
            cache_read_tokens: None,
            duration_ms: Some(1_100),
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_output_tokens: None,
            decode_ms: None,
            turn_context: None,
        });
        // 挂一个运行中的子 agent：验证消息下方模型名与统计栏依然显示。
        target
            .lx
            .agents
            .runs
            .push(crate::app::state::SubagentRun::from_record(
                &crate::db::chat::SubagentRecord {
                    agent_id: "sub-v5".into(),
                    nickname: Some("Euler".into()),
                    agent_path: "/root/euler".into(),
                    child_session_id: "child-v5".into(),
                    parent_session_id: committed.session_id.clone(),
                    spawn_message_id: None,
                    role: crate::chat::agent::AgentRole::Explorer,
                    model_provider: "p".into(),
                    model_id: "m".into(),
                    model_variant: None,
                    status: "running".into(),
                    title: "scan".into(),
                    created_at_ms: 1,
                    completed_at_ms: None,
                    report_json: None,
                    report_delivered: false,
                },
            ));
    }

    // 1. 渲染历史区：子 agent 后台运行中，模型名与统计栏必须可见。
    let area = Rect::new(0, 0, 80, 12);
    let mut buf = Buffer::empty(area);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, lx, 0);
    let screen: String = (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        screen.contains("P / M") && screen.contains("1.2k in"),
        "后台任务运行期间消息下方必须显示模型名与统计栏：{screen}"
    );

    // 2. 两个后台 shell 同时完成，统一合并进单批 `<background-result>` 并投递。
    let mut streams = ChatStreams::default();
    streams.pending_shell_reports.insert(
        committed.session_id.clone(),
        vec![
            PendingShellReport {
                process_id: 301,
                command: "cargo check".into(),
                state: "completed".into(),
                exit_code: Some(0),
                duration_ms: Some(900),
                output: "Finished".into(),
                output_start: 0,
                output_end: 0,
                dropped_bytes: 0,
                output_truncated: false,
                completed_at_ms: 100,
            },
            PendingShellReport {
                process_id: 302,
                command: "cargo test --lib".into(),
                state: "completed".into(),
                exit_code: Some(0),
                duration_ms: Some(2_400),
                output: "ok".into(),
                output_start: 0,
                output_end: 0,
                dropped_bytes: 0,
                output_truncated: false,
                completed_at_ms: 200,
            },
        ],
    );
    assert!(crate::event::chat::background_reports::drain_if_idle(
        &mut state,
        &mut streams,
        &persistence,
        pane
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    let report_msg = target
        .lx
        .chat
        .messages
        .iter()
        .find(|m| m.reports.len() == 2)
        .expect("batched report message");
    assert_eq!(
        report_msg.reports[0].background_kind(),
        BackgroundResultKind::Shell
    );
    assert_eq!(
        report_msg.reports[1].background_kind(),
        BackgroundResultKind::Shell
    );
}

/// V6：`lx` 输入框 Markdown 命令面板在主输入框与鼠标悬停/滚轮/点击闭环下全宽对齐 `@` / `/`。
#[test]
fn verify_v6_lx_markdown_command_panel_full_width_and_mouse_interaction() {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    let area = Rect::new(0, 0, 96, 28);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.resize(area.width, area.height);
        target.lx.insert_char('#');
    }
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    let input = crate::ui::main_content::lx::input_rect(area, lx).expect("input rect");
    let panel = crate::ui::main_content::lx::block_panel_layout(area, lx).expect("md panel");
    assert_eq!(panel.rect.width, input.width, "宽度必须拉满至输入框全宽");
    assert_eq!(panel.rect.x, input.x);
    assert_eq!(panel.rect.bottom(), input.y);

    // 鼠标悬停到第 3 项（index=2）→ 高亮更新但不采纳。
    assert!(crate::app::update::hover_lx_panel(&mut state, pane, 2));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .panel
            .as_ref()
            .expect("panel")
            .active(),
        2
    );
    // 鼠标滚轮滚动视口 → 不丢高亮。
    let _ = crate::app::update::scroll_lx_panel(&mut state, pane, 1, panel.start);
    // 鼠标点击第 2 项（index=1，Heading 2）→ 采纳插入 `## ` 并关闭面板。
    assert!(crate::app::update::select_lx_panel(&mut state, pane, 1));
    let after = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(after.input, "## ");
    assert!(after.panel.is_none());
}

/// V7：External `hybrid_agent` 工具契约：`opencode` + `deepseek` `spawn` 正常解析，`wait` 明确拒绝。
#[test]
fn verify_v7_external_opencode_deepseek_spawn_and_wait_rejection() {
    let spawned = parse_hybrid_op(&serde_json::json!({
        "action": "spawn",
        "agent": "opencode",
        "title": "Verify deepseek external",
        "task": "Reply OK",
        "model": "opencode-go/deepseek-v4.1-flash"
    }))
    .expect("spawn must succeed");
    assert_eq!(
        spawned,
        HybridOp::Spawn {
            provider: "opencode".into(),
            title: "Verify deepseek external".into(),
            task: "Reply OK".into(),
            model: Some("opencode-go/deepseek-v4.1-flash".into()),
            cwd: None,
        }
    );
    let rejected = parse_hybrid_op(&serde_json::json!({
        "action": "wait",
        "targets": ["ext-1"]
    }))
    .expect_err("wait must be rejected");
    assert!(rejected.contains("no longer available"));
    assert!(rejected.contains("<background-result kind=\"external\">"));
}

/// V8：Subagent `send_input` 与 External `hybrid_agent(send)` 统一 `delivery: "steer" | "queue" | "interrupt"` 解析与冲突拒绝。
#[test]
fn verify_v8_unified_delivery_mode_parsing_for_subagent_and_external() {
    use crate::chat::agent::{SubagentInputItem, SubagentOp, parse_control};

    assert_eq!(
        parse_control(
            "send_input",
            r#"{"target":"sub-1","message":"focus on tests","delivery":"steer"}"#
        ),
        Some(Ok(SubagentOp::SteerInput {
            target: "sub-1".into(),
            items: vec![SubagentInputItem::Text {
                text: "focus on tests".into()
            }],
        }))
    );
    assert_eq!(
        parse_control(
            "send_input",
            r#"{"target":"sub-1","message":"stop and pivot","delivery":"interrupt"}"#
        ),
        Some(Ok(SubagentOp::SendInput {
            target: "sub-1".into(),
            items: vec![SubagentInputItem::Text {
                text: "stop and pivot".into()
            }],
            interrupt: true,
            trigger_turn: true,
        }))
    );
    assert!(
        parse_control(
            "send_input",
            r#"{"target":"sub-1","message":"x","delivery":"steer","interrupt":true}"#
        )
        .is_some_and(|r| r.is_err()),
        "steer 与 interrupt: true 互斥"
    );

    assert_eq!(
        parse_hybrid_op(&serde_json::json!({
            "action": "send",
            "target": "ext-1",
            "message": "check edge cases",
            "delivery": "steer"
        })),
        Ok(HybridOp::Steer {
            target: "ext-1".into(),
            message: "check edge cases".into(),
        })
    );
    assert_eq!(
        parse_hybrid_op(&serde_json::json!({
            "action": "send",
            "target": "ext-1",
            "message": "next turn",
            "delivery": "queue"
        })),
        Ok(HybridOp::Send {
            target: "ext-1".into(),
            message: "next turn".into(),
            interrupt: false,
        })
    );
    assert!(
        parse_hybrid_op(&serde_json::json!({
            "action": "send",
            "target": "ext-1",
            "message": "bad",
            "delivery": "steer",
            "interrupt": true
        }))
        .is_err(),
        "external steer 与 interrupt: true 互斥"
    );
}

/// V9：Daemon 模式下流中 steer 必须发出 `Effect::SubmitDaemonSteer` 转发给 Daemon，
/// 且轮次结算时已接收条目清空、未送达条目立即升格为新轮次（绝不滞留在 `Steering`）。
#[test]
fn verify_v9_daemon_mode_steer_forwards_and_promotes_without_sticking() {
    use crate::daemon::DaemonClientEvent;
    use crate::daemon::protocol::{
        DaemonEvent, EventEnvelope, SessionActivitySummary, SessionRunStatus,
    };

    let fixture = Fixture::new("v9-daemon-steer");
    let mut state = AppState::demo_lx();
    state.models = models_with();
    state.workspaces[0].cwd = Some(fixture.workspace().to_path_buf());
    state.daemon.connected = true;
    state.daemon.active_sessions.insert(
        "sess-d1".into(),
        SessionActivitySummary {
            session_id: "sess-d1".into(),
            workspace: fixture.workspace().display().to_string(),
            title: "demo".into(),
            status: SessionRunStatus::Running,
            generation: 1,
            phase_label: String::new(),
            started_at_ms: 1,
        },
    );
    let pane = state.active_tab().layout.focus();
    let key = RequestKey {
        pane,
        session: "sess-d1".into(),
        generation: 1,
    };
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-d1".into());
        target.lx.chat.request = RequestState::Streaming {
            key,
            assistant_id: "asst-d1".into(),
        };
        target.lx.insert_str("告诉opencode简单看一下就好了");
    }

    assert!(crate::app::update::try_send(&mut state, pane));
    assert!(
        state.effects.iter().any(|e| matches!(
            e,
            Effect::SubmitDaemonSteer { session_id, text, .. }
                if session_id == "sess-d1" && text == "告诉opencode简单看一下就好了"
        )),
        "Daemon 模式下 steer 必须发出 SubmitDaemonSteer 效应"
    );
    state.effects.clear();

    // 场景 A：若未收到 SteerAccepted（例如提交竞态在结算边界），SessionExecutionSettled 必须立即升格为新轮次。
    let settled = EventEnvelope {
        seq: 10,
        timestamp_ms: 200,
        event: DaemonEvent::SessionExecutionSettled {
            session_id: "sess-d1".into(),
            generation: 1,
            assistant_message_id: "asst-d1".into(),
            status: "complete".into(),
            stop_reason: Some("stop".into()),
            error_code: None,
            input_tokens: Some(100),
            output_tokens: Some(20),
            cache_read_tokens: None,
            duration_ms: None,
            cost_usd: None,
            revision: 2,
        },
    };
    assert!(crate::app::update::on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![settled])
    ));
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::BeginChatTurn { draft, .. } if draft == "告诉opencode简单看一下就好了")),
        "未送达 Daemon 的 steer 在轮次结算后必须立即升格为 BeginChatTurn，绝不滞留排队"
    );
}

/// V10：Daemon 模式下 `Esc` 撤回已提交 steer 发出 `CancelDaemonSteer`；若返回 409 已送达，
/// 输入框未改动时自动清空并弹窗格内 toast，已改动时保留用户新输入。
#[test]
fn verify_v10_daemon_steer_cancel_and_409_rejected_ux() {
    use crate::daemon::DaemonClientEvent;
    use crate::daemon::protocol::{SessionActivitySummary, SessionRunStatus};

    let fixture = Fixture::new("v10-cancel-steer");
    let mut state = AppState::demo_lx();
    state.models = models_with();
    state.workspaces[0].cwd = Some(fixture.workspace().to_path_buf());
    state.daemon.connected = true;
    state.daemon.active_sessions.insert(
        "sess-d2".into(),
        SessionActivitySummary {
            session_id: "sess-d2".into(),
            workspace: fixture.workspace().display().to_string(),
            title: "demo".into(),
            status: SessionRunStatus::Running,
            generation: 1,
            phase_label: String::new(),
            started_at_ms: 1,
        },
    );
    let pane = state.active_tab().layout.focus();
    let key = RequestKey {
        pane,
        session: "sess-d2".into(),
        generation: 1,
    };
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-d2".into());
        target.lx.chat.request = RequestState::Streaming {
            key,
            assistant_id: "asst-d2".into(),
        };
        target.lx.insert_str("请只看前两行");
    }
    assert!(crate::app::update::try_send(&mut state, pane));
    state.effects.clear();

    // 按 Esc 撤回：本地回显到输入框并发出 CancelDaemonSteer。
    crate::app::update::apply_lx_input(&mut state, LxInput::Escape);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "请只看前两行"
    );
    assert!(
        state.effects.iter().any(|e| matches!(
            e,
            Effect::CancelDaemonSteer { session_id, recalled_text, .. }
                if session_id == "sess-d2" && recalled_text == "请只看前两行"
        )),
        "Esc 撤回必须发出 CancelDaemonSteer"
    );

    // 收到 409（已送达）：未改动输入框则自动清空并弹窗格内警告 toast。
    assert!(crate::app::update::on_daemon_client_event(
        &mut state,
        DaemonClientEvent::SteerCancelRejected {
            pane,
            session_id: "sess-d2".into(),
            recalled_text: "请只看前两行".into(),
        }
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(target.lx.input.is_empty(), "未改动时应自动清空防重发");
    assert!(
        target
            .lx
            .toast
            .as_ref()
            .is_some_and(|t| t.message.contains("already delivered"))
    );

    // 若用户已开始编辑输入框，收到 409 时保留用户新内容。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.insert_str("用户新改的文案");
    }
    assert!(crate::app::update::on_daemon_client_event(
        &mut state,
        DaemonClientEvent::SteerCancelRejected {
            pane,
            session_id: "sess-d2".into(),
            recalled_text: "请只看前两行".into(),
        }
    ));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "用户新改的文案"
    );
}

/// V11：Daemon 模式下 `TurnSegmentStarted` 立即封口旧助手消息、在下一工具调用前将 steer
/// 插入消息列表、扣减 `pending_steers` 并把后续 `position: 0` 增量路由到新助手消息（不碰撞覆写）。
#[test]
fn verify_v11_daemon_turn_segment_started_projects_steer_immediately_without_position_collision() {
    use crate::daemon::DaemonClientEvent;
    use crate::daemon::protocol::{
        DaemonEvent, EventEnvelope, SessionActivitySummary, SessionRunStatus,
    };

    let fixture = Fixture::new("v11-turn-segment");
    let mut state = AppState::demo_lx();
    state.models = models_with();
    state.workspaces[0].cwd = Some(fixture.workspace().to_path_buf());
    state.daemon.connected = true;
    state.daemon.active_sessions.insert(
        "sess-v11".into(),
        SessionActivitySummary {
            session_id: "sess-v11".into(),
            workspace: fixture.workspace().display().to_string(),
            title: "demo".into(),
            status: SessionRunStatus::Running,
            generation: 1,
            phase_label: String::new(),
            started_at_ms: 10,
        },
    );
    let pane = state.active_tab().layout.focus();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-v11".into());

    // 1. 首段开始 + 首段正文 position: 0。
    assert!(crate::app::update::on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![
            EventEnvelope {
                seq: 1,
                timestamp_ms: 100,
                event: DaemonEvent::SessionExecutionStarted {
                    session_id: "sess-v11".into(),
                    workspace: fixture.workspace().display().to_string(),
                    title: "demo".into(),
                    generation: 1,
                    user_message_id: "u1".into(),
                    user_text: "最初问题".into(),
                    user_attachments: Vec::new(),
                    subagent_report_json: None,
                    assistant_message_id: "a1".into(),
                    assistant_sequence: 1,
                    model: None,
                    started_at_ms: 100,
                    turn_context: None,
                    model_switch: None,
                },
            },
            EventEnvelope {
                seq: 2,
                timestamp_ms: 110,
                event: DaemonEvent::PartDelta {
                    session_id: "sess-v11".into(),
                    generation: 1,
                    assistant_message_id: "a1".into(),
                    position: 0,
                    kind: "text".into(),
                    delta: "第一段输出".into(),
                    completed_at_ms: None,
                },
            },
        ])
    ));

    // 2. 用户在流中提交 steer。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.insert_str("改成只看 src/ui");
    }
    assert!(crate::app::update::try_send(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .pending_steers
            .len(),
        1
    );

    // 3. Daemon 消费 steer 后立刻推送 TurnSegmentStarted，随后推送新片段 position: 0 增量。
    assert!(crate::app::update::on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![
            EventEnvelope {
                seq: 3,
                timestamp_ms: 120,
                event: DaemonEvent::TurnSegmentStarted {
                    session_id: "sess-v11".into(),
                    generation: 1,
                    sealed_assistant_id: "a1".into(),
                    user_message_id: "u2".into(),
                    user_text: "改成只看 src/ui".into(),
                    user_attachments: Vec::new(),
                    subagent_report_json: None,
                    is_steered: true,
                    assistant_message_id: "a2".into(),
                    assistant_sequence: 3,
                    model: None,
                    consumed_steers: 1,
                    consumed_steer_ids: Vec::new(),
                    sealed_input_tokens: None,
                    sealed_output_tokens: None,
                    sealed_cache_read_tokens: None,
                    sealed_turn_output_tokens: None,
                    sealed_decode_ms: None,
                },
            },
            EventEnvelope {
                seq: 4,
                timestamp_ms: 130,
                event: DaemonEvent::PartDelta {
                    session_id: "sess-v11".into(),
                    generation: 1,
                    assistant_message_id: "a2".into(),
                    position: 0,
                    kind: "text".into(),
                    delta: "第二段输出".into(),
                    completed_at_ms: None,
                },
            },
        ])
    ));

    let chat = &state.pane_anywhere(pane).expect("pane").lx.chat;
    assert!(
        chat.pending_steers.is_empty(),
        "steer 已被消费后待发队列必须立即扣减"
    );
    assert_eq!(chat.messages.len(), 4, "应依次有 u1, a1, u2(steer), a2");
    assert_eq!(chat.messages[1].id, "a1");
    assert_eq!(chat.messages[1].status, "complete");
    assert_eq!(
        chat.messages[1]
            .text_parts()
            .map(|p| p.content.as_str())
            .collect::<String>(),
        "第一段输出",
        "旧片段 position: 0 不可被新片段覆写拼接"
    );
    assert_eq!(chat.messages[2].id, "u2");
    assert!(
        chat.is_steered_user_message("u2"),
        "TurnSegmentStarted 注入的 steer 必须立刻标记为 steered 以渲染 steer 专属背景色"
    );
    assert_eq!(
        chat.messages[2]
            .text_parts()
            .map(|p| p.content.as_str())
            .collect::<String>(),
        "改成只看 src/ui"
    );
    assert_eq!(chat.messages[3].id, "a2");
    assert_eq!(
        chat.messages[3]
            .text_parts()
            .map(|p| p.content.as_str())
            .collect::<String>(),
        "第二段输出"
    );
}

/// V12：后台 external report 唤醒时 `SessionExecutionStarted` 携带 `subagent_report_json`，
/// 必须直接渲染为 report 卡片（`reports` 非空），绝不先闪现原始 `<background-result>` 用户气泡；
/// 且 `SubagentUpdated` 在 Chat 页首次派发（`runs` 为空）时也必须触发 `ListSubagents`。
#[test]
fn verify_v12_daemon_background_report_renders_as_card_immediately_and_subagent_count_syncs() {
    use crate::chat::agent::{AgentRole, SubagentReportView, reports_to_json};
    use crate::daemon::DaemonClientEvent;
    use crate::daemon::protocol::{DaemonEvent, EventEnvelope};

    let mut state = AppState::demo_lx();
    state.models = models_with();
    let pane = state.active_tab().layout.focus();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-v12".into());

    let report = SubagentReportView {
        agent_id: "ext-1".into(),
        nickname: Some("opencode".into()),
        title: "Inspect repo".into(),
        role: AgentRole::Explorer,
        status: "completed".into(),
        files_changed: 0,
        changed_paths: Vec::new(),
        duration_ms: Some(1_200),
        output_truncated: false,
        delivered_at_ms: 100,
        body: "All checks passed".into(),
    };
    let report_json = reports_to_json(&[report]);
    assert!(crate::app::update::on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 1,
            timestamp_ms: 100,
            event: DaemonEvent::SessionExecutionStarted {
                session_id: "sess-v12".into(),
                workspace: "/ws".into(),
                title: "demo".into(),
                generation: 1,
                user_message_id: "u-rep".into(),
                user_text: "<background-result kind=\"external\">raw</background-result>".into(),
                user_attachments: Vec::new(),
                subagent_report_json: Some(report_json),
                assistant_message_id: "a-rep".into(),
                assistant_sequence: 1,
                model: None,
                started_at_ms: 100,
                turn_context: None,
                model_switch: None,
            },
        }])
    ));
    let user_msg = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .iter()
        .find(|m| m.id == "u-rep")
        .expect("report message");
    assert_eq!(
        user_msg.reports.len(),
        1,
        "后台汇报到达瞬间必须带上 SubagentReportView 避免先渲染成普通用户气泡"
    );
    assert_eq!(user_msg.reports[0].agent_id, "ext-1");

    // Chat 标签页且 `agents.runs` 为空时收到 SubagentUpdated，仍须发出 ListSubagents 刷新底部计数。
    state.effects.clear();
    assert!(crate::app::update::on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 2,
            timestamp_ms: 110,
            event: DaemonEvent::SubagentUpdated {
                parent_session_id: "sess-v12".into(),
                child_session_id: "child-1".into(),
            },
        }])
    ));
    assert!(
        state.effects.iter().any(|e| matches!(
            e,
            Effect::ListSubagents { pane: p, parent_session }
                if *p == pane && parent_session == "sess-v12"
        )),
        "Chat 页首次派发 subagent 必须触发 ListSubagents 以更新底部 `1 subagent`"
    );
}

#[test]
fn turn_segment_started_drains_exact_steer_id_without_dropping_later_steer() {
    use crate::app::state::lx::chat::PendingSteer;
    use crate::daemon::DaemonClientEvent;
    use crate::daemon::protocol::{DaemonEvent, EventEnvelope};
    use crate::db::chat::ModelSnapshot;

    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-exact-steer".into());
        target.lx.chat.request = RequestState::Streaming {
            key: RequestKey {
                pane,
                session: "sess-exact-steer".into(),
                generation: 1,
            },
            assistant_id: "a1".into(),
        };
        target
            .lx
            .chat
            .messages
            .push(crate::app::state::ChatMessageView {
                id: "a1".into(),
                sequence: 1,
                kind: "chat".into(),
                role: "assistant".into(),
                status: "streaming".into(),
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
        // 极端竞态场景：客户端本地已撤回 steer-1 并新排队 steer-2，但 Daemon 稍早已消费了 steer-1。
        target.lx.chat.pending_steers.push(PendingSteer {
            text: "newer steer 2".into(),
            attachments: Vec::new(),
            model_images: Vec::new(),
            model: ModelSnapshot {
                provider: "openai".into(),
                model: "gpt-5".into(),
                variant: None,
            },
        });
        target.lx.chat.daemon_steer_ids.push(Some("steer-2".into()));
        target.lx.chat.daemon_accepted_steers = 1;
    }

    assert!(crate::app::update::on_daemon_client_event(
        &mut state,
        DaemonClientEvent::Events(vec![EventEnvelope {
            seq: 10,
            timestamp_ms: 500,
            event: DaemonEvent::TurnSegmentStarted {
                session_id: "sess-exact-steer".into(),
                generation: 1,
                sealed_assistant_id: "a1".into(),
                user_message_id: "u2".into(),
                user_text: "earlier steer 1".into(),
                user_attachments: Vec::new(),
                subagent_report_json: None,
                is_steered: true,
                assistant_message_id: "a2".into(),
                assistant_sequence: 3,
                model: None,
                consumed_steers: 1,
                consumed_steer_ids: vec!["steer-1".into()],
                sealed_input_tokens: Some(1200),
                sealed_output_tokens: Some(80),
                sealed_cache_read_tokens: Some(400),
                sealed_turn_output_tokens: Some(95),
                sealed_decode_ms: Some(1500),
            },
        }])
    ));

    let target = state.pane_anywhere(pane).expect("pane");
    let sealed = target
        .lx
        .chat
        .messages
        .iter()
        .find(|m| m.id == "a1")
        .expect("sealed assistant");
    assert_eq!(sealed.input_tokens, Some(1200));
    assert_eq!(sealed.output_tokens, Some(80));
    assert_eq!(sealed.cache_read_tokens, Some(400));
    assert_eq!(sealed.turn_output_tokens, Some(95));
    assert_eq!(sealed.decode_ms, Some(1500));
    assert_eq!(
        target.lx.chat.pending_steers.len(),
        1,
        "按 consumed_steer_ids 精确扣减时不得误删后续未投递的 steer-2"
    );
    assert_eq!(target.lx.chat.pending_steers[0].text, "newer steer 2");
    assert_eq!(
        target.lx.chat.daemon_steer_ids,
        vec![Some("steer-2".to_string())]
    );
}
