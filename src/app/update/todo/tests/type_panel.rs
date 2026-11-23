//! `/` 类型命令面板行为：触发条件、过滤、导航、采纳、`Esc` 关闭、
//! 既有正文保留与空候选退化。

use super::*;
use crate::app::state::todo::TodoTypeTab;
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

/// 打开既有条目的编辑现场并把光标移到行首。
fn edit_existing_at_line_start(state: &mut AppState, index: usize) {
    assert!(begin_todo_edit(state, TodoEditTarget::Current(index)));
    assert!(apply_todo_key(state, TodoKey::Home));
    assert_eq!(edit_cursor(state), 0);
}

#[test]
fn slash_opens_panel_with_all_types_and_empty_query() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    assert!(apply_todo_key(&mut state, TodoKey::Char('/')));

    assert!(state.todo.type_panel_open());
    assert_eq!(
        type_names(&state),
        ["add", "bug", "fix", "refactor", "docs", "chore"],
        "空查询返回全部内置类型"
    );
    assert_eq!(state.todo.type_panel_active(), 0);
}

#[test]
fn slash_query_filters_types_and_resets_highlight() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "/");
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
fn slash_navigation_wraps_and_updates_anchor_with_long_candidate_lists() {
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
    type_text(&mut state, "/");
    let total = type_names(&state).len();
    assert!(total > 7, "前提：候选超过可视行数");

    assert!(apply_todo_key(&mut state, TodoKey::Up));
    assert_eq!(state.todo.type_panel_active(), total - 1, "Up 循环到末尾");
    assert_eq!(
        state.todo.type_panel_anchor(),
        total - 1,
        "键盘导航同步窗口锚点"
    );
    assert_eq!(
        state.todo.type_panel_viewport(),
        None,
        "键盘导航清空显式视口"
    );

    assert!(apply_todo_key(&mut state, TodoKey::Down));
    assert_eq!(state.todo.type_panel_active(), 0, "Down 循环回开头");
    assert_eq!(state.todo.type_panel_anchor(), 0);
    assert_eq!(state.todo.type_panel_viewport(), None);
}

#[test]
fn tab_adopts_active_type_and_stays_in_edit_mode() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "/bu");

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
    type_text(&mut state, "/bu rest");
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
    type_text(&mut state, "/fi");

    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    assert_eq!(edit_text(&state), "fix: ");
    assert!(state.todo.is_editing(), "第一次 Enter 只采纳类型");

    type_text(&mut state, "crash");
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    assert_eq!(texts(&state), ["fix: crash"]);
    assert!(!state.todo.is_editing());
}

#[test]
fn slash_later_in_text_never_opens_panel() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "add: foo /bar");

    assert!(!state.todo.type_panel_open());
    assert!(type_names(&state).is_empty());
}

#[test]
fn space_after_slash_closes_panel_and_backspace_reopens() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "/");
    assert!(state.todo.type_panel_open());

    assert!(apply_todo_key(&mut state, TodoKey::Space));
    assert!(!state.todo.type_panel_open(), "`/ ` 关闭面板");

    assert!(apply_todo_key(&mut state, TodoKey::Backspace));
    assert!(state.todo.type_panel_open(), "删掉空格后重新打开");

    assert!(apply_todo_key(&mut state, TodoKey::Backspace));
    assert!(!state.todo.type_panel_open(), "删掉 `/` 后面板关闭");
}

#[test]
fn esc_dismisses_panel_without_cancelling_edit_and_second_esc_cancels() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "/bu");
    assert!(state.todo.type_panel_open());

    assert!(apply_todo_key(&mut state, TodoKey::Esc));
    assert!(state.todo.is_editing(), "第一次 Esc 只关闭面板");
    assert!(!state.todo.type_panel_open());
    assert_eq!(edit_text(&state), "/bu");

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
    type_text(&mut state, "/");
    assert!(apply_todo_key(&mut state, TodoKey::Esc));
    assert!(!state.todo.type_panel_open());

    assert!(apply_todo_key(&mut state, TodoKey::Backspace));
    type_text(&mut state, "/");
    assert!(
        state.todo.type_panel_open(),
        "清空 `/` 前缀后重新输入应恢复自动弹出"
    );
}

