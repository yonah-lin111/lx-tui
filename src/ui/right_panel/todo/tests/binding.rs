//! Todo 绑定 Prompt 页的状态框方括号着色：仅方括号 Amber，中间状态字形保持原状态色。

use std::path::PathBuf;

use super::*;
use crate::db::{PromptTodoBinding, PromptTodoPageBinding};

/// 在未打开工作区的 DB 快照里写入一条绑定（覆盖跨工作区判定路径）。
fn bind_via_index(state: &mut AppState, binding: PromptTodoBinding) {
    state
        .todo
        .replace_saved_prompt_bindings(vec![PromptTodoPageBinding {
            workspace_path: PathBuf::from("/tmp/lx-todo-binding-other-workspace"),
            prompt_id: 1,
            page_id: 1,
            binding,
            updated_at: 10,
        }]);
}

/// 三个状态框字符格：`(`, `中`, `)`。
fn bracket_cells(buffer: &Buffer, list: Rect, y: u16) -> [&ratatui::buffer::Cell; 3] {
    let x = row_status_x(list);
    [
        &buffer[(x, y)],
        &buffer[(x.saturating_add(1), y)],
        &buffer[(x.saturating_add(2), y)],
    ]
}

fn status_fg(status: TodoStatus) -> Color {
    let style = match status {
        TodoStatus::Todo => style::todo_status_open(),
        TodoStatus::InProgress => style::todo_status_active(),
        TodoStatus::Done => style::todo_status_done(),
    };
    style.fg.unwrap_or(Color::Reset)
}

#[test]
fn bound_single_status_brackets_are_amber_and_middle_keeps_status_color() {
    for (status, middle) in [
        (TodoStatus::Todo, " "),
        (TodoStatus::InProgress, "~"),
        (TodoStatus::Done, "x"),
    ] {
        let mut state = AppState::demo();
        let today = state.todo.today_date().to_string();
        let mut record = TodoRecord::new_on(&today, "task", status, TodoPriority::P1, 0);
        record.id = "todo-bound".into();
        state.todo.replace(vec![record]);
        bind_via_index(&mut state, PromptTodoBinding::Item("todo-bound".into()));

        let area = panel(44);
        let list = list_rect(area);
        let (buffer, _) = render_panel(&state, area);
        let [open, center, close] = bracket_cells(&buffer, list, list.y);

        assert_eq!(open.symbol(), "[", "{status:?}");
        assert_eq!(center.symbol(), middle, "{status:?}");
        assert_eq!(close.symbol(), "]", "{status:?}");
        let amber = Color::Indexed(214);
        assert_eq!(open.fg, amber, "{status:?} 左括号必须 Amber");
        assert_eq!(close.fg, amber, "{status:?} 右括号必须 Amber");
        assert_ne!(center.fg, amber, "{status:?} 中间字形禁止 Amber");
        assert_eq!(
            center.fg,
            status_fg(status),
            "{status:?} 中间字形保持原状态色"
        );
        if status == TodoStatus::InProgress {
            let body = &buffer[(row_text_x(list), list.y)];
            assert_eq!(
                body.fg,
                style::text().fg.unwrap_or(Color::Reset),
                "已绑定进行中条目的正文必须保持默认色"
            );
        }
    }
}

#[test]
fn bound_status_brackets_keep_selection_background() {
    let mut state = AppState::demo();
    state.set_focus(crate::app::state::FocusedContainer::Todo);
    let today = state.todo.today_date().to_string();
    let mut record = TodoRecord::new_on(&today, "selected", TodoStatus::Todo, TodoPriority::P1, 0);
    record.id = "todo-selected".into();
    state.todo.replace(vec![record]);
    bind_via_index(&mut state, PromptTodoBinding::Item("todo-selected".into()));

    let area = panel(44);
    let list = list_rect(area);
    let (buffer, _) = render_panel(&state, area);
    let [open, center, close] = bracket_cells(&buffer, list, list.y);
    let selection = style::selection().bg;
    for cell in [open, center, close] {
        assert_eq!(
            cell.bg,
            selection.unwrap_or(Color::Reset),
            "选中底色不得被状态框覆盖"
        );
    }
}

