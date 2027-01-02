use super::*;
use crate::app::state::{
    ChatPartView, CommandView, LxChat, LxCompact, McpDetailView, ProcessStateView, ToolSummary,
};
use crate::ui::main_content::lx::grid::CONTINUATION;
use unicode_width::UnicodeWidthStr;

fn scan_group(
    source: HistorySource<'_>,
    message_index: usize,
    message: &ChatMessageView,
    start: usize,
) -> Option<SummaryGroup> {
    scan_group_in_range(
        source,
        message_index,
        message,
        start,
        0,
        message.steps.len(),
    )
}

fn make_part(
    kind: PartKind,
    started_at_ms: Option<i64>,
    ended_at_ms: Option<i64>,
    completed_at_ms: Option<i64>,
) -> AssistantStepView {
    AssistantStepView::Part {
        position: 0,
        part: ChatPartView {
            kind,
            content: "step".into(),
            provider_metadata_json: None,
            started_at_ms,
            ended_at_ms,
            completed_at_ms,
        },
    }
}

fn thought_done(duration_ms: i64) -> AssistantStepView {
    make_part(
        PartKind::Reasoning,
        Some(1_000),
        Some(1_000 + duration_ms),
        Some(1_000 + duration_ms),
    )
}

fn thought_no_time() -> AssistantStepView {
    make_part(PartKind::Reasoning, None, None, Some(1_000))
}

fn thought_streaming() -> AssistantStepView {
    make_part(PartKind::Reasoning, Some(1_000), None, None)
}

fn text_step() -> AssistantStepView {
    make_part(PartKind::Text, None, None, Some(1_000))
}

fn tool_step(call_id: &str, name: &str, status: ToolStatus) -> AssistantStepView {
    AssistantStepView::Tool {
        position: 0,
        call: ToolCallView {
            call_id: call_id.into(),
            name: name.into(),
            position: 0,
            arguments_json: "{}".into(),
            status,
            summary: Some(Box::new(ToolSummary::default())),
            error: None,
            result_json: None,
            detail: None,
            model_output: None,
        },
    }
}

fn mcp_step(
    call_id: &str,
    qualified_name: &str,
    server: &str,
    status: ToolStatus,
) -> AssistantStepView {
    AssistantStepView::Tool {
        position: 0,
        call: ToolCallView {
            call_id: call_id.into(),
            name: qualified_name.into(),
            position: 0,
            arguments_json: "{}".into(),
            status,
            summary: None,
            error: None,
            result_json: None,
            detail: Some(Box::new(ToolDetailView::Mcp(McpDetailView {
                server: server.into(),
                tool: "tool".into(),
                summary: None,
                arguments: Vec::new(),
                arguments_more: 0,
                result: Vec::new(),
                result_more: 0,
                result_truncated: false,
                images: Vec::new(),
                images_omitted: 0,
                duration_ms: None,
            }))),
            model_output: None,
        },
    }
}

fn running_bg_shell_step(call_id: &str) -> AssistantStepView {
    AssistantStepView::Tool {
        position: 0,
        call: ToolCallView {
            call_id: call_id.into(),
            name: "exec_command".into(),
            position: 0,
            arguments_json: "{}".into(),
            status: ToolStatus::Completed,
            summary: None,
            error: None,
            result_json: None,
            detail: Some(Box::new(ToolDetailView::Command(CommandView {
                process_session_id: Some(7),
                command: "sleep 10".into(),
                cwd: "/tmp".into(),
                tty: false,
                state: ProcessStateView::Running,
                duration_ms: None,
                output_preview: Vec::new(),
                truncated: false,
                dropped_bytes: 0,
                output_tail: String::new(),
                started_at_ms: Some(1_000),
                ended_at_ms: None,
            }))),
            model_output: None,
        },
    }
}

