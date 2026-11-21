//! `-` 类型命令面板行为：触发条件、过滤、导航、采纳、`Esc` 关闭与空候选退化。

use super::*;
use crate::app::state::todo::TYPE_PANEL_MAX_ROWS;
use crate::config::todo::{CustomTodoType, TodoTypeColor, TodoTypesConfig};

fn type_names(state: &AppState) -> Vec<String> {
    state
        .todo
        .type_panel_candidates()
        .into_iter()
        .map(|entry| entry.name)
        .collect()
}

fn edit_text(state: &AppState) -> String {
    state
        .todo
        .editing()
        .map(|edit| edit.input.text().to_string())
        .unwrap_or_default()
}

fn edit_cursor(state: &AppState) -> usize {
    state.todo.editing().map_or(0, |edit| edit.input.cursor())
}

fn open_new_edit(state: &mut AppState) {
    assert!(begin_todo_edit(state, TodoEditTarget::New));
}

#[test]
fn dash_opens_panel_with_all_types_and_empty_query() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    assert!(apply_todo_key(&mut state, TodoKey::Char('-')));

    assert!(state.todo.type_panel_open());
    assert_eq!(
        type_names(&state),
        ["add", "bug", "fix", "refactor", "docs", "chore"],
        "空查询返回全部内置类型"
    );
    assert_eq!(state.todo.type_panel_active(), 0);
}

#[test]
fn dash_query_filters_types_and_resets_highlight() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "-");
    assert!(apply_todo_key(&mut state, TodoKey::Down));
    assert_eq!(state.todo.type_panel_active(), 1);

    type_text(&mut state, "bu");
    assert!(state.todo.type_panel_open());
    assert_eq!(type_names(&state), ["bug"]);
    assert_eq!(state.todo.type_panel_active(), 0, "查询变化重置高亮");

    type_text(&mut state, "zzz");
    assert!(state.todo.type_panel_open(), "无匹配时面板仍打开");
    assert!(type_names(&state).is_empty());
}

#[test]
fn dash_navigation_wraps_and_scrolls_with_long_candidate_lists() {
    let mut state = todo_state(&[]);
    let custom = (0..8)
        .map(|index| CustomTodoType {
            name: format!("tag{index}"),
            color: TodoTypeColor::Blue,
        })
        .collect();
    assert!(state.todo.set_types(TodoTypesConfig {
        custom_types: custom
    }));
    open_new_edit(&mut state);
    type_text(&mut state, "-");
    let total = type_names(&state).len();
    assert!(total > TYPE_PANEL_MAX_ROWS, "前提：候选超过可视行数");

    assert!(apply_todo_key(&mut state, TodoKey::Up));
    assert_eq!(state.todo.type_panel_active(), total - 1, "Up 循环到末尾");
    assert!(
        state.todo.type_panel_scroll() > 0,
        "高亮移动后窗口跟随，保证末尾项可见"
    );

    assert!(apply_todo_key(&mut state, TodoKey::Down));
    assert_eq!(state.todo.type_panel_active(), 0, "Down 循环回开头");
    assert_eq!(state.todo.type_panel_scroll(), 0);
}

#[test]
fn tab_adopts_active_type_and_stays_in_edit_mode() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "-bu");

    assert!(apply_todo_key(&mut state, TodoKey::Tab));

    assert_eq!(edit_text(&state), "bug: ");
    assert_eq!(edit_cursor(&state), 5, "光标停在 `<type>: ` 之后");
    assert!(state.todo.is_editing(), "采纳后保持编辑态");
    assert!(!state.todo.type_panel_open(), "采纳后面板关闭");
    assert!(state.todo.is_empty(), "未提交前不产生条目");
}

#[test]
fn adoption_replaces_token_and_preserves_trailing_text_with_single_space() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "-bu rest");
    assert!(!state.todo.type_panel_open(), "光标越过首 token 后面板关闭");
    for _ in 0..5 {
        apply_todo_key(&mut state, TodoKey::Left);
    }
    assert!(state.todo.type_panel_open(), "光标回到首 token 内重新打开");
    assert_eq!(edit_cursor(&state), 3);

    assert!(apply_todo_key(&mut state, TodoKey::Tab));

    assert_eq!(edit_text(&state), "bug: rest", "不产生双空格");
    assert_eq!(edit_cursor(&state), 5);
    assert!(state.todo.is_editing());
}