#[test]
fn enter_with_no_matches_commits_normally() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "/zzz");
    assert!(state.todo.type_panel_open());
    assert!(type_names(&state).is_empty());

    assert!(apply_todo_key(&mut state, TodoKey::Enter));

    assert_eq!(texts(&state), ["/zzz"], "空候选时 Enter 走普通提交");
    assert!(!state.todo.is_editing());
}

#[test]
fn tab_with_no_matches_is_noop() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "/zzz");

    assert!(!apply_todo_key(&mut state, TodoKey::Tab));
    assert_eq!(edit_text(&state), "/zzz");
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
    type_text(&mut state, "/tag");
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
    assert!(apply_todo_paste(&mut state, "/bu"));

    assert!(state.todo.type_panel_open());
    assert_eq!(type_names(&state), ["bug"], "粘贴后立即按新查询过滤");
}

#[test]
fn adopting_type_at_line_start_preserves_existing_chinese_text() {
    let mut state = todo_state(&["修复登录问题"]);
    edit_existing_at_line_start(&mut state, 0);
    type_text(&mut state, "/");
    assert!(state.todo.type_panel_open(), "行首 `/` 打开全部候选");
    assert_eq!(edit_cursor(&state), 1);

    assert!(apply_todo_key(&mut state, TodoKey::Down));
    assert!(apply_todo_key(&mut state, TodoKey::Tab));

    assert_eq!(edit_text(&state), "bug: 修复登录问题");
    assert_eq!(edit_cursor(&state), 5, "光标落在 `bug: ` 之后");
    assert!(state.todo.is_editing());
}

#[test]
fn filtered_prefix_at_line_start_preserves_existing_chinese_text() {
    let mut state = todo_state(&["修复登录问题"]);
    edit_existing_at_line_start(&mut state, 0);
    type_text(&mut state, "/b");
    assert!(state.todo.type_panel_open());

    assert!(apply_todo_key(&mut state, TodoKey::Tab));

    assert_eq!(edit_text(&state), "bug: 修复登录问题");
    assert_eq!(edit_cursor(&state), 5);
}

#[test]
fn adopting_type_at_line_start_preserves_existing_english_text() {
    let mut state = todo_state(&["hello world"]);
    edit_existing_at_line_start(&mut state, 0);
    type_text(&mut state, "/");
    assert!(state.todo.type_panel_open());

    // add -> bug -> fix
    assert!(apply_todo_key(&mut state, TodoKey::Down));
    assert!(apply_todo_key(&mut state, TodoKey::Down));
    assert!(apply_todo_key(&mut state, TodoKey::Tab));

    assert_eq!(edit_text(&state), "fix: hello world");
    assert_eq!(edit_cursor(&state), 5);
}

#[test]
fn space_after_trigger_on_existing_todo_closes_panel() {
    let mut state = todo_state(&["hello world"]);
    edit_existing_at_line_start(&mut state, 0);
    type_text(&mut state, "/ ");

    assert_eq!(edit_text(&state), "/ hello world");
    assert!(!state.todo.type_panel_open(), "`/ ` 不弹出面板");
}

#[test]
fn adopting_before_existing_leading_space_does_not_double_it() {
    let mut state = todo_state(&[" hello world"]);
    edit_existing_at_line_start(&mut state, 0);
    type_text(&mut state, "/");
    assert!(state.todo.type_panel_open());
    assert_eq!(edit_cursor(&state), 1);

    assert!(apply_todo_key(&mut state, TodoKey::Tab));

    assert_eq!(edit_text(&state), "add: hello world");
    assert_eq!(edit_cursor(&state), 5);
}

#[test]
fn mid_line_slash_never_opens_panel() {
    let mut state = todo_state(&["fix src/ui/mod.rs"]);
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(0)));
    assert!(apply_todo_key(&mut state, TodoKey::Home));
    for _ in 0..8 {
        assert!(apply_todo_key(&mut state, TodoKey::Right));
    }
    assert_eq!(edit_cursor(&state), 8, "光标停在正文中的 `/` 之后");
    assert!(!state.todo.type_panel_open(), "正文中的 `/` 不触发面板");
    assert!(type_names(&state).is_empty());

    let mut fresh = todo_state(&[]);
    open_new_edit(&mut fresh);
    type_text(&mut fresh, "fix src/ui/mod.rs");
    assert!(!fresh.todo.type_panel_open(), "输入中途的 `/` 不触发面板");
}

