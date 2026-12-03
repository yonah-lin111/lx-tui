//! todo 行为层测试：三态循环、编辑提交/取消、删除撤销、工具栏与粘贴分派。
//!
//! 全部走 `AppState` 公开入口，断言内存列表与登记的 [`Effect`]，不触库。

use std::time::Duration;

use crate::input::TodoKey;

use super::*;

/// 造一条列表并切到 Todo 面板、聚焦（键盘动作的前提）。
fn todo_state(texts: &[&str]) -> AppState {
    let mut state = AppState::demo();
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    let ws_key = super::scope::desired_workspace_scope(&state).to_db_key();
    let records = texts
        .iter()
        .enumerate()
        .map(|(index, text)| {
            TodoRecord::new(*text, TodoStatus::Todo, index as i64).with_workspace_key(&ws_key)
        })
        .collect();
    apply_todo_list(&mut state, records);
    // 切到 Todo tab 已经同时把焦点交给右栏（见 `select_right_tab`），这里只做断言。
    assert!(state.todo_focused(), "切到 Todo tab 后右栏应持焦点");
    state
}

/// 逐字输入。
fn type_text(state: &mut AppState, text: &str) {
    for ch in text.chars() {
        apply_todo_key(state, TodoKey::Char(ch));
    }
}

/// 当前列表文本快照。
fn texts(state: &AppState) -> Vec<&str> {
    state
        .todo
        .items()
        .iter()
        .map(|item| item.text.as_str())
        .collect()
}

/// 取走全部 `SaveTodo` 效应并清空效应队列，返回各次写入的状态序列。
fn take_saved(state: &mut AppState) -> Vec<TodoStatus> {
    let statuses = state
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::SaveTodo { record } => Some(record.status),
            _ => None,
        })
        .collect();
    state.effects.clear();
    statuses
}

#[test]
fn space_cycles_todo_status_and_emits_save() {
    let mut state = todo_state(&["task"]);

    assert!(apply_todo_key(&mut state, TodoKey::Space));
    assert_eq!(state.todo.items()[0].status, TodoStatus::InProgress);
    assert_eq!(take_saved(&mut state), [TodoStatus::InProgress]);

    assert!(apply_todo_key(&mut state, TodoKey::Space));
    assert_eq!(state.todo.items()[0].status, TodoStatus::Done);
    assert_eq!(take_saved(&mut state), [TodoStatus::Done]);

    assert!(apply_todo_key(&mut state, TodoKey::Space));
    assert_eq!(state.todo.items()[0].status, TodoStatus::Todo);
    assert_eq!(take_saved(&mut state), [TodoStatus::Todo]);

    assert_eq!(state.todo.len(), 1, "循环不改条数");
}

#[test]
fn new_todo_on_empty_enter_creates_nothing() {
    let mut state = todo_state(&[]);

    assert!(apply_todo_key(&mut state, TodoKey::Char('a')));
    assert!(state.todo.is_editing(), "前提：进入新建编辑");

    assert!(apply_todo_key(&mut state, TodoKey::Enter));

    assert!(state.todo.is_empty(), "空输入不创建条目");
    assert!(!state.todo.is_editing(), "提交后退出编辑态");
    assert!(state.effects.is_empty(), "不登记写库效应");
}

#[test]
fn commit_with_text_inserts_item_and_emits_save() {
    let mut state = todo_state(&["first"]);

    assert!(apply_todo_key(&mut state, TodoKey::Char('a')));
    type_text(&mut state, "second");
    assert!(apply_todo_key(&mut state, TodoKey::Enter));

    assert_eq!(texts(&state), ["first", "second"]);
    assert_eq!(state.todo.items()[1].position, 1, "位置归一为下标");
    assert_eq!(state.todo.selected(), Some(1), "新建后选中新条目");
    assert!(!state.todo.is_editing());
    let saved = take_saved(&mut state);
    assert_eq!(saved, [TodoStatus::Todo], "登记一次写入");
}

#[test]
fn editing_cleared_text_deletes_item() {
    let mut state = todo_state(&["keep", "drop"]);
    assert!(state.todo.select(1));
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(1)));

    assert!(apply_todo_key(&mut state, TodoKey::Clear));
    assert_eq!(state.todo.editing().expect("editing").input.text(), "");
    assert!(apply_todo_key(&mut state, TodoKey::Enter));

    assert_eq!(texts(&state), ["keep"], "清空文本提交即删除该条");
    assert!(
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::DeleteTodo { .. })),
        "登记删除效应"
    );
    assert!(state.todo.can_undo(), "删除进入撤销槽");
}

#[test]
fn esc_cancels_edit_restoring_original_text() {
    let mut state = todo_state(&["origin"]);
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(0)));
    type_text(&mut state, "junk");

    assert!(apply_todo_key(&mut state, TodoKey::Esc));

    assert!(!state.todo.is_editing());
    assert_eq!(texts(&state), ["origin"], "取消不改原文");
    assert!(state.effects.is_empty(), "取消不写库");
}

#[test]
fn switch_tab_commits_edit() {
    let mut state = todo_state(&[]);
    assert!(apply_todo_key(&mut state, TodoKey::Char('a')));
    type_text(&mut state, "committed");

    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Prompt
    ));

    assert!(!state.todo.is_editing(), "切 tab 提交编辑");
    assert_eq!(texts(&state), ["committed"]);
    assert_eq!(take_saved(&mut state), [TodoStatus::Todo]);
}

#[test]
fn switch_workspace_commits_edit_and_preserves_list() {
    let mut state = todo_state(&["a", "b", "c"]);
    crate::app::update::create_workspace(&mut state);
    assert_eq!(state.active_workspace, 1, "前提：第二个工作区已激活");
    state.todo.set_viewport_rows(1);
    assert!(state.todo.select(2));
    // `select` 已把末项滚入视口（scroll = 2）；降到 1 才是一次真实位移。
    assert!(set_todo_scroll(&mut state, 1));
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(2)));
    type_text(&mut state, "-edited");
    // 进入编辑会把编辑行滚入视口（新口径），此处以**切换前**的视口为准。
    let scroll = state.todo.scroll();

    crate::app::update::switch_workspace(&mut state, 0);

    assert!(!state.todo.is_editing(), "切工作区提交编辑");
    assert_eq!(texts(&state), ["a", "b", "c-edited"]);
    assert_eq!(state.todo.selected(), Some(2), "选中不随工作区变化");
    assert_eq!(state.todo.scroll(), scroll, "视口不随工作区变化");
    assert!(state.todo_focused(), "焦点不随工作区变化");
}

