//! Move todo 弹窗的几何、命中与渲染测试。

use std::path::PathBuf;

use super::*;

use crate::app::overlay::{MoveTodoDialog, MoveTodoMode, MoveTodoTarget, TextInput};
use crate::app::state::todo::TodoScope;
use crate::ui::widgets;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

const SCREEN: Rect = Rect {
    x: 0,
    y: 0,
    width: 80,
    height: 24,
};

fn target(name: &str, closed: bool) -> MoveTodoTarget {
    if name == "Global" {
        MoveTodoTarget {
            scope: TodoScope::Global,
            label: "Global".to_string(),
            closed,
            is_remote: false,
        }
    } else {
        MoveTodoTarget {
            scope: TodoScope::Workspace(PathBuf::from(format!("/tmp/{name}"))),
            label: name.to_string(),
            closed,
            is_remote: false,
        }
    }
}

fn targets(count: usize) -> Vec<MoveTodoTarget> {
    (0..count)
        .map(|i| {
            if i == 0 {
                target("Global", false)
            } else {
                target(&format!("ws-{i}"), i % 2 == 1)
            }
        })
        .collect()
}

fn make_dialog(
    targets: Vec<MoveTodoTarget>,
    group: Option<(String, usize)>,
    selected: usize,
) -> MoveTodoDialog {
    let mut dialog = MoveTodoDialog::new(
        "todo-1".to_string(),
        TodoScope::Workspace(PathBuf::from("/tmp/source")),
        "source".to_string(),
        group,
        targets,
    );
    dialog.selected = selected;
    dialog
}

fn draw(
    dialog: &MoveTodoDialog,
    width: u16,
    height: u16,
) -> (Vec<String>, Buffer, Option<(u16, u16)>) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test backend");
    let mut cursor = None;
    terminal
        .draw(|frame| {
            cursor = render_move_todo(frame, frame.area(), dialog);
        })
        .expect("draw succeeds");
    let buffer = terminal.backend().buffer().clone();
    let lines = (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect()
        })
        .collect();
    (lines, buffer, cursor)
}

#[test]
fn standalone_item_hides_mode_toggle_and_matches_new_agent_height() {
    let height = |count| {
        let dialog = make_dialog(targets(count), None, 0);
        move_todo_shell(SCREEN, &dialog)
            .expect("shell fits")
            .area
            .height
    };
    assert_eq!(height(0), 9);
    assert_eq!(height(1), 9);
    assert_eq!(height(2), 10);
    assert_eq!(height(8), 16);
    assert_eq!(height(20), 16, "超过 8 条按 8 条计算");

    let dialog = make_dialog(targets(3), None, 0);
    let shell = move_todo_shell(SCREEN, &dialog).expect("shell fits");
    assert_eq!(move_todo_mode_rects(&shell, &dialog), None);
    assert_eq!(
        move_todo_mode_at(&shell, &dialog, shell.inner.x, shell.inner.y),
        None
    );
    assert_eq!(
        move_todo_search_rect(&shell, &dialog),
        Some(Rect::new(
            shell.inner.x,
            shell.inner.y,
            shell.inner.width,
            1
        ))
    );
    assert_eq!(move_todo_max_rows(&shell, &dialog), 3);

    let (lines, _, _) = draw(&dialog, 80, 24);
    assert!(lines.iter().any(|l| l.contains("Move todo")));
    assert!(!lines.iter().any(|l| l.contains("This item")));
    assert!(!lines.iter().any(|l| l.contains("Entire group")));
}

