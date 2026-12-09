//! E2 渲染与命中单元测试：Hook 卡片排版/折叠/命中一致、运行中呼吸态、`chat_bar`、`/hooks` 面板与 `HookReview` 弹窗。

use std::path::PathBuf;

use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::slash_panels::buffer_lines;
use super::*;
use crate::app::overlay::{HookReviewButton, HookReviewDialog, HookReviewItem, Overlay};
use crate::app::state::{
    AppState, CardTarget, HookEventView, HooksPanel, LiveHookPhase, LiveHookRun,
};
use crate::chat::hooks::{HookHandlerType, HookRunStatus};
use crate::config::hooks::{
    HookEventName, HookFailurePolicy, HookListEntry, HookSource, HookTrustStatus,
};
use crate::tiling::PaneId;

fn sample_event(id: &str, status: HookRunStatus, summary_text: &str) -> HookEventView {
    HookEventView {
        id: id.into(),
        sequence: 0,
        event_name: HookEventName::PreToolUse,
        event_label: "PreToolUse".into(),
        handler_type: HookHandlerType::Command,
        source: HookSource::Repo,
        source_label: "repo".into(),
        status,
        status_message: None,
        summary_text: summary_text.into(),
        executed_content: summary_text.into(),
        entries: Vec::new(),
        has_injected_context: false,
        visible: true,
        duration_ms: 42,
        created_at_ms: 1_000,
        message_id: None,
        step_position: None,
        target_summary: None,
        trigger_detail: None,
        tool_call_id: None,
    }
}

#[test]
fn hook_event_card_renders_folds_and_hits_consistently() {
    let area = Rect::new(0, 0, 80, 20);
    let mut lx = Lx::new();
    let long_body = "line 1\n\nline 2\n\nline 3\n\nline 4\n\nline 5";
    let mut ev = sample_event("hk-1", HookRunStatus::Blocked, long_body);
    ev.target_summary = Some("$ guard.sh".into());
    ev.trigger_detail = Some("tool: read".into());
    lx.hooks.events.push(ev);

    // 折叠态渲染（标题含 source/type/duration，树体至多 1 行 ├─ 与 └─ 执行正文）
    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, false, None, &mut cache);
    let lines = buffer_lines(&buf, area);
    let joined = lines.join("\n");
    assert!(
        joined.contains("◆ Hook blocked · PreToolUse · 42ms"),
        "{joined}"
    );
    assert!(joined.contains("├─ $ guard.sh (repo, command)"), "{joined}");
    assert!(!joined.contains("tool: read"), "{joined}");
    assert!(joined.contains("└─ line 1"), "{joined}");
    assert!(joined.contains("more lines"), "折叠提示应存在：{joined}");

    // 标题整行黄加粗；连接符保持中性；target 用 param 浅黄，(repo, command) 用 muted。
    let header_y = lines
        .iter()
        .position(|line| line.contains("Hook blocked"))
        .expect("header row") as u16;
    let col_of = |line: &str, needle: &str| -> u16 {
        let idx = line.find(needle).expect("needle in line");
        u16::try_from(unicode_width::UnicodeWidthStr::width(&line[..idx])).expect("display col")
    };
    let left_x = col_of(&lines[usize::from(header_y)], "◆");
    for offset in
        0..u16::try_from("◆ Hook blocked · PreToolUse · 42ms".chars().count()).unwrap_or(0)
    {
        let cell = &buf[(area.x + left_x + offset, area.y + header_y)];
        assert_eq!(
            cell.fg,
            ratatui::style::Color::Rgb(0xde, 0xb0, 0x52),
            "col {offset}"
        );
        assert!(cell.modifier.contains(ratatui::style::Modifier::BOLD));
    }
    let meta_y = header_y + 1;
    let leaf_y = header_y + 2;
    for y in [meta_y, leaf_y] {
        let conn = &buf[(area.x + left_x + 2, area.y + y)];
        assert_eq!(conn.fg, ratatui::style::Color::Reset);
        assert!(
            conn.modifier
                .contains(style::chat_notice_connector().add_modifier)
        );
    }
    let target_x = col_of(&lines[usize::from(meta_y)], "$ guard.sh");
    assert_eq!(
        buf[(area.x + target_x, area.y + meta_y)].fg,
        style::chat_tool_param().fg.expect("param fg")
    );
    let source_x = col_of(&lines[usize::from(meta_y)], "(repo, command)");
    assert_eq!(
        buf[(area.x + source_x, area.y + meta_y)].fg,
        ratatui::style::Color::Reset
    );
    assert!(
        buf[(area.x + source_x, area.y + meta_y)]
            .modifier
            .contains(ratatui::style::Modifier::DIM)
    );

    // 标题行（y=0）与单行 ├─ 元信息行（y=1）不得命中；正文行（y=2）必须命中 CardTarget::HookEvent
    let source = super::history::HistorySource::from(&lx);
    assert!(
        history_hit::card_target_at_source(area, 0, source, area.x + 2, area.y, &mut cache)
            .is_none(),
        "标题行不可点击"
    );
    assert!(
        history_hit::card_target_at_source(area, 0, source, area.x + 6, area.y + 1, &mut cache)
            .is_none(),
        "元信息行不可点击"
    );
    let hit =
        history_hit::card_target_at_source(area, 0, source, area.x + 6, area.y + 2, &mut cache);
    assert_eq!(
        hit,
        Some(CardTarget::HookEvent {
            event_id: "hk-1".into(),
        })
    );

    // 展开后更多行可见且无 `more lines` 提示
    lx.hooks.expanded.insert("hk-1".into());
    let mut expanded_buf = Buffer::empty(area);
    render(area, &mut expanded_buf, &lx, false, None, &mut cache);
    let expanded_text = buffer_lines(&expanded_buf, area).join("\n");
    assert!(expanded_text.contains("line 5"), "{expanded_text}");
    assert!(!expanded_text.contains("more lines"), "{expanded_text}");
}

