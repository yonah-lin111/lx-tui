//! 子 agent 启动恢复与过期报告清理 DB 单元测试。

use super::*;

#[test]
fn subagent_sessions_needing_recovery_finds_running_streaming_and_running_input() {
    let fixture = Fixture::new("recovery-scan");
    let parent = fixture.parent();

    // 1. 仍在运行的子 agent（status='running'）
    let running = fixture.spawn(&parent, AgentRole::Explorer, "still running");

    // 2. 已完成的子 agent，但子会话仍有 streaming assistant 消息（模拟异常状态）
    let streaming_child = fixture.spawn(&parent, AgentRole::Explorer, "streaming child");
    fixture.finish_child(
        &streaming_child,
        TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        None,
    );
    fixture
        .database
        .connection()
        .execute(
            "UPDATE agent_message SET status = 'streaming' WHERE external_id = ?1",
            params![streaming_child.child_assistant_id],
        )
        .expect("force streaming");

    // 3. 已完成的子 agent，但仍有 running 输入项
    let running_input_child = fixture.spawn(&parent, AgentRole::Explorer, "running input");
    fixture.finish_child(
        &running_input_child,
        TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        None,
    );
    fixture
        .database
        .connection()
        .execute(
            "UPDATE agent_subagent_input SET status = 'running' WHERE agent_id = ?1",
            params![running_input_child.agent_id],
        )
        .expect("force running input");

    // 4. 完全终态的子 agent 不得进入扫描结果
    let done = fixture.spawn(&parent, AgentRole::Explorer, "done");
    fixture.finish_child(
        &done,
        TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Some(&report()),
    );

    let mut pairs = fixture
        .database
        .subagent_sessions_needing_recovery()
        .expect("scan");
    pairs.sort();
    let mut expected = vec![
        (parent.clone(), running.child_session_id),
        (parent.clone(), streaming_child.child_session_id),
        (parent, running_input_child.child_session_id),
    ];
    expected.sort();
    assert_eq!(pairs, expected);
    cleanup(fixture.root);
}

#[test]
fn recover_running_subagents_for_scopes_updates_and_preserves_queued_inputs() {
    let fixture = Fixture::new("recovery-scoped");
    let parent = fixture.parent();
    let target = fixture.spawn(&parent, AgentRole::Executor, "target");
    let untouched = fixture.spawn(&parent, AgentRole::Executor, "untouched");

    // 给 target 额外排队一条 queued 输入，恢复时必须保留 queued
    let queued = fixture
        .database
        .enqueue_input(
            fixture.workspace(),
            &parent,
            &target.agent_id,
            "dedupe-queued",
            None,
            None,
            &[PersistedInputItem::Text {
                text: "follow up".into(),
            }],
            false,
            true,
        )
        .expect("enqueue");

    assert_eq!(
        fixture
            .database
            .recover_running_subagents_for(&[])
            .expect("empty"),
        0
    );
    assert_eq!(
        fixture
            .database
            .recover_running_subagents_for(std::slice::from_ref(&target.child_session_id))
            .expect("recover target"),
        1
    );

    let records = fixture
        .database
        .list_subagents(fixture.workspace(), &parent)
        .expect("list");
    let target_rec = records
        .iter()
        .find(|r| r.agent_id == target.agent_id)
        .expect("target record");
    let untouched_rec = records
        .iter()
        .find(|r| r.agent_id == untouched.agent_id)
        .expect("untouched record");
    assert_eq!(target_rec.status, "cancelled");
    assert_eq!(untouched_rec.status, "running");

    let target_msgs = fixture
        .database
        .load_chat_session(fixture.workspace(), &target.child_session_id)
        .expect("load target")
        .expect("target msgs");
    assert_eq!(target_msgs[1].status, "interrupted");

    let untouched_msgs = fixture
        .database
        .load_chat_session(fixture.workspace(), &untouched.child_session_id)
        .expect("load untouched")
        .expect("untouched msgs");
    assert_eq!(untouched_msgs[1].status, "streaming");

    let spawn_input_status: String = fixture
        .database
        .connection()
        .query_row(
            "SELECT status FROM agent_subagent_input WHERE agent_id = ?1 AND position = 0",
            params![target.agent_id],
            |row| row.get(0),
        )
        .expect("spawn input");
    assert_eq!(spawn_input_status, "interrupted");

    let queued_input_status: String = fixture
        .database
        .connection()
        .query_row(
            "SELECT status FROM agent_subagent_input WHERE external_id = ?1",
            params![queued.submission_id],
            |row| row.get(0),
        )
        .expect("queued input");
    assert_eq!(queued_input_status, "queued");

    let untouched_input_status: String = fixture
        .database
        .connection()
        .query_row(
            "SELECT status FROM agent_subagent_input WHERE agent_id = ?1 AND position = 0",
            params![untouched.agent_id],
            |row| row.get(0),
        )
        .expect("untouched input");
    assert_eq!(untouched_input_status, "running");

    cleanup(fixture.root);
}