fn make_message(
    id: &str,
    role: &str,
    status: &str,
    steps: Vec<AssistantStepView>,
) -> ChatMessageView {
    ChatMessageView {
        sequence: 0,
        id: id.into(),
        role: role.into(),
        status: status.into(),
        turn_index: 0,
        kind: "chat".into(),
        shell: None,
        steps,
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

fn call_named(name: &str) -> ToolCallView {
    ToolCallView {
        call_id: "c1".into(),
        name: name.into(),
        position: 0,
        arguments_json: "{}".into(),
        status: ToolStatus::Completed,
        summary: None,
        error: None,
        result_json: None,
        detail: None,
        model_output: None,
    }
}

#[test]
fn is_collapsible_tool_matches_inclusion_and_exclusion_lists() {
    for collapsible in [
        "read",
        "search",
        "glob",
        "web_search",
        "curr_time",
        "exec_command",
        "write_stdin",
        "inspect_command",
        "change_directory",
        "list_agents",
        "close_agent",
        "interrupt_agent",
        "cancel_agent_input",
        "mcp__codegraph__codegraph_explore",
        "list_resources",
        "list_resource_templates",
        "read_resource",
        "custom_unknown_tool",
    ] {
        assert!(
            is_collapsible_tool(&call_named(collapsible)),
            "{collapsible} should be collapsible"
        );
    }

    for collapsible in ["edit", "apply_patch", "write"] {
        assert!(
            is_collapsible_tool(&call_named(collapsible)),
            "{collapsible} should be collapsible in unified summary"
        );
    }

    for non_collapsible in [
        "ask",
        "ask_async",
        "update_todo",
        "enter_plan",
        "request_build",
        "spawn_agent",
        "send_input",
        "resume_agent",
        "hybrid_agent",
    ] {
        assert!(
            !is_collapsible_tool(&call_named(non_collapsible)),
            "{non_collapsible} should NOT be collapsible"
        );
    }
}

#[test]
fn scan_group_handles_single_mixed_leading_and_trailing_thoughts() {
    let mut chat = LxChat::new();
    let compact = LxCompact::default();

    // 用户消息不折叠
    chat.messages = vec![make_message("u1", "user", "complete", vec![text_step()])];
    assert_eq!(
        scan_group(
            HistorySource::from_chat(&chat, &compact),
            0,
            &chat.messages[0],
            0
        ),
        None
    );

    // 单个可折叠工具
    chat.messages = vec![make_message(
        "m1",
        "assistant",
        "complete",
        vec![tool_step("c1", "exec_command", ToolStatus::Completed)],
    )];
    assert_eq!(
        scan_group(
            HistorySource::from_chat(&chat, &compact),
            0,
            &chat.messages[0],
            0
        ),
        Some(SummaryGroup {
            start: 0,
            end: 1,
            anchor_step: 0,
            anchor_call_id: "c1".into(),
            expanded: false,
        })
    );

    // 前导思考 + 混合工具 + 中间思考 + 尾部思考（尾部思考直接入组）
    chat.messages = vec![make_message(
        "m2",
        "assistant",
        "complete",
        vec![
            thought_done(400),
            tool_step("c1", "read", ToolStatus::Completed),
            thought_done(200),
            tool_step("c2", "exec_command", ToolStatus::Completed),
            thought_done(500),
        ],
    )];
    assert_eq!(
        scan_group(
            HistorySource::from_chat(&chat, &compact),
            0,
            &chat.messages[0],
            0
        ),
        Some(SummaryGroup {
            start: 0,
            end: 5,
            anchor_step: 1,
            anchor_call_id: "c1".into(),
            expanded: false,
        })
    );
}

#[test]
fn scan_group_ignores_standalone_thoughts_and_breaks_on_non_collapsible_steps() {
    let mut chat = LxChat::new();
    let compact = LxCompact::default();

    // 独立思考（后无工具 / 后接 ask / 后接 Text）
    chat.messages = vec![make_message(
        "m1",
        "assistant",
        "complete",
        vec![
            thought_done(300),
            tool_step("a1", "ask", ToolStatus::Completed),
            thought_done(300),
            text_step(),
            thought_done(300),
        ],
    )];
    let source = HistorySource::from_chat(&chat, &compact);
    for idx in 0..chat.messages[0].steps.len() {
        assert_eq!(scan_group(source, 0, &chat.messages[0], idx), None);
    }

    // 在 ask / update_todo / spawn_agent / Text 处断开
    for breaker in [
        tool_step("b3", "ask", ToolStatus::Completed),
        tool_step("b4", "update_todo", ToolStatus::Completed),
        tool_step("b5", "spawn_agent", ToolStatus::Completed),
        AssistantStepView::Part {
            position: 1,
            part: ChatPartView {
                kind: PartKind::Text,
                content: "Key finding:\n- breaks group".into(),
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: Some(1),
                provider_metadata_json: None,
            },
        },
    ] {
        chat.messages = vec![make_message(
            "m2",
            "assistant",
            "complete",
            vec![
                tool_step("c1", "read", ToolStatus::Completed),
                breaker,
                tool_step("c2", "search", ToolStatus::Completed),
            ],
        )];
        let source = HistorySource::from_chat(&chat, &compact);
        assert_eq!(
            scan_group(source, 0, &chat.messages[0], 0),
            Some(SummaryGroup {
                start: 0,
                end: 1,
                anchor_step: 0,
                anchor_call_id: "c1".into(),
                expanded: false,
            })
        );
        assert_eq!(scan_group(source, 0, &chat.messages[0], 1), None);
        assert_eq!(
            scan_group(source, 0, &chat.messages[0], 2),
            Some(SummaryGroup {
                start: 2,
                end: 3,
                anchor_step: 2,
                anchor_call_id: "c2".into(),
                expanded: false,
            })
        );
    }
}

#[test]
fn scan_group_respects_manually_expanded_thought_unless_group_expanded() {
    let mut chat = LxChat::new();
    let compact = LxCompact::default();
    chat.messages = vec![make_message(
        "m1",
        "assistant",
        "complete",
        vec![
            thought_done(300),
            tool_step("c1", "exec_command", ToolStatus::Completed),
            thought_done(400),
            tool_step("c2", "read", ToolStatus::Completed),
        ],
    )];

    // 折叠态下，手动展开的前导思考留在组外
    chat.toggle_reasoning(0, 0);
    {
        let source = HistorySource::from_chat(&chat, &compact);
        assert_eq!(scan_group(source, 0, &chat.messages[0], 0), None);
        assert_eq!(
            scan_group(source, 0, &chat.messages[0], 1),
            Some(SummaryGroup {
                start: 1,
                end: 4,
                anchor_step: 1,
                anchor_call_id: "c1".into(),
                expanded: false,
            })
        );
    }

    // 折叠态下，手动展开的中间思考也会阻断向右吸收
    chat.toggle_reasoning(0, 0); // 还原 0
    chat.toggle_reasoning(0, 2); // 展开中间 2
    {
        let source = HistorySource::from_chat(&chat, &compact);
        assert_eq!(
            scan_group(source, 0, &chat.messages[0], 0),
            Some(SummaryGroup {
                start: 0,
                end: 2,
                anchor_step: 1,
                anchor_call_id: "c1".into(),
                expanded: false,
            })
        );
    }

    // 摘要组本身展开时，前导与中间已展开思考稳定保留在组内
    chat.toggle_reasoning(0, 0);
    assert!(chat.toggle_summary_group("m1", "c1"));
    {
        let source = HistorySource::from_chat(&chat, &compact);
        assert_eq!(
            scan_group(source, 0, &chat.messages[0], 0),
            Some(SummaryGroup {
                start: 0,
                end: 4,
                anchor_step: 1,
                anchor_call_id: "c1".into(),
                expanded: true,
            })
        );
    }
}

#[test]
fn mcp_server_name_extracts_detail_then_qualified_name_then_fallback() {
    let mut call = call_named("mcp__codegraph__codegraph_explore");
    assert_eq!(mcp_server_name(&call), "codegraph");

    call.detail = Some(Box::new(ToolDetailView::Mcp(McpDetailView {
        server: "  codebase-memory-mcp  ".into(),
        tool: "search".into(),
        summary: None,
        arguments: Vec::new(),
        arguments_more: 0,
        result: Vec::new(),
        result_more: 0,
        result_truncated: false,
        images: Vec::new(),
        images_omitted: 0,
        duration_ms: None,
    })));
    assert_eq!(mcp_server_name(&call), "codebase-memory-mcp");

    // 空白 detail.server 回退 split_qualified
    if let Some(ToolDetailView::Mcp(view)) = call.detail.as_deref_mut() {
        view.server = "   ".into();
    }
    assert_eq!(mcp_server_name(&call), "codegraph");

    // 无 detail 且无法 split_qualified 时兜底 "mcp"
    let resource_call = call_named("list_resources");
    assert_eq!(mcp_server_name(&resource_call), "mcp");
}

#[test]
fn build_segments_matches_claude_code_examples_and_statuses() {
    let mut chat = LxChat::new();
    let compact = LxCompact::default();

    // 1. Called codebase-memory-mcp, ran 1 shell command
    chat.messages = vec![make_message(
        "m1",
        "assistant",
        "complete",
        vec![
            mcp_step(
                "c1",
                "mcp__codebase-memory-mcp__search_graph",
                "codebase-memory-mcp",
                ToolStatus::Completed,
            ),
            tool_step("c2", "exec_command", ToolStatus::Completed),
        ],
    )];
    let segs = build_segments(
        HistorySource::from_chat(&chat, &compact),
        0,
        0,
        2,
        false,
        true,
    );
    assert_eq!(
        segs,
        vec![
            Segment::new("» ", style::muted()),
            Segment::new("1 command, 1 codebase-memory-mcp call", style::muted())
        ]
    );

    // 2. 1 thought, 1 command
    chat.messages = vec![make_message(
        "m2",
        "assistant",
        "complete",
        vec![
            thought_done(4_000),
            tool_step("c1", "exec_command", ToolStatus::Completed),
        ],
    )];
    let segs = build_segments(
        HistorySource::from_chat(&chat, &compact),
        0,
        0,
        2,
        false,
        true,
    );
    assert_eq!(
        segs,
        vec![
            Segment::new("» ", style::muted()),
            Segment::new("1 thought, 1 command", style::muted())
        ]
    );

    // 3. 2 thoughts, 3 commands · 1 failed (红)
    chat.messages = vec![make_message(
        "m3",
        "assistant",
        "complete",
        vec![
            tool_step("c1", "exec_command", ToolStatus::Failed),
            thought_done(320),
            tool_step("c2", "exec_command", ToolStatus::Completed),
            thought_done(581),
            tool_step("c3", "exec_command", ToolStatus::Completed),
        ],
    )];
    let segs = build_segments(
        HistorySource::from_chat(&chat, &compact),
        0,
        0,
        5,
        false,
        true,
    );
    assert_eq!(
        segs,
        vec![
            Segment::new("» ", style::muted()),
            Segment::new("2 thoughts, 3 commands", style::muted()),
            Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()),
            Segment::new("1 failed", style::agent_fail()),
        ]
    );

    // 4. 整组尚无已完成项时：仅显示首个运行项短状态词 + 省略号
    chat.messages = vec![make_message(
        "m4",
        "assistant",
        "streaming",
        vec![
            thought_streaming(),
            tool_step("c1", "read", ToolStatus::Running),
            running_bg_shell_step("c2"),
        ],
    )];
    // animated = false（如点击命中宽度计算）保持静态压暗前缀；animated = true 在帧 0 为亮粗前缀。
    let segs_static = build_segments(
        HistorySource::from_chat(&chat, &compact),
        0,
        0,
        3,
        true,
        false,
    );
    assert_eq!(
        segs_static,
        vec![
            Segment::new("« ", style::muted()),
            Segment::new("Thinking…", style::muted()),
        ]
    );
    let segs_anim = build_segments(
        HistorySource::from_chat(&chat, &compact),
        0,
        0,
        3,
        true,
        true,
    );
    assert_eq!(
        segs_anim,
        vec![
            Segment::new("« ", style::chat_step_mark_running_body()),
            Segment::new("Thinking…", style::muted()),
        ]
    );

    // 5. 多 MCP 保序聚合（仅 MCP 用 `(N)`）+ 非 MCP 系统工具直出名称不含 `(N)` + 三态后缀
    chat.messages = vec![make_message(
        "m5",
        "assistant",
        "complete",
        vec![
            thought_no_time(),
            tool_step("c1", "read", ToolStatus::Completed),
            tool_step("c2", "read", ToolStatus::Completed),
            tool_step("c3", "search", ToolStatus::Completed),
            tool_step("c4", "web_search", ToolStatus::Completed),
            tool_step("c5", "web_search", ToolStatus::Completed),
            mcp_step(
                "c6",
                "mcp__codegraph__explore",
                "codegraph",
                ToolStatus::Completed,
            ),
            mcp_step(
                "c7",
                "mcp__codebase-memory-mcp__query",
                "codebase-memory-mcp",
                ToolStatus::Interrupted,
            ),
            mcp_step(
                "c8",
                "mcp__codegraph__explore",
                "codegraph",
                ToolStatus::Completed,
            ),
            tool_step("c9", "write_stdin", ToolStatus::Cancelled),
            tool_step("c10", "curr_time", ToolStatus::Completed),
            tool_step("c11", "custom_tool", ToolStatus::Failed),
        ],
    )];
    let segs = build_segments(
        HistorySource::from_chat(&chat, &compact),
        0,
        0,
        12,
        false,
        true,
    );
    assert_eq!(
        segs,
        vec![
            Segment::new("» ", style::muted()),
            Segment::new(
                "1 thought, 2 reads, 1 search, 2 web searches, 1 command, 1 time check, 2 codegraph calls, 1 codebase-memory-mcp call, 1 custom_tool",
                style::muted()
            ),
            Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()),
            Segment::new("1 failed", style::agent_fail()),
            Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()),
            Segment::new("1 interrupted", style::agent_warn()),
            Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()),
            Segment::new("1 cancelled", style::muted()),
        ]
    );
}