#[test]
fn live_hook_running_card_and_chat_bar_status_render() {
    let area = Rect::new(0, 0, 60, 14);
    let mut lx = Lx::new();
    lx.hooks.live_runs.push(LiveHookRun {
        run_id: "run-1".into(),
        event_name: HookEventName::Stop,
        handler_type: HookHandlerType::Command,
        source_label: "user".into(),
        status_message: Some("Running cargo clippy check...".into()),
        started_at_ms: 1_000,
        phase: LiveHookPhase::VisibleRunning {
            revealed_at_ms: 1_300,
        },
    });

    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, false, None, &mut cache);
    let lines = buffer_lines(&buf, area);
    let text = lines.join("\n");
    assert!(text.contains("Hook running · Stop"), "{text}");
    assert!(text.contains("Running cargo clippy check..."), "{text}");
    let run_y = lines
        .iter()
        .position(|line| line.contains("Hook running · Stop"))
        .expect("running row") as u16;
    let run_left = lines[usize::from(run_y)]
        .find(['◇', '◆'])
        .expect("diamond start") as u16;
    let amber = style::chat_step_mark_alive().fg.expect("amber fg");
    for offset in 0..u16::try_from("◇ Hook running · Stop".chars().count()).unwrap_or(0) {
        assert_eq!(
            buf[(area.x + run_left + offset, area.y + run_y)].fg,
            amber,
            "running header must be uniform orange-amber at offset {offset}"
        );
    }

    // 窄宽下 chat_bar 仍可安全截断而不 panic
    let narrow = Rect::new(0, 0, 28, 10);
    let mut narrow_buf = Buffer::empty(narrow);
    render(narrow, &mut narrow_buf, &lx, false, None, &mut cache);
}

#[test]
fn slash_hooks_panel_renders_events_and_handlers_stages() {
    let area = Rect::new(0, 0, 96, 24);
    let entries = vec![HookListEntry {
        key: "repo:/r:pre_tool_use:0:0".into(),
        event_name: HookEventName::PreToolUse,
        matcher: Some("Bash".into()),
        source: HookSource::Repo,
        source_path: PathBuf::from("/tmp/repo/.lx/hooks.json"),
        handler_type: "command".into(),
        summary: "echo guard".into(),
        is_async: false,
        timeout_sec: 15,
        on_failure: HookFailurePolicy::Block,
        status_message: None,
        content_hash: "h1".into(),
        trust_status: HookTrustStatus::Untrusted,
        enabled: true,
        runnable: false,
    }];
    let mut panel = HooksPanel::new(entries, vec!["warn".into()]);
    let mut lx = Lx::new();
    lx.slash = Some(SlashPanel::Hooks(Box::new(panel.clone())));

    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let events_text = buffer_lines(&buf, area).join("\n");
    assert!(events_text.contains(text::LX_HOOK_PANEL_EVENTS_TITLE));
    assert!(events_text.contains("PreToolUse"));
    assert!(events_text.contains("1 review needed"));
    assert!(events_text.contains("1 config warning"));

    assert!(panel.enter_selected_event());
    lx.slash = Some(SlashPanel::Hooks(Box::new(panel)));
    let mut buf2 = Buffer::empty(area);
    render(area, &mut buf2, &lx, false, None, &mut PaneCache::default());
    let handlers_text = buffer_lines(&buf2, area).join("\n");
    assert!(handlers_text.contains("[!] echo guard"), "{handlers_text}");
    assert!(handlers_text.contains("tools: Bash"), "{handlers_text}");
    assert!(handlers_text.contains("[repo · new]"), "{handlers_text}");
}

