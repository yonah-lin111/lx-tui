//! 用户主动停止语义：排队取消、不自动恢复、wait/list 标记与显式唤醒。

use super::subagent::{fixture_with_parent, op, spawn_explorer};
use super::*;
use crate::chat::agent::{AgentRole, SubagentInputItem, SubagentOp, SubagentOutcome};

#[tokio::test]
async fn user_stop_marks_stopped_and_cancels_queued_inputs() {
    let (fixture, mut state, key, persistence, mut streams, parent) = fixture_with_parent();
    let agent_id = spawn_explorer(&mut state, &mut streams, &persistence, &key, "first").await;
    // 运行中排队第二条输入：停止时它必须一起取消。
    let queued = op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        SubagentOp::SendInput {
            target: agent_id.clone(),
            items: vec![SubagentInputItem::Text {
                text: "later".into(),
            }],
            interrupt: false,
            trigger_turn: true,
        },
    )
    .await
    .expect("queued input");
    assert_eq!(queued.tool_name(), "send_input");

    let stopped = crate::event::chat::subagent::stop_subagents_by_user(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &parent,
        Some(&agent_id),
    );
    assert_eq!(stopped, 1);
    assert!(streams.user_stopped.contains(&agent_id));
    let handle = streams
        .subagents
        .values()
        .find(|handle| handle.agent_id == agent_id)
        .expect("handle");
    assert!(handle.stopped_by_user);
    assert!(*handle.cancel.borrow(), "在途轮次收到取消信号");

    let database = persistence.database().expect("db");
    let queues = database
        .subagent_queue_states(fixture.workspace(), &parent)
        .expect("queues");
    assert_eq!(queues.get(&agent_id).map_or(0, |q| q.queued_count), 0);
    let run = state
        .pane_anywhere(key.pane)
        .unwrap()
        .lx
        .agents
        .by_agent(&agent_id)
        .expect("run");
    assert!(run.stopped_by_user);
    assert_eq!(run.display_status(), "stopped");
    assert_eq!(run.queued_count, 0);
}

#[tokio::test]
async fn stop_all_does_not_rewrite_completed_agents_as_stopped() {
    let (_fixture, mut state, key, persistence, mut streams, parent) = fixture_with_parent();
    let agent_id = spawn_explorer(&mut state, &mut streams, &persistence, &key, "done").await;
    let child_session = streams
        .subagents
        .values()
        .find(|handle| handle.agent_id == agent_id)
        .map(|handle| handle.child_session_id.clone())
        .expect("handle");
    crate::event::chat::subagent::finish_subagent(
        &mut state,
        &mut streams,
        &persistence,
        RequestKey {
            pane: key.pane,
            session: child_session,
            generation: key.generation,
        },
        crate::chat::events::StopReason::Complete,
        crate::db::chat::Usage::default(),
    );
    let stopped = crate::event::chat::subagent::stop_subagents_by_user(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &parent,
        None,
    );
    assert_eq!(stopped, 0, "已完成的 agent 不进入用户停止集合");
    assert!(streams.user_stopped.is_empty());
    let run = state
        .pane_anywhere(key.pane)
        .unwrap()
        .lx
        .agents
        .by_agent(&agent_id)
        .expect("run");
    assert!(!run.stopped_by_user);
    assert_eq!(run.display_status(), "completed");
}

#[tokio::test]
async fn user_stop_produces_no_report_on_settlement() {
    let (fixture, mut state, key, persistence, mut streams, parent) = fixture_with_parent();
    let agent_id = spawn_explorer(&mut state, &mut streams, &persistence, &key, "report?").await;
    crate::event::chat::subagent::stop_subagents_by_user(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &parent,
        Some(&agent_id),
    );
    let child_session = streams
        .subagents
        .values()
        .find(|handle| handle.agent_id == agent_id)
        .map(|handle| handle.child_session_id.clone())
        .expect("handle");
    crate::event::chat::subagent::finish_subagent(
        &mut state,
        &mut streams,
        &persistence,
        RequestKey {
            pane: key.pane,
            session: child_session,
            generation: key.generation,
        },
        crate::chat::events::StopReason::Cancelled,
        crate::db::chat::Usage::default(),
    );
    let pending = persistence
        .database()
        .expect("db")
        .pending_reports(fixture.workspace(), &parent)
        .expect("pending");
    assert!(pending.is_empty(), "用户主动停止不得生成报告");
}

