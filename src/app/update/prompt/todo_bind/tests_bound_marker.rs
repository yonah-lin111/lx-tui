//! `/addTodo` 选择器三态绑定标记（`BoundCurrent` / `BoundOther` / `Unbound`）与聚合组成员命中测试。

use std::path::PathBuf;

use crate::app::markdown::{SlashInsertion, TodoBindState, TodoChooserEntry, TodoChooserTab};
use crate::app::state::{AppState, Workspace};
use crate::app::update::{apply_prompt_tree, edit_prompt_item, open_temp_prompt};
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};
use crate::db::{PromptPageRecord, PromptRecord, PromptTodoBinding, PromptTodoPageBinding};

use super::{build_todo_chooser_items_for_tab, set_current_page_todo_binding};

fn todo_record(id: &str, text: &str, group_id: Option<&str>, order: i64) -> TodoRecord {
    let mut rec = TodoRecord::new_on(
        "2026-12-02",
        text,
        TodoStatus::Todo,
        TodoPriority::P1,
        order,
    )
    .with_group_id(group_id.map(str::to_string));
    rec.id = id.to_string();
    rec
}

fn prompt_with_pages(id: i64, name: &str, pages: Vec<PromptPageRecord>) -> PromptRecord {
    let active_page_id = pages.first().map(|p| p.id);
    let content = pages.first().map(|p| p.content.clone()).unwrap_or_default();
    PromptRecord {
        id,
        folder_id: None,
        name: name.into(),
        content,
        active_page_id,
        pages,
    }
}

fn page(id: i64, position: i64, binding: Option<PromptTodoBinding>) -> PromptPageRecord {
    PromptPageRecord {
        id,
        position,
        name: format!("Page {}", position + 1),
        content: String::new(),
        updated_at: 10,
        todo_binding: binding,
    }
}

fn chooser_entries(state: &AppState, tab: TodoChooserTab) -> Vec<TodoChooserEntry> {
    build_todo_chooser_items_for_tab(state, tab, "")
        .into_iter()
        .filter_map(|item| match item.insertion {
            SlashInsertion::TodoBind(entry) => Some(entry),
            _ => None,
        })
        .collect()
}

fn bind_state_of(entries: &[TodoChooserEntry], target: &PromptTodoBinding) -> TodoBindState {
    entries
        .iter()
        .find(|entry| &entry.binding == target)
        .map(|entry| entry.bind_state)
        .unwrap_or_else(|| panic!("missing chooser entry for {target:?}"))
}

fn seed_state() -> AppState {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/ws-a"));
    state.workspaces[0].git = None;
    state.prompt.resize(40, 16);
    state.todo.set_today_date("2026-12-02");
    let _ = state.todo.select_date("2026-12-02");
    state.todo.replace(vec![
        todo_record("t-current", "Current page todo", None, 0),
        todo_record("t-other-page", "Other page todo", None, 1),
        todo_record("t-other-ws", "Other workspace todo", None, 2),
        todo_record("t-temp", "Temp prompt todo", None, 3),
        todo_record("t-closed", "Closed workspace todo", None, 4),
        todo_record("t-unbound", "Unbound todo", None, 5),
        todo_record("g1-a", "Group 1 member A", Some("grp-1"), 6),
        todo_record("g1-b", "Group 1 member B", Some("grp-1"), 7),
        todo_record("g2-a", "Group 2 member A", Some("grp-2"), 8),
        todo_record("g2-b", "Group 2 member B", Some("grp-2"), 9),
    ]);
    state
}

#[test]
fn todo_bind_state_predicates_match_tri_state_semantics() {
    assert!(!TodoBindState::Unbound.is_bound());
    assert!(!TodoBindState::Unbound.is_current());
    assert!(TodoBindState::BoundOther.is_bound());
    assert!(!TodoBindState::BoundOther.is_current());
    assert!(TodoBindState::BoundCurrent.is_bound());
    assert!(TodoBindState::BoundCurrent.is_current());
    assert_eq!(TodoBindState::default(), TodoBindState::Unbound);
}