#[test]
fn delete_then_undo_restores_position() {
    let mut state = todo_state(&["a", "b", "c"]);
    assert!(state.todo.select(1));

    assert!(delete_todo_selected(&mut state));
    assert_eq!(texts(&state), ["a", "c"]);
    assert!(state.todo.can_undo());
    assert!(
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::DeleteTodo { .. }))
    );

    assert!(undo_todo_delete(&mut state));

    assert_eq!(texts(&state), ["a", "b", "c"], "插回原位置");
    assert_eq!(state.todo.items()[1].text, "b");
    assert!(!state.todo.can_undo(), "撤销槽一次即失效");
    assert!(
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::RestoreTodos { .. })),
        "登记恢复效应"
    );
}

#[test]
fn delete_todo_removes_item_and_can_be_undone() {
    let mut state = todo_state(&["first", "second"]);
    state.todo.select(0);
    assert!(delete_todo_selected(&mut state));
    assert_eq!(texts(&state), ["second"]);
    assert!(undo_todo_delete(&mut state));
    assert_eq!(texts(&state), ["first", "second"]);
}

#[test]
fn write_failure_keeps_items_and_toasts() {
    let mut state = todo_state(&["a", "b"]);
    let before: Vec<String> = state
        .todo
        .items()
        .iter()
        .map(|item| item.text.clone())
        .collect();

    fail_todo_write(&mut state);

    assert_eq!(
        state
            .todo
            .items()
            .iter()
            .map(|item| item.text.clone())
            .collect::<Vec<_>>(),
        before,
        "写库失败不改内存列表"
    );
    assert!(state.toast.is_some(), "失败必须 toast");
    assert_eq!(
        state.toast.as_ref().and_then(|toast| toast.anchor),
        Some(state.prompt.id()),
        "Todo 写库失败 toast 必须锚定在右侧面板容器内"
    );
}

#[test]
fn toolbar_button_disabled_states() {
    let mut state = todo_state(&[]);
    let snapshot = (
        state.todo.len(),
        state.todo.selected(),
        state.todo.is_editing(),
        state.prompt_focused(),
    );

    assert!(
        !apply_todo_button(&mut state, TodoButton::Sort),
        "单条以下不可排序"
    );
    assert_eq!(
        (
            state.todo.len(),
            state.todo.selected(),
            state.todo.is_editing(),
            state.prompt_focused(),
        ),
        snapshot,
        "无效按钮不产生任何状态变化"
    );

    assert!(
        apply_todo_button(&mut state, TodoButton::List),
        "列表管理切换按钮始终可用"
    );
    assert_eq!(
        state.todo.view_mode(),
        crate::app::state::todo::TodoViewMode::ScopeList
    );
    assert!(!todo_button_enabled(&state, TodoButton::New));
    assert!(!todo_button_enabled(&state, TodoButton::Sort));
    assert!(apply_todo_button(&mut state, TodoButton::List));
    assert_eq!(
        state.todo.view_mode(),
        crate::app::state::todo::TodoViewMode::Items
    );

    assert!(
        apply_todo_button(&mut state, TodoButton::New),
        "新建始终可用"
    );
    assert!(state.todo.is_editing());
}

#[test]
fn paste_in_list_mode_is_swallowed() {
    let mut state = todo_state(&["a"]);

    assert!(!apply_todo_paste(&mut state, "pasted"));
    assert!(!state.todo.is_editing());
    assert_eq!(texts(&state), ["a"], "列表态粘贴不建条目");
    assert!(state.effects.is_empty());
}

#[test]
fn paste_while_editing_inserts() {
    let mut state = todo_state(&[]);
    assert!(apply_todo_key(&mut state, TodoKey::Char('a')));

    assert!(apply_todo_paste(&mut state, "pasted text"));

    assert_eq!(
        state.todo.editing().expect("editing").input.text(),
        "pasted text",
        "编辑态粘贴写入输入框"
    );
    assert!(state.todo.items().is_empty(), "提交前不建条目");
}

#[test]
fn tab_in_list_mode_cycles_status() {
    let mut state = todo_state(&["a", "b"]);

    assert!(apply_todo_key(&mut state, TodoKey::Tab));
    assert_eq!(state.todo.items()[0].status, TodoStatus::InProgress);
    assert_eq!(take_saved(&mut state), [TodoStatus::InProgress]);
    assert!(!state.todo.is_editing(), "列表态 Tab 只切状态，不进编辑");

    assert!(apply_todo_key(&mut state, TodoKey::Tab));
    assert_eq!(state.todo.items()[0].status, TodoStatus::Done);
}

#[test]
fn tab_while_editing_cycles_status_and_keeps_editing() {
    let mut state = todo_state(&["item"]);
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(0)));
    type_text(&mut state, "-edited");

    assert!(apply_todo_key(&mut state, TodoKey::Tab));

    assert!(state.todo.is_editing(), "Tab 不结束编辑");
    assert_eq!(
        state.todo.editing().expect("editing").input.text(),
        "item-edited",
        "Tab 不写进输入框"
    );
    assert_eq!(state.todo.items()[0].status, TodoStatus::InProgress);
    assert_eq!(take_saved(&mut state), [TodoStatus::InProgress]);
}

#[test]
fn tab_while_editing_new_todo_is_swallowed() {
    let mut state = todo_state(&[]);
    assert!(begin_todo_edit(&mut state, TodoEditTarget::New));

    assert!(
        !apply_todo_key(&mut state, TodoKey::Tab),
        "新建态没有记录可切状态"
    );
    assert!(state.todo.is_editing());
    assert!(state.effects.is_empty());
}