#[test]
fn leading_at_sign_never_opens_panel() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "@");
    assert!(!state.todo.type_panel_open(), "行首 `@` 不触发类型面板");
    assert!(type_names(&state).is_empty());

    type_text(&mut state, "bug");
    assert!(!state.todo.type_panel_open(), "`@bug` 不触发类型面板");
    assert!(!apply_todo_key(&mut state, TodoKey::Tab));
    assert_eq!(edit_text(&state), "@bug", "Tab 不应改写 `@bug`");
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    assert_eq!(texts(&state), ["@bug"], "Enter 直接提交 `@bug`");
    assert!(!state.todo.is_editing());

    let mut mention = todo_state(&[]);
    open_new_edit(&mut mention);
    type_text(&mut mention, "@alice check api");
    assert!(!mention.todo.type_panel_open());
    assert!(!apply_todo_key(&mut mention, TodoKey::Tab));
    assert_eq!(edit_text(&mention), "@alice check api");
    assert!(apply_todo_key(&mut mention, TodoKey::Enter));
    assert_eq!(texts(&mention), ["@alice check api"]);

    // 既有 `@bug fix` 进入编辑并将光标放到首 token 内，同样不得弹出面板且 Tab 保持文本原样。
    let mut existing = todo_state(&["@bug fix"]);
    edit_existing_at_line_start(&mut existing, 0);
    assert!(apply_todo_key(&mut existing, TodoKey::Right));
    assert!(apply_todo_key(&mut existing, TodoKey::Right));
    assert_eq!(edit_cursor(&existing), 2);
    assert!(!existing.todo.type_panel_open());
    assert!(apply_todo_key(&mut existing, TodoKey::Tab));
    assert_eq!(edit_text(&existing), "@bug fix");
}

#[test]
fn adopting_type_refuses_when_result_would_exceed_max_todo_chars() {
    let body = "a".repeat(crate::db::todo::MAX_TODO_TEXT_CHARS - 1);
    let mut state = todo_state(&[&body]);
    edit_existing_at_line_start(&mut state, 0);
    type_text(&mut state, "/");
    assert!(state.todo.type_panel_open());
    assert_eq!(
        edit_text(&state).chars().count(),
        crate::db::todo::MAX_TODO_TEXT_CHARS
    );

    // 选中内置类型 "refactor"（add=0, bug=1, fix=2, refactor=3）。
    for _ in 0..3 {
        assert!(apply_todo_key(&mut state, TodoKey::Down));
    }
    let before = edit_text(&state);
    assert!(apply_todo_key(&mut state, TodoKey::Tab));

    assert_eq!(
        edit_text(&state),
        before,
        "采纳后会超过 500 字符上限时必须拒绝修改缓冲"
    );
    assert!(
        edit_text(&state).chars().count() <= crate::db::todo::MAX_TODO_TEXT_CHARS,
        "编辑缓冲长度绝不能突破 MAX_TODO_TEXT_CHARS"
    );
    assert!(state.todo.is_editing());
    assert!(state.todo.type_panel_open());
    let toast = state.toast.as_ref().expect("拒绝采纳应给出超长提示");
    assert_eq!(toast.message, crate::ui::text::TOAST_TODO_TOO_LONG);
    assert_eq!(toast.anchor, Some(state.prompt.id()));

    // 恰好贴合 500 字符上限时（490 + "refactor: " = 500）允许采纳。
    let exact_body = "b".repeat(crate::db::todo::MAX_TODO_TEXT_CHARS - "refactor: ".len());
    let mut exact = todo_state(&[&exact_body]);
    edit_existing_at_line_start(&mut exact, 0);
    type_text(&mut exact, "/");
    for _ in 0..3 {
        assert!(apply_todo_key(&mut exact, TodoKey::Down));
    }
    assert!(apply_todo_key(&mut exact, TodoKey::Enter));
    assert_eq!(
        edit_text(&exact).chars().count(),
        crate::db::todo::MAX_TODO_TEXT_CHARS
    );
    assert!(edit_text(&exact).starts_with("refactor: "));
}