#[tokio::test]
async fn list_marks_stopped_by_user() {
    let (_fixture, mut state, key, persistence, mut streams, parent) = fixture_with_parent();
    let agent_id = spawn_explorer(&mut state, &mut streams, &persistence, &key, "stop me").await;
    crate::event::chat::subagent::stop_subagents_by_user(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &parent,
        Some(&agent_id),
    );

    let listed = op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        SubagentOp::List {
            path_prefix: None,
            include_private: false,
        },
    )
    .await
    .expect("list");
    match listed {
        SubagentOutcome::Listed { agents } => {
            assert!(
                agents
                    .iter()
                    .any(|agent| agent.agent_id == agent_id && agent.stopped_by_user),
                "list_agents 必须标记 stopped_by_user"
            );
        }
        other => panic!("expected listed, got {other:?}"),
    }
}

#[tokio::test]
async fn send_input_wakes_user_stopped_agent() {
    let (_fixture, mut state, key, persistence, mut streams, parent) = fixture_with_parent();
    let agent_id = spawn_explorer(&mut state, &mut streams, &persistence, &key, "wake me").await;
    crate::event::chat::subagent::stop_subagents_by_user(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &parent,
        Some(&agent_id),
    );
    let resumed = op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        SubagentOp::SendInput {
            target: agent_id.clone(),
            items: vec![SubagentInputItem::Text {
                text: "keep going".into(),
            }],
            interrupt: false,
            trigger_turn: true,
        },
    )
    .await
    .expect("wake via send_input");
    assert_eq!(resumed.tool_name(), "send_input");
    assert!(
        !streams.user_stopped.contains(&agent_id),
        "显式唤醒后解除用户停止标记"
    );
    let run = state
        .pane_anywhere(key.pane)
        .unwrap()
        .lx
        .agents
        .by_agent(&agent_id)
        .expect("run");
    assert!(!run.stopped_by_user, "唤醒后 UI 投影不得继续显示 stopped");
}

#[tokio::test]
async fn resume_wakes_user_stopped_agent() {
    let (_fixture, mut state, key, persistence, mut streams, parent) = fixture_with_parent();
    let agent_id = spawn_explorer(&mut state, &mut streams, &persistence, &key, "resume me").await;
    crate::event::chat::subagent::stop_subagents_by_user(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &parent,
        Some(&agent_id),
    );
    let resumed = op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        SubagentOp::Resume {
            id: agent_id.clone(),
        },
    )
    .await
    .expect("resume");
    assert_eq!(resumed.tool_name(), "resume_agent");
    assert!(!streams.user_stopped.contains(&agent_id));
    let run = state
        .pane_anywhere(key.pane)
        .unwrap()
        .lx
        .agents
        .by_agent(&agent_id)
        .expect("run");
    assert!(!run.stopped_by_user, "resume 同步清除 UI stopped 投影");
}

#[test]
fn stop_settles_a_handle_whose_cancel_receiver_is_already_gone() {
    let (fixture, mut state, key, persistence, mut streams, parent) = fixture_with_parent();
    let agent_id = tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(spawn_explorer(
            &mut state,
            &mut streams,
            &persistence,
            &key,
            "dead handle",
        ));
    // 模拟子 loop 已退出、但 Finished 尚未处理：cancel 接收端已销毁。
    let child_session = streams
        .subagents
        .values()
        .find(|handle| handle.agent_id == agent_id)
        .map(|handle| handle.child_session_id.clone())
        .expect("handle");
    let mut handle = streams.subagents.remove(&child_session).expect("handle");
    let (cancel, receiver) = watch::channel(false);
    drop(receiver);
    handle.cancel = cancel;
    streams.subagents.insert(child_session.clone(), handle);

    let stopped = crate::event::chat::subagent::stop_subagents_by_user(
        &mut state,
        &mut streams,
        &persistence,
        key.pane,
        &parent,
        Some(&agent_id),
    );
    assert_eq!(stopped, 1);
    assert!(
        !streams.subagents.contains_key(&child_session),
        "迟到的结算路径必须收掉句柄，不能留下永久 running"
    );
    let messages = persistence
        .database()
        .expect("db")
        .load_chat_session(fixture.workspace(), &child_session)
        .expect("load")
        .unwrap_or_default();
    assert!(
        messages.iter().all(|message| message.status != "streaming"),
        "死句柄必须被结算，DB 不能永久停在 streaming"
    );
    assert!(streams.user_stopped.contains(&agent_id));
}