#[test]
fn fit_single_line_and_header_row_cols_handle_narrow_widths_and_cjk() {
    let segs = vec![
        Segment::new("» ", style::muted()),
        Segment::new("Called 中文服务", style::muted()),
        Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()),
        Segment::new("1 failed", style::agent_fail()),
    ];

    // width == 0
    assert!(fit_single_line(segs.clone(), 0).is_empty());

    // width == 1
    assert_eq!(
        fit_single_line(segs.clone(), 1),
        vec![Segment::new("…", style::muted())]
    );

    // 单行退化裁切宽字符安全：`"» Called 中文"`（13 列），width = 12 只能留 `"» Called 中…"` (12)
    let fitted = fit_single_line(segs.clone(), 12);
    let text: String = fitted.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(text, "» Called 中…");
    assert!(text.width() <= 12);

    // width = 11（budget = 10），不切半个宽字符
    let fitted_11 = fit_single_line(segs, 11);
    let text_11: String = fitted_11.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(text_11, "» Called …");
    assert!(text_11.width() <= 11);

    // header_row_cols 校验（`"» Called 中文服务"` 共 17 列）：
    // width=0 为空，width=1 退化单行 `…`，width=12 自动折 2 行（不省略），width=80 单行 17 列。
    let mut chat = LxChat::new();
    let compact = LxCompact::default();
    chat.messages = vec![make_message(
        "m1",
        "assistant",
        "complete",
        vec![mcp_step(
            "c1",
            "mcp__zh__op",
            "中文服务",
            ToolStatus::Completed,
        )],
    )];
    let source = HistorySource::from_chat(&chat, &compact);
    assert_eq!(header_row_cols(source, 0, 0, 1, false, 0), Vec::new());
    assert_eq!(
        header_row_cols(source, 0, 0, 1, false, 1),
        vec![Some((0, 1))]
    );
    assert_eq!(
        header_row_cols(source, 0, 0, 1, false, 12),
        vec![Some((0, 12)), Some((2, 6))]
    );
    assert_eq!(
        header_row_cols(source, 0, 0, 1, false, 80),
        vec![Some((0, 17))]
    );
}

