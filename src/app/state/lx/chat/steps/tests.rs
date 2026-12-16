//! 步骤视图与工具状态的纯数据测试（无 IO、无时间依赖）。

use super::*;
use crate::chat::events::MAX_SUMMARY_CHARS;

fn text(content: &str) -> ChatPartView {
    ChatPartView {
        kind: PartKind::Text,
        content: content.into(),
        provider_metadata_json: None,
        started_at_ms: None,
        ended_at_ms: None,
        completed_at_ms: None,
    }
}

fn reasoning(content: &str) -> ChatPartView {
    ChatPartView {
        kind: PartKind::Reasoning,
        content: content.into(),
        ..text("")
    }
}

fn assistant() -> ChatMessageView {
    ChatMessageView {
        sequence: 0,
        id: "a".into(),
        role: "assistant".into(),
        status: "streaming".into(),
        turn_index: 0,
        kind: "chat".into(),
        shell: None,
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

#[test]
fn positions_increment_per_new_step_and_stay_stable_on_merge() {
    let mut message = assistant();
    assert_eq!(message.next_position(), 0);
    assert_eq!(message.push_part(text("a")), 0);
    assert_eq!(message.push_part(reasoning("r")), 1);
    assert_eq!(message.push_tool(ToolCallView::new("c1", "read", 0)), 2);
    assert_eq!(message.push_part(text("b")), 3);
    assert_eq!(
        message
            .steps
            .iter()
            .map(AssistantStepView::position)
            .collect::<Vec<_>>(),
        vec![0, 1, 2, 3]
    );
    assert_eq!(message.max_position(), Some(3));
    assert_eq!(message.next_position(), 4);
}

#[test]
fn iterator_helpers_skip_tools_and_keep_order() {
    let mut message = assistant();
    message.push_part(reasoning("想"));
    message.push_part(text("答"));
    message.push_tool(ToolCallView::new("c1", "read", 0));
    message.push_part(text("续"));

    assert_eq!(message.parts().count(), 3);
    assert_eq!(message.text_parts().count(), 2);
    assert_eq!(message.reasoning_parts().count(), 1);
    assert_eq!(message.tools().count(), 1);
    assert_eq!(message.text(), "答续");
    assert!(message.tool("c1").is_some());
    assert!(message.tool("missing").is_none());
    assert!(
        message
            .step_at(2)
            .and_then(AssistantStepView::tool)
            .is_some()
    );
    assert!(message.step_at(9).is_none());
}

#[test]
fn open_reasoning_tracks_only_unfinished_tail() {
    let mut message = assistant();
    message.push_part(text("正文"));
    assert!(message.open_reasoning_mut().is_none(), "正文不是思考块");

    message.push_part(reasoning("想"));
    assert!(message.open_reasoning_mut().is_some());

    if let Some(part) = message.open_reasoning_mut() {
        part.completed_at_ms = Some(1);
    }
    assert!(message.open_reasoning_mut().is_none(), "已完成的不再开放");

    message.push_tool(ToolCallView::new("c1", "read", 0));
    assert!(message.open_reasoning_mut().is_none(), "尾部不是思考块");
}

#[test]
fn tool_status_terminal_classification_and_stored_mapping() {
    for status in [
        ToolStatus::Completed,
        ToolStatus::Failed,
        ToolStatus::Cancelled,
        ToolStatus::Interrupted,
    ] {
        assert!(status.is_terminal(), "{status:?}");
        assert!(!status.is_open(), "{status:?}");
    }
    for status in [
        ToolStatus::InputStreaming,
        ToolStatus::Pending,
        ToolStatus::Running,
    ] {
        assert!(status.is_open(), "{status:?}");
        assert!(!status.is_terminal(), "{status:?}");
    }
    assert_eq!(
        ToolStatus::from_stored("pending"),
        Some(ToolStatus::Pending)
    );
    assert_eq!(
        ToolStatus::from_stored("interrupted"),
        Some(ToolStatus::Interrupted)
    );
    assert_eq!(ToolStatus::from_stored("input_streaming"), None);
    assert_eq!(ToolStatus::from_stored("weird"), None);
}

#[test]
fn summary_extracts_path_and_read_range_only() {
    let summary = ToolSummary::from_arguments(r#"{"path":"src/a.rs","offset":10,"limit":5}"#);
    assert_eq!(summary.path.as_deref(), Some("src/a.rs"));
    assert_eq!(summary.range, Some((10, 14)));

    // 单边参数推不出闭区间：区间以结果体为准，参数侧只是兜底。
    let offset_only = ToolSummary::from_arguments(r#"{"path":"src/b.rs","offset":7}"#);
    assert_eq!(
        offset_only.range, None,
        "只有 offset 不推导区间（旧实现会塌成 (7,7)）"
    );

    let limit_only = ToolSummary::from_arguments(r#"{"path":"src/c.rs","limit":29}"#);
    assert_eq!(limit_only.range, None, "只有 limit 同样不推导区间");

    let zero_limit = ToolSummary::from_arguments(r#"{"path":"src/d.rs","offset":3,"limit":0}"#);
    assert_eq!(zero_limit.range, None, "limit 为 0 时没有区间");

    let no_range = ToolSummary::from_arguments(r#"{"path":"src/e.rs"}"#);
    assert_eq!(no_range.range, None);

    let invalid = ToolSummary::from_arguments("{not json");
    assert_eq!(invalid, ToolSummary::default());
}

#[test]
fn summary_path_is_truncated_to_max_chars() {
    let long = "x".repeat(MAX_SUMMARY_CHARS + 40);
    let summary = ToolSummary::from_arguments(&format!(r#"{{"path":"{long}"}}"#));
    let path = summary.path.expect("path");
    assert_eq!(path.chars().count(), MAX_SUMMARY_CHARS);
}

#[test]
fn accept_arguments_marks_pending_or_reports_invalid() {
    let mut call = ToolCallView::new("c1", "read", 0);
    assert_eq!(call.status, ToolStatus::InputStreaming);
    assert!(call.accept_arguments(r#"{"path":"a"}"#.into()));
    assert_eq!(call.status, ToolStatus::Pending);
    assert_eq!(
        call.summary.and_then(|summary| summary.path).as_deref(),
        Some("a")
    );

    for bad in ["{半截", "[1,2,3]", "null", "42", ""] {
        let mut broken = ToolCallView::new("c2", "read", 1);
        broken.arguments_json = bad.into();
        assert!(!broken.accept_arguments(bad.into()), "{bad}");
        assert_eq!(broken.arguments_json, "{}", "{bad} 必须立即归一为 {{}}");
        assert_eq!(broken.status, ToolStatus::InputStreaming);
        broken.fail("bad");
        assert_eq!(broken.status, ToolStatus::Failed);
        assert_eq!(broken.error.as_deref(), Some("bad"));
    }
}

#[test]
fn mcp_call_has_identity_detail_before_arguments_arrive() {
    let call = ToolCallView::new("c-mcp", "mcp__github__create_issue", 0);
    let Some(crate::app::state::ToolDetailView::Mcp(view)) = call.detail.as_deref() else {
        panic!("MCP 调用必须在流式早期就带身份详情");
    };
    assert_eq!(view.server, "github");
    assert_eq!(view.tool, "create_issue");
    assert_eq!(view.duration_ms, None);
}

#[test]
fn resource_call_has_identity_detail_before_arguments_arrive() {
    let call = ToolCallView::new("c-resource", "read_resource", 0);
    let Some(crate::app::state::ToolDetailView::Mcp(view)) = call.detail.as_deref() else {
        panic!("resources 桥接工具也必须有身份详情");
    };
    assert_eq!(view.server, "all servers");
    assert_eq!(view.tool, "read_resource");
}

#[test]
fn image_result_clears_argument_derived_range() {
    let summary = ToolSummary::from_arguments(r#"{"path":"a.png","offset":12,"limit":29}"#);
    assert_eq!(summary.range, Some((12, 40)));
    let result = ToolSummary {
        path: Some("a.png".into()),
        read_kind: Some(crate::chat::tools::ReadKind::Image),
        ..ToolSummary::default()
    };
    let merged = summary.absorb_summary(&result);
    assert_eq!(merged.range, None, "图片结果必须清掉参数推测区间");
    assert_eq!(merged.read_lines, None);
}

#[test]
fn relativize_project_path_strips_current_project_prefix_and_keeps_external_paths() {
    let root = std::path::Path::new("/Users/yonah/projects/agent/lx-tui");
    assert_eq!(
        relativize_project_path(
            "/Users/yonah/projects/agent/lx-tui/.worktrees/tool-message-tree",
            root
        ),
        ".worktrees/tool-message-tree"
    );
    assert_eq!(
        relativize_project_path(
            "/Users/yonah/projects/agent/lx-tui/.worktrees/tool-message-tree/AGENTS.md",
            root
        ),
        ".worktrees/tool-message-tree/AGENTS.md"
    );
    assert_eq!(
        relativize_project_path("/Users/yonah/projects/agent/lx-tui", root),
        "."
    );
    assert_eq!(
        relativize_project_path("/Users/yonah/Desktop/lx_tool_demo.txt", root),
        "/Users/yonah/Desktop/lx_tool_demo.txt"
    );
    assert_eq!(relativize_project_path("src/main.rs", root), "src/main.rs");
    assert_eq!(
        relativize_project_path("./src/main.rs", root),
        "src/main.rs"
    );
    assert_eq!(relativize_project_path("./", root), ".");

    // 当项目根从 worktree 子目录切换为主仓库根时，rebuild_paths 从原始 JSON 恢复并重算。
    let mut call = ToolCallView {
        call_id: "c-wt".into(),
        name: "read".into(),
        position: 0,
        arguments_json:
            r#"{"path":"/Users/yonah/projects/agent/lx-tui/.worktrees/tool-message-tree/AGENTS.md"}"#
                .into(),
        status: ToolStatus::Completed,
        summary: Some(Box::new(ToolSummary {
            path: Some(
                "/Users/yonah/projects/agent/lx-tui/.worktrees/tool-message-tree/AGENTS.md".into(),
            ),
            ..ToolSummary::default()
        })),
        error: None,
        result_json: None,
        detail: None,
        model_output: None,
    };
    let wt =
        std::path::Path::new("/Users/yonah/projects/agent/lx-tui/.worktrees/tool-message-tree");
    assert!(call.relativize_paths(wt));
    assert_eq!(
        call.summary.as_ref().and_then(|s| s.path.as_deref()),
        Some("AGENTS.md")
    );
    assert!(call.rebuild_paths(root));
    assert_eq!(
        call.summary.as_ref().and_then(|s| s.path.as_deref()),
        Some(".worktrees/tool-message-tree/AGENTS.md")
    );
}

#[test]
fn user_history_reference_paths_extracts_attachments_and_mentions_from_user_messages_only() {
    let mut chat = super::super::LxChat::new();

    // 1. 用户消息 1：包含附件 main.rs 与正文 @src/lib.rs
    let mut msg1 = assistant();
    msg1.role = "user".into();
    msg1.attachments
        .push(crate::db::chat::MessageAttachmentMeta {
            id: "att1".into(),
            position: 0,
            kind: crate::db::chat::MessageAttachmentKind::File,
            label: "src/main.rs".into(),
            marker_start: None,
            marker_end: None,
            source_path: Some("src/main.rs".into()),
            mime: None,
            width: None,
            height: None,
        });
    msg1.steps.push(AssistantStepView::Part {
        position: 0,
        part: text("请查看 @src/lib.rs 和目录 @src/ui/"),
    });
    chat.messages.push(msg1);

    // 2. Assistant 消息：包含 @src/ignored.rs，应被忽略
    let mut msg2 = assistant();
    msg2.role = "assistant".into();
    msg2.steps.push(AssistantStepView::Part {
        position: 0,
        part: text("我已经修改了 @src/ignored.rs"),
    });
    chat.messages.push(msg2);

    // 3. 用户消息 2：包含 @docs/readme.md
    let mut msg3 = assistant();
    msg3.role = "user".into();
    msg3.steps.push(AssistantStepView::Part {
        position: 0,
        part: text("再看 @docs/readme.md 以及已有的 @src/main.rs"),
    });
    chat.messages.push(msg3);

    let paths = chat.user_history_reference_paths();
    assert_eq!(
        paths,
        vec![
            ("docs/readme.md".to_string(), false),
            ("src/main.rs".to_string(), false),
            ("src/lib.rs".to_string(), false),
            ("src/ui".to_string(), true),
        ]
    );
}

#[test]
fn display_step_indices_places_auto_cd_before_parent_tool_call() {
    let mut message = assistant();
    message.push_part(text("准备写入"));
    message.push_tool(ToolCallView::new("call_w", "write", 0));
    message.push_tool_at(
        2,
        ToolCallView::new("auto-cd:call_w", "change_directory", 2),
    );
    message.push_part(text("写完了"));

    let ordered: Vec<&str> = message
        .display_step_indices()
        .into_iter()
        .map(|idx| match &message.steps[idx] {
            AssistantStepView::Part { part, .. } => part.content.as_str(),
            AssistantStepView::Tool { call, .. } => call.call_id.as_str(),
            AssistantStepView::Hook { .. } => "hook",
            AssistantStepView::ContextInjection { .. } => "context_injection",
        })
        .collect();
    assert_eq!(
        ordered,
        vec!["准备写入", "auto-cd:call_w", "call_w", "写完了"]
    );
}

#[test]
fn visible_tool_hooks_sort_by_phase_and_position_and_detect_anomalies() {
    use crate::app::state::HookEventView;
    use crate::chat::hooks::{HookHandlerType, HookRunStatus};
    use crate::config::hooks::{HookEventName, HookSource};

    let make_hook = |id: &str,
                     event_name: HookEventName,
                     status: HookRunStatus,
                     visible: bool,
                     tool_call_id: Option<&str>| HookEventView {
        id: id.into(),
        sequence: 0,
        event_name,
        event_label: event_name.pascal_name().into(),
        handler_type: HookHandlerType::Command,
        source: HookSource::Repo,
        source_label: "repo".into(),
        status,
        status_message: None,
        summary_text: id.into(),
        executed_content: id.into(),
        entries: Vec::new(),
        has_injected_context: false,
        visible,
        duration_ms: 10,
        created_at_ms: 1_000,
        message_id: Some("a".into()),
        step_position: None,
        target_summary: None,
        trigger_detail: None,
        tool_call_id: tool_call_id.map(str::to_string),
    };

    let mut message = assistant();
    message.push_tool(ToolCallView::new("call-1", "read", 0));
    message.upsert_hook(
        1,
        make_hook(
            "post-1",
            HookEventName::PostToolUse,
            HookRunStatus::Completed,
            true,
            Some("call-1"),
        ),
    );
    message.upsert_hook(
        2,
        make_hook(
            "perm-1",
            HookEventName::PermissionRequest,
            HookRunStatus::Completed,
            true,
            Some("call-1"),
        ),
    );
    message.upsert_hook(
        3,
        make_hook(
            "pre-hidden",
            HookEventName::PreToolUse,
            HookRunStatus::Blocked,
            false,
            Some("call-1"),
        ),
    );
    message.upsert_hook(
        4,
        make_hook(
            "pre-1",
            HookEventName::PreToolUse,
            HookRunStatus::Completed,
            true,
            Some("call-1"),
        ),
    );
    message.upsert_hook(
        5,
        make_hook(
            "orphan",
            HookEventName::PreToolUse,
            HookRunStatus::Blocked,
            true,
            Some("missing-call"),
        ),
    );

    let ordered_ids: Vec<&str> = message
        .visible_tool_hooks("call-1")
        .into_iter()
        .map(|h| h.id.as_str())
        .collect();
    assert_eq!(ordered_ids, vec!["pre-1", "perm-1", "post-1"]);
    assert!(!message.has_anomalous_tool_hooks("call-1"));
    assert!(message.visible_tool_hooks("").is_empty());

    let pre_hook = message.visible_tool_hooks("call-1")[0].clone();
    let orphan_hook = make_hook(
        "orphan-2",
        HookEventName::PreToolUse,
        HookRunStatus::Completed,
        true,
        Some("missing-call"),
    );
    assert!(message.is_attached_tool_hook(&pre_hook));
    assert!(!message.is_attached_tool_hook(&orphan_hook));

    message.upsert_hook(
        6,
        make_hook(
            "post-fail",
            HookEventName::PostToolUse,
            HookRunStatus::Failed,
            true,
            Some("call-1"),
        ),
    );
    assert!(message.has_anomalous_tool_hooks("call-1"));
}