#[test]
fn left_right_switches_tabs_filters_candidates_and_resets_window_state() {
    let mut state = todo_state(&[]);
    assert!(state.todo.set_types(TodoTypesConfig {
        custom_types: vec![
            CustomTodoType {
                name: "perf".into(),
                color: TodoTypeColor::Yellow,
            },
            CustomTodoType {
                name: "ops".into(),
                color: TodoTypeColor::Teal,
            },
        ],
    }));
    open_new_edit(&mut state);
    type_text(&mut state, "/");
    assert_eq!(state.todo.type_panel_tab(), TodoTypeTab::All);
    assert_eq!(
        type_names(&state),
        [
            "add", "bug", "fix", "refactor", "docs", "chore", "perf", "ops"
        ]
    );

    // 移动高亮并设置滚轮视口后切 Tab：须重置 active/anchor/viewport。
    assert!(apply_todo_key(&mut state, TodoKey::Down));
    assert!(scroll_todo_types(&mut state, 1, 0, 3));
    assert_eq!(state.todo.type_panel_active(), 1);
    assert_eq!(state.todo.type_panel_viewport(), Some(3));

    assert!(apply_todo_key(&mut state, TodoKey::Right));
    assert_eq!(state.todo.type_panel_tab(), TodoTypeTab::BuiltIn);
    assert_eq!(
        type_names(&state),
        ["add", "bug", "fix", "refactor", "docs", "chore"]
    );
    assert_eq!(state.todo.type_panel_active(), 0);
    assert_eq!(state.todo.type_panel_anchor(), 0);
    assert_eq!(state.todo.type_panel_viewport(), None);

    assert!(apply_todo_key(&mut state, TodoKey::Right));
    assert_eq!(state.todo.type_panel_tab(), TodoTypeTab::Custom);
    assert_eq!(type_names(&state), ["perf", "ops"]);

    assert!(apply_todo_key(&mut state, TodoKey::Right));
    assert_eq!(state.todo.type_panel_tab(), TodoTypeTab::All);

    assert!(apply_todo_key(&mut state, TodoKey::Left));
    assert_eq!(state.todo.type_panel_tab(), TodoTypeTab::Custom);

    // 离开首 token 后 Tab 重置回默认 All。
    assert!(apply_todo_key(&mut state, TodoKey::Space));
    assert!(!state.todo.type_panel_open());
    assert!(apply_todo_key(&mut state, TodoKey::Backspace));
    assert!(state.todo.type_panel_open());
    assert_eq!(state.todo.type_panel_tab(), TodoTypeTab::All);
}

#[test]
fn anchor_and_viewport_stay_separate_across_keys_hover_and_wheel() {
    let mut state = todo_state(&[]);
    open_new_edit(&mut state);
    type_text(&mut state, "/");

    assert!(apply_todo_key(&mut state, TodoKey::Down));
    assert!(apply_todo_key(&mut state, TodoKey::Down));
    assert_eq!(state.todo.type_panel_active(), 2);
    assert_eq!(state.todo.type_panel_anchor(), 2);
    assert_eq!(state.todo.type_panel_viewport(), None);

    // 滚轮只改 viewport，不动 active 与 anchor。
    assert!(scroll_todo_types(&mut state, 1, 0, 2));
    assert_eq!(state.todo.type_panel_active(), 2);
    assert_eq!(state.todo.type_panel_anchor(), 2);
    assert_eq!(state.todo.type_panel_viewport(), Some(3));

    // 悬停只改 active，不动 anchor 与 viewport。
    assert!(set_todo_type_hover(&mut state, Some(4)));
    assert_eq!(state.todo.type_panel_active(), 4);
    assert_eq!(state.todo.type_panel_anchor(), 2);
    assert_eq!(state.todo.type_panel_viewport(), Some(3));

    // 键盘导航清 viewport，并同步 anchor = active。
    assert!(apply_todo_key(&mut state, TodoKey::Up));
    assert_eq!(state.todo.type_panel_active(), 3);
    assert_eq!(state.todo.type_panel_anchor(), 3);
    assert_eq!(state.todo.type_panel_viewport(), None);
}

#[test]
fn panel_keys_scroll_edited_row_back_into_view_when_scrolled_away() {
    let mut state = todo_state(&["0", "1", "2", "3", "4", "5"]);
    state.todo.set_viewport_rows(2);
    edit_existing_at_line_start(&mut state, 0);
    type_text(&mut state, "/");
    assert!(state.todo.type_panel_open());
    assert_eq!(state.todo.scroll(), 0);

    // 滚轮手动滚离编辑行（follow_selected 置为 false）。
    assert!(state.todo.scroll_by(3));
    assert_eq!(state.todo.scroll(), 3);

    // Down 移动高亮时应把编辑行滚回视口并恢复跟随。
    assert!(apply_todo_key(&mut state, TodoKey::Down));
    assert_eq!(state.todo.scroll(), 0);

    // 再次滚离后按 Right 切换 Tab，同样把编辑行滚回视口。
    assert!(state.todo.scroll_by(3));
    assert_eq!(state.todo.scroll(), 3);
    assert!(apply_todo_key(&mut state, TodoKey::Right));
    assert_eq!(state.todo.scroll(), 0);
}

