//! Todo 全局单绑定（组等价抢占、静默解绑旧页、Temp/Saved 互通）测试。

use std::path::Path;

use crate::app::effects::Effect;
use crate::app::prompt::{PromptEditing, PromptPageId};
use crate::app::state::AppState;
use crate::app::update::{apply_prompt_tree, edit_prompt_item, edit_prompt_temp};
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};
use crate::db::{PromptPageRecord, PromptRecord, PromptTodoBinding};

use super::super::set_current_page_todo_binding;

fn page(id: i64, content: &str) -> PromptPageRecord {
    PromptPageRecord {
        id,
        position: 0,
        name: "Page 1".into(),
        content: content.into(),
        updated_at: 10,
        todo_binding: None,
    }
}

fn prompt(id: i64, name: &str, page: PromptPageRecord) -> PromptRecord {
    PromptRecord {
        id,
        folder_id: None,
        name: name.into(),
        content: page.content.clone(),
        active_page_id: Some(page.id),
        pages: vec![page],
    }
}

fn seed_two_prompts() -> AppState {
    let mut state = AppState::demo();
    apply_prompt_tree(
        &mut state,
        0,
        Path::new("/ws"),
        Vec::new(),
        vec![
            prompt(10, "Alpha", page(100, "alpha body")),
            prompt(20, "Beta", page(200, "beta body")),
        ],
    );
    state.workspaces[0].cwd = Some(std::path::PathBuf::from("/ws"));
    state.prompt.resize(40, 12);
    state.todo.set_today_date("2026-11-18");
    let _ = state.todo.select_date("2026-11-18");
    let mut login = TodoRecord::new_on(
        "2026-11-18",
        "Fix login bug",
        TodoStatus::Todo,
        TodoPriority::P0,
        0,
    );
    login.id = "todo-login".into();
    let mut g1 = TodoRecord::new_on(
        "2026-11-18",
        "Group step A",
        TodoStatus::InProgress,
        TodoPriority::P1,
        1,
    )
    .with_group_id(Some("tgrp-1".into()));
    g1.id = "todo-g1".into();
    let mut g2 = TodoRecord::new_on(
        "2026-11-18",
        "Group step B",
        TodoStatus::InProgress,
        TodoPriority::P2,
        2,
    )
    .with_group_id(Some("tgrp-1".into()));
    g2.id = "todo-g2".into();
    state.todo.replace(vec![login, g1, g2]);
    state
}

fn page_binding(state: &AppState, prompt_id: i64, page_id: i64) -> Option<PromptTodoBinding> {
    state.workspaces[0]
        .prompt_panel
        .tree
        .item(prompt_id)
        .and_then(|item| item.page(PromptPageId::Saved(page_id)))
        .and_then(|page| page.todo_binding.clone())
}

fn temp_page(state: &AppState, temp_id: u64) -> (Option<PromptTodoBinding>, String) {
    let temp = state.workspaces[0]
        .prompt_panel
        .temp(temp_id)
        .expect("temp exists");
    let page = temp.active_page().expect("active temp page");
    (page.todo_binding.clone(), page.content.clone())
}

#[test]
fn new_saved_binding_silently_clears_previous_prompt_and_keeps_its_content() {
    let mut state = seed_two_prompts();
    assert!(edit_prompt_item(&mut state, 0, 20));
    assert!(set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("todo-login".into()))
    ));
    state.effects.clear();

    assert!(edit_prompt_item(&mut state, 0, 10));
    assert!(set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("todo-login".into()))
    ));

    assert_eq!(
        page_binding(&state, 20, 200),
        None,
        "旧 Prompt 页应被静默解绑"
    );
    let old_content = state.workspaces[0]
        .prompt_panel
        .tree
        .item(20)
        .and_then(|item| item.page(PromptPageId::Saved(200)))
        .map(|page| page.content.clone());
    assert_eq!(old_content.as_deref(), Some("beta body"), "旧页正文不变");
    assert_eq!(
        page_binding(&state, 10, 100),
        Some(PromptTodoBinding::Item("todo-login".into()))
    );
    let snapshot: Vec<i64> = state
        .todo
        .saved_prompt_bindings()
        .iter()
        .map(|entry| entry.page_id)
        .collect();
    assert_eq!(snapshot, vec![100], "索引只保留新页");
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::SetPromptPageTodoBinding {
            prompt_id: 10,
            page_id: 100,
            binding: Some(PromptTodoBinding::Item(id)),
            ..
        } if id == "todo-login"
    )));
}

