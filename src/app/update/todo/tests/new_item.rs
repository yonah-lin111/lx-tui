//! 新建待办快捷键：`Shift+Enter`（独立条目）与 `Shift+Ctrl/Cmd+Enter`（组内条目/延迟成组）。

use super::*;

/// 把前 `count` 条两两合并成一个聚合组，并整组切到 `status`。
fn grouped_state(texts_in: &[&str], count: usize, status: TodoStatus) -> AppState {
    let mut state = todo_state(texts_in);
    for _ in 0..count.saturating_sub(1) {
        assert!(apply_todo_key(&mut state, TodoKey::Char('m')));
    }
    let cycles = match status {
        TodoStatus::Todo => 0,
        TodoStatus::InProgress => 1,
        TodoStatus::Done => 2,
    };
    for _ in 0..cycles {
        assert!(!state.todo.cycle_status(0).is_empty());
    }
    assert_eq!(state.todo.group_range(0), 0..count.min(state.todo.len()));
    state
}

#[test]
fn shift_enter_on_standalone_item_inserts_after_it() {
    let mut state = todo_state(&["a", "b", "c"]);
    assert!(state.todo.select(1));

    assert!(apply_todo_key(&mut state, TodoKey::ShiftEnter));
    let edit = state.todo.editing().expect("editing");
    assert!(edit.target.is_none());
    assert_eq!(edit.at, 2);
    assert_eq!(edit.group_id, None);
    assert_eq!(edit.pending_group_anchor, None);

    type_text(&mut state, "new");
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    assert_eq!(texts(&state), ["a", "b", "new", "c"]);
    assert_eq!(state.todo.items()[2].group_id, None);
    assert_eq!(state.todo.items()[2].status, TodoStatus::Todo);
}

#[test]
fn shift_enter_on_any_group_member_inserts_after_entire_group() {
    for selected in [0, 1, 2] {
        let mut state = grouped_state(&["g0", "g1", "g2", "tail"], 3, TodoStatus::Todo);
        state.todo.select(selected);
        assert_eq!(state.todo.selected(), Some(selected));

        assert!(apply_todo_key(&mut state, TodoKey::ShiftEnter));
        let edit = state.todo.editing().expect("editing");
        assert_eq!(edit.at, 3, "选中组内第 {selected} 项都应插到组尾");
        assert_eq!(edit.group_id, None);
        assert_eq!(edit.pending_group_anchor, None);

        type_text(&mut state, "new");
        assert!(apply_todo_key(&mut state, TodoKey::Enter));
        assert_eq!(texts(&state), ["g0", "g1", "g2", "new", "tail"]);
        assert_eq!(state.todo.group_range(0), 0..3, "原组不得被拆分");
        assert_eq!(state.todo.items()[3].group_id, None);
    }
}

#[test]
fn shift_enter_on_empty_list_creates_at_zero() {
    let mut state = todo_state(&[]);

    assert!(apply_todo_key(&mut state, TodoKey::ShiftEnter));
    let edit = state.todo.editing().expect("editing");
    assert_eq!(edit.at, 0);
    assert_eq!(edit.group_id, None);

    type_text(&mut state, "first");
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    assert_eq!(texts(&state), ["first"]);
}

#[test]
fn shift_enter_while_editing_standalone_commits_then_inserts_after_block() {
    let mut state = todo_state(&["a", "b"]);
    assert_eq!(state.todo.selected(), Some(0));
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(0)));
    type_text(&mut state, "-x");

    assert!(apply_todo_key(&mut state, TodoKey::ShiftEnter));
    assert_eq!(texts(&state), ["a-x", "b"]);
    let edit = state.todo.editing().expect("new edit");
    assert!(edit.target.is_none());
    assert_eq!(edit.at, 1);

    type_text(&mut state, "c");
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    assert_eq!(texts(&state), ["a-x", "c", "b"]);
}

