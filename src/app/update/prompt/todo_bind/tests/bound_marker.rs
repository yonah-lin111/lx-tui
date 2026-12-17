//! `/addTodo` 选择器三态绑定标记（`BoundCurrent` / `BoundOther` / `Unbound`）与聚合组成员命中测试。

use std::path::PathBuf;

use crate::app::markdown::{SlashInsertion, TodoBindState, TodoChooserEntry, TodoChooserTab};
use crate::app::state::{AppState, Workspace};
use crate::app::update::{apply_prompt_tree, edit_prompt_item, open_temp_prompt};
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};
use crate::db::{PromptPageRecord, PromptRecord, PromptTodoBinding, PromptTodoPageBinding};

use super::super::{build_todo_chooser_items_for_tab, set_current_page_todo_binding};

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

#[test]
fn chooser_marks_group_bound_current_when_members_bound_to_current_and_other_pages() {
    let mut state = seed_state();

    // grp-1: 成员 A 绑当前页、成员 B 绑另一页；grp-2: 成员 A 绑另一页、成员 B 绑第 3 页。
    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/ws-a"),
        Vec::new(),
        vec![prompt_with_pages(
            10,
            "Prompt Overlap",
            vec![
                page(100, 0, Some(PromptTodoBinding::Item("g1-a".into()))),
                page(101, 1, Some(PromptTodoBinding::Item("g1-b".into()))),
                page(102, 2, Some(PromptTodoBinding::Item("g2-b".into()))),
            ],
        )],
    );
    assert!(crate::app::update::open_prompt_item_page(
        &mut state, 0, 10, 100
    ));
    let entries_p100 = chooser_entries(&state, TodoChooserTab::Global);
    assert_eq!(
        bind_state_of(&entries_p100, &PromptTodoBinding::Group("grp-1".into())),
        TodoBindState::BoundCurrent,
        "同组两成员分别绑定当前页与其他页时，BoundCurrent 必须胜出"
    );
    assert_eq!(
        bind_state_of(&entries_p100, &PromptTodoBinding::Group("grp-2".into())),
        TodoBindState::BoundOther
    );

    // 切到绑定 grp-2 次席成员 g2-b 的页 102：grp-2 升为 BoundCurrent，grp-1 退为 BoundOther。
    assert!(crate::app::update::open_prompt_item_page(
        &mut state, 0, 10, 102
    ));
    let entries_p102 = chooser_entries(&state, TodoChooserTab::Global);
    assert_eq!(
        bind_state_of(&entries_p102, &PromptTodoBinding::Group("grp-2".into())),
        TodoBindState::BoundCurrent,
        "仅检查代表首成员时也必须命中绑定了次席成员的当前页"
    );
    assert_eq!(
        bind_state_of(&entries_p102, &PromptTodoBinding::Group("grp-1".into())),
        TodoBindState::BoundOther
    );
}

#[test]
fn deleting_or_splitting_bound_group_member_reverts_remaining_to_unbound() {
    let mut state = seed_state();
    let mut records = state.todo.items().to_vec();
    records.extend([
        todo_record("g3-a", "Group 3 member A", Some("grp-3"), 10),
        todo_record("g3-b", "Group 3 member B", Some("grp-3"), 11),
        todo_record("g3-c", "Group 3 member C", Some("grp-3"), 12),
    ]);
    state.todo.replace(records);

    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/ws-a"),
        Vec::new(),
        vec![prompt_with_pages(
            10,
            "Prompt Group Mutate",
            vec![
                page(100, 0, None),
                page(101, 1, Some(PromptTodoBinding::Item("g1-b".into()))),
                page(102, 2, Some(PromptTodoBinding::Item("g3-c".into()))),
            ],
        )],
    );
    assert!(crate::app::update::open_prompt_item_page(
        &mut state, 0, 10, 100
    ));

    let before = chooser_entries(&state, TodoChooserTab::Global);
    assert_eq!(
        bind_state_of(&before, &PromptTodoBinding::Group("grp-1".into())),
        TodoBindState::BoundOther
    );
    assert_eq!(
        bind_state_of(&before, &PromptTodoBinding::Group("grp-3".into())),
        TodoBindState::BoundOther
    );

    // 删除 2 人组 grp-1 中被绑定的成员 g1-b：幸存成员 g1-a 退化为独立条目且恢复 Unbound。
    assert!(crate::app::update::delete_todo_by_id(&mut state, "g1-b"));
    // 拆出 3 人组 grp-3 中被绑定的成员 g3-c：剩余 2 人组 grp-3 恢复 Unbound，g3-c 仍为 BoundOther。
    assert!(crate::app::update::split_todo_by_id(&mut state, "g3-c"));

    let after = chooser_entries(&state, TodoChooserTab::Global);
    assert_eq!(
        bind_state_of(&after, &PromptTodoBinding::Item("g1-a".into())),
        TodoBindState::Unbound
    );
    assert_eq!(
        bind_state_of(&after, &PromptTodoBinding::Group("grp-3".into())),
        TodoBindState::Unbound
    );
    assert_eq!(
        bind_state_of(&after, &PromptTodoBinding::Item("g3-c".into())),
        TodoBindState::BoundOther
    );
}