#[test]
fn dismiss_stale_pending_reports_marks_delivered_and_preserves_report_json() {
    let fixture = Fixture::new("dismiss-stale-reports");
    let orphan_parent = fixture.parent();
    let live_parent = fixture.parent();

    let orphan_child = fixture.spawn(&orphan_parent, AgentRole::Explorer, "orphan task");
    let live_child = fixture.spawn(&live_parent, AgentRole::Explorer, "live task");
    let legacy_child = fixture.spawn(&orphan_parent, AgentRole::Explorer, "legacy task");

    let payload = ReportPayload {
        title: "Orphan findings".into(),
        body: "verbatim report body".into(),
        files_changed: 1,
        changed_paths: vec!["src/main.rs".into()],
        duration_ms: Some(420),
    };
    fixture.finish_child(
        &orphan_child,
        TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Some(&payload),
    );
    fixture.finish_child(
        &live_child,
        TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Some(&payload),
    );
    // 模拟未写入 agent_subagent_report 的历史 legacy report_json 行
    fixture
        .database
        .connection()
        .execute(
            r#"UPDATE agent_subagent
               SET status = 'completed', report_json = ?1, report_delivered = 0
               WHERE external_id = ?2"#,
            params![r#"{"agent_id":"legacy","title":"Legacy","body":"legacy body","role":"explorer","status":"completed","files_changed":0,"changed_paths":[],"duration_ms":10,"delivered_at_ms":1}"#, legacy_child.agent_id],
        )
        .expect("seed legacy report");

    let parents = fixture
        .database
        .parent_sessions_with_pending_reports()
        .expect("parents");
    assert!(parents.contains(&orphan_parent));
    assert!(parents.contains(&live_parent));

    let dismissed = fixture
        .database
        .dismiss_stale_pending_reports_for_parents(std::slice::from_ref(&orphan_parent))
        .expect("dismiss");
    assert_eq!(dismissed, 2);

    // 幂等：重复调用返回 0
    assert_eq!(
        fixture
            .database
            .dismiss_stale_pending_reports_for_parents(std::slice::from_ref(&orphan_parent))
            .expect("idempotent"),
        0
    );

    // 孤儿父会话不再有任何未投递报告；未处理的 live_parent 保持不动
    assert!(
        fixture
            .database
            .pending_reports(fixture.workspace(), &orphan_parent)
            .expect("orphan pending")
            .is_empty()
    );
    assert_eq!(
        fixture
            .database
            .pending_reports(fixture.workspace(), &live_parent)
            .expect("live pending")
            .len(),
        1
    );

    // report_json 原文必须完整保留且 report_delivered = true
    let orphan_records = fixture
        .database
        .list_subagents(fixture.workspace(), &orphan_parent)
        .expect("list orphan");
    let orphan_rec = orphan_records
        .iter()
        .find(|r| r.agent_id == orphan_child.agent_id)
        .expect("orphan record");
    assert!(orphan_rec.report_delivered);
    assert!(
        orphan_rec
            .report_json
            .as_deref()
            .is_some_and(|json| json.contains("verbatim report body"))
    );
    let stored_report: String = fixture
        .database
        .connection()
        .query_row(
            "SELECT report_json FROM agent_subagent_report WHERE agent_id = ?1",
            params![orphan_child.agent_id],
            |row| row.get(0),
        )
        .expect("stored report_json");
    assert!(stored_report.contains("verbatim report body"));

    cleanup(fixture.root);
}
