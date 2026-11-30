//! `close_idle_subagent` 完结未投递旧报告回归测试。

use super::*;

#[test]
fn close_idle_subagent_dismisses_pending_reports_while_preserving_report_json() {
    let fixture = Fixture::new("close-dismisses-pending-report");
    let parent = fixture.parent();
    let closed_agent = fixture.spawn(&parent, AgentRole::Explorer, "read line 6");
    let sibling_agent = fixture.spawn(&parent, AgentRole::Explorer, "sibling task");

    let closed_report = ReportPayload {
        title: "Read line 6".into(),
        body: "line 6: - delta".into(),
        files_changed: 0,
        changed_paths: Vec::new(),
        duration_ms: Some(300),
    };
    let sibling_report = ReportPayload {
        title: "Sibling".into(),
        body: "sibling ok".into(),
        files_changed: 0,
        changed_paths: Vec::new(),
        duration_ms: Some(200),
    };

    fixture.finish_child(
        &closed_agent,
        TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Some(&closed_report),
    );
    fixture.finish_child(
        &sibling_agent,
        TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Some(&sibling_report),
    );

    let before = fixture
        .database
        .pending_reports(fixture.workspace(), &parent)
        .expect("pending before close");
    assert_eq!(before.len(), 2);

    fixture
        .database
        .close_idle_subagent(fixture.workspace(), &parent, &closed_agent.agent_id)
        .expect("close idle subagent");

    // 已关闭子代理的未投递报告不得再留在 pending_reports，兄弟子代理报告保持不受影响。
    let after = fixture
        .database
        .pending_reports(fixture.workspace(), &parent)
        .expect("pending after close");
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].agent_id, sibling_agent.agent_id);

    // 历史 report_json 原文必须完整保留供 UI 查阅。
    let stored_report: String = fixture
        .database
        .connection()
        .query_row(
            "SELECT report_json FROM agent_subagent_report WHERE agent_id = ?1",
            params![closed_agent.agent_id],
            |row| row.get(0),
        )
        .expect("stored report_json");
    assert!(stored_report.contains("line 6: - delta"));
    cleanup(fixture.root);
}