#[test]
fn click_row_twice_within_window_enters_edit() {
    let mut state = todo_state(&["a", "b"]);
    let t0 = Instant::now();

    assert!(click_todo_row(&mut state, 1, t0));
    assert_eq!(state.todo.selected(), Some(1));
    assert!(!state.todo.is_editing(), "单击不进入编辑");

    assert!(click_todo_row(
        &mut state,
        1,
        t0 + Duration::from_millis(50)
    ));
    assert!(state.todo.is_editing(), "双击进入编辑");
    assert_eq!(
        state.todo.editing().expect("editing").input.text(),
        "b",
        "编辑现场带原文"
    );
}

#[test]
fn click_different_row_resets_double_click() {
    let mut state = todo_state(&["a", "b", "c"]);
    let t0 = Instant::now();

    // 首行本来就是选中并聚焦的：这一击没有可见变化，返回值只能是 false。
    assert!(!click_todo_row(&mut state, 0, t0), "已选中行单击无变化");
    click_todo_row(&mut state, 1, t0 + Duration::from_millis(50));
    assert!(!state.todo.is_editing(), "换行后不算双击");
    // 同一次点击序列被换行重置；紧接着再点第二行仍是一次单击。
    click_todo_row(&mut state, 1, t0 + Duration::from_millis(80));
    assert!(state.todo.is_editing(), "同行为双击");
}

#[test]
fn click_outside_window_is_single_click() {
    let mut state = todo_state(&["a"]);
    let t0 = Instant::now();

    // 唯一一行已被选中，单击无变化。
    assert!(!click_todo_row(&mut state, 0, t0));
    click_todo_row(
        &mut state,
        0,
        t0 + crate::app::update::PROMPT_DOUBLE_CLICK_WINDOW + Duration::from_millis(1),
    );
    assert!(!state.todo.is_editing(), "超出窗口只算单击");
}

#[test]
fn double_click_editing_row_does_not_restart_edit() {
    let mut state = todo_state(&["a", "b"]);
    let t0 = Instant::now();
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(1)));
    type_text(&mut state, "-draft");

    click_todo_row(&mut state, 1, t0);
    click_todo_row(&mut state, 1, t0 + Duration::from_millis(30));

    assert!(state.todo.is_editing(), "仍是编辑态（未被打断）");
    assert_eq!(
        state.todo.editing().expect("editing").input.text(),
        "b-draft",
        "草稿不得被原文覆盖"
    );
}

/// 幽灵行占一个显示槽位：它下方的行在显示序列里整体后移一位，点击必须换算回列表下标。
#[test]
fn click_below_ghost_row_maps_display_to_list_index() {
    let mut state = todo_state(&["a", "b", "c"]);
    // 在 a 之后插入：显示序列 a(0) / 幽灵(1) / b(2) / c(3)。
    assert!(begin_todo_edit(&mut state, TodoEditTarget::After(0)));

    assert!(click_todo_row(&mut state, 2, Instant::now()));
    assert_eq!(
        state.todo.selected_item().map(|item| item.text.as_str()),
        Some("b"),
        "点幽灵行下方第一行必须选中 b，不是 c"
    );
}

/// 幽灵行打开时点它下方的行：选中按**条目**而不是行号落位；
/// 提交让幽灵行消失后，同一屏幕行的内容已经变了，点击序列随之作废（第二击只选中、不编辑）。
#[test]
fn click_below_ghost_selects_by_item_then_resets_sequence() {
    let mut state = todo_state(&["a", "b", "c"]);
    assert!(begin_todo_edit(&mut state, TodoEditTarget::After(0)));
    let t0 = Instant::now();

    assert!(click_todo_row(&mut state, 2, t0));
    assert_eq!(
        state.todo.selected_item().map(|item| item.text.as_str()),
        Some("b"),
        "第一击必须选中 b（按条目，不按行号）"
    );
    assert!(!state.todo.is_editing(), "空白幽灵行提交后不创建条目");
    assert!(state.todo_row_click.is_none(), "幽灵行消失后点击序列作废");

    click_todo_row(&mut state, 2, t0 + Duration::from_millis(20));
    assert_eq!(
        state.todo.selected_item().map(|item| item.text.as_str()),
        Some("c"),
        "行号已整体上移，同一屏幕行现在是 c"
    );
    assert!(!state.todo.is_editing(), "序列已作废，不得编辑任何条目");
}

/// 幽灵行打开时双击幽灵行本身：不提交、不重开——草稿保留。
#[test]
fn double_click_ghost_row_keeps_draft() {
    let mut state = todo_state(&["a", "b"]);
    assert!(begin_todo_edit(&mut state, TodoEditTarget::After(0)));
    type_text(&mut state, "draft");
    let t0 = Instant::now();

    click_todo_row(&mut state, 1, t0);
    click_todo_row(&mut state, 1, t0 + Duration::from_millis(20));

    let edit = state.todo.editing().expect("仍在编辑");
    assert!(edit.target.is_none(), "仍是新建");
    assert_eq!(edit.input.text(), "draft", "草稿保留");
}

#[test]
fn todo_edit_shortcuts_and_selection_lifecycle() {
    let mut state = todo_state(&["hello world"]);
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(0)));

    // Ctrl+A / LineStart 移至句首
    assert!(apply_todo_key(&mut state, TodoKey::LineStart));
    assert_eq!(state.todo.edit_input_mut().unwrap().cursor(), 0);

    // Ctrl+E / LineEnd 移至句末
    assert!(apply_todo_key(&mut state, TodoKey::LineEnd));
    assert_eq!(state.todo.edit_input_mut().unwrap().cursor(), 11);

    // 选区与退格
    state.todo.edit_input_mut().unwrap().begin_selection(6);
    state.todo.edit_input_mut().unwrap().drag_selection(11);
    assert_eq!(
        state
            .todo
            .edit_input_mut()
            .unwrap()
            .selected_text()
            .as_deref(),
        Some("world")
    );
    assert!(apply_todo_key(&mut state, TodoKey::Backspace));
    assert_eq!(state.todo.editing().unwrap().input.text(), "hello ");

    // Ctrl+U 删至行首
    assert!(apply_todo_key(&mut state, TodoKey::DeleteToLineStart));
    assert_eq!(state.todo.editing().unwrap().input.text(), "");
}