#[test]
fn shift_enter_while_editing_group_member_inserts_after_whole_group() {
    let mut state = grouped_state(&["g0", "g1", "tail"], 2, TodoStatus::Todo);
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(1)));
    type_text(&mut state, "-x");

    assert!(apply_todo_key(&mut state, TodoKey::ShiftEnter));
    assert_eq!(texts(&state), ["g0", "g1-x", "tail"]);
    let edit = state.todo.editing().expect("new edit");
    assert_eq!(edit.at, 2, "提交后选中组内第 1 项，插入点仍是整组之后");
    assert_eq!(edit.group_id, None);

    type_text(&mut state, "solo");
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    assert_eq!(texts(&state), ["g0", "g1-x", "solo", "tail"]);
    assert_eq!(state.todo.group_range(0), 0..2);
    assert!(!state.todo.is_grouped(2));
}

#[test]
fn shift_enter_while_editing_empty_ghost_closes_and_reinserts_after_selection() {
    let mut state = todo_state(&["a", "b"]);
    assert_eq!(state.todo.selected(), Some(0));
    assert!(begin_todo_edit(
        &mut state,
        TodoEditTarget::AfterStandalone(0)
    ));
    assert!(
        state
            .todo
            .editing()
            .is_some_and(|edit| edit.target.is_none())
    );

    assert!(apply_todo_key(&mut state, TodoKey::ShiftEnter));

    let edit = state.todo.editing().expect("new edit");
    assert!(edit.target.is_none());
    assert_eq!(edit.at, 1, "空幽灵行丢弃后按当前选中项重新落位");
    assert_eq!(state.todo.len(), 2, "空提交不创建条目");
}

#[test]
fn shift_ctrl_enter_on_group_member_joins_group_after_selected_row() {
    for selected in [0, 1] {
        let mut state = grouped_state(&["g0", "g1"], 2, TodoStatus::InProgress);
        let gid = state.todo.items()[0].group_id.clone().expect("grouped");
        state.todo.select(selected);
        assert_eq!(state.todo.selected(), Some(selected));
        state.effects.clear();

        assert!(apply_todo_key(&mut state, TodoKey::ShiftCtrlEnter));
        let edit = state.todo.editing().expect("editing");
        assert_eq!(edit.at, selected + 1);
        assert_eq!(edit.group_id.as_deref(), Some(gid.as_str()));
        assert_eq!(edit.initial_status, TodoStatus::InProgress);
        assert_eq!(edit.pending_group_anchor, None);

        type_text(&mut state, "mid");
        assert!(apply_todo_key(&mut state, TodoKey::Enter));
        assert_eq!(state.todo.group_range(0), 0..3);
        assert_eq!(state.todo.items()[selected + 1].text, "mid");
        assert_eq!(
            state.todo.items()[selected + 1].group_id.as_deref(),
            Some(gid.as_str())
        );
        assert_eq!(
            state.todo.items()[selected + 1].status,
            TodoStatus::InProgress
        );
        assert!(
            state
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::SyncDateTodos { .. })),
            "组内新建必须登记整日同步"
        );
    }
}

#[test]
fn shift_ctrl_enter_on_standalone_holds_anchor_until_commit() {
    let mut state = grouped_state(&["anchor"], 1, TodoStatus::InProgress);
    let anchor_id = state.todo.items()[0].id.clone();
    state.effects.clear();

    assert!(apply_todo_key(&mut state, TodoKey::ShiftCtrlEnter));
    let edit = state.todo.editing().expect("editing");
    assert!(edit.target.is_none());
    assert_eq!(edit.at, 1);
    assert_eq!(edit.group_id, None);
    assert_eq!(
        edit.pending_group_anchor.as_deref(),
        Some(anchor_id.as_str())
    );
    assert_eq!(edit.initial_status, TodoStatus::InProgress);

    assert_eq!(
        state.todo.items()[0].group_id,
        None,
        "提交前锚点不得提前成组"
    );
    assert!(state.effects.is_empty(), "提交前不得写库");
}