#[test]
fn enter_adopts_type_before_committing() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "-fi");

    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    assert_eq!(edit_text(&state), "fix: ");
    assert!(state.todo.is_editing(), "第一次 Enter 只采纳类型");

    type_text(&mut state, "crash");
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    assert_eq!(texts(&state), ["fix: crash"]);
    assert!(!state.todo.is_editing());
}

#[test]
fn dash_later_in_text_never_opens_panel() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "add: foo -bar");

    assert!(!state.todo.type_panel_open());
    assert!(type_names(&state).is_empty());
}

#[test]
fn space_after_dash_closes_panel_and_backspace_reopens() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "-");
    assert!(state.todo.type_panel_open());

    assert!(apply_todo_key(&mut state, TodoKey::Space));
    assert!(!state.todo.type_panel_open(), "`- ` 关闭面板");

    assert!(apply_todo_key(&mut state, TodoKey::Backspace));
    assert!(state.todo.type_panel_open(), "删掉空格后重新打开");

    assert!(apply_todo_key(&mut state, TodoKey::Backspace));
    assert!(!state.todo.type_panel_open(), "删掉 `-` 后面板关闭");
}

#[test]
fn esc_dismisses_panel_without_cancelling_edit_and_second_esc_cancels() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "-bu");
    assert!(state.todo.type_panel_open());

    assert!(apply_todo_key(&mut state, TodoKey::Esc));
    assert!(state.todo.is_editing(), "第一次 Esc 只关闭面板");
    assert!(!state.todo.type_panel_open());
    assert_eq!(edit_text(&state), "-bu");

    // 继续输入仍不重新弹出（抑制态持续到前缀离开首 token）。
    type_text(&mut state, "g");
    assert!(!state.todo.type_panel_open());

    assert!(apply_todo_key(&mut state, TodoKey::Esc));
    assert!(!state.todo.is_editing(), "第二次 Esc 取消编辑");
}

#[test]
fn cleared_prefix_resets_esc_suppression() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "-");
    assert!(apply_todo_key(&mut state, TodoKey::Esc));
    assert!(!state.todo.type_panel_open());

    assert!(apply_todo_key(&mut state, TodoKey::Backspace));
    type_text(&mut state, "-");
    assert!(
        state.todo.type_panel_open(),
        "清空 `-` 前缀后重新输入应恢复自动弹出"
    );
}

#[test]
fn enter_with_no_matches_commits_normally() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "-zzz");
    assert!(state.todo.type_panel_open());
    assert!(type_names(&state).is_empty());

    assert!(apply_todo_key(&mut state, TodoKey::Enter));

    assert_eq!(texts(&state), ["-zzz"], "空候选时 Enter 走普通提交");
    assert!(!state.todo.is_editing());
}

#[test]
fn tab_with_no_matches_is_noop() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "-zzz");

    assert!(!apply_todo_key(&mut state, TodoKey::Tab));
    assert_eq!(edit_text(&state), "-zzz");
    assert!(state.todo.is_editing());
}

#[test]
fn set_types_clamps_open_panel_selection() {
    let mut state = todo_state(&[]);
    let custom = (0..4)
        .map(|index| CustomTodoType {
            name: format!("tag{index}"),
            color: TodoTypeColor::Teal,
        })
        .collect();
    assert!(state.todo.set_types(TodoTypesConfig {
        custom_types: custom
    }));
    open_new_edit(&mut state);
    type_text(&mut state, "-tag");
    let total = type_names(&state).len();
    assert!(total > 1);
    for _ in 0..total - 1 {
        assert!(apply_todo_key(&mut state, TodoKey::Down));
    }
    assert_eq!(state.todo.type_panel_active(), total - 1);

    // 自定义类型整体删除后，高亮必须钳回内置候选范围。
    assert!(state.todo.set_types(TodoTypesConfig::default()));
    assert!(type_names(&state).is_empty());
    assert_eq!(state.todo.type_panel_active(), 0);
}

#[test]
fn paste_updates_panel_query() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    assert!(apply_todo_paste(&mut state, "-bu"));

    assert!(state.todo.type_panel_open());
    assert_eq!(type_names(&state), ["bug"], "粘贴后立即按新查询过滤");
}