#[test]
fn todo_undo_and_redo_editing_and_list_mode_swallowed() {
    let mut state = todo_state(&["item"]);

    // 列表态：按 Undo/Redo 直接吞掉，不再恢复已删待办项
    assert!(!apply_todo_key(&mut state, TodoKey::Undo));
    assert!(!apply_todo_key(&mut state, TodoKey::Redo));

    // 编辑态：撤销打字与重做
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(0)));
    apply_todo_key(&mut state, TodoKey::Char('!'));
    assert_eq!(state.todo.editing().unwrap().input.text(), "item!");

    // 撤销
    assert!(apply_todo_key(&mut state, TodoKey::Undo));
    assert_eq!(state.todo.editing().unwrap().input.text(), "item");

    // 重做
    assert!(apply_todo_key(&mut state, TodoKey::Redo));
    assert_eq!(state.todo.editing().unwrap().input.text(), "item!");
}

#[test]
fn todo_replace_at_max_limit_with_selection() {
    let mut state = todo_state(&[]);
    assert!(begin_todo_edit(&mut state, TodoEditTarget::New));
    let max_text = "a".repeat(crate::db::todo::MAX_TODO_TEXT_CHARS);
    assert!(apply_todo_paste(&mut state, &max_text));

    // 选中最后 5 个字符，插入 1 个字符替换
    state.todo.edit_input_mut().unwrap().set_selection(
        crate::db::todo::MAX_TODO_TEXT_CHARS - 5,
        crate::db::todo::MAX_TODO_TEXT_CHARS,
    );
    assert!(apply_todo_key(&mut state, TodoKey::Char('b')));
    assert_eq!(
        state.todo.editing().unwrap().input.text().chars().count(),
        crate::db::todo::MAX_TODO_TEXT_CHARS - 4
    );
    assert!(state.todo.editing().unwrap().input.text().ends_with('b'));
}

/// 幽灵行打开时点未选中行之外的位置不再造成越界选中。
#[test]
fn click_beyond_list_with_ghost_is_ignored() {
    let mut state = todo_state(&["a"]);
    assert!(begin_todo_edit(&mut state, TodoEditTarget::After(0)));
    // 显示序列：a(0) / 幽灵(1)，长度 2。点显示下标 2 越界。
    assert!(!click_todo_row(&mut state, 2, Instant::now()));
    assert_eq!(state.todo.len(), 1);
}

/// 列表态 `Enter` 编辑当前项（不是新建）；`Shift+Enter` 才是新建。
#[test]
fn enter_edits_current_row_and_shift_enter_creates() {
    let mut state = todo_state(&["a", "b"]);
    assert!(state.todo.select(1));

    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    let edit = state.todo.editing().expect("Enter 进入编辑");
    assert_eq!(
        edit.target.as_deref(),
        Some(state.todo.items()[1].id.as_str()),
        "编辑的是当前选中项"
    );
    assert_eq!(edit.input.text(), "b", "输入框带原文");
    assert!(apply_todo_key(&mut state, TodoKey::Esc));

    assert!(apply_todo_key(&mut state, TodoKey::ShiftEnter));
    let edit = state.todo.editing().expect("Shift+Enter 新建");
    assert!(edit.target.is_none(), "新建现场没有目标 id");
    assert_eq!(edit.at, 2, "插在当前项之后");
    assert_eq!(edit.input.text(), "", "新建输入框为空");
}

/// 列表为空时 `Enter` 退化为新建（没有当前项可编辑）。
#[test]
fn enter_on_empty_list_starts_new_todo() {
    let mut state = todo_state(&[]);
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    assert!(
        state
            .todo
            .editing()
            .is_some_and(|edit| edit.target.is_none())
    );
}

/// 编辑态 `Shift+Enter`：先提交当前编辑，再在提交结果之后开始新的独立条目。
#[test]
fn shift_enter_while_editing_commits_then_starts_standalone() {
    let mut state = todo_state(&["seed"]);
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    type_text(&mut state, "-x");

    assert!(apply_todo_key(&mut state, TodoKey::ShiftEnter));

    assert_eq!(texts(&state), ["seed-x"], "先提交当前编辑");
    let edit = state.todo.editing().expect("提交后立刻打开新建现场");
    assert!(edit.target.is_none());
    assert_eq!(edit.at, 1, "新独立条目插在刚提交的条目之后");
    assert_eq!(edit.group_id, None);
    assert_eq!(edit.pending_group_anchor, None);
}

/// 切顶部标签栏：编辑现场必须被提交，不能悬空。
#[test]
fn switching_top_tab_commits_todo_edit() {
    let mut state = todo_state(&["seed"]);
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    type_text(&mut state, "-x");

    crate::app::update::switch_tab(&mut state, 0);

    assert!(!state.todo.is_editing(), "切标签必须提交编辑");
    assert_eq!(texts(&state), ["seed-x"]);
    assert_eq!(take_saved(&mut state), [TodoStatus::Todo], "提交要写库");
    assert!(state.panes_focused(), "焦点回到主区");
}

/// 新建标签同样提交：`focus_panes` 是所有「交回主区」路径的唯一收口。
#[test]
fn creating_tab_commits_todo_edit() {
    let mut state = todo_state(&["seed"]);
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    type_text(&mut state, "-y");

    crate::app::update::create_tab(&mut state);

    assert!(!state.todo.is_editing());
    assert_eq!(texts(&state), ["seed-y"]);
}

/// 列表溢出时在末尾新建：编辑行必须滚进视口（否则用户看不到输入位置）。
#[test]
fn begin_edit_scrolls_ghost_row_into_view() {
    let mut state = todo_state(&["a", "b", "c", "d", "e", "f", "g", "h"]);
    state.todo.set_viewport_rows(3);
    assert_eq!(state.todo.scroll(), 0, "前提：视口贴顶");

    assert!(begin_todo_edit(&mut state, TodoEditTarget::New));

    assert_eq!(state.todo.scroll(), 6, "8 条 + 幽灵 1 行 - 视口 3 行");
}