#[test]
fn shift_ctrl_enter_commit_groups_anchor_and_new_item() {
    let mut state = grouped_state(&["anchor", "tail"], 1, TodoStatus::InProgress);
    let anchor_id = state.todo.items()[0].id.clone();
    assert!(apply_todo_key(&mut state, TodoKey::ShiftCtrlEnter));
    type_text(&mut state, "peer");
    state.effects.clear();

    assert!(apply_todo_key(&mut state, TodoKey::Enter));

    assert_eq!(texts(&state), ["anchor", "peer", "tail"]);
    assert_eq!(state.todo.group_range(0), 0..2);
    let gid = state.todo.items()[0]
        .group_id
        .clone()
        .expect("anchor grouped");
    assert!(!gid.is_empty());
    assert_eq!(state.todo.items()[0].id, anchor_id);
    assert_eq!(
        state.todo.items()[1].group_id.as_deref(),
        Some(gid.as_str())
    );
    assert_eq!(state.todo.items()[0].status, TodoStatus::InProgress);
    assert_eq!(
        state.todo.items()[1].status,
        TodoStatus::InProgress,
        "新条目必须继承锚点状态以维持组状态不变量"
    );

    let saved: Vec<TodoRecord> = state
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::SaveTodo { record } => Some(record.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(saved.len(), 2, "锚点与新条目都必须落库");
    assert!(
        saved.iter().any(
            |record| record.id == anchor_id && record.group_id.as_deref() == Some(gid.as_str())
        ),
        "锚点的 group_id 变更必须写入"
    );
    assert!(
        saved.iter().any(
            |record| record.id != anchor_id && record.group_id.as_deref() == Some(gid.as_str())
        ),
        "新条目必须携带同一 group_id 写入"
    );
    assert!(
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::SyncDateTodos { .. })),
        "延迟成组必须登记整日同步"
    );
}

#[test]
fn esc_cancels_deferred_group_and_leaves_anchor_untouched() {
    let mut state = grouped_state(&["anchor"], 1, TodoStatus::InProgress);
    let anchor_id = state.todo.items()[0].id.clone();
    assert!(apply_todo_key(&mut state, TodoKey::ShiftCtrlEnter));
    type_text(&mut state, "draft");
    state.effects.clear();

    assert!(apply_todo_key(&mut state, TodoKey::Esc));

    assert!(!state.todo.is_editing());
    assert_eq!(state.todo.len(), 1);
    assert_eq!(state.todo.items()[0].id, anchor_id);
    assert_eq!(state.todo.items()[0].group_id, None);
    assert_eq!(state.todo.items()[0].status, TodoStatus::InProgress);
    assert!(state.effects.is_empty(), "取消不得写库");
}

#[test]
fn empty_or_whitespace_commit_discards_deferred_group_without_touching_anchor() {
    for text in ["", "   "] {
        let mut state = grouped_state(&["anchor"], 1, TodoStatus::InProgress);
        let anchor_id = state.todo.items()[0].id.clone();
        assert!(apply_todo_key(&mut state, TodoKey::ShiftCtrlEnter));
        type_text(&mut state, text);
        state.effects.clear();

        assert!(apply_todo_key(&mut state, TodoKey::Enter));

        assert!(!state.todo.is_editing());
        assert_eq!(state.todo.len(), 1, "空提交不创建条目");
        assert_eq!(state.todo.items()[0].id, anchor_id);
        assert_eq!(state.todo.items()[0].group_id, None);
        assert_eq!(state.todo.items()[0].status, TodoStatus::InProgress);
        assert!(state.effects.is_empty(), "空提交不得写库");
    }
}

#[test]
fn deferred_commit_uses_anchor_current_status() {
    let mut state = todo_state(&["anchor"]);
    assert!(apply_todo_key(&mut state, TodoKey::ShiftCtrlEnter));
    // 编辑期间锚点被外部改成 Done：提交必须跟随锚点的**当前**状态。
    assert!(
        state
            .todo
            .update(0, "anchor".to_string(), TodoStatus::Done)
            .is_some()
    );

    type_text(&mut state, "peer");
    assert!(apply_todo_key(&mut state, TodoKey::Enter));

    assert_eq!(state.todo.items()[0].status, TodoStatus::Done);
    assert_eq!(state.todo.items()[1].status, TodoStatus::Done);
    assert_eq!(
        state.todo.items()[0].group_id,
        state.todo.items()[1].group_id
    );
}