#[test]
fn wrap_summary_allows_up_to_three_lines_and_always_preserves_tail_statuses() {
    let prefix = Segment::new("» ", style::muted());

    // 1. 恰好 3 行以内：完整显示、无省略、第 2/3 行带 2 列悬挂缩进。
    let body_3 =
        "Thought for 4.0s, read 5 files, searched for 3 patterns, called codegraph 2 times";
    let tail_fail = vec![
        Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()),
        Segment::new("2 failed", style::agent_fail()),
    ];
    let lines_3 = wrap_summary(prefix.clone(), body_3, tail_fail.clone(), 44);
    let rendered_3: Vec<String> = lines_3
        .iter()
        .map(|l| {
            format!(
                "{}{}",
                " ".repeat(usize::from(l.indent)),
                l.segments
                    .iter()
                    .map(|s| s.text.as_str())
                    .collect::<String>()
            )
        })
        .collect();
    assert_eq!(
        rendered_3,
        vec![
            "» Thought for 4.0s, read 5 files, searched",
            "  for 3 patterns, called codegraph 2 times",
            "  · 2 failed",
        ]
    );
    assert!(
        !rendered_3.join("\n").contains('…'),
        "3 行内放得下时不得省略"
    );

    // 2. 超过 3 行且带 `2 failed`：严格 3 行，正文尾部截断补 `…`，`· 2 failed` 红色完整保留在末尾。
    let body_long = "Thought for 4.0s, read 5 files, searched for 3 patterns, called codegraph 2 times, called codebase-memory-mcp 4 times, ran 2 shell commands";
    let lines_long = wrap_summary(prefix.clone(), body_long, tail_fail, 44);
    assert_eq!(lines_long.len(), MAX_SUMMARY_LINES);
    for line in &lines_long {
        let cols = usize::from(line.indent) + segments_char_cols(&line.segments);
        assert!(cols <= 44, "单行超宽: {line:?}");
    }
    assert_eq!(lines_long[0].indent, 0);
    assert_eq!(lines_long[1].indent, 2);
    assert_eq!(lines_long[2].indent, 2);
    let last_text: String = lines_long[2]
        .segments
        .iter()
        .map(|s| s.text.as_str())
        .collect();
    assert!(
        last_text.ends_with("… · 2 failed"),
        "第 3 行必须以截断正文+完整失败后缀收尾：{last_text:?}"
    );
    assert_eq!(
        lines_long[2]
            .segments
            .last()
            .map(|s| (s.text.as_str(), s.style)),
        Some(("2 failed", style::agent_fail())),
        "失败后缀保持红色语义"
    );

    // 3. 超 3 行且同时存在 failed + interrupted + cancelled：全部异常后缀均完整保底在末尾。
    let tail_all = vec![
        Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()),
        Segment::new("1 failed", style::agent_fail()),
        Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()),
        Segment::new("2 interrupted", style::agent_warn()),
        Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()),
        Segment::new("1 cancelled", style::muted()),
    ];
    let lines_all = wrap_summary(prefix.clone(), body_long, tail_all, 56);
    assert_eq!(lines_all.len(), MAX_SUMMARY_LINES);
    let joined_all: String = lines_all
        .iter()
        .map(|l| {
            l.segments
                .iter()
                .map(|s| s.text.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined_all.ends_with("· 1 failed · 2 interrupted · 1 cancelled"),
        "全部异常后缀必须完整保底在末尾：{joined_all:?}"
    );

    // 4. 超过 3 行且无异常后缀：严格 3 行，末行以 `…` 收尾且运行中不出现 `……`。
    let body_running = format!("{body_long}…");
    let lines_no_tail = wrap_summary(prefix.clone(), &body_running, Vec::new(), 36);
    assert_eq!(lines_no_tail.len(), MAX_SUMMARY_LINES);
    let last_no_tail: String = lines_no_tail[2]
        .segments
        .iter()
        .map(|s| s.text.as_str())
        .collect();
    assert!(last_no_tail.ends_with('…'), "{last_no_tail:?}");
    assert!(
        !last_no_tail.ends_with("……"),
        "不得叠加双省略号：{last_no_tail:?}"
    );

    // 5. 极窄宽度（width = 0..=20）含多状态后缀与中文不越界、不 panic。
    let cjk_body = "Called 代码知识图谱服务 3 times, ran 2 shell commands";
    let fail_tail = vec![
        Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()),
        Segment::new("1 failed", style::agent_fail()),
    ];
    for width in 0u16..=20 {
        let lines = wrap_summary(prefix.clone(), cjk_body, fail_tail.clone(), width);
        assert!(lines.len() <= MAX_SUMMARY_LINES, "width={width}");
        for line in &lines {
            let cols = usize::from(line.indent) + segments_char_cols(&line.segments);
            assert!(cols <= usize::from(width), "width={width} line={line:?}");
            assert!(line.cols(width).is_some(), "width={width} 不得出现空白行");
        }
    }
}

