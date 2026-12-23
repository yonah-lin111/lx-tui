//! Todo 绑定等价类展开与 Prompt 页绑定快照清理测试。

use std::path::PathBuf;

use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};
use crate::db::{PromptTodoBinding, PromptTodoPageBinding};

use super::*;

fn grouped_panel() -> TodoPanel {
    let mut panel = TodoPanel::new();
    panel.set_today_date("2026-11-18");
    let _ = panel.select_date("2026-11-18");
    let mut a = TodoRecord::new_on("2026-11-18", "home", TodoStatus::Todo, TodoPriority::P1, 0)
        .with_group_id(Some("tgrp-1".into()));
    a.id = "todo-a".into();
    let mut b = TodoRecord::new_on("2026-11-18", "work", TodoStatus::Todo, TodoPriority::P1, 1)
        .with_group_id(Some("tgrp-1".into()));
    b.id = "todo-b".into();
    panel.replace(vec![a, b]);
    panel
}

#[test]
fn binding_targets_for_binding_expands_group_members_equivalently() {
    let panel = grouped_panel();
    let expected = [
        PromptTodoBinding::Group("tgrp-1".into()),
        PromptTodoBinding::Item("todo-a".into()),
        PromptTodoBinding::Item("todo-b".into()),
    ];

    let group_targets =
        panel.binding_targets_for_binding(&PromptTodoBinding::Group("tgrp-1".into()));
    assert_eq!(group_targets.len(), 3);
    for target in &expected {
        assert!(group_targets.contains(target), "组目标缺少 {target:?}");
    }

    let item_targets = panel.binding_targets_for_binding(&PromptTodoBinding::Item("todo-a".into()));
    assert_eq!(item_targets.len(), 3);
    for target in &expected {
        assert!(item_targets.contains(target), "成员目标缺少 {target:?}");
    }

    // 已删除/不存在的条目只能精确匹配自身。
    let dangling = panel.binding_targets_for_binding(&PromptTodoBinding::Item("missing".into()));
    assert_eq!(dangling, vec![PromptTodoBinding::Item("missing".into())]);

    // 无组关系时只展开自身。
    let mut single = TodoPanel::new();
    let mut solo = TodoRecord::new("solo", TodoStatus::Todo, 0);
    solo.id = "todo-solo".into();
    single.replace(vec![solo]);
    assert_eq!(
        single.binding_targets_for_binding(&PromptTodoBinding::Item("todo-solo".into())),
        vec![PromptTodoBinding::Item("todo-solo".into())]
    );
}

fn page_binding(page_id: i64, binding: PromptTodoBinding) -> PromptTodoPageBinding {
    PromptTodoPageBinding {
        workspace_path: PathBuf::from("/ws"),
        prompt_id: 1,
        page_id,
        binding,
        updated_at: page_id,
    }
}

#[test]
fn blank_group_id_does_not_expand_members() {
    let mut panel = TodoPanel::new();
    let mut record =
        TodoRecord::new("empty-group", TodoStatus::Todo, 0).with_group_id(Some(String::new()));
    record.id = "todo-empty".into();
    panel.replace(vec![record]);
    assert_eq!(
        panel.binding_targets_for_binding(&PromptTodoBinding::Group(String::new())),
        vec![PromptTodoBinding::Group(String::new())]
    );
}

#[test]
fn saved_prompt_binding_snapshot_helpers_respect_targets_and_keep_page() {
    let mut panel = grouped_panel();
    panel.replace_saved_prompt_bindings(vec![
        page_binding(1, PromptTodoBinding::Item("todo-a".into())),
        page_binding(2, PromptTodoBinding::Group("tgrp-1".into())),
        page_binding(3, PromptTodoBinding::Item("todo-other".into())),
    ]);
    let targets = panel.binding_targets_for_binding(&PromptTodoBinding::Group("tgrp-1".into()));

    panel.remove_saved_prompt_bindings_for_targets_except(&targets, Some(2));
    let mut remaining: Vec<i64> = panel
        .saved_prompt_bindings()
        .iter()
        .map(|entry| entry.page_id)
        .collect();
    remaining.sort_unstable();
    assert_eq!(remaining, vec![2, 3], "保留 keep_page 与无关目标");

    panel.remove_saved_prompt_pages(&[3]);
    let remaining: Vec<i64> = panel
        .saved_prompt_bindings()
        .iter()
        .map(|entry| entry.page_id)
        .collect();
    assert_eq!(remaining, vec![2]);

    panel.remove_saved_prompt_pages(&[]);
    assert_eq!(panel.saved_prompt_bindings().len(), 1);
}