#[test]
fn workspace_switch_and_focus_panes_close_open_todo_chooser() {
    use crate::app::actions::EditorCommand;
    use crate::app::update::{
        apply_editor, create_tab, focus_panes, focus_prompt, swap_display_prompt, switch_tab,
        switch_workspace,
    };

    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/ws-a"));
    state.workspaces[0].git = None;
    let mut ws_b = Workspace::single_terminal("ws-b".into(), Some(PathBuf::from("/ws-b")));
    ws_b.git = None;
    state.workspaces.push(ws_b);
    state.prompt.resize(40, 16);
    state.todo.set_today_date("2026-12-02");
    let _ = state.todo.select_date("2026-12-02");
    state
        .todo
        .replace(vec![todo_record("t-ws", "Task for chooser", None, 0)]);

    let open_chooser = |state: &mut AppState| {
        focus_prompt(state);
        state.prompt.set_text("");
        for ch in "/addTodo".chars() {
            apply_editor(state, EditorCommand::InsertChar(ch));
        }
        apply_editor(state, EditorCommand::Newline);
        assert!(state.prompt.todo_chooser_open(), "前提：TodoChooser 已打开");
    };

    // 1. 直接调用 swap_display_prompt（即便焦点不在 Prompt）：换出的草稿内 TodoChooser 必须关闭。
    open_chooser(&mut state);
    state.set_focus(crate::app::state::FocusedContainer::Panes);
    swap_display_prompt(&mut state, 0, 1);
    let parked = state.workspaces[0].prompt.as_ref().expect("parked draft");
    assert!(
        !parked.editor.todo_chooser_open() && parked.editor.slash_panel().is_none(),
        "swap_display_prompt 换出工作区草稿时必须收起 TodoChooser"
    );
    swap_display_prompt(&mut state, 1, 0);

    // 2. 切到另一工作区并在其上修改绑定后切回：原工作区不得残留带陈旧 bind_state 快照的 TodoChooser。
    open_chooser(&mut state);
    switch_workspace(&mut state, 1);
    assert!(set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("t-ws".into())),
    ));
    switch_workspace(&mut state, 0);
    assert!(
        !state.prompt.todo_chooser_open() && state.prompt.slash_panel().is_none(),
        "切回原工作区时不得重新展示旧 TodoChooser 快照"
    );

    // 3. focus_panes 以及顶部标签栏新建/切换标签：焦点离开 Prompt 后关闭 TodoChooser。
    open_chooser(&mut state);
    assert!(focus_panes(&mut state));
    assert!(!state.prompt_focused());
    assert!(!state.prompt.todo_chooser_open());
    assert!(state.prompt.slash_panel().is_none());

    open_chooser(&mut state);
    create_tab(&mut state);
    assert!(!state.prompt_focused());
    assert!(!state.prompt.todo_chooser_open());
    assert!(state.prompt.slash_panel().is_none());

    open_chooser(&mut state);
    switch_tab(&mut state, 0);
    assert!(!state.prompt_focused());
    assert!(!state.prompt.todo_chooser_open());
    assert!(state.prompt.slash_panel().is_none());
}