#[test]
fn grouped_item_shows_mode_toggle_and_maps_mode_hits() {
    let height = |count| {
        let dialog = make_dialog(targets(count), Some(("g1".into(), 3)), 0);
        move_todo_shell(SCREEN, &dialog)
            .expect("shell fits")
            .area
            .height
    };
    assert_eq!(height(0), 11);
    assert_eq!(height(1), 11);
    assert_eq!(height(2), 12);
    assert_eq!(height(8), 18);
    assert_eq!(height(20), 18);

    let mut dialog = make_dialog(targets(3), Some(("g1".into(), 3)), 0);
    let shell = move_todo_shell(SCREEN, &dialog).expect("shell");
    let (single_rect, group_rect) =
        move_todo_mode_rects(&shell, &dialog).expect("mode rects visible");
    assert_eq!(single_rect.y, shell.inner.y);
    assert_eq!(group_rect.y, shell.inner.y);
    assert_eq!(
        move_todo_mode_at(&shell, &dialog, single_rect.x + 1, single_rect.y),
        Some(MoveTodoMode::SingleItem)
    );
    assert_eq!(
        move_todo_mode_at(&shell, &dialog, group_rect.x + 1, group_rect.y),
        Some(MoveTodoMode::EntireGroup)
    );
    // 间隔空白与搜索行均不命中模式按钮
    assert_eq!(
        move_todo_mode_at(&shell, &dialog, single_rect.right(), single_rect.y),
        None
    );
    assert_eq!(
        move_todo_search_rect(&shell, &dialog),
        Some(Rect::new(
            shell.inner.x,
            shell.inner.y + 2,
            shell.inner.width,
            1
        ))
    );
    assert_eq!(move_todo_max_rows(&shell, &dialog), 3);

    let (lines, buffer, cursor) = draw(&dialog, 80, 24);
    assert!(lines.iter().any(|l| l.contains("This item")));
    assert!(lines.iter().any(|l| l.contains("Entire group (3)")));
    assert_eq!(
        buffer[(single_rect.x, single_rect.y)].bg,
        style::right_tab_active().bg.unwrap_or(Color::Reset),
        "默认高亮 This item"
    );
    assert_ne!(
        buffer[(group_rect.x, group_rect.y)].bg,
        style::right_tab_active().bg.unwrap_or(Color::Reset)
    );
    assert!(
        cursor.is_some_and(|(x, y)| x > shell.inner.x && y == shell.inner.y + 2),
        "光标停在模式栏下方的搜索框行"
    );

    dialog.mode = MoveTodoMode::EntireGroup;
    let (_, buffer2, _) = draw(&dialog, 80, 24);
    assert_eq!(
        buffer2[(group_rect.x, group_rect.y)].bg,
        style::right_tab_active().bg.unwrap_or(Color::Reset),
        "切到 Entire group 后胶囊高亮切换"
    );
    assert_ne!(
        buffer2[(single_rect.x, single_rect.y)].bg,
        style::right_tab_active().bg.unwrap_or(Color::Reset)
    );
}

#[test]
fn search_filtering_and_row_hit_mapping() {
    let mut dialog = make_dialog(
        vec![
            target("Global", false),
            target("alpha", false),
            target("beta-repo", true),
            target("gamma", false),
        ],
        Some(("g1".into(), 2)),
        0,
    );
    dialog.query = TextInput::new("beta");
    assert_eq!(dialog.filtered_indices(), vec![2]);

    let shell = move_todo_shell(SCREEN, &dialog).expect("shell");
    let rows_rect = move_todo_rows_rect(&shell, &dialog).expect("rows rect");
    assert_eq!(rows_rect.y, shell.inner.y + 4);
    assert_eq!(
        move_todo_row_at(&shell, &dialog, rows_rect.x, rows_rect.y),
        Some(0)
    );
    assert_eq!(
        move_todo_row_at(&shell, &dialog, rows_rect.x, rows_rect.y + 1),
        None
    );

    let (lines, _, _) = draw(&dialog, 80, 24);
    assert!(lines.iter().any(|l| l.contains("beta-repo (closed)")));
    assert!(!lines.iter().any(|l| l.contains("Global")));
    assert!(!lines.iter().any(|l| l.contains("alpha")));
}

#[test]
fn scrollbar_and_row_hit_exclude_track_and_respect_viewport() {
    let mut dialog = make_dialog(targets(10), Some(("g1".into(), 2)), 0);
    dialog.viewport = Some(3);
    let short_screen = Rect::new(0, 0, 80, 12);
    let shell = move_todo_shell(short_screen, &dialog).expect("short shell");
    let rows_rect = move_todo_rows_rect(&shell, &dialog).expect("rows rect");
    assert_eq!(rows_rect.height, 2);

    let bar = move_todo_scrollbar(&shell, &dialog).expect("overflow scrollbar");
    assert_eq!(bar.track.x, rows_rect.right() - 1);
    assert_eq!(
        move_todo_row_at(&shell, &dialog, rows_rect.x, rows_rect.y),
        Some(3),
        "显式视口起点映射到第 3 个候选"
    );
    assert_eq!(
        move_todo_row_at(&shell, &dialog, bar.track.x, rows_rect.y),
        None,
        "滚动条列不命中候选行"
    );
    assert_eq!(
        move_todo_row_at(&shell, &dialog, rows_rect.x, rows_rect.bottom()),
        None,
        "可视窗口外不命中"
    );
}