#[test]
fn slash_hooks_panel_formats_tool_targets_and_non_tool_matchers() {
    let area = Rect::new(0, 0, 120, 24);
    let make_entry =
        |key: &str, event: HookEventName, matcher: Option<&str>, summary: &str| HookListEntry {
            key: key.into(),
            event_name: event,
            matcher: matcher.map(str::to_string),
            source: HookSource::User,
            source_path: PathBuf::from("/tmp/hooks.json"),
            handler_type: "command".into(),
            summary: summary.into(),
            is_async: false,
            timeout_sec: 15,
            on_failure: HookFailurePolicy::Continue,
            status_message: None,
            content_hash: "h".into(),
            trust_status: HookTrustStatus::Trusted,
            enabled: true,
            runnable: true,
        };
    let entries = vec![
        make_entry(
            "user:pre_tool_use:0:0",
            HookEventName::PreToolUse,
            Some("write|edit"),
            "check write",
        ),
        make_entry(
            "user:post_tool_use:0:0",
            HookEventName::PostToolUse,
            None,
            "audit all",
        ),
        make_entry(
            "user:permission_request:0:0",
            HookEventName::PermissionRequest,
            Some("read|search|edit|write|exec_command"),
            "many tools",
        ),
        make_entry(
            "user:session_start:0:0",
            HookEventName::SessionStart,
            Some("startup|resume"),
            "on start",
        ),
    ];

    for (event, expected_label) in [
        (HookEventName::PreToolUse, "tools: write, edit"),
        (HookEventName::PostToolUse, "tools: *"),
        (
            HookEventName::PermissionRequest,
            "tools: read, search, edit, +2",
        ),
        (HookEventName::SessionStart, "matcher: startup|resume"),
    ] {
        let mut panel = HooksPanel::new(entries.clone(), Vec::new());
        let idx = panel
            .event_rows
            .iter()
            .position(|row| row.event == event)
            .expect("event row");
        panel.window.set_active(idx);
        assert!(panel.enter_selected_event());
        let mut lx = Lx::new();
        lx.slash = Some(SlashPanel::Hooks(Box::new(panel)));
        let mut buf = Buffer::empty(area);
        render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
        let rendered = buffer_lines(&buf, area).join("\n");
        assert!(
            rendered.contains(expected_label),
            "expected `{expected_label}` for {:?}, got:\n{rendered}",
            event
        );
    }

    // 计入 `tools: ` 7 列前缀与显示列宽后，长工具名会提前收口为 `+N` 而非被外层硬切。
    let long_entries = vec![
        make_entry(
            "user:pre_tool_use:0:0",
            HookEventName::PreToolUse,
            Some("mcp__srv-a__read|mcp__srv-a__write"),
            "long mcp pair",
        ),
        make_entry(
            "user:post_tool_use:0:0",
            HookEventName::PostToolUse,
            Some("read|write|mcp__long_server__long_tool_name"),
            "mixed length tools",
        ),
    ];
    for (event, expected_label) in [
        (HookEventName::PreToolUse, "tools: mcp__srv-a__read, +1"),
        (HookEventName::PostToolUse, "tools: read, write, +1"),
    ] {
        let mut panel = HooksPanel::new(long_entries.clone(), Vec::new());
        let idx = panel
            .event_rows
            .iter()
            .position(|row| row.event == event)
            .expect("event row");
        panel.window.set_active(idx);
        assert!(panel.enter_selected_event());
        let mut lx = Lx::new();
        lx.slash = Some(SlashPanel::Hooks(Box::new(panel)));
        let mut buf = Buffer::empty(area);
        render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
        let rendered = buffer_lines(&buf, area).join("\n");
        assert!(
            rendered.contains(expected_label),
            "expected `{expected_label}` for {:?}, got:\n{rendered}",
            event
        );
    }
}

