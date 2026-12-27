use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::state::{
    AssistantStepView, ChatMessageView, ChatPartView, ExternalAgentRunView, Lx, LxChat,
    SubagentRun, TaskPage, TaskTab,
};
use crate::chat::events::PartKind;
use crate::chat::hybrid::ExternalAgentStatus;
use crate::ui::PaneCache;
use crate::ui::main_content::lx::{LxChatHit, chat_hit, render};

fn find_copy_button_positions(buf: &Buffer, area: Rect) -> Vec<(u16, u16)> {
    let mut positions = Vec::new();
    for y in area.y..area.bottom() {
        for x in area.x..area.right().saturating_sub(2) {
            if buf[(x, y)].symbol() == "["
                && buf[(x + 1, y)].symbol() == "c"
                && buf[(x + 2, y)].symbol() == "]"
            {
                positions.push((x + 1, y));
            }
        }
    }
    positions
}

fn find_copy_button_pos(buf: &Buffer, area: Rect) -> Option<(u16, u16)> {
    find_copy_button_positions(buf, area).into_iter().next()
}

fn assistant_msg(id: &str, content: &str) -> ChatMessageView {
    ChatMessageView {
        sequence: 1,
        id: id.into(),
        role: "assistant".into(),
        status: "complete".into(),
        turn_index: 0,
        kind: "chat".into(),
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: content.into(),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            },
        }],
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
fn chat_hit_returns_copy_code_on_assistant_code_block_button_and_misses_outside() {
    let area = Rect::new(0, 0, 50, 18);
    let mut lx = Lx::new();
    let mut chat = LxChat::new();
    chat.messages.push(assistant_msg(
        "a-1",
        "```rust\nfn demo() -> usize {\n    42\n}\n```",
    ));
    lx.chat = chat;

    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, true, None, &mut cache);

    let (btn_x, btn_y) = find_copy_button_pos(&buf, area).expect("copy button in buffer");
    assert_eq!(
        chat_hit(area, &lx, btn_x, btn_y, &mut cache),
        Some(LxChatHit::CopyCode(
            "fn demo() -> usize {\n    42\n}".into()
        )),
        "点击 `[c]` 应返回未折行的原始代码块内容"
    );
    // 按钮左边缘 `[` 与右边缘 `]` 命中，按钮贴内容区右缘（右侧无空白，btn_x + 2 为滚动条列不命中）。
    assert_eq!(
        chat_hit(area, &lx, btn_x - 1, btn_y, &mut cache),
        Some(LxChatHit::CopyCode(
            "fn demo() -> usize {\n    42\n}".into()
        ))
    );
    assert_eq!(
        chat_hit(area, &lx, btn_x + 1, btn_y, &mut cache),
        Some(LxChatHit::CopyCode(
            "fn demo() -> usize {\n    42\n}".into()
        ))
    );
    assert_eq!(
        chat_hit(area, &lx, btn_x + 2, btn_y, &mut cache),
        None,
        "按钮右缘之外不得命中复制"
    );
    // 按钮左侧留白与最左侧语言标签 `rust` 均不应触发复制。
    assert_eq!(
        chat_hit(area, &lx, btn_x - 2, btn_y, &mut cache),
        None,
        "按钮左侧的填充空白不应命中复制按钮"
    );
    let bar_x = (area.x..area.right())
        .find(|&x| buf[(x, btn_y)].symbol() == "│")
        .expect("left border of code block header");
    let lang_x = bar_x + 2; // `│ ` 之后首列即语言名
    assert_eq!(
        chat_hit(area, &lx, lang_x, btn_y, &mut cache),
        None,
        "点击最左侧语言名区域不应命中复制按钮"
    );
    assert_eq!(
        buf[(lang_x, btn_y)].symbol(),
        "r",
        "语言名 `rust` 应位于最左侧内边距之后"
    );
}

