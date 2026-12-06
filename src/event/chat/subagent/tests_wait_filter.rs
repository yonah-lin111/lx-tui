//! `wait_agent` 空 `targets` 过滤已完成旧 agent 的生命周期回归测试。

use super::tests::*;
use super::*;
use crate::chat::agent::{AgentRole, SubagentInputItem, SubagentOp, SubagentOutcome, WaitMode};
use crate::chat::events::StopReason;

fn text(value: &str) -> SubagentInputItem {
    SubagentInputItem::Text {
        text: value.to_string(),
    }
}

/// 第 1 轮完成且报告经 `wait_agent` 交付后：
/// 1. 再次空 `targets` `wait_agent`（All / Any）均过滤旧 agent 并立即返回空 `agents: []`；
/// 2. 仅调 `resume_agent`（停在 `idle`、无新输入）仍被过滤；
/// 3. 调 `send_input(trigger_turn=false)` 入队或 `send_input(trigger_turn=true)` 跑新 turn 后立即重新纳入；
/// 4. 显式传 `targets` 仍可点名已完成且已交付的旧 agent。
#[tokio::test]
async fn wait_all_filters_delivered_and_idle_resumed_agents_but_reincludes_reused_agents() {
    let (_fixture, mut state, key, persistence, mut streams, _parent) = setup_parent();

    let SubagentOutcome::Spawned { agent_id, .. } = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("w-spawn"),
        spawn_op(AgentRole::Explorer, "First task", "turn 1"),
    )
    .await
    .expect("spawn") else {
        panic!("expected spawned");
    };
    let child_session = child_of(&streams, &agent_id);

    // 第 1 轮完成，生成未交付报告。
    finish(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &child_session,
        StopReason::Complete,
    );
    assert!(
        state
            .pane_anywhere(key.pane)
            .expect("pane")
            .lx
            .agents
            .by_agent(&agent_id)
            .expect("run")
            .has_undelivered_report,
        "终态写入报告后 UI run 应标记存在未交付报告"
    );

    // 首次空 targets wait_agent：因存在未交付报告，必须纳入并领取报告。
    let waited_1 = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("w-wait-1"),
        SubagentOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 1_000,
        },
    )
    .await
    .expect("wait 1");
    let SubagentOutcome::Waited {
        timed_out, agents, ..
    } = waited_1
    else {
        panic!("expected waited");
    };
    assert!(!timed_out);
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0].agent_id, agent_id);
    assert_eq!(agents[0].status, "completed");
    assert!(agents[0].report.is_some());
    assert!(
        !state
            .pane_anywhere(key.pane)
            .expect("pane")
            .lx
            .agents
            .by_agent(&agent_id)
            .expect("run")
            .has_undelivered_report,
        "wait_agent 领取报告后应同步清除 UI run 的未交付标记"
    );

    // 二次空 targets wait_agent（All / Any）：已完成且已交付，必须过滤并立即返回空列表。
    for (call_id, mode) in [
        ("w-wait-empty-all", WaitMode::All),
        ("w-wait-empty-any", WaitMode::Any),
    ] {
        let empty = run_op(
            &mut state,
            &mut streams,
            &persistence,
            &key,
            Some(call_id),
            SubagentOp::Wait {
                targets: Vec::new(),
                mode,
                timeout_ms: 5_000,
            },
        )
        .await
        .expect("empty wait");
        let SubagentOutcome::Waited {
            timed_out, agents, ..
        } = empty
        else {
            panic!("expected waited");
        };
        assert!(!timed_out);
        assert!(
            agents.is_empty(),
            "已交付旧 agent 在 {mode:?} 模式下必须被过滤: {agents:?}"
        );
    }

    // 显式点名 targets：即使已完成已交付仍照常返回。
    let explicit = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("w-wait-explicit"),
        SubagentOp::Wait {
            targets: vec![agent_id.clone()],
            mode: WaitMode::All,
            timeout_ms: 1_000,
        },
    )
    .await
    .expect("explicit wait");
    let SubagentOutcome::Waited { agents, .. } = explicit else {
        panic!("expected waited");
    };
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0].agent_id, agent_id);
    assert_eq!(agents[0].status, "completed");
    assert_eq!(agents[0].report, None);

    // 仅 resume_agent（停在 idle，尚未发新输入）：空 targets wait 仍应过滤。
    let resumed = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("w-resume"),
        SubagentOp::Resume {
            id: agent_id.clone(),
        },
    )
    .await
    .expect("resume");
    assert!(matches!(
        resumed,
        SubagentOutcome::Resumed { ref status, queued_count: 0, .. } if status == "idle"
    ));
    let idle_wait = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("w-wait-idle"),
        SubagentOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::Any,
            timeout_ms: 5_000,
        },
    )
    .await
    .expect("idle wait");
    let SubagentOutcome::Waited { agents, .. } = idle_wait else {
        panic!("expected waited");
    };
    assert!(
        agents.is_empty(),
        "仅 resume 停在 idle 尚未发输入时不得纳入空 targets wait: {agents:?}"
    );

    // send_input(trigger_turn=false) 入队（queued_count > 0）：空 targets wait 重新纳入。
    run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("w-queue"),
        SubagentOp::SendInput {
            target: agent_id.clone(),
            items: vec![text("queued follow-up")],
            interrupt: false,
            trigger_turn: false,
        },
    )
    .await
    .expect("queue");
    let queued_wait = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("w-wait-queued"),
        SubagentOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 1_000,
        },
    )
    .await
    .expect("queued wait");
    let SubagentOutcome::Waited { agents, .. } = queued_wait else {
        panic!("expected waited");
    };
    assert_eq!(agents.len(), 1, "有排队任务时应重新纳入空 targets wait");
    assert_eq!(agents[0].agent_id, agent_id);

    // 显式 resume 唤醒排队任务进入 running：空 targets wait 必须阻塞等待新 turn，不会立即返回空。
    run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("w-resume-run"),
        SubagentOp::Resume {
            id: agent_id.clone(),
        },
    )
    .await
    .expect("resume run");
    assert!(streams.subagents.contains_key(&child_session));
    let (reply, mut rx) = tokio::sync::oneshot::channel();
    handle_subagent_op_with_call(
        &mut state,
        &mut streams,
        &persistence,
        key.clone(),
        Some("w-wait-running"),
        SubagentOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 5_000,
        },
        reply,
    );
    assert!(
        rx.try_recv().is_err(),
        "重新唤醒并开始运行后，空 targets wait_agent 必须进入等待"
    );

    // 第 2 轮完成产生新未交付报告：空 targets wait 再次纳入并交付新报告。
    finish(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &child_session,
        StopReason::Complete,
    );
    let waited_2 = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("w-wait-2"),
        SubagentOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 1_000,
        },
    )
    .await
    .expect("wait 2");
    let SubagentOutcome::Waited { agents, .. } = waited_2 else {
        panic!("expected waited");
    };
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0].agent_id, agent_id);
    assert!(agents[0].report.is_some());
}