#[test]
fn hook_review_overlay_renders_at_min_and_normal_bounds_with_button_hits() {
    let dialog = HookReviewDialog::new(
        PaneId::alloc(),
        PathBuf::from("/tmp/repo"),
        "fp".into(),
        vec![
            HookReviewItem {
                key: "k1".into(),
                event_name: HookEventName::PreToolUse,
                trust_status: HookTrustStatus::Untrusted,
                handler_type: "command".into(),
                summary: "echo first".into(),
                content_hash: "h1".into(),
            },
            HookReviewItem {
                key: "k2".into(),
                event_name: HookEventName::Stop,
                trust_status: HookTrustStatus::Modified,
                handler_type: "prompt".into(),
                summary: "check tests".into(),
                content_hash: "h2".into(),
            },
        ],
    );

    for (w, h) in [(56_u16, 12_u16), (100_u16, 28_u16)] {
        let screen = Rect::new(0, 0, w, h);
        let mut state = AppState::standalone_lx();
        state.overlay = Some(Overlay::HookReview(dialog.clone()));

        let mut terminal = Terminal::new(TestBackend::new(w, h)).expect("backend");
        terminal
            .draw(|frame| {
                let _ = crate::ui::overlay::render(frame, screen, &state);
            })
            .expect("draw");
        let buf = terminal.backend().buffer().clone();
        let all: String = (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(all.contains(text::LX_HOOK_REVIEW_TITLE), "{all}");
        assert!(all.contains("PreToolUse"), "{all}");
        assert!(all.contains("new"), "{all}");

        let layout = crate::ui::overlay::compute_hook_review_layout(screen, &dialog)
            .expect("hook review layout");
        let b0 = layout.buttons[0];
        let b1 = layout.buttons[1];
        let b2 = layout.buttons[2];
        assert_eq!(
            crate::ui::overlay::hook_review_button_at(screen, &dialog, b0.x, b0.y),
            Some(HookReviewButton::ReviewInHooks)
        );
        assert_eq!(
            crate::ui::overlay::hook_review_button_at(screen, &dialog, b1.x, b1.y),
            Some(HookReviewButton::TrustAll)
        );
        assert_eq!(
            crate::ui::overlay::hook_review_button_at(screen, &dialog, b2.x, b2.y),
            Some(HookReviewButton::SkipUntrusted)
        );
    }
}

#[test]
fn inline_hook_step_renders_between_tool_and_text_with_context_injected_tag() {
    use crate::app::state::{
        AssistantStepView, ChatMessageView, ChatPartView, ToolCallView, ToolStatus,
    };
    use crate::chat::events::PartKind;

    let area = Rect::new(0, 0, 80, 24);
    let mut lx = Lx::new();
    let mut ctx_hook = sample_event("hk-inline", HookRunStatus::Completed, "");
    ctx_hook.source = HookSource::User;
    ctx_hook.source_label = "user".into();
    ctx_hook.has_injected_context = true;
    ctx_hook.message_id = Some("msg-1".into());
    ctx_hook.step_position = Some(1);

    let mut tool = ToolCallView::new("c-1", "read", 0);
    tool.status = ToolStatus::Completed;

    lx.chat.messages.push(ChatMessageView {
        id: "msg-1".into(),
        sequence: 0,
        kind: "chat".into(),
        role: "assistant".into(),
        status: "complete".into(),
        turn_index: 1,
        shell: None,
        steps: vec![
            AssistantStepView::Tool {
                position: 0,
                call: tool,
            },
            AssistantStepView::Hook {
                position: 1,
                event: ctx_hook,
            },
            AssistantStepView::Part {
                position: 2,
                part: ChatPartView {
                    kind: PartKind::Text,
                    content: "final answer".into(),
                    provider_metadata_json: None,
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: None,
                },
            },
        ],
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

    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, false, None, &mut cache);
    let collapsed = buffer_lines(&buf, area).join("\n");
    assert!(collapsed.contains("» Read 1 file · 1 hook"), "{collapsed}");
    assert!(!collapsed.contains("◆ Hook"), "{collapsed}");
    let sum_pos = collapsed.find("» Read 1 file").expect("summary rendered");
    let text_pos = collapsed.find("final answer").expect("text rendered");
    assert!(sum_pos < text_pos, "{collapsed}");

    // 展开大折叠摘要后：内联非工具 Hook 仍在工具与回答正文之间渲染，且隐藏 context injected 标签。
    assert!(lx.chat.toggle_summary_group("msg-1", "c-1"));
    let mut buf_exp = Buffer::empty(area);
    render(area, &mut buf_exp, &lx, false, None, &mut cache);
    let joined = buffer_lines(&buf_exp, area).join("\n");
    assert!(joined.contains("◆ Hook · PreToolUse · 42ms"), "{joined}");
    assert!(joined.contains("└─ (user, command)"), "{joined}");
    assert!(!joined.contains("context injected"), "{joined}");
    let tool_pos = joined.find("Read").expect("tool rendered");
    let hook_pos = joined.find("Hook · PreToolUse").expect("hook rendered");
    let text_pos = joined.find("final answer").expect("text rendered");
    assert!(tool_pos < hook_pos && hook_pos < text_pos, "{joined}");
}

#[test]
fn consecutive_hooks_merge_into_group_and_tool_hooks_attach_via_form3() {
    use crate::app::state::{AssistantStepView, ChatMessageView, ToolCallView, ToolStatus};

    let area = Rect::new(0, 0, 90, 32);
    let mut lx = Lx::new();

    // 1. 两条连续无 tool_call_id 的正常 Hook 随相邻可折叠工具纳入大折叠；展开大折叠后合并成 ◆ Hooks · 2 calls
    let mut h_start = sample_event("hk-start", HookRunStatus::Completed, "");
    h_start.event_name = HookEventName::SessionStart;
    h_start.executed_content = "TOKEN_A=1".into();
    h_start.target_summary = Some("$ start.sh".into());
    h_start.duration_ms = 100;
    h_start.message_id = Some("msg-1".into());
    h_start.step_position = Some(0);

    let mut h_prompt = sample_event("hk-prompt", HookRunStatus::Completed, "");
    h_prompt.event_name = HookEventName::UserPromptSubmit;
    h_prompt.executed_content = "line 1\n\nline 2\n\nline 3\n\nline 4".into();
    h_prompt.target_summary = Some("$ prompt.sh".into());
    h_prompt.duration_ms = 200;
    h_prompt.message_id = Some("msg-1".into());
    h_prompt.step_position = Some(1);

    // 2. 挂载到工具 calls 的正常工具 Hook 走形态 3 标题徽标，不渲染独立 ◆ 卡片
    let mut tool_a = ToolCallView::new("call-a", "read", 2);
    tool_a.status = ToolStatus::Completed;
    let mut tool_b = ToolCallView::new("call-b", "exec_command", 3);
    tool_b.status = ToolStatus::Completed;

    let mut pre_a = sample_event("hk-pre-a", HookRunStatus::Completed, "");
    pre_a.event_name = HookEventName::PreToolUse;
    pre_a.executed_content = "PRE_A".into();
    pre_a.tool_call_id = Some("call-a".into());
    pre_a.message_id = Some("msg-1".into());
    pre_a.step_position = Some(4);

    let mut pre_b = sample_event("hk-pre-b", HookRunStatus::Completed, "");
    pre_b.event_name = HookEventName::PreToolUse;
    pre_b.executed_content = "PRE_B".into();
    pre_b.tool_call_id = Some("call-b".into());
    pre_b.message_id = Some("msg-1".into());
    pre_b.step_position = Some(5);

    lx.chat.messages.push(ChatMessageView {
        id: "msg-1".into(),
        sequence: 0,
        kind: "chat".into(),
        role: "assistant".into(),
        status: "complete".into(),
        turn_index: 1,
        shell: None,
        steps: vec![
            AssistantStepView::Hook {
                position: 0,
                event: h_start,
            },
            AssistantStepView::Hook {
                position: 1,
                event: h_prompt,
            },
            AssistantStepView::Tool {
                position: 2,
                call: tool_a,
            },
            AssistantStepView::Tool {
                position: 3,
                call: tool_b,
            },
            AssistantStepView::Hook {
                position: 4,
                event: pre_a,
            },
            AssistantStepView::Hook {
                position: 5,
                event: pre_b,
            },
        ],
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

    // 默认折叠态：整段合并为一条摘要行 `» Read 1 file, ran 1 shell command · 4 hooks`
    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, false, None, &mut cache);
    let collapsed = buffer_lines(&buf, area).join("\n");
    assert!(
        collapsed.contains("» Read 1 file, ran 1 shell command · 4 hooks"),
        "{collapsed}"
    );
    assert!(!collapsed.contains("◆"), "{collapsed}");

    // 展开大折叠：非工具 Hook 合并成 ◆ Hooks · 2 calls · 300ms；工具 Hook 以形态 3 徽标挂在工具标题尾部
    assert!(lx.chat.toggle_summary_group("msg-1", "call-a"));
    let mut buf_exp = Buffer::empty(area);
    render(area, &mut buf_exp, &lx, false, None, &mut cache);
    let joined = buffer_lines(&buf_exp, area).join("\n");
    assert!(joined.contains("Hooks · 2 calls · 300ms"), "{joined}");
    assert!(joined.contains("more lines"), "{joined}");
    assert!(joined.contains("■ Read · 1 hook"), "{joined}");
    assert!(joined.contains("■ Run command · 1 hook"), "{joined}");
    assert!(!joined.contains("PRE_A"), "{joined}");
    assert!(!joined.contains("PRE_B"), "{joined}");

    let p_group = joined.find("Hooks · 2 calls").expect("group");
    let p_read = joined.find("■ Read · 1 hook").expect("read");
    let p_cmd = joined.find("■ Run command · 1 hook").expect("cmd");
    assert!(
        p_group < p_read && p_read < p_cmd,
        "unexpected order:\n{joined}"
    );

    // 展开单个工具的挂载 Hook 子树：PRE_A 与 PRE_B 分别出现在各自工具卡片底部
    assert!(lx.hooks.toggle_tool_hooks("call-a"));
    assert!(lx.hooks.toggle_tool_hooks("call-b"));
    let mut buf_hooks = Buffer::empty(area);
    render(area, &mut buf_hooks, &lx, false, None, &mut cache);
    let with_hooks = buffer_lines(&buf_hooks, area).join("\n");
    let p_read2 = with_hooks.find("■ Read · 1 hook").expect("read2");
    let p_pre_a = with_hooks.find("PRE_A").expect("pre_a");
    let p_cmd2 = with_hooks.find("■ Run command · 1 hook").expect("cmd2");
    let p_pre_b = with_hooks.find("PRE_B").expect("pre_b");
    assert!(
        p_read2 < p_pre_a && p_pre_a < p_cmd2 && p_cmd2 < p_pre_b,
        "unexpected hook subtree order:\n{with_hooks}"
    );
}

#[test]
fn single_hook_cards_use_consistent_header_colors_and_meta_without_target() {
    use ratatui::style::{Color, Modifier};

    for (status, expected_title, expected_fg, expect_bold) in [
        (
            HookRunStatus::Completed,
            "◆ Hook · PreToolUse · 42ms",
            Color::Rgb(0x5c, 0xa8, 0xcc),
            true,
        ),
        (
            HookRunStatus::Failed,
            "◆ Hook failed · PreToolUse · 42ms",
            Color::Rgb(0xd9, 0x6b, 0x6b),
            true,
        ),
        (
            HookRunStatus::Stopped,
            "◆ Hook stopped · PreToolUse · 42ms",
            Color::Rgb(0xd9, 0x6b, 0x6b),
            true,
        ),
    ] {
        let area = Rect::new(0, 0, 70, 10);
        let mut lx = Lx::new();
        let ev = sample_event("hk-single", status, "");
        lx.hooks.events.push(ev);

        let mut buf = Buffer::empty(area);
        render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
        let lines = buffer_lines(&buf, area);
        assert_eq!(lines[0].trim(), expected_title, "{status:?}: {lines:?}");
        assert_eq!(
            lines[1].trim(),
            "└─ (repo, command)",
            "{status:?}: {lines:?}"
        );

        let left_x = lines[0].find('◆').expect("diamond col") as u16;
        assert_eq!(buf[(area.x + left_x, area.y)].fg, expected_fg);
        assert_eq!(
            buf[(area.x + left_x, area.y)]
                .modifier
                .contains(Modifier::BOLD),
            expect_bold
        );
        let dur_idx = lines[0].find("42ms").expect("dur x");
        let dur_x = u16::try_from(unicode_width::UnicodeWidthStr::width(&lines[0][..dur_idx]))
            .expect("col");
        if status == HookRunStatus::Completed {
            assert_eq!(buf[(area.x + dur_x, area.y)].fg, Color::Reset);
            assert!(
                buf[(area.x + dur_x, area.y)]
                    .modifier
                    .contains(Modifier::DIM)
            );
        } else {
            assert_eq!(buf[(area.x + dur_x, area.y)].fg, expected_fg);
            assert!(
                buf[(area.x + dur_x, area.y)]
                    .modifier
                    .contains(Modifier::BOLD)
            );
        }
        // Connector `└─` always stays neutral.
        assert_eq!(buf[(area.x + left_x + 2, area.y + 1)].fg, Color::Reset);
        assert!(
            buf[(area.x + left_x + 2, area.y + 1)]
                .modifier
                .contains(style::chat_notice_connector().add_modifier)
        );
    }
}

#[test]
fn hook_group_keeps_neutral_header_colors_only_abnormal_items_and_uses_smart_separator() {
    use ratatui::style::{Color, Modifier};

    // Case A: 4 single-row hook items (Completed / Blocked / Failed / Stopped) — NO blank `│` spacers,
    // neutral `◆ Hooks` header, neutral connectors, only failed/stopped/blocked item text tinted.
    let area = Rect::new(0, 0, 100, 14);
    let mut lx = Lx::new();
    let mut e1 = sample_event("hk-1", HookRunStatus::Completed, "");
    e1.sequence = 1;
    e1.target_summary = Some("$ ok.sh".into());
    let mut e2 = sample_event("hk-2", HookRunStatus::Blocked, "");
    e2.sequence = 2;
    e2.target_summary = Some("$ warn.sh".into());
    let mut e3 = sample_event("hk-3", HookRunStatus::Failed, "");
    e3.sequence = 3;
    e3.event_name = HookEventName::PostToolUse;
    let mut e4 = sample_event("hk-4", HookRunStatus::Stopped, "");
    e4.sequence = 4;
    e4.event_name = HookEventName::Stop;
    e4.target_summary = Some("$ stop.sh".into());
    lx.hooks.events = vec![e1, e2, e3, e4];

    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, false, None, &mut cache);
    let lines = buffer_lines(&buf, area);
    let left_x = lines[0].find('◆').expect("diamond col") as u16;
    let stripped: Vec<&str> = lines
        .iter()
        .map(|s| s.get(usize::from(left_x)..).unwrap_or("").trim_end())
        .collect();
    assert_eq!(
        stripped[0],
        "◆ Hooks · 4 calls · 168ms · 1 blocked · 1 stopped · 1 failed"
    );
    assert_eq!(
        stripped[1],
        "  ├─ PreToolUse · $ ok.sh (repo, command, 42ms)"
    );
    assert_eq!(
        stripped[2],
        "  ├─ PreToolUse · $ warn.sh (repo, command, 42ms, blocked)"
    );
    assert_eq!(
        stripped[3],
        "  ├─ PostToolUse (repo, command, 42ms, failed)"
    );
    assert_eq!(
        stripped[4],
        "  └─ Stop · $ stop.sh (repo, command, 42ms, stopped)"
    );
    assert!(
        !stripped[1..=4].iter().any(|l| l.trim() == "│"),
        "single-row hook items must sit compactly without blank │ separators: {stripped:?}"
    );

    // Group header stays chat_system_event() (#5ca8cc, BOLD) even with blocked/stopped/failed items.
    assert_eq!(
        buf[(area.x + left_x, area.y)].fg,
        Color::Rgb(0x5c, 0xa8, 0xcc)
    );
    assert!(
        buf[(area.x + left_x, area.y)]
            .modifier
            .contains(Modifier::BOLD)
    );
    assert_eq!(
        buf[(area.x + left_x + 2, area.y)].fg,
        Color::Rgb(0x5c, 0xa8, 0xcc)
    );
    let dot_x = left_x + "◆ Hooks".chars().count() as u16 + 1;
    assert_eq!(buf[(area.x + dot_x, area.y)].fg, Color::Reset);
    assert!(
        buf[(area.x + dot_x, area.y)]
            .modifier
            .contains(Modifier::DIM)
    );

    // All connectors remain neutral chat_notice_connector().
    for y in 1..=4u16 {
        let cell = &buf[(area.x + left_x + 2, area.y + y)];
        assert_eq!(cell.fg, Color::Reset, "connector row {y}");
        assert!(
            cell.modifier
                .contains(style::chat_notice_connector().add_modifier)
        );
    }

    // Completed item uses Crisp Slate body color; Blocked is softened warn (#deb052); Failed/Stopped are softened fail (#d96b6b).
    assert_eq!(
        buf[(area.x + left_x + 5, area.y + 1)].fg,
        style::md_read_body().fg.expect("md_read_body fg")
    );
    let ok_idx = lines[1].find("$ ok.sh").expect("ok target");
    let ok_target_x = u16::try_from(unicode_width::UnicodeWidthStr::width(&lines[1][..ok_idx]))
        .expect("ok target col");
    assert_eq!(
        buf[(area.x + ok_target_x, area.y + 1)].fg,
        style::chat_tool_param().fg.expect("param fg")
    );
    assert_eq!(
        buf[(area.x + left_x + 5, area.y + 2)].fg,
        Color::Rgb(0xde, 0xb0, 0x52)
    );
    assert_eq!(
        buf[(area.x + left_x + 5, area.y + 3)].fg,
        Color::Rgb(0xd9, 0x6b, 0x6b)
    );
    assert_eq!(
        buf[(area.x + left_x + 5, area.y + 4)].fg,
        Color::Rgb(0xd9, 0x6b, 0x6b)
    );

    // Case B: mixed single-row and multi-row items — only multi-row item gets trailing `  │` spacer.
    let area_b = Rect::new(0, 0, 100, 16);
    let mut lx_b = Lx::new();
    let mut s1 = sample_event("s-1", HookRunStatus::Completed, "");
    s1.sequence = 1;
    s1.target_summary = Some("$ single.sh".into());
    let mut s2 = sample_event(
        "s-2",
        HookRunStatus::Failed,
        "err line 1\nerr line 2\nerr line 3",
    );
    s2.sequence = 2;
    s2.target_summary = Some("$ fail.sh".into());
    let mut s3 = sample_event("s-3", HookRunStatus::Completed, "");
    s3.sequence = 3;
    s3.target_summary = Some("$ tail.sh".into());
    lx_b.hooks.events = vec![s1, s2, s3];

    let mut cache_b = PaneCache::default();
    let mut buf_b = Buffer::empty(area_b);
    render(area_b, &mut buf_b, &lx_b, false, None, &mut cache_b);
    let lines_b = buffer_lines(&buf_b, area_b);
    let left_b = lines_b[0].find('◆').expect("diamond col") as u16;
    let stripped_b: Vec<&str> = lines_b
        .iter()
        .map(|s| s.get(usize::from(left_b)..).unwrap_or("").trim_end())
        .collect();
    assert_eq!(
        stripped_b[1],
        "  ├─ PreToolUse · $ single.sh (repo, command, 42ms)"
    );
    // No spacer between single-row s1 and s2!
    assert_eq!(
        stripped_b[2],
        "  ├─ PreToolUse · $ fail.sh (repo, command, 42ms, failed)"
    );
    assert_eq!(stripped_b[3], "  │  └─ err line 1");
    assert_eq!(stripped_b[4], "  │     … 2 more lines");
    // Multi-row s2 gets neutral `  │` spacer before s3!
    assert_eq!(stripped_b[5], "  │");
    assert_eq!(
        stripped_b[6],
        "  └─ PreToolUse · $ tail.sh (repo, command, 42ms)"
    );
    assert_eq!(
        buf_b[(area_b.x + left_b + 2, area_b.y + 3)].fg,
        Color::Reset
    );
    assert_eq!(
        buf_b[(area_b.x + left_b + 2, area_b.y + 5)].fg,
        Color::Reset
    );

    // Click on s2's nested output hits CardTarget::HookEvent { event_id: "s-2" }.
    let source_b = super::history::HistorySource::from(&lx_b);
    let hit = history_hit::card_target_at_source(
        area_b,
        0,
        source_b,
        area_b.x + 8,
        area_b.y + 3,
        &mut cache_b,
    );
    assert_eq!(
        hit,
        Some(CardTarget::HookEvent {
            event_id: "s-2".into(),
        })
    );
}
