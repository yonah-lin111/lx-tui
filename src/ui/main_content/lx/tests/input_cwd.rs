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

    // 1. 欢迎页回退：show_input_cwd = true 显示启动工作区路径（默认 muted 样式）。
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
    let welcome_input = layout(area, &lx).input.expect("welcome input rect");
    let startup_start = welcome_input.x + 1;
    let startup_cell = &welcome_buf[(startup_start, welcome_input.y)];
    assert_eq!(startup_cell.fg, Color::Reset);
    assert!(
        startup_cell
            .modifier
            .contains(ratatui::style::Modifier::DIM)
    );
    assert!(
        !startup_cell
            .modifier
            .contains(ratatui::style::Modifier::BOLD)
    );

    // 2. 聊天页回退：show_input_cwd = true 且 active_cwd 生效时使用 `lx_cwd_switched()` 青色高亮。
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
    let chat_input = layout(area, &lx).input.expect("chat input rect");
    let switched_start = chat_input.x + 1;
    let switched_style = crate::ui::style::lx_cwd_switched();
    for offset in 0..u16::try_from("/repo/switched".len()).expect("len fits") {
        let cell = &chat_buf[(switched_start + offset, chat_input.y)];
        assert_eq!(cell.fg, switched_style.fg.unwrap_or(Color::Reset));
        assert!(cell.modifier.contains(ratatui::style::Modifier::BOLD));
        assert!(!cell.modifier.contains(ratatui::style::Modifier::DIM));
    }
}

#[test]
fn standalone_mode_hides_input_cwd_when_width_left_of_sandbox_label_is_below_four_cols() {
    // area.width = 22 -> margin = 0, input.width = 22；
    // 右侧 `Workspace Write` 占 15 列 + 右端 1 列横线，左侧起止余量 = 22 - 16 - 1 - 2 = 3 < 4。
    let area = Rect::new(0, 0, 22, 16);
    let mut lx = Lx::new();
    lx.set_mention_root(Some(PathBuf::from("/repo/startup")));
    lx.cwd_switch.active_cwd = Some(PathBuf::from("/repo/switched"));

    let mut buf = Buffer::empty(area);
    let _ = render_with_input_cwd(
        area,
        &mut buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        true,
    );
    let top = input_top_rule_row(area, &buf, &lx);
    assert!(
        !top.contains("/repo") && !top.contains('…'),
        "窄宽剩余不足 4 列时应隐藏左侧路径，保留右侧权限标签: {top:?}"
    );
    assert!(top.ends_with("─Workspace Write─"), "{top:?}");
}

#[test]
fn top_rule_displays_startup_cwd_when_active_cwd_is_none_even_if_mention_cwd_differs() {
    let area = Rect::new(0, 0, 80, 16);
    let mut lx = Lx::new();
    lx.cwd_switch.startup_cwd = Some(PathBuf::from("/repo/startup"));
    lx.cwd_switch.mention_cwd = Some(PathBuf::from("/repo/manual-cd"));
    lx.cwd_switch.active_cwd = None;
    lx.set_mention_root(Some(PathBuf::from("/repo/manual-cd")));

    let mut buf = Buffer::empty(area);
    let _ = render_with_input_cwd(
        area,
        &mut buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
        true,
    );
    let top = input_top_rule_row(area, &buf, &lx);
    assert!(
        top.starts_with("─/repo/startup──"),
        "Agent 切回启动目录且 mention_cwd 仍在别处时，顶边必须显示启动目录而非 mention_cwd: {top:?}"
    );
    assert!(
        !top.contains("/repo/manual-cd"),
        "顶边不得误显 mention_cwd: {top:?}"
    );
}