#[test]
fn unix_paths_and_urls_close_panel_without_hijacking_navigation_or_esc() {
    for path in ["/usr/bin", "/src/main.rs", "/api/v1"] {
        let mut state = todo_state(&[]);
        open_new_edit(&mut state);
        type_text(&mut state, path);

        assert_eq!(
            state.todo.editing().and_then(|edit| edit.type_query()),
            None,
            "路径/URL `{path}` 的 query 必须为 None"
        );
        assert!(
            !state.todo.type_panel_open(),
            "路径/URL `{path}` 必须立即关闭类型面板"
        );

        let len = path.chars().count();
        assert_eq!(edit_cursor(&state), len);
        assert!(apply_todo_key(&mut state, TodoKey::Left));
        assert_eq!(
            edit_cursor(&state),
            len - 1,
            "`{path}` 下 Left 移动文本光标而非切面板 Tab"
        );
        assert_eq!(state.todo.type_panel_tab(), TodoTypeTab::All);

        assert!(apply_todo_key(&mut state, TodoKey::Right));
        assert_eq!(
            edit_cursor(&state),
            len,
            "`{path}` 下 Right 移动文本光标而非切面板 Tab"
        );
        assert_eq!(state.todo.type_panel_tab(), TodoTypeTab::All);

        assert!(apply_todo_key(&mut state, TodoKey::Esc));
        assert!(!state.todo.is_editing(), "`{path}` 下 Esc 直接取消编辑");
    }
}

#[test]
fn inline_edit_on_existing_path_does_not_open_panel_or_hijack_keys() {
    let mut state = todo_state(&["/api/v1"]);
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(0)));

    assert_eq!(
        state.todo.editing().and_then(|edit| edit.type_query()),
        None
    );
    assert!(!state.todo.type_panel_open());
    assert_eq!(edit_cursor(&state), 7);

    assert!(apply_todo_key(&mut state, TodoKey::Left));
    assert_eq!(edit_cursor(&state), 6);
    assert!(apply_todo_key(&mut state, TodoKey::Right));
    assert_eq!(edit_cursor(&state), 7);
    assert!(apply_todo_key(&mut state, TodoKey::Esc));
    assert!(!state.todo.is_editing());
}

#[test]
fn prefix_slash_b_before_cjk_text_keeps_query_and_adopts() {
    let mut state = todo_state(&["修复登录问题"]);
    edit_existing_at_line_start(&mut state, 0);
    type_text(&mut state, "/b");

    assert_eq!(
        state
            .todo
            .editing()
            .and_then(|edit| edit.type_query())
            .as_deref(),
        Some("b")
    );
    assert!(state.todo.type_panel_open());

    assert!(apply_todo_key(&mut state, TodoKey::Tab));
    assert_eq!(edit_text(&state), "bug: 修复登录问题");
    assert_eq!(edit_cursor(&state), 5);
}

#[test]
fn undo_after_adopting_slash_before_space_restores_cursor_and_reopens_panel() {
    let mut state = todo_state(&[" hello world"]);
    edit_existing_at_line_start(&mut state, 0);
    type_text(&mut state, "/");
    assert_eq!(edit_text(&state), "/ hello world");
    assert_eq!(edit_cursor(&state), 1);
    assert!(state.todo.type_panel_open());

    assert!(apply_todo_key(&mut state, TodoKey::Tab));
    assert_eq!(edit_text(&state), "add: hello world");
    assert_eq!(edit_cursor(&state), 5);
    assert!(!state.todo.type_panel_open());

    assert!(apply_todo_key(&mut state, TodoKey::Undo));
    assert_eq!(edit_text(&state), "/ hello world");
    assert_eq!(edit_cursor(&state), 1, "撤销后光标回到 `/` 之后");
    assert_eq!(
        state
            .todo
            .editing()
            .and_then(|edit| edit.type_query())
            .as_deref(),
        Some("")
    );
    assert!(state.todo.type_panel_open(), "撤销后 `/` 面板重新打开");
}