/// 输入边界即存储上限：超长不得进内存列表（否则写库被拒、重启即丢）。
#[test]
fn typing_stops_at_storage_limit() {
    let mut state = todo_state(&[]);
    assert!(apply_todo_key(&mut state, TodoKey::Char('a')));
    let limit = crate::db::todo::MAX_TODO_TEXT_CHARS;
    type_text(&mut state, &"字".repeat(limit + 50));

    let text = state
        .todo
        .editing()
        .expect("仍在编辑")
        .input
        .text()
        .to_string();
    assert_eq!(text.chars().count(), limit, "逐字输入到上限即停");

    assert!(commit_todo_edit(&mut state));
    assert_eq!(
        state.todo.items()[0].text.chars().count(),
        limit,
        "落库条目不会超过上限"
    );
}

/// 粘贴按剩余空间裁剪，同样不会超出上限。
#[test]
fn paste_is_clipped_to_storage_limit() {
    let mut state = todo_state(&[]);
    assert!(apply_todo_key(&mut state, TodoKey::Char('a')));
    let limit = crate::db::todo::MAX_TODO_TEXT_CHARS;
    assert!(apply_todo_paste(&mut state, &"字".repeat(limit + 50)));

    let text = state
        .todo
        .editing()
        .expect("仍在编辑")
        .input
        .text()
        .to_string();
    assert_eq!(text.chars().count(), limit, "粘贴按剩余空间裁剪");

    // 已经装满：再粘贴不产生变化，也不置脏。
    assert!(!apply_todo_paste(&mut state, "more"));
}

#[test]
fn sort_todos_orders_incomplete_first_then_by_priority() {
    let mut state = todo_state(&[]);
    let today = state.todo.today_date().to_string();
    let ws_key = state.todo.active_workspace_key();
    state.todo.replace(vec![
        TodoRecord::new_on(&today, "done-p0", TodoStatus::Done, TodoPriority::P0, 0)
            .with_workspace_key(&ws_key),
        TodoRecord::new_on(&today, "open-p3", TodoStatus::Todo, TodoPriority::P3, 1)
            .with_workspace_key(&ws_key),
        TodoRecord::new_on(
            &today,
            "doing-p0",
            TodoStatus::InProgress,
            TodoPriority::P0,
            2,
        )
        .with_workspace_key(&ws_key),
        TodoRecord::new_on(&today, "open-p1", TodoStatus::Todo, TodoPriority::P1, 3)
            .with_workspace_key(&ws_key),
    ]);

    assert!(apply_todo_button(&mut state, TodoButton::Sort));
    assert_eq!(
        texts(&state),
        vec!["doing-p0", "open-p1", "open-p3", "done-p0"]
    );
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::ReorderTodos { workspace_key, .. } if workspace_key == &ws_key
        )),
        "必须登记 ReorderTodos 效应"
    );
}

#[test]
fn cycle_priority_by_key_and_click() {
    let mut state = todo_state(&["first", "second"]);
    assert_eq!(state.todo.items()[0].priority, TodoPriority::P1);

    // 键盘 `p` 切换当前选中项优先级。
    assert!(apply_todo_key(&mut state, TodoKey::Char('p')));
    assert_eq!(state.todo.items()[0].priority, TodoPriority::P2);

    // 鼠标点击第 1 行徽标选中并切换第 1 行优先级。
    assert!(click_todo_priority(&mut state, 1));
    assert_eq!(state.todo.selected(), Some(1));
    assert_eq!(state.todo.items()[1].priority, TodoPriority::P2);
}

#[test]
fn date_selection_and_rollover_past_incomplete_to_today() {
    let mut state = todo_state(&[]);
    state.todo.set_today_date("2026-10-31");
    let ws_key = state.todo.active_workspace_key();
    let item = |date, text, status, prio, pos| {
        TodoRecord::new_on(date, text, status, prio, pos).with_workspace_key(&ws_key)
    };
    state.todo.replace(vec![
        item(
            "2026-10-29",
            "old-open",
            TodoStatus::Todo,
            TodoPriority::P0,
            0,
        ),
        item(
            "2026-10-29",
            "old-done",
            TodoStatus::Done,
            TodoPriority::P2,
            1,
        ),
        item(
            "2026-10-31",
            "today-item",
            TodoStatus::Todo,
            TodoPriority::P1,
            0,
        ),
    ]);

    assert!(
        state.todo.has_rollover_banner(),
        "查看今天且存在历史未完成时显示横幅"
    );
    assert_eq!(state.todo.past_incomplete_count(), 1);

    // 切到历史日期时横幅隐藏，只显示该日条目。
    assert!(select_todo_date(&mut state, "2026-10-29"));
    assert!(!state.todo.has_rollover_banner());
    assert_eq!(texts(&state), vec!["old-open", "old-done"]);

    // 切回今天并执行顺延：仅未完成项被移到今天末尾。
    assert!(select_todo_date(&mut state, "2026-10-31"));
    assert!(execute_todo_rollover(&mut state));
    assert!(!state.todo.has_rollover_banner());
    assert_eq!(texts(&state), vec!["today-item", "old-open"]);
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            Effect::RolloverTodos { workspace_key, .. } if workspace_key == &ws_key
        )),
        "必须登记 RolloverTodos 效应"
    );
}

#[test]
fn pending_g_is_cleared_by_non_g_keys_and_clear_done_preserves_edit_commit() {
    let mut state = todo_state(&["a", "b", "c"]);
    assert!(apply_todo_key(&mut state, TodoKey::Char('G')));
    assert_eq!(state.todo.selected(), Some(2));

    // 按一次 `g` 后再按 `k`（非 `g`），挂起状态必须清除，随后再按一次 `g` 不应直接跳到第 0 行。
    assert!(!apply_todo_key(&mut state, TodoKey::Char('g')));
    assert!(state.todo.pending_g());
    assert!(apply_todo_key(&mut state, TodoKey::Char('k')));
    assert!(!state.todo.pending_g(), "非 g 按键必须清除 pending_g");
    assert_eq!(state.todo.selected(), Some(1));
    assert!(!apply_todo_key(&mut state, TodoKey::Char('g')));
    assert_eq!(state.todo.selected(), Some(1), "单个 g 不应触发 gg 跳首");

    // 仅有一条已完成项，进入编辑清空文本后提交：
    // commit_todo_edit 会删除该条，返回值仍必须为 true。
    let mut state2 = todo_state(&["only-done"]);
    state2
        .todo
        .update(0, "only-done".to_string(), TodoStatus::Done);
    assert!(begin_todo_edit(&mut state2, TodoEditTarget::Current(0)));
    state2.todo.edit_input_mut().expect("edit").clear();
    assert!(
        commit_todo_edit(&mut state2),
        "commit_todo_edit 清空文本时删除该条并返回变化"
    );
    assert!(state2.todo.is_empty());
}