#[test]
fn stale_code_copy_hit_resolves_message_by_id() {
    let area = Rect::new(0, 0, 50, 18);
    let old_code = "fn old() -> usize {\n    1\n}";
    let mut lx = Lx::new();
    let mut chat = LxChat::new();
    chat.messages
        .push(assistant_msg("a-1", &format!("```rust\n{old_code}\n```")));
    lx.chat = chat;
    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, true, None, &mut cache);
    let (btn_x, btn_y) = find_copy_button_pos(&buf, area).expect("copy button");

    // 绘制后插入一条消息：旧快照的 message_index=0 已指向另一条消息。
    lx.chat.messages.insert(
        0,
        assistant_msg("a-0", "```rust\nfn inserted() -> usize {\n    0\n}\n```"),
    );
    assert_eq!(
        chat_hit(area, &lx, btn_x, btn_y, &mut cache),
        Some(LxChatHit::CopyCode(old_code.into())),
        "必须按稳定消息 ID 复制旧屏幕上的代码"
    );
}

#[test]
fn chat_hit_returns_raw_unwrapped_code_for_soft_wrapped_block() {
    let area = Rect::new(0, 0, 40, 20);
    let raw = "fn long() {\n    let value = aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa;\n\n    done();\n}";
    let mut lx = Lx::new();
    let mut chat = LxChat::new();
    chat.messages
        .push(assistant_msg("a-wrap", &format!("```rust\n{raw}\n```")));
    lx.chat = chat;

    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, true, None, &mut cache);

    let (btn_x, btn_y) = find_copy_button_pos(&buf, area).expect("copy button in buffer");
    assert_eq!(
        chat_hit(area, &lx, btn_x, btn_y, &mut cache),
        Some(LxChatHit::CopyCode(raw.into())),
        "窄宽度软折行后仍必须复制原始未折行代码"
    );
}

#[test]
fn chat_hit_copies_second_code_block_by_its_own_index() {
    let area = Rect::new(0, 0, 50, 20);
    let mut lx = Lx::new();
    let mut chat = LxChat::new();
    chat.messages.push(assistant_msg(
        "a-multi",
        "```rust\nfirst();\n```\n\n```python\nsecond();\n```",
    ));
    lx.chat = chat;

    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, true, None, &mut cache);
    let buttons = find_copy_button_positions(&buf, area);
    assert_eq!(buttons.len(), 2, "两条代码块各有一个复制按钮");
    let (btn_x, btn_y) = buttons[1];
    assert_eq!(
        chat_hit(area, &lx, btn_x, btn_y, &mut cache),
        Some(LxChatHit::CopyCode("second();".into())),
        "第二个代码块必须按 block_index=1 提取"
    );
}

#[test]
fn chat_hit_uses_scrolled_viewport_for_code_button() {
    let area = Rect::new(0, 0, 40, 14);
    let mut lx = Lx::new();
    let mut chat = LxChat::new();
    let mut content = "line\n".repeat(20);
    content.push_str("```rust\nscrolled();\n```");
    chat.messages.push(assistant_msg("a-scroll", &content));
    lx.chat = chat;

    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, true, None, &mut cache);
    let (btn_x, btn_y) = find_copy_button_pos(&buf, area).expect("scrolled copy button");
    assert_eq!(
        chat_hit(area, &lx, btn_x, btn_y, &mut cache),
        Some(LxChatHit::CopyCode("scrolled();".into())),
        "滚动后按钮命中必须使用当前 view.scroll"
    );
}

#[test]
fn chat_hit_does_not_copy_stale_history_while_session_is_loading() {
    let area = Rect::new(0, 0, 50, 18);
    let mut lx = Lx::new();
    let mut chat = LxChat::new();
    chat.messages
        .push(assistant_msg("a-loading", "```rust\nlet hidden = 1;\n```"));
    lx.chat = chat;

    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, true, None, &mut cache);
    let (btn_x, btn_y) = find_copy_button_pos(&buf, area).expect("copy button");

    lx.chat.loading_session = true;
    assert_eq!(
        chat_hit(area, &lx, btn_x, btn_y, &mut cache),
        None,
        "恢复会话加载中只画 loading 占位，旧历史按钮不得穿透命中"
    );
}