#[test]
fn wrap_summary_narrow_three_statuses_keeps_body_prefix_and_all_statuses() {
    let prefix = Segment::new("» ", style::muted());
    let body = "Thought for 4.0s, read 5 files, ran 2 shell commands";
    let tail_all = vec![
        Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()),
        Segment::new("1 failed", style::agent_fail()),
        Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()),
        Segment::new("1 interrupted", style::agent_warn()),
        Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()),
        Segment::new("1 cancelled", style::muted()),
    ];

    // 窄分屏 width=27：3 个状态分占 3 行，但第 1 行左侧仍有 14 列空间，必须保留截断正文 + `…` + 全部 3 状态。
    let lines_27 = wrap_summary(prefix.clone(), body, tail_all.clone(), 27);
    assert_eq!(lines_27.len(), MAX_SUMMARY_LINES);
    let rendered_27: Vec<String> = lines_27
        .iter()
        .map(|l| {
            format!(
                "{}{}",
                " ".repeat(usize::from(l.indent)),
                l.segments
                    .iter()
                    .map(|s| s.text.as_str())
                    .collect::<String>()
            )
        })
        .collect();
    assert!(
        rendered_27[0].contains("Thought") && rendered_27[0].contains("… · 1 failed"),
        "第 1 行不得丢弃正文与省略号：{rendered_27:?}"
    );
    assert_eq!(rendered_27[1], "  · 1 interrupted");
    assert_eq!(rendered_27[2], "  · 1 cancelled");

    // 极窄 width=16（body_width=14，3*14=42 >= 40）：紧凑字符流保底保留全部三态后缀不静默丢失。
    let lines_16 = wrap_summary(prefix.clone(), body, tail_all, 16);
    assert_eq!(lines_16.len(), MAX_SUMMARY_LINES);
    let joined_16: String = lines_16
        .iter()
        .flat_map(|l| l.segments.iter().map(|s| s.text.as_str()))
        .collect();
    assert!(
        joined_16.contains("1 failed")
            && joined_16.contains("1 interrupted")
            && joined_16.contains("1 cancelled"),
        "width=16 紧凑保底应保留全部三态后缀：{joined_16:?}"
    );
}

#[test]
fn wrap_summary_width_three_with_cjk_and_combining_and_truncate_zwj_safety() {
    let prefix = Segment::new("» ", style::muted());
    // width=3 退化安全单行，不丢双宽字符也不产出纯零宽空行。
    let lines = wrap_summary(prefix, "a 中\u{0301}", Vec::new(), 3);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].cols(3), Some((0, 3)));
    let text: String = lines[0].segments.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(text, "» …");

    // 已放下时不强行追加 `…`，ZWJ 处截断不残留悬空 U+200D。
    assert_eq!(
        truncate_text_with_ellipsis("Read 1 file", 20),
        "Read 1 file"
    );
    let zwj_trunc = truncate_text_with_ellipsis("👨\u{200d}👩\u{200d}👧", 4);
    assert!(
        !zwj_trunc.contains('\u{200d}'),
        "截断后不得残留悬空 ZWJ：{zwj_trunc:?}"
    );
    assert_eq!(zwj_trunc, "👨…");
}