#[test]
fn list_c_key_is_swallowed_without_state_change() {
    let mut state = todo_state(&["alpha"]);

    // 字符统计块删除后 `c` 不再切换图表；列表态必须吞掉且不产生任何副作用。
    assert!(!apply_todo_key(&mut state, TodoKey::Char('c')));
    assert_eq!(texts(&state), vec!["alpha"]);
    assert_eq!(state.todo.selected(), Some(0));
    assert!(!state.todo.pending_g());

    // 编辑态仍按普通字符输入，不能被列表态的吞键规则影响。
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    assert!(apply_todo_key(&mut state, TodoKey::Char('c')));
    assert!(
        state
            .todo
            .edit_input()
            .is_some_and(|input| input.text().contains('c')),
        "编辑态必须能输入 c"
    );
}

#[test]
fn todo_item_and_blank_context_menu_commands_execute() {
    use crate::app::overlay::{MenuCommand, Overlay, OverlayTarget};

    let mut state = todo_state(&["item-1", "item-2"]);
    let id_0 = state.todo.items()[0].id.clone();
    let id_1 = state.todo.items()[1].id.clone();

    // 1. 打开首项菜单：下方还有 item-2，包含 Edit / GroupWithNext / CyclePriority / Delete
    open_todo_item_menu(&mut state, &id_0, (10, 10));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu opened");
    };
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::EditTodo,
            MenuCommand::GroupTodoWithNext,
            MenuCommand::CycleTodoPriority,
            MenuCommand::MoveTodo,
            MenuCommand::DeleteTodo,
        ]
    );

    // 2. 执行 EditTodo 命令
    assert!(crate::app::update::activate_menu(&mut state).is_none());
    assert!(state.todo.is_editing());
    assert_eq!(state.todo.selected(), Some(0));
    commit_todo_edit(&mut state);

    // 3. 打开末项菜单：无下一项，包含 Edit / CyclePriority / MoveTodo / Delete，执行 CycleTodoPriority
    open_todo_item_menu(&mut state, &id_1, (10, 10));
    assert!(crate::app::update::set_menu_selection(&mut state, 1));
    assert!(crate::app::update::activate_menu(&mut state).is_none());
    assert_eq!(state.todo.items()[1].priority, TodoPriority::P2);

    // 4. DeleteTodo 需二次确认，确认后删除该项
    open_todo_item_menu(&mut state, &id_0, (10, 10));
    assert!(crate::app::update::set_menu_selection(&mut state, 4));
    assert!(crate::app::update::activate_menu(&mut state).is_none());
    // 第一次点击进入确认中状态
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("still confirming");
    };
    assert!(menu.confirming);
    // 第二次点击确认删除
    assert!(crate::app::update::activate_menu(&mut state).is_none());
    assert_eq!(texts(&state), vec!["item-2"]);
    assert_eq!(state.todo.selected(), Some(0));

    // 5. 空白区菜单：NewTodo 与 SortTodos
    open_todo_blank_menu(&mut state, (10, 10));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("blank menu opened");
    };
    assert_eq!(
        menu.commands,
        vec![MenuCommand::NewTodo, MenuCommand::SortTodos]
    );
    assert_eq!(menu.target, OverlayTarget::TodoBlank);
    // 激活 NewTodo 进入新建编辑
    assert!(crate::app::update::activate_menu(&mut state).is_none());
    assert!(state.todo.is_editing());
    assert_eq!(
        state.todo.editing().map(|e| e.target.as_deref()),
        Some(None)
    );
}

#[test]
fn right_click_todo_list_with_open_ghost_or_empty_edit_targets_exact_item() {
    use crate::app::overlay::{Overlay, OverlayTarget};

    // 场景 1：在 a 后打开空白幽灵行（显示槽位 1），b 与 c 顺延到显示槽位 2、3；
    // 右键点击显示槽位 2（即条目 b）时，必须在提交前解析出 b，绝不可误中 c。
    let mut state = todo_state(&["a", "b", "c"]);
    let id_b = state.todo.items()[1].id.clone();
    assert!(begin_todo_edit(&mut state, TodoEditTarget::After(0)));
    right_click_todo_list(&mut state, Some(2), (10, 10));
    assert!(!state.todo.is_editing(), "右键先提交/销毁空白幽灵行");
    assert_eq!(state.todo.selected(), Some(1), "选中落在 b 上而非 c");
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu opened for b");
    };
    assert_eq!(
        menu.target,
        OverlayTarget::TodoItem { id: id_b },
        "右键菜单目标必须是 b 而非 c"
    );

    // 场景 2：在 a 后打开空白幽灵行（显示槽位 1），直接右键点击空白幽灵行本身（显示槽位 1）：
    // 销毁幽灵行后必须弹出 TodoBlank 空白菜单，绝不可误打开顶替上来的 b 的条目菜单。
    let mut state2 = todo_state(&["a", "b"]);
    assert!(begin_todo_edit(&mut state2, TodoEditTarget::After(0)));
    right_click_todo_list(&mut state2, Some(1), (10, 10));
    let Some(Overlay::Menu(menu2)) = state2.overlay.as_ref() else {
        panic!("blank menu opened");
    };
    assert_eq!(
        menu2.target,
        OverlayTarget::TodoBlank,
        "右键空白幽灵行应打开 TodoBlank 菜单"
    );

    // 场景 3：编辑第 0 行 a 并清空文本（提交会删除 a），随后右键点击显示槽位 1（即 b）：
    // 提交后 a 被删、b 前移到下标 0，菜单仍必须绑定在 b 上。
    let mut state3 = todo_state(&["a", "b", "c"]);
    let id_b3 = state3.todo.items()[1].id.clone();
    assert!(begin_todo_edit(&mut state3, TodoEditTarget::Current(0)));
    state3.todo.edit_input_mut().expect("edit").clear();
    right_click_todo_list(&mut state3, Some(1), (10, 10));
    assert_eq!(texts(&state3), vec!["b", "c"]);
    assert_eq!(state3.todo.selected(), Some(0));
    let Some(Overlay::Menu(menu3)) = state3.overlay.as_ref() else {
        panic!("menu opened for b after deleting empty a");
    };
    assert_eq!(menu3.target, OverlayTarget::TodoItem { id: id_b3 });
}