/// 祖辈 `/root` 空 `targets` `wait_agent` 不得把孙 agent 归属 depth-1 父级的未交付报告误算到自己头上。
#[tokio::test]
async fn root_wait_all_ignores_grandchild_pending_reports_owned_by_depth_one_parent() {
    let (_fixture, mut state, key, persistence, mut streams, _parent) = setup_parent();
    state.subagents_config.max_depth = 2;

    let SubagentOutcome::Spawned {
        agent_id: parent_id,
        ..
    } = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("g-spawn-p"),
        spawn_op(AgentRole::Executor, "Depth 1", "coordinate"),
    )
    .await
    .expect("spawn parent")
    else {
        panic!("expected spawned");
    };
    let parent_child_session = child_of(&streams, &parent_id);
    let depth1_key = RequestKey {
        pane: key.pane,
        session: parent_child_session.clone(),
        generation: key.generation,
    };

    // depth-1 派发孙 agent。
    let SubagentOutcome::Spawned {
        agent_id: grand_id, ..
    } = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &depth1_key,
        Some("g-spawn-grand"),
        spawn_op(AgentRole::Explorer, "Depth 2", "inspect leaf"),
    )
    .await
    .expect("spawn grand")
    else {
        panic!("expected spawned");
    };
    let grand_session = child_of(&streams, &grand_id);

    // 孙 agent 先完成（报告属于 depth-1，尚未被 depth-1 领取），depth-1 随后也完成。
    finish(
        &mut state,
        &mut streams,
        &persistence,
        &depth1_key,
        &grand_session,
        StopReason::Complete,
    );
    finish(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        &parent_child_session,
        StopReason::Complete,
    );

    // /root 首次空 targets wait：只应看到 depth-1（归 /root 的未交付报告），不应被孙 agent 污染。
    let waited_1 = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("g-root-wait-1"),
        SubagentOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 1_000,
        },
    )
    .await
    .expect("root wait 1");
    let SubagentOutcome::Waited { agents, .. } = waited_1 else {
        panic!("expected waited");
    };
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0].agent_id, parent_id);

    // /root 二次空 targets wait：depth-1 报告已交付，孙 agent 报告仍未交付但属于 depth-1 -> /root 应返回空。
    let waited_2 = run_op(
        &mut state,
        &mut streams,
        &persistence,
        &key,
        Some("g-root-wait-2"),
        SubagentOp::Wait {
            targets: Vec::new(),
            mode: WaitMode::All,
            timeout_ms: 1_000,
        },
    )
    .await
    .expect("root wait 2");
    let SubagentOutcome::Waited { agents, .. } = waited_2 else {
        panic!("expected waited");
    };
    assert!(
        agents.is_empty(),
        "孙 agent 归属 depth-1 的未交付报告不得让 /root 反复看到: {agents:?}"
    );
}