#[test]
fn chat_hit_on_sticky_prompt_header_does_not_fall_through_to_history() {
    let area = Rect::new(0, 0, 50, 14);
    let mut lx = Lx::new();
    let mut chat = LxChat::new();
    chat.messages.push(ChatMessageView {
        sequence: 0,
        id: "u-0".into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index: 0,
        kind: "chat".into(),
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: "User question".into(),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            },
        }],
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
    chat.messages.push(assistant_msg(
        "a-1",
        "```rust\nline_1();\nline_2();\nline_3();\nline_4();\nline_5();\nline_6();\nline_7();\nline_8();\nline_9();\n```",
    ));
    chat.follow_bottom = false;
    chat.history_scroll = 2;
    lx.chat = chat;

    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, true, None, &mut cache);

    // 顶行第 0 行在置顶条覆盖范围内，任何列点击都应命中 PromptHeader 而非穿透到代码块 `[c]`。
    assert!(matches!(
        chat_hit(area, &lx, area.right() - 3, area.y, &mut cache),
        Some(LxChatHit::PromptHeader {
            surface: crate::app::state::StickyTargetSurface::MainChat,
            ..
        })
    ));
}

#[test]
fn ready_hit_does_not_panic_when_live_messages_shrink() {
    let area = Rect::new(0, 0, 50, 18);
    let mut lx = Lx::new();
    let mut chat = LxChat::new();
    for index in 0..6 {
        let role = if index % 2 == 0 { "user" } else { "assistant" };
        let mut message = assistant_msg(&format!("m{index}"), "正文内容\n第二行\n第三行");
        message.role = role.into();
        chat.messages.push(message);
    }
    lx.chat = chat;
    lx.chat.follow_bottom = false;
    lx.chat.history_scroll = 4;
    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, true, None, &mut cache);

    // 模拟 /resume 到更短会话：快照仍是 6 条，实时消息只剩 1 条；不重绘直接命中。
    lx.chat.messages.truncate(1);
    let _ = chat_hit(area, &lx, 1, 1, &mut cache);
    let _ = crate::ui::main_content::lx::history_rows(area, &lx, &mut cache);
}

#[test]
fn chat_hit_supports_code_copy_button_in_task_agents_detail_view() {
    let area = Rect::new(0, 0, 60, 22);
    let mut lx = Lx::new();
    let mut run = SubagentRun::from_record(&crate::db::chat::SubagentRecord {
        agent_id: "ag-1".into(),
        nickname: None,
        agent_path: "/root/agent".into(),
        child_session_id: "sess-1".into(),
        parent_session_id: "parent".into(),
        spawn_message_id: None,
        role: crate::chat::agent::AgentRole::Explorer,
        model_provider: String::new(),
        model_id: String::new(),
        model_variant: None,
        status: "completed".into(),
        title: "explore".into(),
        created_at_ms: 0,
        completed_at_ms: Some(100),
        report_json: None,
        report_delivered: false,
    });
    run.loaded = true;
    run.chat.messages.push(assistant_msg(
        "sub-a-1",
        "```python\nprint('from subagent')\n```",
    ));
    lx.agents.runs.push(run);
    lx.task = Some(TaskPage {
        tab: TaskTab::Agents,
        ..Default::default()
    });

    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, true, None, &mut cache);

    let (btn_x, btn_y) = find_copy_button_pos(&buf, area).expect("subagent copy button in buffer");
    assert_eq!(
        chat_hit(area, &lx, btn_x, btn_y, &mut cache),
        Some(LxChatHit::CopyCode("print('from subagent')".into()))
    );
}

#[test]
fn chat_hit_supports_code_copy_button_in_btw_view() {
    let area = Rect::new(0, 0, 60, 22);
    let mut lx = Lx::new();
    lx.task = Some(TaskPage {
        tab: TaskTab::Btw,
        ..Default::default()
    });
    lx.btw.ensure_thread("qa-1");
    let thread = lx.btw.active_thread_mut().expect("thread");
    thread.loaded = true;
    thread.chat.messages.push(assistant_msg(
        "btw-a-1",
        "```python\nprint('from btw')\n```",
    ));

    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, true, None, &mut cache);

    let (btn_x, btn_y) = find_copy_button_pos(&buf, area).expect("btw copy button in buffer");
    assert_eq!(
        chat_hit(area, &lx, btn_x, btn_y, &mut cache),
        Some(LxChatHit::CopyCode("print('from btw')".into()))
    );
}