#[test]
fn delete_resets_double_click_sequence_and_clamps_hover() {
    let mut state = todo_state(&["a", "b"]);
    let t0 = Instant::now();
    // 单击第 0 行 a，记录双击序列起点；同时悬停在末行 1。
    click_todo_row(&mut state, 0, t0);
    state.todo_hover = Some(1);
    assert!(state.todo_row_click.is_some());

    // 按 d 删除 a：b 上移到第 0 行，此时双击序列必须作废，越界的 hover (1 >= len 1) 必须清空。
    assert!(apply_todo_key(&mut state, TodoKey::Char('d')));
    assert!(state.todo_row_click.is_none(), "删除后双击计时序列必须清空");
    assert_eq!(state.todo_hover, None, "越界悬停下标必须清空");

    // 在双击时间窗内单击第 0 行（现在的 b），只能算首次单击，不得误入编辑态。
    click_todo_row(&mut state, 0, t0 + Duration::from_millis(30));
    assert!(
        !state.todo.is_editing(),
        "删除导致行上移后，同坐标单击不得被误判为双击进入编辑"
    );
}

#[test]
fn list_esc_keeps_todo_focus_and_selection_while_q_blurs() {
    let mut state = todo_state(&["first", "second"]);
    assert!(state.todo.select(1));
    assert!(state.todo_focused());

    // 先按一次 `g` 进入 pending_g，随后按 Esc：清理 pending_g，但焦点与选中均留在 Todo。
    assert!(!apply_todo_key(&mut state, TodoKey::Char('g')));
    assert!(state.todo.pending_g());
    assert!(!apply_todo_key(&mut state, TodoKey::Esc));
    assert!(!state.todo.pending_g(), "列表态 Esc 清理 pending_g");
    assert!(state.todo_focused(), "列表态 Esc 不得切回主内容区");
    assert_eq!(state.todo.selected(), Some(1), "列表态 Esc 保持当前选中项");

    // 主动按 `q` 依然切回主内容区。
    assert!(apply_todo_key(&mut state, TodoKey::Char('q')));
    assert!(!state.todo_focused(), "q 仍释放 Todo 焦点回主区");
}

#[test]
fn scope_shortcut_buttons_track_active_state_and_switch_scopes() {
    use crate::app::state::todo::{TodoScope, TodoScopeMode, TodoViewMode};
    use std::path::PathBuf;

    let cur_path = PathBuf::from("/tmp/todo-btn-cur");
    let other_path = PathBuf::from("/tmp/todo-btn-other");

    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(cur_path.clone());
    state.workspaces[0].git = None;
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    apply_todo_list(&mut state, vec![]);

    // 1) 当前工作区：`Current` 激活、`Global` 未激活；点 `Global` 切至 `Global (PinnedGlobal)`，再点 `Current` 回到工作区 (`FollowWorkspace`)。
    assert_eq!(
        *state.todo.active_scope(),
        TodoScope::Workspace(cur_path.clone())
    );
    assert_eq!(*state.todo.scope_mode(), TodoScopeMode::FollowWorkspace);
    assert!(todo_button_active(&state, TodoButton::Current));
    assert!(!todo_button_active(&state, TodoButton::Global));
    assert!(todo_button_enabled(&state, TodoButton::Global));
    assert!(todo_button_enabled(&state, TodoButton::Current));

    assert!(apply_todo_button(&mut state, TodoButton::Global));
    assert_eq!(*state.todo.active_scope(), TodoScope::Global);
    assert_eq!(*state.todo.scope_mode(), TodoScopeMode::PinnedGlobal);
    assert!(todo_button_active(&state, TodoButton::Global));
    assert!(!todo_button_active(&state, TodoButton::Current));

    assert!(apply_todo_button(&mut state, TodoButton::Current));
    assert_eq!(
        *state.todo.active_scope(),
        TodoScope::Workspace(cur_path.clone())
    );
    assert_eq!(*state.todo.scope_mode(), TodoScopeMode::FollowWorkspace);
    assert!(todo_button_active(&state, TodoButton::Current));
    assert!(!todo_button_active(&state, TodoButton::Global));

    // 2) 处于第 3 个 `ExplicitWorkspace`：两者均未激活且均可点，点 `Current` 一键回到当前工作区。
    assert!(enter_todo_scope(
        &mut state,
        TodoScope::Workspace(other_path.clone())
    ));
    assert_eq!(
        *state.todo.scope_mode(),
        TodoScopeMode::ExplicitWorkspace(other_path)
    );
    assert!(!todo_button_active(&state, TodoButton::Global));
    assert!(!todo_button_active(&state, TodoButton::Current));
    assert!(todo_button_enabled(&state, TodoButton::Global));
    assert!(todo_button_enabled(&state, TodoButton::Current));

    assert!(apply_todo_button(&mut state, TodoButton::Current));
    assert_eq!(*state.todo.active_scope(), TodoScope::Workspace(cur_path));
    assert_eq!(*state.todo.scope_mode(), TodoScopeMode::FollowWorkspace);
    assert!(todo_button_active(&state, TodoButton::Current));

    // 3) `ScopeList` 模式下 `Global` 与 `Current` 均禁用且未激活。
    assert!(toggle_todo_scope_list(&mut state));
    assert_eq!(state.todo.view_mode(), TodoViewMode::ScopeList);
    assert!(!todo_button_enabled(&state, TodoButton::Global));
    assert!(!todo_button_enabled(&state, TodoButton::Current));
    assert!(!todo_button_active(&state, TodoButton::Global));
    assert!(!todo_button_active(&state, TodoButton::Current));
    assert!(!apply_todo_button(&mut state, TodoButton::Global));
    assert!(!apply_todo_button(&mut state, TodoButton::Current));
}