#[test]
fn unbound_single_status_brackets_keep_status_color() {
    for status in [TodoStatus::Todo, TodoStatus::InProgress, TodoStatus::Done] {
        let mut state = AppState::demo();
        let today = state.todo.today_date().to_string();
        state.todo.replace(vec![TodoRecord::new_on(
            &today,
            "task",
            status,
            TodoPriority::P1,
            0,
        )]);

        let area = panel(44);
        let list = list_rect(area);
        let (buffer, _) = render_panel(&state, area);
        let [open, center, close] = bracket_cells(&buffer, list, list.y);
        let expected = status_fg(status);
        assert_eq!(open.fg, expected, "{status:?} 未绑定左括号保持原色");
        assert_eq!(center.fg, expected, "{status:?}");
        assert_eq!(close.fg, expected, "{status:?} 未绑定右括号保持原色");
        assert_ne!(open.fg, Color::Indexed(214), "{status:?}");
    }
}

fn grouped_state(group_binding: Option<PromptTodoBinding>) -> AppState {
    let mut state = AppState::demo();
    let today = state.todo.today_date().to_string();
    let mut first = TodoRecord::new_on(
        &today,
        "group a",
        TodoStatus::InProgress,
        TodoPriority::P1,
        0,
    )
    .with_group_id(Some("grp-bound".into()));
    first.id = "group-a".into();
    let mut second = TodoRecord::new_on(
        &today,
        "group b",
        TodoStatus::InProgress,
        TodoPriority::P2,
        1,
    )
    .with_group_id(Some("grp-bound".into()));
    second.id = "group-b".into();
    state.todo.replace(vec![first, second]);
    if let Some(binding) = group_binding {
        bind_via_index(&mut state, binding);
    }
    state
}

#[test]
fn bound_group_anchor_brackets_are_amber_with_status_middle() {
    let state = grouped_state(Some(PromptTodoBinding::Group("grp-bound".into())));
    let area = panel(44);
    let list = list_rect(area);
    let (buffer, _) = render_panel(&state, area);
    let [open, center, close] = bracket_cells(&buffer, list, list.y);

    assert_eq!(open.symbol(), "[");
    assert_eq!(center.symbol(), "~");
    assert_eq!(close.symbol(), "]");
    assert_eq!(open.fg, Color::Indexed(214));
    assert_eq!(close.fg, Color::Indexed(214));
    assert_eq!(center.fg, status_fg(TodoStatus::InProgress));

    // 非锚点成员行不画状态框，方括号只出现在锚点行。
    let (next, _) = render_panel(&state, area);
    let member = bracket_cells(&next, list, list.y + 1);
    assert_ne!(member[0].symbol(), "[", "成员行不得重复画状态框");
}

#[test]
fn any_group_member_binding_lights_the_group_anchor() {
    let state = grouped_state(Some(PromptTodoBinding::Item("group-b".into())));
    let record = state.todo.items()[0].clone();
    assert!(
        state.is_todo_record_bound(&record),
        "组内任一成员被绑定时整组视为已绑定"
    );

    let area = panel(44);
    let list = list_rect(area);
    let (buffer, _) = render_panel(&state, area);
    let [open, center, close] = bracket_cells(&buffer, list, list.y);
    assert_eq!(open.symbol(), "[");
    assert_eq!(open.fg, Color::Indexed(214));
    assert_eq!(close.fg, Color::Indexed(214));
    assert_eq!(center.fg, status_fg(TodoStatus::InProgress));
    assert!(
        row_text(&buffer, list, list.y).starts_with("❯ [~] P1 group a"),
        "首条应保留组级 P1 与列 9 正文: {:?}",
        row_text(&buffer, list, list.y)
    );
    assert!(
        row_text(&buffer, list, list.y + 1).starts_with("      └─ group b"),
        "子项无 P(n) 且正文从列 9 起: {:?}",
        row_text(&buffer, list, list.y + 1)
    );
}