#[test]
fn draw_header_renders_grid_cells_and_advances_row_index() {
    let mut chat = LxChat::new();
    let compact = LxCompact::default();
    chat.messages = vec![make_message(
        "m1",
        "assistant",
        "complete",
        vec![tool_step("c1", "exec_command", ToolStatus::Failed)],
    )];
    let source = HistorySource::from_chat(&chat, &compact);
    let rect = Rect::new(2, 3, 40, 4);

    // 可见行绘制并推进 row_index
    let mut grid = Grid::new(Rect::new(0, 0, 50, 10));
    let mut row_index = 1;
    draw_header(&mut grid, rect, 0, &mut row_index, source, 0, 0, 1, false);
    assert_eq!(row_index, 2);

    let y = 4; // rect.y(3) + (1 - 0)
    let expected = "» 1 command · 1 failed";
    let mut actual = String::new();
    for dx in 0..expected.width() as u16 {
        let cell = grid.cell(rect.x + dx, y);
        if cell.ch != CONTINUATION {
            actual.push(cell.ch);
        }
    }
    assert_eq!(actual, expected);
    assert_eq!(grid.cell(rect.x, y).style, style::muted());
    assert_eq!(
        grid.cell(rect.x + "» 1 command · ".width() as u16, y).style,
        style::agent_fail()
    );
    // 行尾之后保持空白
    assert_eq!(grid.cell(rect.x + expected.width() as u16, y).ch, ' ');

    // 滚出视口时不写入但仍推进 row_index
    let mut grid_scrolled = Grid::new(Rect::new(0, 0, 50, 10));
    let mut row_index = 1;
    draw_header(
        &mut grid_scrolled,
        rect,
        5,
        &mut row_index,
        source,
        0,
        0,
        1,
        false,
    );
    assert_eq!(row_index, 2);
    assert_eq!(grid_scrolled.cell(rect.x, rect.y).ch, ' ');

    // width == 0 立即返回且不推进
    let mut row_index = 1;
    draw_header(
        &mut grid_scrolled,
        Rect::new(2, 3, 0, 4),
        0,
        &mut row_index,
        source,
        0,
        0,
        1,
        false,
    );
    assert_eq!(row_index, 1);
}

#[test]
fn summary_prefix_and_header_animate_running_chevron_with_constant_two_cols() {
    let ticks = text::agent::STEP_BREATH_TICKS;

    // 1. 纯前缀状态机：运行且 animating 时按 STEP_BREATH_TICKS 交替亮/暗且恒占 2 列。
    for frame in [0, ticks - 1, ticks * 2] {
        let col_bright = summary_prefix(false, true, frame, true);
        assert_eq!(col_bright, ("» ", style::chat_step_mark_running_body()));
        assert_eq!(col_bright.0.width(), 2);

        let exp_bright = summary_prefix(true, true, frame, true);
        assert_eq!(exp_bright, ("« ", style::chat_step_mark_running_body()));
        assert_eq!(exp_bright.0.width(), 2);
    }
    for frame in [ticks, ticks * 2 - 1] {
        let col_dim = summary_prefix(false, true, frame, true);
        assert_eq!(col_dim, ("» ", style::muted()));
        assert_eq!(col_dim.0.width(), 2);

        let exp_dim = summary_prefix(true, true, frame, true);
        assert_eq!(exp_dim, ("« ", style::muted()));
        assert_eq!(exp_dim.0.width(), 2);
    }

    // 动画冻结或完成后立即停在静态压暗 `» ` / `« `。
    for frame in [0, ticks] {
        assert_eq!(
            summary_prefix(false, true, frame, false),
            ("» ", style::muted())
        );
        assert_eq!(
            summary_prefix(true, true, frame, false),
            ("« ", style::muted())
        );
        assert_eq!(
            summary_prefix(false, false, frame, true),
            ("» ", style::muted())
        );
        assert_eq!(
            summary_prefix(true, false, frame, true),
            ("« ", style::muted())
        );
    }

    // 2. draw_header + header_cols 端到端校验列宽稳定与动画门控。
    let mut chat = LxChat::new();
    let compact = LxCompact::default();
    chat.messages = vec![make_message(
        "m1",
        "assistant",
        "streaming",
        vec![tool_step("c1", "exec_command", ToolStatus::Running)],
    )];
    let rect = Rect::new(0, 0, 50, 4);

    // 亮相（frame = 0）vs 暗相（frame = ticks）：折叠态 & 展开态正文起始列完全一致，hit 宽恒等。
    chat.loading_frame = 0;
    let src_bright = HistorySource::from_chat(&chat, &compact);
    let cols_bright = header_row_cols(src_bright, 0, 0, 1, false, rect.width);

    let mut grid_col_bright = Grid::new(rect);
    let mut r = 0;
    draw_header(
        &mut grid_col_bright,
        rect,
        0,
        &mut r,
        src_bright,
        0,
        0,
        1,
        false,
    );
    assert_eq!(grid_col_bright.cell(0, 0).ch, '»');
    assert_eq!(
        grid_col_bright.cell(0, 0).style,
        style::chat_step_mark_running_body()
    );
    assert_eq!(grid_col_bright.cell(2, 0).ch, 'R');

    chat.loading_frame = ticks;
    let src_dim = HistorySource::from_chat(&chat, &compact);
    let cols_dim = header_row_cols(src_dim, 0, 0, 1, false, rect.width);
    assert_eq!(cols_bright, cols_dim);

    let mut grid_col_dim = Grid::new(rect);
    let mut r = 0;
    draw_header(&mut grid_col_dim, rect, 0, &mut r, src_dim, 0, 0, 1, false);
    assert_eq!(grid_col_dim.cell(0, 0).ch, '»');
    assert_eq!(grid_col_dim.cell(0, 0).style, style::muted());
    assert_eq!(grid_col_dim.cell(2, 0).ch, 'R');

    let mut grid_exp_dim = Grid::new(rect);
    let mut r = 0;
    draw_header(&mut grid_exp_dim, rect, 0, &mut r, src_dim, 0, 0, 1, true);
    assert_eq!(grid_exp_dim.cell(0, 0).ch, '«');
    assert_eq!(grid_exp_dim.cell(0, 0).style, style::muted());
    assert_eq!(grid_exp_dim.cell(2, 0).ch, 'R');

    // 动画冻结（例如 ask 等待输入时 `source.animating = false`）在暗相帧下也必须回到静态压暗 `» ` / `« `。
    let mut src_frozen = src_dim;
    src_frozen.animating = false;
    let mut grid_frozen = Grid::new(rect);
    let mut r = 0;
    draw_header(
        &mut grid_frozen,
        rect,
        0,
        &mut r,
        src_frozen,
        0,
        0,
        1,
        false,
    );
    assert_eq!(grid_frozen.cell(0, 0).ch, '»');
    assert_eq!(grid_frozen.cell(0, 0).style, style::muted());
}