#[test]
fn deleting_the_parent_session_cancels_live_children() {
    let (fixture, _state, key, persistence, mut streams, parent) = fixture_with_parent();
    // 手工登记一个在册句柄：子 turn 的接收端由测试自己持有，信号可确定性观测。
    let (cancel, mut cancel_rx) = tokio::sync::watch::channel(false);
    let (done, _done_rx) = tokio::sync::watch::channel(false);
    streams.subagents.insert(
        "sess-child".into(),
        super::super::subagent::SubagentHandle {
            parent: key.clone(),
            agent_id: "sub-agent".into(),
            nickname: None,
            agent_path: "/root/agent".into(),
            root_session: parent.clone(),
            depth: 1,
            child_session_id: "sess-child".into(),
            child_assistant_id: "msg-child".into(),
            child_user_message_id: "msg-user".into(),
            turn_user_message_ids: vec!["msg-user".into()],
            role: AgentRole::Explorer,
            title: "work".into(),
            task: "work".into(),
            cancel,
            done,
            status: crate::event::chat::subagent::STATUS_RUNNING,
            started_at_ms: 0,
            max_tokens: None,
            closed_without_report: false,
            stopped_by_user: false,
            notify_parent: true,
            pending_parent_steers: 0,
            mutation_user_id: std::sync::Arc::new(std::sync::RwLock::new(String::new())),
            chat: crate::app::state::LxChat::new(),
            workspace: fixture.workspace().to_path_buf(),
            cwd: fixture.workspace().to_path_buf(),
        },
    );
    assert!(
        persistence
            .database()
            .expect("db")
            .delete_chat_session(fixture.workspace(), &parent)
            .is_ok()
    );
    assert!(crate::event::chat::subagent::cancel_for_session(
        &mut streams,
        &parent,
        None,
        None,
    ));
    assert!(cancel_rx.has_changed().expect("receiver alive"));
    assert!(*cancel_rx.borrow_and_update(), "子 turn 收到取消信号");
}

#[tokio::test]
async fn close_agent_after_resume_suppresses_stale_undelivered_report_from_waking_parent() {
    let (fixture, mut state, key, persistence, mut streams, _parent) = fixture_with_parent();
    let agent_id =
        spawn_explorer(&mut state, &mut streams, &persistence, &key, "read line 6").await;
    let child = streams
        .subagents
        .values()
        .find(|handle| handle.agent_id == agent_id)
        .map(|handle| handle.child_session_id.clone())
        .expect("child handle");
    // 子代理先完成一轮，落库未投递报告（主代理未调用 wait_agent）。
    crate::event::chat::subagent::finish_subagent(
        &mut state,
        &mut streams,
        &persistence,
        RequestKey {
            pane: key.pane,
            session: child,
            generation: key.generation,
        },
        crate::chat::events::StopReason::Complete,
        crate::db::chat::Usage::default(),
    );
    assert_eq!(
        persistence
            .database()
            .expect("db")
            .pending_reports(fixture.workspace(), &key.session)
            .expect("pending before close")
            .len(),
        1
    );

    // 复现 sess-18eccea8fc8da878-0：resume_agent -> close_agent 关闭该子代理。
    op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        SubagentOp::Resume {
            id: agent_id.clone(),
        },
    )
    .await
    .expect("resume");
    op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        SubagentOp::Close {
            target: agent_id.clone(),
        },
    )
    .await
    .expect("close");

    // 主代理切回 Idle 后尝试 drain_reports：已关闭子代理的旧报告不得再唤醒新一轮。
    {
        let target = state.pane_mut_anywhere(key.pane).expect("pane");
        target.lx.chat.request = crate::app::state::RequestState::Idle;
        target.lx.chat.status.streaming = false;
        target.lx.chat.queue.clear();
    }
    let before_messages = state
        .pane_anywhere(key.pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .len();
    assert!(
        !crate::event::chat::subagent::drain_reports(&mut state, &persistence, key.pane),
        "close_agent 之后滞留旧报告不得自动唤醒父代理新轮"
    );
    assert_eq!(
        state
            .pane_anywhere(key.pane)
            .expect("pane")
            .lx
            .chat
            .messages
            .len(),
        before_messages
    );
}