#[test]
fn empty_targets_and_no_matches_disable_move_button() {
    let empty_dialog = make_dialog(Vec::new(), None, 0);
    let (lines, buffer, _) = draw(&empty_dialog, 80, 24);
    assert!(lines.iter().any(|l| l.contains("No other workspaces")));
    let shell = move_todo_shell(SCREEN, &empty_dialog).expect("shell");
    let rects = widgets::modal::button_row(
        shell.inner,
        &MOVE_TODO_BUTTONS,
        BUTTON_GAP,
        shell.inner.height.saturating_sub(1),
    );
    assert_ne!(
        buffer[(rects[0].x, rects[0].y)].bg,
        Color::Cyan,
        "无目标时 move 主按钮置灰禁用"
    );

    let mut no_match = make_dialog(targets(3), Some(("g1".into(), 2)), 0);
    no_match.query = TextInput::new("zzz");
    let (lines2, buffer2, _) = draw(&no_match, 80, 24);
    assert!(lines2.iter().any(|l| l.contains("No matching workspaces")));
    let shell2 = move_todo_shell(SCREEN, &no_match).expect("shell2");
    let rects2 = widgets::modal::button_row(
        shell2.inner,
        &MOVE_TODO_BUTTONS,
        BUTTON_GAP,
        shell2.inner.height.saturating_sub(1),
    );
    assert_ne!(
        buffer2[(rects2[0].x, rects2[0].y)].bg,
        Color::Cyan,
        "搜索无匹配时 move 主按钮置灰禁用"
    );
}

#[test]
fn button_hit_targets_move_and_cancel_and_highlights_selected_row() {
    let dialog = make_dialog(targets(3), None, 1);
    let (lines, buffer, _) = draw(&dialog, 80, 24);
    assert!(lines.iter().any(|l| l.contains("move")));
    assert!(lines.iter().any(|l| l.contains("cancel")));

    let shell = move_todo_shell(SCREEN, &dialog).expect("shell");
    let rects = widgets::modal::button_row(
        shell.inner,
        &MOVE_TODO_BUTTONS,
        BUTTON_GAP,
        shell.inner.height.saturating_sub(1),
    );
    assert_eq!(
        buffer[(rects[0].x, rects[0].y)].bg,
        Color::Cyan,
        "有目标时 move 主按钮启用"
    );
    assert_eq!(
        move_todo_button_at(&shell, rects[0].x + 1, rects[0].y),
        Some(MoveTodoButton::Move)
    );
    assert_eq!(
        move_todo_button_at(&shell, rects[1].x + 1, rects[1].y),
        Some(MoveTodoButton::Cancel)
    );
    assert_eq!(
        move_todo_button_at(&shell, shell.inner.x, shell.inner.y),
        None
    );

    let rows_rect = move_todo_rows_rect(&shell, &dialog).expect("rows");
    assert_eq!(
        buffer[(rows_rect.x, rows_rect.y + 1)].bg,
        Color::Indexed(240),
        "选中行铺 overlay_selection 底色"
    );
    assert_eq!(
        buffer[(rows_rect.x, rows_rect.y)].bg,
        Color::Reset,
        "未选中行不铺底色"
    );
}

#[test]
fn title_shows_source_scope_with_styles_and_degrades_on_long_or_narrow_width() {
    use ratatui::style::Modifier;

    // 1. 普通工作区：标题行显示 `Move todo · from source`，三段样式分别为 strong / muted / accent。
    let ws_dialog = make_dialog(targets(2), None, 0);
    let shell = move_todo_shell(SCREEN, &ws_dialog).expect("shell");
    let (lines, buffer, _) = draw(&ws_dialog, 80, 24);
    let title_y = shell.area.y + 1;
    let title_line = &lines[usize::from(title_y)];
    assert!(
        title_line.contains("Move todo · from source"),
        "title line: {title_line:?}"
    );
    let title_x = shell.area.x + 2;
    assert!(
        buffer[(title_x, title_y)].modifier.contains(Modifier::BOLD),
        "Move todo 保持加粗"
    );
    assert!(
        buffer[(title_x + 11, title_y)]
            .modifier
            .contains(Modifier::DIM),
        "· from 连接段使用 muted"
    );
    assert_eq!(
        buffer[(title_x + 17, title_y)].fg,
        Color::Cyan,
        "来源工作区使用 accent"
    );

    // 2. Global 来源：标题行显示 `Move todo · from Global`。
    let global_dialog = MoveTodoDialog::new(
        "todo-g".into(),
        TodoScope::Global,
        "Global".into(),
        None,
        targets(2),
    );
    let (global_lines, _, _) = draw(&global_dialog, 80, 24);
    assert!(
        global_lines
            .iter()
            .any(|l| l.contains("Move todo · from Global")),
        "{global_lines:?}"
    );

    // 3. 超长中英文来源名：只截断来源名并追加 `…`，不破坏 `Move todo` 与右边框。
    let long_dialog = MoveTodoDialog::new(
        "todo-long".into(),
        TodoScope::Workspace(PathBuf::from("/tmp/long")),
        "超长工作区名称-workspace-with-a-very-long-name-1234567890".into(),
        None,
        targets(2),
    );
    let long_shell = move_todo_shell(SCREEN, &long_dialog).expect("shell");
    let (long_lines, long_buf, _) = draw(&long_dialog, 80, 24);
    let long_y = long_shell.area.y + 1;
    assert!(long_lines[usize::from(long_y)].contains("Move todo · from "));
    assert!(long_lines[usize::from(long_y)].contains('…'));
    assert_eq!(
        long_buf[(long_shell.area.right() - 1, long_y)].symbol(),
        "│",
        "长来源名不得覆盖模态右边框"
    );

    // 4. 窄屏下放不下 ` · from ` 时平滑退化为仅展示 `Move todo`，不留残缺前缀。
    let (narrow_lines, _, _) = draw(&ws_dialog, 20, 24);
    assert!(narrow_lines.iter().any(|l| l.contains("Move todo")));
    assert!(!narrow_lines.iter().any(|l| l.contains("from")));
}