#[test]
fn bound_group_displays_highest_member_priority_on_anchor_only() {
    let mut state = AppState::demo();
    let today = state.todo.today_date().to_string();
    let mut first = TodoRecord::new_on(
        &today,
        "group a",
        TodoStatus::InProgress,
        TodoPriority::P2,
        0,
    )
    .with_group_id(Some("grp-bound-prio".into()));
    first.id = "ga".into();
    let mut second = TodoRecord::new_on(
        &today,
        "group b",
        TodoStatus::InProgress,
        TodoPriority::P0,
        1,
    )
    .with_group_id(Some("grp-bound-prio".into()));
    second.id = "gb".into();
    state.todo.replace(vec![first, second]);
    bind_via_index(&mut state, PromptTodoBinding::Item("gb".into()));

    let area = panel(44);
    let list = list_rect(area);
    let (buffer, _) = render_panel(&state, area);
    let [open, center, close] = bracket_cells(&buffer, list, list.y);
    assert_eq!(open.fg, Color::Indexed(214));
    assert_eq!(close.fg, Color::Indexed(214));
    assert_eq!(center.fg, status_fg(TodoStatus::InProgress));
    assert!(
        row_text(&buffer, list, list.y).starts_with("❯ [~] P0 group a"),
        "已绑定组首条仍展示组内最高 P0: {:?}",
        row_text(&buffer, list, list.y)
    );
    assert!(
        row_text(&buffer, list, list.y + 1).starts_with("      └─ group b"),
        "已绑定组子项不展示 P(n) 且正文在列 9: {:?}",
        row_text(&buffer, list, list.y + 1)
    );
    assert_eq!(
        priority_at(area, &state, row_priority_x(list), list.y),
        Some(1)
    );
    assert_eq!(
        priority_at(area, &state, row_priority_x(list), list.y + 1),
        None
    );
}

#[test]
fn unbound_group_anchor_keeps_status_color() {
    let state = grouped_state(None);
    let area = panel(44);
    let list = list_rect(area);
    let (buffer, _) = render_panel(&state, area);
    let [open, center, close] = bracket_cells(&buffer, list, list.y);
    assert_eq!(open.fg, status_fg(TodoStatus::InProgress));
    assert_eq!(center.fg, status_fg(TodoStatus::InProgress));
    assert_eq!(close.fg, status_fg(TodoStatus::InProgress));
}

#[test]
fn bound_group_ghost_anchor_keeps_amber_brackets() {
    let mut state = grouped_state(Some(PromptTodoBinding::Group("grp-bound".into())));
    assert!(crate::app::update::begin_todo_edit(
        &mut state,
        crate::app::state::TodoEditTarget::AfterGrouped(0)
    ));

    let area = panel(44);
    let list = list_rect(area);
    let (buffer, _) = render_panel(&state, area);
    // 2 条已绑定组在首项之后插入幽灵行（3 槽，锚点固定在首条 display 0 即 list.y）。
    let [open, center, close] = bracket_cells(&buffer, list, list.y);
    assert_eq!(open.symbol(), "[");
    assert_eq!(center.symbol(), "~");
    assert_eq!(close.symbol(), "]");
    assert_eq!(
        open.fg,
        Color::Indexed(214),
        "插入组内幽灵行时首条锚点左括号必须保持 Amber"
    );
    assert_eq!(
        close.fg,
        Color::Indexed(214),
        "插入组内幽灵行时首条锚点右括号必须保持 Amber"
    );
    assert_eq!(center.fg, status_fg(TodoStatus::InProgress));

    let ghost = bracket_cells(&buffer, list, list.y + 1);
    assert_ne!(ghost[0].symbol(), "[", "组内幽灵子项不得重复绘制状态框");
}