#[test]
fn chooser_marks_bound_current_bound_other_across_sources_and_unbound() {
    let mut state = seed_state();

    // 工作区 0：Prompt 10 有两页（Page 100 绑 t-current，Page 101 绑 t-other-page）。
    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/ws-a"),
        Vec::new(),
        vec![prompt_with_pages(
            10,
            "Prompt A",
            vec![
                page(100, 0, Some(PromptTodoBinding::Item("t-current".into()))),
                page(101, 1, Some(PromptTodoBinding::Item("t-other-page".into()))),
            ],
        )],
    );

    // 工作区 1（已打开但非当前显示）：Prompt 20 绑 t-other-ws。
    let mut ws_b = Workspace::single_terminal("ws-b".into(), Some(PathBuf::from("/ws-b")));
    ws_b.git = None;
    state.workspaces.push(ws_b);
    apply_prompt_tree(
        &mut state,
        1,
        std::path::Path::new("/ws-b"),
        Vec::new(),
        vec![prompt_with_pages(
            20,
            "Prompt B",
            vec![page(
                200,
                0,
                Some(PromptTodoBinding::Item("t-other-ws".into())),
            )],
        )],
    );

    // 临时 Prompt 页绑定 t-temp。
    assert!(open_temp_prompt(&mut state));
    assert!(set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("t-temp".into())),
    ));

    // 已关闭工作区的 DB 索引绑定 t-closed。
    state
        .todo
        .replace_saved_prompt_bindings(vec![PromptTodoPageBinding {
            workspace_path: PathBuf::from("/ws-closed"),
            prompt_id: 99,
            page_id: 999,
            binding: PromptTodoBinding::Item("t-closed".into()),
            updated_at: 42,
        }]);

    // 切回工作区 0 的 Prompt 10 Page 100（绑定 t-current）。
    assert!(edit_prompt_item(&mut state, 0, 10));

    let entries = chooser_entries(&state, TodoChooserTab::Global);
    assert_eq!(
        bind_state_of(&entries, &PromptTodoBinding::Item("t-current".into())),
        TodoBindState::BoundCurrent
    );
    assert_eq!(
        bind_state_of(&entries, &PromptTodoBinding::Item("t-other-page".into())),
        TodoBindState::BoundOther
    );
    assert_eq!(
        bind_state_of(&entries, &PromptTodoBinding::Item("t-other-ws".into())),
        TodoBindState::BoundOther
    );
    assert_eq!(
        bind_state_of(&entries, &PromptTodoBinding::Item("t-temp".into())),
        TodoBindState::BoundOther
    );
    assert_eq!(
        bind_state_of(&entries, &PromptTodoBinding::Item("t-closed".into())),
        TodoBindState::BoundOther
    );
    assert_eq!(
        bind_state_of(&entries, &PromptTodoBinding::Item("t-unbound".into())),
        TodoBindState::Unbound
    );
    assert_eq!(
        bind_state_of(&entries, &PromptTodoBinding::Group("grp-1".into())),
        TodoBindState::Unbound
    );
}

#[test]
fn chooser_detects_group_member_item_binding_for_current_and_other_pages() {
    let mut state = seed_state();

    // 当前页绑定的是聚合组 grp-1 的单个成员 Item("g1-b")，另一页绑定聚合组 grp-2 的单个成员 Item("g2-a")。
    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/ws-a"),
        Vec::new(),
        vec![prompt_with_pages(
            10,
            "Prompt Group",
            vec![
                page(100, 0, Some(PromptTodoBinding::Item("g1-b".into()))),
                page(101, 1, Some(PromptTodoBinding::Item("g2-a".into()))),
            ],
        )],
    );
    assert!(edit_prompt_item(&mut state, 0, 10));

    let entries = chooser_entries(&state, TodoChooserTab::Global);
    assert_eq!(
        bind_state_of(&entries, &PromptTodoBinding::Group("grp-1".into())),
        TodoBindState::BoundCurrent,
        "当前页绑定聚合组任一成员 Item 时，折叠后的 Group 候选必须标为 BoundCurrent"
    );
    assert_eq!(
        bind_state_of(&entries, &PromptTodoBinding::Group("grp-2".into())),
        TodoBindState::BoundOther,
        "其他页绑定聚合组任一成员 Item 时，折叠后的 Group 候选必须标为 BoundOther"
    );
}

#[test]
fn chooser_detects_direct_group_binding_and_allows_rebinding_other_bound_todo() {
    let mut state = seed_state();

    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/ws-a"),
        Vec::new(),
        vec![prompt_with_pages(
            10,
            "Prompt Rebind",
            vec![
                page(100, 0, Some(PromptTodoBinding::Group("grp-1".into()))),
                page(101, 1, Some(PromptTodoBinding::Item("t-other-page".into()))),
            ],
        )],
    );
    assert!(edit_prompt_item(&mut state, 0, 10));

    let before = chooser_entries(&state, TodoChooserTab::Global);
    assert_eq!(
        bind_state_of(&before, &PromptTodoBinding::Group("grp-1".into())),
        TodoBindState::BoundCurrent
    );
    assert_eq!(
        bind_state_of(&before, &PromptTodoBinding::Item("t-other-page".into())),
        TodoBindState::BoundOther
    );

    // 允许当前页复用绑定已被其他页绑定的 Todo：换绑后目标升级为 BoundCurrent，原 grp-1 回到 Unbound。
    assert!(set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("t-other-page".into())),
    ));
    let after = chooser_entries(&state, TodoChooserTab::Global);
    assert_eq!(
        bind_state_of(&after, &PromptTodoBinding::Item("t-other-page".into())),
        TodoBindState::BoundCurrent
    );
    assert_eq!(
        bind_state_of(&after, &PromptTodoBinding::Group("grp-1".into())),
        TodoBindState::Unbound
    );
}