#[test]
fn scan_group_and_build_segments_bridge_whitespace_and_absorb_trailing_thought() {
    let mut chat = LxChat::new();
    let compact = LxCompact::default();
    let blank = make_part(PartKind::Text, None, None, None);
    let blank = match blank {
        AssistantStepView::Part { position, mut part } => {
            part.content = "\n   ".into();
            AssistantStepView::Part { position, part }
        }
        other => other,
    };

    chat.messages = vec![make_message(
        "m1",
        "assistant",
        "streaming",
        vec![
            tool_step("c1", "exec_command", ToolStatus::Completed),
            blank,
            thought_streaming(),
        ],
    )];
    let source = HistorySource::from_chat(&chat, &compact);
    assert_eq!(
        scan_group(source, 0, &chat.messages[0], 0),
        Some(SummaryGroup {
            start: 0,
            end: 3,
            anchor_step: 0,
            anchor_call_id: "c1".into(),
            expanded: false,
        })
    );
    let segs = build_segments(source, 0, 0, 3, false, true);
    assert_eq!(
        segs,
        vec![
            Segment::new("» ", style::chat_step_mark_running_body()),
            Segment::new("1 command…", style::muted()),
        ]
    );
}

#[test]
fn summary_line_counts_tool_and_inline_hooks_without_double_counting() {
    use crate::app::state::HookEventView;
    use crate::chat::hooks::{HookHandlerType, HookRunStatus};
    use crate::config::hooks::{HookEventName, HookSource};

    let make_hook = |id: &str,
                     pos: i64,
                     event_name: HookEventName,
                     status: HookRunStatus,
                     visible: bool,
                     tool_call_id: Option<&str>| AssistantStepView::Hook {
        position: pos,
        event: HookEventView {
            id: id.into(),
            sequence: pos,
            event_name,
            event_label: event_name.pascal_name().into(),
            handler_type: HookHandlerType::Command,
            source: HookSource::Repo,
            source_label: "repo".into(),
            status,
            status_message: None,
            summary_text: "ok".into(),
            executed_content: "ok".into(),
            entries: Vec::new(),
            has_injected_context: false,
            visible,
            duration_ms: 5,
            created_at_ms: 1_000,
            message_id: Some("m1".into()),
            step_position: Some(pos),
            target_summary: None,
            trigger_detail: None,
            tool_call_id: tool_call_id.map(str::to_string),
        },
    };

    let mut chat = LxChat::new();
    let compact = LxCompact::default();

    // 1. 单数 `· 1 hook`（1 个工具挂载 Hook）
    chat.messages = vec![make_message(
        "m1",
        "assistant",
        "complete",
        vec![
            tool_step("c1", "read", ToolStatus::Completed),
            make_hook(
                "h1",
                1,
                HookEventName::PreToolUse,
                HookRunStatus::Completed,
                true,
                Some("c1"),
            ),
        ],
    )];
    let segs1 = build_segments(
        HistorySource::from_chat(&chat, &compact),
        0,
        0,
        2,
        false,
        true,
    );
    assert_eq!(
        segs1,
        vec![
            Segment::new("» ", style::muted()),
            Segment::new("1 read · 1 hook", style::muted()),
        ]
    );

    // 2. 复数 `· 3 hooks`：1 个内联非工具 Hook + 2 个工具挂载 Hook（不重复计数）+ 1 个不可见 Hook
    chat.messages = vec![make_message(
        "m1",
        "assistant",
        "complete",
        vec![
            make_hook(
                "h_inline",
                0,
                HookEventName::SessionStart,
                HookRunStatus::Completed,
                true,
                None,
            ),
            tool_step("c1", "read", ToolStatus::Completed),
            make_hook(
                "h_pre",
                2,
                HookEventName::PreToolUse,
                HookRunStatus::Completed,
                true,
                Some("c1"),
            ),
            make_hook(
                "h_hidden",
                3,
                HookEventName::PostToolUse,
                HookRunStatus::Completed,
                false,
                Some("c1"),
            ),
            tool_step("c2", "exec_command", ToolStatus::Failed),
            make_hook(
                "h_post",
                5,
                HookEventName::PostToolUse,
                HookRunStatus::Completed,
                true,
                Some("c2"),
            ),
        ],
    )];
    let segs3 = build_segments(
        HistorySource::from_chat(&chat, &compact),
        0,
        0,
        6,
        false,
        true,
    );
    assert_eq!(
        segs3,
        vec![
            Segment::new("» ", style::muted()),
            Segment::new("1 read, 1 command · 3 hooks", style::muted()),
            Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()),
            Segment::new("1 failed", style::agent_fail()),
        ]
    );
}