#[test]
fn chat_hit_supports_code_copy_button_in_task_external_detail_view() {
    let area = Rect::new(0, 0, 60, 24);
    let mut lx = Lx::new();
    lx.task = Some(TaskPage {
        tab: TaskTab::External,
        ..Default::default()
    });
    let mut chat = LxChat::new();
    chat.messages.push(assistant_msg(
        "ext-a-1",
        "```python\nprint('from external')\n```",
    ));
    lx.external_agents.runs.push(ExternalAgentRunView {
        agent_id: "ext-1".into(),
        provider: "opencode".into(),
        acp_session_id: "acp-ext-1".into(),
        title: "Fix auth".into(),
        cwd: "/workspace/demo".into(),
        model: None,
        status: ExternalAgentStatus::Idle,
        started_at_ms: 0,
        last_active_at_ms: None,
        completed_at_ms: None,
        live_activity: None,
        last_report: None,
        error_message: None,
        chat,
        available_models: Vec::new(),
        waiting_interaction: None,
        wait_pending_delivery: false,
    });

    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, true, None, &mut cache);

    let (btn_x, btn_y) = find_copy_button_pos(&buf, area).expect("external copy button in buffer");
    assert_eq!(
        chat_hit(area, &lx, btn_x, btn_y, &mut cache),
        Some(LxChatHit::CopyCode("print('from external')".into()))
    );
}

#[test]
fn chat_hit_allows_jump_bottom_in_btw_view() {
    let area = Rect::new(0, 0, 60, 24);
    let mut lx = Lx::new();
    lx.task = Some(TaskPage {
        tab: TaskTab::Btw,
        ..Default::default()
    });
    lx.btw.ensure_thread("qa-1");
    let thread = lx.btw.active_thread_mut().expect("thread");
    thread.loaded = true;
    thread
        .chat
        .messages
        .push(assistant_msg("btw-a-1", "answer"));
    thread.total_rows = 20;
    thread.visible = 5;
    thread.follow = false;
    thread.scroll = 0;

    let button = crate::ui::main_content::lx::chat_bar::jump_bottom_rect(area, &lx)
        .expect("jump button rect");
    let mut cache = PaneCache::default();
    assert_eq!(
        chat_hit(area, &lx, button.x + 1, button.y, &mut cache),
        Some(LxChatHit::JumpBottom)
    );
}

#[test]
fn sticky_summary_hit_covers_text_and_blocks_trailing_blank_in_main_and_agents() {
    let area = Rect::new(0, 0, 60, 18);
    let mut lx = Lx::new();
    let mut chat = LxChat::new();
    let mut user = assistant_msg("u1", "inspect codebase");
    user.role = "user".into();
    let mut asst = assistant_msg("a1", "");
    asst.steps.clear();
    for idx in 0..10 {
        let pos = idx as i64;
        asst.steps.push(crate::app::state::AssistantStepView::Tool {
            position: pos,
            call: crate::app::state::ToolCallView {
                call_id: format!("c{idx}"),
                name: "read".into(),
                arguments_json: r#"{"path":"src/main.rs"}"#.into(),
                status: crate::app::state::ToolStatus::Completed,
                position: pos,
                summary: None,
                result_json: None,
                error: None,
                detail: None,
                model_output: None,
            },
        });
    }
    chat.messages.push(user);
    chat.messages.push(asst);
    assert!(chat.toggle_summary_group("a1", "c0"));
    chat.follow_bottom = false;
    chat.history_scroll = 4;
    lx.chat = chat;

    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, true, None, &mut cache);

    // 第 0 行命中 PromptHeader
    assert!(matches!(
        chat_hit(area, &lx, area.x + 2, area.y, &mut cache),
        Some(LxChatHit::PromptHeader {
            surface: crate::app::state::StickyTargetSurface::MainChat,
            target_row: 0,
        })
    ));
    // 第 1 行左侧文字列命中 SummaryHeader
    assert!(matches!(
        chat_hit(area, &lx, area.x + 2, area.y + 1, &mut cache),
        Some(LxChatHit::SummaryHeader {
            surface: crate::app::state::StickyTargetSurface::MainChat,
            ref message_id,
            ref anchor_call_id,
            ..
        }) if message_id == "a1" && anchor_call_id == "c0"
    ));
    // 第 1 行最右侧空白列阻断穿透（返回 StickyBlocked，不穿透到底层卡片）
    assert_eq!(
        chat_hit(area, &lx, area.right() - 2, area.y + 1, &mut cache),
        Some(LxChatHit::StickyBlocked)
    );
}