#[test]
fn short_screen_height_5_skips_title_and_keeps_search_row_clean() {
    let dialog = make_dialog(targets(3), None, 0);
    let short_screen = Rect::new(0, 0, 80, 5);
    let shell = move_todo_shell(short_screen, &dialog).expect("shell fits height 5");
    assert_eq!(shell.area.height, 5);
    assert_eq!(shell.inner.y, shell.area.y + 1);

    let (lines, _, cursor) = draw(&dialog, 80, 5);
    let search_row = usize::from(shell.area.y + 1);
    assert!(
        !lines[search_row].contains("Move todo"),
        "短屏高度 5 不得把标题写进搜索行: {:?}",
        lines[search_row]
    );
    assert!(
        !lines[search_row].contains("from"),
        "短屏高度 5 搜索行不得残留 from: {:?}",
        lines[search_row]
    );
    assert!(
        lines[search_row].contains(text::MOVE_TODO_SEARCH_PLACEHOLDER),
        "搜索行应正常显示占位符: {:?}",
        lines[search_row]
    );
    assert!(
        cursor.is_some_and(|(_, y)| y == shell.area.y + 1),
        "光标仍落在搜索行"
    );

    let mut query_dialog = dialog;
    query_dialog.query = TextInput::new("beta");
    let (query_lines, _, _) = draw(&query_dialog, 80, 5);
    assert!(query_lines[search_row].contains("beta"));
    assert!(!query_lines[search_row].contains("Move todo"));
    assert!(!query_lines[search_row].contains("from"));
}

#[test]
fn title_sanitizes_control_characters_in_source_label() {
    let dialog = MoveTodoDialog::new(
        "todo-ctrl".into(),
        TodoScope::Workspace(PathBuf::from("/tmp/ctrl")),
        "alpha\nbeta\tgamma\x07delta".into(),
        None,
        targets(2),
    );
    let shell = move_todo_shell(SCREEN, &dialog).expect("shell fits");
    let title_y = shell.area.y + 1;
    let (lines, buffer, _) = draw(&dialog, 80, 24);
    let title_line = &lines[usize::from(title_y)];
    assert!(
        title_line.contains("Move todo · from alpha beta gamma delta"),
        "控制字符应替换为单空格且不得在 \\n 处截断: {title_line:?}"
    );
    for x in shell.area.x..shell.area.right() {
        assert!(
            !buffer[(x, title_y)].symbol().chars().any(char::is_control),
            "单元格 ({x}, {title_y}) 不得写入控制字符"
        );
    }

    // 纯控制字符与空白的 source_label 清理后为空，应退化为仅展示 `Move todo`。
    let blank_ctrl_dialog = MoveTodoDialog::new(
        "todo-ctrl-blank".into(),
        TodoScope::Workspace(PathBuf::from("/tmp/ctrl-blank")),
        "\n\t\x1b ".into(),
        None,
        targets(2),
    );
    let (blank_lines, _, _) = draw(&blank_ctrl_dialog, 80, 24);
    let blank_title = &blank_lines[usize::from(title_y)];
    assert!(blank_title.contains("Move todo"));
    assert!(!blank_title.contains("from"));
}