#[test]
fn temp_binding_steals_saved_page_and_requests_db_unbind() {
    let mut state = seed_two_prompts();
    assert!(edit_prompt_item(&mut state, 0, 10));
    assert!(set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("todo-login".into()))
    ));
    state.effects.clear();

    let temp_id = state.workspaces[0]
        .prompt_panel
        .temps()
        .first()
        .map(|temp| temp.id)
        .expect("default temp exists");
    assert!(edit_prompt_temp(&mut state, 0, temp_id));
    state.effects.clear();
    assert!(set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("todo-login".into()))
    ));

    assert_eq!(page_binding(&state, 10, 100), None);
    assert_eq!(
        state.workspaces[0]
            .prompt_panel
            .tree
            .item(10)
            .and_then(|item| item.page(PromptPageId::Saved(100)))
            .map(|page| page.content.as_str()),
        Some("alpha body"),
        "旧 Saved 页正文不变"
    );
    assert_eq!(
        temp_page(&state, temp_id).0,
        Some(PromptTodoBinding::Item("todo-login".into()))
    );
    assert!(
        state.todo.saved_prompt_bindings().is_empty(),
        "临时页抢占后旧 Saved 页索引移除"
    );
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::UnbindAllPromptTodoPages { targets }
            if targets.contains(&PromptTodoBinding::Item("todo-login".into()))
    )));
}

#[test]
fn group_and_member_item_bindings_conflict_and_same_page_rebind_survives() {
    let mut state = seed_two_prompts();
    assert!(edit_prompt_item(&mut state, 0, 10));
    assert!(set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Group("tgrp-1".into()))
    ));
    state.effects.clear();

    assert!(edit_prompt_item(&mut state, 0, 20));
    assert!(set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("todo-g1".into()))
    ));
    assert_eq!(page_binding(&state, 10, 100), None, "组绑定被成员抢占");

    // 当前页在同等价类内从成员 Item 换绑到 Group：不能被自己的冲突集合清空。
    assert!(set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Group("tgrp-1".into()))
    ));
    assert_eq!(
        page_binding(&state, 20, 200),
        Some(PromptTodoBinding::Group("tgrp-1".into()))
    );
    assert_eq!(page_binding(&state, 10, 100), None);
    let snapshot: Vec<i64> = state
        .todo
        .saved_prompt_bindings()
        .iter()
        .map(|entry| entry.page_id)
        .collect();
    assert_eq!(snapshot, vec![200]);

    // 重复绑定同一目标为 no-op。
    assert!(!set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Group("tgrp-1".into()))
    ));
}

#[test]
fn saved_page_without_persistence_key_does_not_clear_other_bindings() {
    let mut state = seed_two_prompts();
    assert!(edit_prompt_item(&mut state, 0, 20));
    assert!(set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("todo-login".into()))
    ));
    state.effects.clear();

    state.workspaces[0].cwd = None;
    state.workspaces[0].git = None;
    assert!(edit_prompt_item(&mut state, 0, 10));
    assert!(
        !set_current_page_todo_binding(
            &mut state,
            Some(PromptTodoBinding::Item("todo-login".into()))
        ),
        "无持久化键的 Saved 页必须直接拒绝，避免只清内存不落库"
    );
    assert_eq!(
        page_binding(&state, 20, 200),
        Some(PromptTodoBinding::Item("todo-login".into())),
        "其它工作区/页绑定不得被误清"
    );
    assert_eq!(
        state
            .todo
            .saved_prompt_bindings()
            .iter()
            .map(|entry| entry.page_id)
            .collect::<Vec<_>>(),
        vec![200]
    );
}

#[test]
fn saved_binding_steals_temp_page_without_db_unbind_effect() {
    let mut state = seed_two_prompts();
    let temp_id = match state.workspaces[0].prompt_panel.editing {
        Some(PromptEditing::Temp(id)) => id,
        other => panic!("expected default temp editing, got {other:?}"),
    };
    let original_temp_content = state.workspaces[0]
        .prompt_panel
        .temp_mut(temp_id)
        .and_then(|temp| temp.active_page_mut())
        .map(|page| {
            page.content = "temp draft body".into();
            page.content.clone()
        })
        .expect("temp page");
    assert!(set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("todo-login".into()))
    ));
    state.effects.clear();

    assert!(edit_prompt_item(&mut state, 0, 10));
    assert!(set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("todo-login".into()))
    ));

    let (temp_binding, temp_content) = temp_page(&state, temp_id);
    assert_eq!(temp_binding, None, "旧临时页绑定被清除");
    assert_eq!(temp_content, original_temp_content, "临时页正文不变");
    assert_eq!(
        page_binding(&state, 10, 100),
        Some(PromptTodoBinding::Item("todo-login".into()))
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::UnbindAllPromptTodoPages { .. })),
        "Saved 页绑定走 SetPromptPageTodoBinding 事务清理，无需额外 UnbindAll"
    );
}
