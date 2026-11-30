//! 输入框顶边框左上角路径显隐测试（嵌套在 `lx-tui` 内隐藏 vs 外部独立终端回退显示）。

use std::path::PathBuf;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::*;
use crate::app::state::{AssistantStepView, ChatMessageView, ChatPartView};

fn sample_user_message() -> ChatMessageView {
    ChatMessageView {
        sequence: 0,
        id: "u0".into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index: 0,
        kind: "chat".into(),
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: crate::chat::events::PartKind::Text,
                content: "hello".into(),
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

fn input_top_rule_row(area: Rect, buf: &Buffer, lx: &Lx) -> String {
    let input = layout(area, lx).input.expect("input rect");
    (input.x..input.right())
        .map(|x| buf[(x, input.y)].symbol())
        .collect()
}

#[test]
fn nested_mode_hides_input_cwd_on_both_welcome_and_chat_while_keeping_permission_label() {
    let area = Rect::new(0, 0, 80, 16);
    let mut lx = Lx::new();
    lx.set_mention_root(Some(PathBuf::from("/repo/startup")));
    lx.cwd_switch.active_cwd = Some(PathBuf::from("/repo/switched"));

    // 1. 欢迎页：show_input_cwd = false 隐藏左上角路径，保留右侧权限标签与完整横线。
    let mut welcome_buf = Buffer::empty(area);
    let _ = render_with_input_cwd(
        area,
        &mut welcome_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        false,
    );
    let welcome_top = input_top_rule_row(area, &welcome_buf, &lx);
    assert!(
        !welcome_top.contains("/repo/"),
        "嵌套模式欢迎页输入框顶边不应绘制路径: {welcome_top:?}"
    );
    assert!(welcome_top.starts_with("────"), "{welcome_top:?}");
    assert!(
        welcome_top.ends_with("─Workspace Write─"),
        "{welcome_top:?}"
    );

    // 2. 聊天页（build_chat 路径）：show_input_cwd = false 同样隐藏左上角路径。
    lx.chat.messages.push(sample_user_message());
    let mut chat_buf = Buffer::empty(area);
    let _ = render_with_input_cwd(
        area,
        &mut chat_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        false,
    );
    let chat_top = input_top_rule_row(area, &chat_buf, &lx);
    assert!(
        !chat_top.contains("/repo/"),
        "嵌套模式聊天页输入框顶边不应绘制路径: {chat_top:?}"
    );
    assert!(chat_top.starts_with("────"), "{chat_top:?}");
    assert!(chat_top.ends_with("─Workspace Write─"), "{chat_top:?}");
}

#[test]
fn standalone_mode_shows_input_cwd_fallback_on_both_welcome_and_chat() {
    let area = Rect::new(0, 0, 80, 16);
    let mut lx = Lx::new();
    lx.set_mention_root(Some(PathBuf::from("/repo/startup")));

    // 1. 欢迎页回退：show_input_cwd = true 显示启动工作区路径。
    let mut welcome_buf = Buffer::empty(area);
    let _ = render_with_input_cwd(
        area,
        &mut welcome_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        true,
    );
    let welcome_top = input_top_rule_row(area, &welcome_buf, &lx);
    assert!(
        welcome_top.starts_with("─/repo/startup──"),
        "独立模式欢迎页应回退显示路径: {welcome_top:?}"
    );
    assert!(
        welcome_top.ends_with("─Workspace Write─"),
        "{welcome_top:?}"
    );

    // 2. 聊天页回退：show_input_cwd = true 显示切换后路径。
    lx.cwd_switch.active_cwd = Some(PathBuf::from("/repo/switched"));
    lx.chat.messages.push(sample_user_message());
    let mut chat_buf = Buffer::empty(area);
    let _ = render_with_input_cwd(
        area,
        &mut chat_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        true,
    );
    let chat_top = input_top_rule_row(area, &chat_buf, &lx);
    assert!(
        chat_top.starts_with("─/repo/switched──"),
        "独立模式聊天页应回退显示切换后路径: {chat_top:?}"
    );
    assert!(chat_top.ends_with("─Workspace Write─"), "{chat_top:?}");
}
