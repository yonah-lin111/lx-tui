//! 单元测试；仅测试构建编译。
use super::*;

#[test]
fn renders_single_subagent_report_with_escaped_attributes() {
    let xml = render_single_background_result(&BackgroundResultEntry {
        kind: BackgroundResultKind::Subagent,
        id: "sub-1".into(),
        state: "completed".into(),
        description: "Inspect \"A & B\" <module>\nline2".into(),
        meta: vec![("role".into(), "explorer".into())],
        body: "Found 3 callers.".into(),
    });
    assert_eq!(
        xml,
        "<background-result kind=\"subagent\" id=\"sub-1\" state=\"completed\" role=\"explorer\" description=\"Inspect &quot;A &amp; B&quot; &lt;module&gt; line2\">\nFound 3 callers.\n</background-result>"
    );
}

#[test]
fn renders_mixed_batch_with_still_running_summary() {
    let batch = render_background_results(
        &[
            BackgroundResultEntry {
                kind: BackgroundResultKind::Subagent,
                id: "sub-1".into(),
                state: "completed".into(),
                description: "Explore code".into(),
                meta: vec![("role".into(), "explorer".into())],
                body: "Done.".into(),
            },
            BackgroundResultEntry {
                kind: BackgroundResultKind::Shell,
                id: "sh_7".into(),
                state: "completed".into(),
                description: "cargo test".into(),
                meta: vec![
                    ("exit_code".into(), "0".into()),
                    ("duration".into(), format_duration_attr(14_200)),
                ],
                body: "test result: ok.".into(),
            },
        ],
        &[StillRunningItem {
            kind: BackgroundResultKind::External,
            summary: "ext-2 (codex): Audit migrations".into(),
        }],
    );
    assert!(batch.contains("<background-result kind=\"subagent\" id=\"sub-1\""));
    assert!(batch.contains(
            "<background-result kind=\"shell\" id=\"sh_7\" state=\"completed\" exit_code=\"0\" duration=\"14.2s\" command=\"cargo test\">"
        ));
    assert!(
        batch.contains(
            "Background work still running:\n- external: ext-2 (codex): Audit migrations"
        )
    );
    assert!(!batch.contains("wait_agent"));
}

#[test]
fn empty_body_falls_back_by_kind() {
    let sub = render_single_background_result(&BackgroundResultEntry {
        kind: BackgroundResultKind::Subagent,
        id: "sub-2".into(),
        state: "completed".into(),
        description: "Quick check".into(),
        meta: Vec::new(),
        body: "   ".into(),
    });
    assert!(sub.contains("Subagent completed without a text response."));

    let shell = render_single_background_result(&BackgroundResultEntry {
        kind: BackgroundResultKind::Shell,
        id: "sh_9".into(),
        state: "completed".into(),
        description: "true".into(),
        meta: Vec::new(),
        body: String::new(),
    });
    assert!(shell.contains("(no output)"));
}