#[test]
fn deferred_commit_joins_anchor_group_if_anchor_grouped_meanwhile() {
    let mut state = todo_state(&["anchor", "tail"]);
    assert!(apply_todo_key(&mut state, TodoKey::ShiftCtrlEnter));
    // 编辑期间锚点被外部并入组（模拟并发变更）：新条目必须加入锚点的组而不是再开新组。
    assert!(state.todo.merge_with_next(0));
    let gid = state.todo.items()[0].group_id.clone().expect("grouped");

    type_text(&mut state, "peer");
    assert!(apply_todo_key(&mut state, TodoKey::Enter));

    assert_eq!(texts(&state), ["anchor", "peer", "tail"]);
    assert_eq!(state.todo.group_range(0), 0..3);
    assert!(
        state
            .todo
            .items()
            .iter()
            .all(|item| item.group_id.as_deref() == Some(gid.as_str()))
    );
}

#[test]
fn shift_ctrl_enter_on_empty_list_creates_standalone_at_zero() {
    let mut state = todo_state(&[]);

    assert!(apply_todo_key(&mut state, TodoKey::ShiftCtrlEnter));
    let edit = state.todo.editing().expect("editing");
    assert_eq!(edit.at, 0);
    assert_eq!(edit.group_id, None);
    assert_eq!(edit.pending_group_anchor, None);
}

#[test]
fn shift_ctrl_enter_while_editing_standalone_commits_then_defers_group() {
    let mut state = todo_state(&["item"]);
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    type_text(&mut state, "-edited");

    assert!(apply_todo_key(&mut state, TodoKey::ShiftCtrlEnter));

    assert_eq!(texts(&state), ["item-edited"]);
    let anchor_id = state.todo.items()[0].id.clone();
    let edit = state.todo.editing().expect("grouped ghost");
    assert!(edit.target.is_none());
    assert_eq!(edit.at, 1);
    assert_eq!(edit.group_id, None);
    assert_eq!(
        edit.pending_group_anchor.as_deref(),
        Some(anchor_id.as_str())
    );

    type_text(&mut state, "peer");
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    assert_eq!(texts(&state), ["item-edited", "peer"]);
    assert_eq!(state.todo.group_range(0), 0..2);
    assert_eq!(
        state.todo.items()[0].status,
        state.todo.items()[1].status,
        "组状态必须一致"
    );
}

#[test]
fn shift_ctrl_enter_while_editing_group_member_joins_same_group() {
    let mut state = grouped_state(&["g0", "g1"], 2, TodoStatus::Todo);
    let gid = state.todo.items()[0].group_id.clone().expect("grouped");
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(0)));
    type_text(&mut state, "-x");

    assert!(apply_todo_key(&mut state, TodoKey::ShiftCtrlEnter));
    assert_eq!(texts(&state), ["g0-x", "g1"]);
    let edit = state.todo.editing().expect("grouped ghost");
    assert_eq!(edit.at, 1);
    assert_eq!(edit.group_id.as_deref(), Some(gid.as_str()));
    assert_eq!(edit.pending_group_anchor, None);

    type_text(&mut state, "mid");
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    assert_eq!(texts(&state), ["g0-x", "mid", "g1"]);
    assert_eq!(state.todo.group_range(0), 0..3);
}

#[test]
fn o_on_standalone_keeps_inline_insert_and_never_defers() {
    let mut state = todo_state(&["a", "b"]);
    assert_eq!(state.todo.selected(), Some(0));

    assert!(apply_todo_key(&mut state, TodoKey::Char('o')));
    let edit = state.todo.editing().expect("editing");
    assert_eq!(edit.at, 1);
    assert_eq!(edit.group_id, None);
    assert_eq!(edit.pending_group_anchor, None);
}
