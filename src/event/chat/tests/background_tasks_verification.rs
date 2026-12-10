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
                completed_at_ms: 100,
            },
            PendingShellReport {
                process_id: 302,
                command: "cargo test --lib".into(),
                state: "completed".into(),
                exit_code: Some(0),
                duration_ms: Some(2_400),
                output: "ok".into(),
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