#[test]
fn stable_monotonic_counts_never_jitter_with_running_args_and_include_b1_tools() {
    let mut chat = LxChat::new();
    let compact = LxCompact::default();

    // 1. 尚无完成项时：仅显示固定短状态词 `Reading…`，不因路径长度变化导致宽度跳动。
    let mut read_call = call_named("read");
    read_call.call_id = "c1".into();
    read_call.status = ToolStatus::Running;
    read_call.summary = Some(Box::new(ToolSummary {
        path: Some("src/ui/main_content/lx/selection.rs".into()),
        ..ToolSummary::default()
    }));
    chat.messages = vec![make_message(
        "m1",
        "assistant",
        "streaming",
        vec![AssistantStepView::Tool {
            position: 0,
            call: read_call.clone(),
        }],
    )];
    let segs = build_segments(
        HistorySource::from_chat(&chat, &compact),
        0,
        0,
        1,
        false,
        false,
    );
    assert_eq!(segs[1].text, "Reading…");

    // 2. 完成 1 项 + 新工具运行中：稳定显示已完成计数 + `…`，不拼动态参数预览。
    let mut read_done = read_call;
    read_done.status = ToolStatus::Completed;
    let mut running_search = call_named("search");
    running_search.call_id = "c2".into();
    running_search.status = ToolStatus::Running;
    running_search.summary = Some(Box::new(ToolSummary {
        pattern: Some("very_long_pattern_that_must_not_widen_title".into()),
        ..ToolSummary::default()
    }));
    chat.messages = vec![make_message(
        "m1",
        "assistant",
        "streaming",
        vec![
            AssistantStepView::Tool {
                position: 0,
                call: read_done,
            },
            AssistantStepView::Tool {
                position: 1,
                call: running_search,
            },
        ],
    )];
    let segs_mid = build_segments(
        HistorySource::from_chat(&chat, &compact),
        0,
        0,
        2,
        false,
        false,
    );
    assert_eq!(segs_mid[1].text, "1 read…");

    // 3. B1 新纳入工具 + inspect_command 归入 commands + 非 MCP 系统工具不使用 (N)
    chat.messages = vec![make_message(
        "m2",
        "assistant",
        "complete",
        vec![
            tool_step("c1", "inspect_command", ToolStatus::Completed),
            tool_step("c2", "change_directory", ToolStatus::Completed),
            tool_step("c3", "list_agents", ToolStatus::Completed),
            tool_step("c4", "list_agents", ToolStatus::Completed),
            mcp_step(
                "c5",
                "mcp__codegraph__explore",
                "codegraph",
                ToolStatus::Completed,
            ),
            mcp_step(
                "c6",
                "mcp__codegraph__explore",
                "codegraph",
                ToolStatus::Completed,
            ),
        ],
    )];
    let segs_b1 = build_segments(
        HistorySource::from_chat(&chat, &compact),
        0,
        0,
        6,
        false,
        false,
    );
    assert_eq!(
        segs_b1[1].text,
        "1 command, 2 codegraph calls, 1 change_directory, 2 list_agents"
    );
}

#[test]
fn skill_reads_count_separately_from_normal_reads_and_show_loading_skill() {
    let mut chat = LxChat::new();
    let compact = LxCompact::default();

    let make_skill_step = |id: &str, name: &str, status: ToolStatus| -> AssistantStepView {
        AssistantStepView::Tool {
            position: 0,
            call: ToolCallView {
                call_id: id.into(),
                name: "read".into(),
                position: 0,
                arguments_json: "{}".into(),
                status,
                summary: None,
                error: None,
                result_json: None,
                detail: Some(Box::new(ToolDetailView::Skill(
                    crate::app::state::SkillDetailView {
                        name: name.into(),
                        scope: "user".into(),
                        source: "system".into(),
                    },
                ))),
                model_output: None,
            },
        }
    };

    // 1. 混合 1 skill + 2 普通 reads -> "1 skill, 2 reads"
    chat.messages = vec![make_message(
        "m1",
        "assistant",
        "complete",
        vec![
            make_skill_step("s1", "lx-grill", ToolStatus::Completed),
            tool_step("r1", "read", ToolStatus::Completed),
            tool_step("r2", "read", ToolStatus::Completed),
        ],
    )];
    let segs = build_segments(
        HistorySource::from_chat(&chat, &compact),
        0,
        0,
        3,
        false,
        false,
    );
    assert_eq!(segs[0].text, "» ");
    assert_eq!(segs[1].text, "1 skill, 2 reads");

    // 2. 仅运行态 skill -> "Loading skill…"
    chat.messages = vec![make_message(
        "m2",
        "assistant",
        "streaming",
        vec![make_skill_step("s2", "lx-grill", ToolStatus::Running)],
    )];
    let running_segs = build_segments(
        HistorySource::from_chat(&chat, &compact),
        0,
        0,
        1,
        false,
        false,
    );
    assert_eq!(running_segs[1].text, "Loading skill…");
}

#[test]
fn unified_summary_mixes_read_and_write_tools_with_diff_counts() {
    let mut chat = LxChat::new();
    let compact = LxCompact::default();

    let mut edit_call = call_named("edit");
    edit_call.call_id = "e1".into();
    edit_call.status = ToolStatus::Completed;
    edit_call.summary = Some(Box::new(ToolSummary {
        added: Some(10),
        removed: Some(3),
        counts_known: true,
        ..ToolSummary::default()
    }));

    let mut write_call = call_named("write");
    write_call.call_id = "w1".into();
    write_call.status = ToolStatus::Completed;
    write_call.summary = Some(Box::new(ToolSummary {
        added: Some(5),
        removed: Some(1),
        counts_known: true,
        ..ToolSummary::default()
    }));

    chat.messages = vec![make_message(
        "m_mix",
        "assistant",
        "complete",
        vec![
            tool_step("r1", "read", ToolStatus::Completed),
            AssistantStepView::Tool {
                position: 1,
                call: edit_call,
            },
            AssistantStepView::Tool {
                position: 2,
                call: write_call,
            },
        ],
    )];

    let source = HistorySource::from_chat(&chat, &compact);
    assert_eq!(
        scan_group(source, 0, &chat.messages[0], 0),
        Some(SummaryGroup {
            start: 0,
            end: 3,
            anchor_step: 0,
            anchor_call_id: "r1".into(),
            expanded: false,
        })
    );
    let segs = build_segments(source, 0, 0, 3, false, false);
    assert_eq!(
        segs,
        vec![
            Segment::new("» ", style::muted()),
            Segment::new("1 read, 1 edit, 1 write", style::muted()),
            Segment::new(" ", style::muted()),
            Segment::new("+15", style::agent_added()),
            Segment::new(" ", style::muted()),
            Segment::new("-4", style::agent_removed()),
        ]
    );
}