#[test]
fn scope_shortcut_buttons_guard_pathless_workspace_and_ongoing_edit() {
    use crate::app::state::todo::{TodoScope, TodoScopeMode};
    use std::path::PathBuf;

    // 1) 无路径占位工作区：`Current` 禁用，未聚焦时点击不聚焦、不置脏、不改状态。
    let mut pathless = AppState::demo();
    pathless.workspaces[0].cwd = None;
    pathless.workspaces[0].git = None;
    assert!(crate::app::update::select_right_tab(
        &mut pathless,
        RightTab::Todo
    ));
    apply_todo_list(&mut pathless, vec![]);
    pathless.set_focus(FocusedContainer::Panes);
    assert!(!todo_button_enabled(&pathless, TodoButton::Current));
    assert!(todo_button_enabled(&pathless, TodoButton::Global));
    assert_eq!(current_workspace_todo_scope(&pathless), None);
    assert!(!apply_todo_button(&mut pathless, TodoButton::Current));
    assert!(!pathless.todo_focused(), "禁用按钮点击不得聚焦");
    assert_eq!(*pathless.todo.active_scope(), TodoScope::Global);
    assert!(pathless.effects.is_empty());

    // 2) 已在目标作用域且处于编辑态时，重复点对应按钮不提交、不取消编辑。
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/todo-edit-guard"));
    state.workspaces[0].git = None;
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    apply_todo_list(&mut state, vec![]);

    assert!(begin_todo_edit(&mut state, TodoEditTarget::New));
    type_text(&mut state, "cur-draft");
    assert!(!apply_todo_button(&mut state, TodoButton::Current));
    assert!(state.todo.is_editing(), "重复点 [cur] 不打断编辑");
    assert_eq!(
        state.todo.editing().expect("editing").input.text(),
        "cur-draft"
    );
    assert!(state.effects.is_empty(), "不触发提交写库");
    assert!(cancel_todo_edit(&mut state));

    assert!(apply_todo_button(&mut state, TodoButton::Global));
    assert_eq!(*state.todo.scope_mode(), TodoScopeMode::PinnedGlobal);
    assert!(begin_todo_edit(&mut state, TodoEditTarget::New));
    type_text(&mut state, "global-draft");
    assert!(!apply_todo_button(&mut state, TodoButton::Global));
    assert!(state.todo.is_editing(), "重复点 [global] 不打断编辑");
    assert_eq!(
        state.todo.editing().expect("editing").input.text(),
        "global-draft"
    );
    assert!(state.effects.is_empty(), "不触发提交写库");
}

#[test]
fn global_button_pins_pathless_workspace_and_current_button_reattaches_explicit_without_interrupting_edit()
 {
    use crate::app::state::todo::{TodoScope, TodoScopeMode};
    use std::path::PathBuf;

    // 1) 无路径占位工作区（初始即 Global + FollowWorkspace）：
    //    点 `[global]` 应在不打断编辑的前提下切至 PinnedGlobal，随后切入有路径工作区仍保持 Global。
    let mut pathless = AppState::demo();
    pathless.workspaces[0].cwd = None;
    pathless.workspaces[0].git = None;
    crate::app::update::create_workspace(&mut pathless);
    pathless.workspaces[1].cwd = Some(PathBuf::from("/tmp/todo-pathed-ws"));
    pathless.workspaces[1].git = None;
    crate::app::update::switch_workspace(&mut pathless, 0);
    assert!(crate::app::update::select_right_tab(
        &mut pathless,
        RightTab::Todo
    ));
    apply_todo_list(&mut pathless, vec![]);
    assert_eq!(*pathless.todo.active_scope(), TodoScope::Global);
    assert_eq!(*pathless.todo.scope_mode(), TodoScopeMode::FollowWorkspace);

    assert!(begin_todo_edit(&mut pathless, TodoEditTarget::New));
    type_text(&mut pathless, "pin-global-draft");
    pathless.effects.clear();
    assert!(apply_todo_button(&mut pathless, TodoButton::Global));
    assert_eq!(*pathless.todo.active_scope(), TodoScope::Global);
    assert_eq!(*pathless.todo.scope_mode(), TodoScopeMode::PinnedGlobal);
    assert!(
        pathless.todo.is_editing(),
        "固定 Global 不得打断进行中的编辑"
    );
    assert_eq!(
        pathless.todo.editing().expect("editing").input.text(),
        "pin-global-draft"
    );
    assert!(pathless.effects.is_empty());

    assert!(cancel_todo_edit(&mut pathless));
    crate::app::update::switch_workspace(&mut pathless, 1);
    assert_eq!(
        *pathless.todo.active_scope(),
        TodoScope::Global,
        "固定 Global 后切到有路径工作区仍停留在 Global"
    );
    assert_eq!(*pathless.todo.scope_mode(), TodoScopeMode::PinnedGlobal);

    // 2) 处于 ExplicitWorkspace(cur) 且 active_scope == Workspace(cur) 时编辑中点击 `[cur]`：
    //    应切回 FollowWorkspace 且不提交、不取消进行中的编辑。
    let cur_path = PathBuf::from("/tmp/todo-explicit-cur");
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(cur_path.clone());
    state.workspaces[0].git = None;
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    apply_todo_list(&mut state, vec![]);
    state
        .todo
        .set_scope_mode(TodoScopeMode::ExplicitWorkspace(cur_path.clone()));
    assert_eq!(
        *state.todo.active_scope(),
        TodoScope::Workspace(cur_path.clone())
    );

    assert!(begin_todo_edit(&mut state, TodoEditTarget::New));
    type_text(&mut state, "reattach-draft");
    assert!(apply_todo_button(&mut state, TodoButton::Current));
    assert_eq!(*state.todo.active_scope(), TodoScope::Workspace(cur_path));
    assert_eq!(*state.todo.scope_mode(), TodoScopeMode::FollowWorkspace);
    assert!(state.todo.is_editing(), "切回 FollowWorkspace 不得打断编辑");
    assert_eq!(
        state.todo.editing().expect("editing").input.text(),
        "reattach-draft"
    );
    assert!(state.effects.is_empty(), "不触发提交写库");
    assert!(!apply_todo_button(&mut state, TodoButton::Current));
    assert!(state.todo.is_editing());
}

mod date_rollover;
mod grouping;
mod new_item;
mod prompt;
mod schedule;
mod type_panel;
