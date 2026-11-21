//! `TodoPanel` 多作用域状态机与跨作用域操作单元测试。

use std::path::{Path, PathBuf};

use crate::app::state::TodoEdit;
use crate::app::state::todo::{ResolvedTodoBinding, TodoBindCandidate};
use crate::db::PromptTodoBinding;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

use super::*;

fn assert_multi_scope_invariants(panel: &TodoPanel) {
    assert!(
        !panel.other_scopes.contains_key(&panel.active_scope),
        "other_scopes 不得包含 active_scope"
    );
    assert!(
        !panel.other_dates.contains_key(&panel.selected_date),
        "other_dates 不得包含 selected_date"
    );
    let active_key = panel.active_scope.to_db_key();
    for (idx, item) in panel.items.iter().enumerate() {
        assert_eq!(item.workspace_key, active_key);
        assert_eq!(item.entry_date, panel.selected_date);
        assert_eq!(item.position, idx as i64);
    }
    for (date, list) in &panel.other_dates {
        assert!(!list.is_empty(), "other_dates 不得残留空切片: {date}");
        for (idx, item) in list.iter().enumerate() {
            assert_eq!(item.workspace_key, active_key);
            assert_eq!(item.entry_date, *date);
            assert_eq!(item.position, idx as i64);
        }
    }
    for (scope, dates) in &panel.other_scopes {
        assert!(
            !dates.is_empty(),
            "other_scopes 不得残留空作用域: {scope:?}"
        );
        let key = scope.to_db_key();
        for (date, list) in dates {
            assert!(!list.is_empty(), "other_scopes 不得残留空日期: {date}");
            for (idx, item) in list.iter().enumerate() {
                assert_eq!(item.workspace_key, key);
                assert_eq!(item.entry_date, *date);
                assert_eq!(item.position, idx as i64);
            }
        }
    }
}

fn item(id: &str, ws: &str, date: &str, text: &str, status: TodoStatus, pos: i64) -> TodoRecord {
    let mut r =
        TodoRecord::new_on(date, text, status, TodoPriority::P1, pos).with_workspace_key(ws);
    r.id = id.to_string();
    r
}

#[test]
fn todo_scope_db_key_roundtrip_and_helpers() {
    assert_eq!(TodoScope::from_db_key(""), TodoScope::Global);
    assert_eq!(TodoScope::from_db_key("   "), TodoScope::Global);
    assert!(TodoScope::Global.is_global());
    assert_eq!(TodoScope::Global.workspace_path(), None);
    assert_eq!(TodoScope::Global.to_db_key(), GLOBAL_WORKSPACE_KEY);

    let ws = TodoScope::from_db_key("/repo/alpha");
    assert_eq!(ws, TodoScope::Workspace(PathBuf::from("/repo/alpha")));
    assert!(!ws.is_global());
    assert_eq!(ws.workspace_path(), Some(Path::new("/repo/alpha")));
    assert_eq!(ws.to_db_key(), "/repo/alpha");
}

#[test]
fn select_scope_roundtrip_preserves_order_groups_dates_and_invariants() {
    let mut panel = TodoPanel::new();
    panel.set_today_date("2026-11-18");
    assert_eq!(panel.selected_date(), "2026-11-18");

    let mut g1 = item("g1", "", "2026-11-18", "global 1", TodoStatus::Todo, 0);
    g1.group_id = Some("grp-g".into());
    let mut g2 = item("g2", "", "2026-11-18", "global 2", TodoStatus::Done, 1);
    g2.group_id = Some("grp-g".into());
    let g_past = item(
        "gp",
        "",
        "2026-11-17",
        "global past",
        TodoStatus::InProgress,
        0,
    );

    let a1 = item(
        "a1",
        "/ws/a",
        "2026-11-18",
        "a today 1",
        TodoStatus::Todo,
        0,
    );
    let a2 = item(
        "a2",
        "/ws/a",
        "2026-11-18",
        "a today 2",
        TodoStatus::Done,
        1,
    );
    let a_past = item("ap", "/ws/a", "2026-11-17", "a past", TodoStatus::Todo, 0);

    let b1 = item("b1", "/ws/b", "2026-11-18", "b today", TodoStatus::Todo, 0);

    panel.replace(vec![g1, g2, g_past, a1, a2, a_past, b1]);
    assert_multi_scope_invariants(&panel);

    // 全局视图下：grp-g 归拢并统一首条状态（Todo）。
    assert_eq!(panel.items().len(), 2);
    assert_eq!(panel.items()[1].status, TodoStatus::Todo);
    assert_eq!(panel.past_incomplete_count(), 1);

    // 写入瞬时状态，切换作用域必须全部复位。
    panel.begin_edit(TodoEdit::new(None, "draft", 2));
    panel.set_undo(vec![item("u1", "", "2026-11-18", "u", TodoStatus::Todo, 0)]);
    panel.set_pending_g(true);
    let scope_a = TodoScope::Workspace(PathBuf::from("/ws/a"));
    let scope_b = TodoScope::Workspace(PathBuf::from("/ws/b"));

    assert!(
        !panel.select_scope(TodoScope::Global),
        "同作用域切换为 no-op"
    );
    assert!(panel.select_scope(scope_a.clone()));
    assert_multi_scope_invariants(&panel);
    assert!(!panel.is_editing());
    assert!(!panel.can_undo());
    assert!(!panel.pending_g());
    assert_eq!(panel.scroll(), 0);
    assert_eq!(panel.active_scope(), &scope_a);
    assert_eq!(panel.active_workspace_key(), "/ws/a");
    assert_eq!(
        panel
            .items()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["a1", "a2"]
    );
    assert!(panel.has_rollover_banner(), "A 有独立的历史未完成项");

    // insert 自动写入当前 active_scope 的 workspace_key。
    let inserted = item("a3", "/wrong-key", "2026-11-18", "a3", TodoStatus::Todo, 0);
    panel.insert(2, inserted);
    assert_eq!(panel.items()[2].workspace_key, "/ws/a");
    assert_multi_scope_invariants(&panel);

    // 切往 B 再切回 Global：原顺序、组结构与历史日期完整保留。
    assert!(panel.select_scope(scope_b.clone()));
    assert_multi_scope_invariants(&panel);
    assert_eq!(panel.items().len(), 1);
    assert!(!panel.has_rollover_banner());

    assert!(panel.select_scope(TodoScope::Global));
    assert_multi_scope_invariants(&panel);
    assert_eq!(
        panel
            .items()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["g1", "g2"]
    );
    assert_eq!(panel.items()[0].group_id.as_deref(), Some("grp-g"));
    assert_eq!(panel.items()[1].group_id.as_deref(), Some("grp-g"));

    // 统计全部作用域（open, total）。
    let counts = panel.scope_counts();
    assert_eq!(counts.get(&TodoScope::Global), Some(&(3, 3)));
    assert_eq!(counts.get(&scope_a), Some(&(3, 4)));
    assert_eq!(counts.get(&scope_b), Some(&(1, 1)));
}

#[test]
fn move_items_to_scope_handles_single_detach_and_group_preserve() {
    let mut panel = TodoPanel::new();
    panel.set_today_date("2026-11-18");
    assert_eq!(panel.selected_date(), "2026-11-18");

    let scope_a = TodoScope::Workspace(PathBuf::from("/ws/a"));
    let scope_b = TodoScope::Workspace(PathBuf::from("/ws/b"));

    let mut a1 = item("a1", "/ws/a", "2026-11-18", "a1", TodoStatus::Todo, 0);
    a1.group_id = Some("grp-a".into());
    let mut a2 = item("a2", "/ws/a", "2026-11-18", "a2", TodoStatus::Todo, 1);
    a2.group_id = Some("grp-a".into());
    let mut ap1 = item("ap1", "/ws/a", "2026-11-17", "ap1", TodoStatus::Todo, 0);
    ap1.group_id = Some("grp-past".into());
    let mut ap2 = item("ap2", "/ws/a", "2026-11-17", "ap2", TodoStatus::Todo, 1);
    ap2.group_id = Some("grp-past".into());
    let mut ap3 = item("ap3", "/ws/a", "2026-11-17", "ap3", TodoStatus::Todo, 2);
    ap3.group_id = Some("grp-past".into());
    let b1 = item("b1", "/ws/b", "2026-11-18", "b1", TodoStatus::Todo, 0);
    let solo = item("solo", "", "2026-11-18", "solo", TodoStatus::Todo, 0);

    panel.replace(vec![a1, a2, ap1, ap2, ap3, b1, solo]);
    assert!(panel.select_scope(scope_a.clone()));
    assert_multi_scope_invariants(&panel);

    assert_eq!(panel.group_info_for_id("a1"), Some(("grp-a".into(), 2)));
    assert_eq!(panel.group_member_ids_for_id("a1"), vec!["a1", "a2"]);
    assert_eq!(panel.group_info_for_id("solo"), None);
    assert_eq!(panel.group_member_ids_for_id("solo"), vec!["solo"]);

    // 1. 单条移动：将 2 人组中的 a1 移往 scope_b 并拆组；幸存 a2 自动解散为独立条目。
    assert_eq!(panel.move_items_to_scope(&["a1".into()], &scope_b, true), 1);
    assert_multi_scope_invariants(&panel);
    assert_eq!(panel.items().len(), 1);
    assert_eq!(panel.items()[0].id, "a2");
    assert_eq!(
        panel.items()[0].group_id,
        None,
        "源组仅剩 1 条时必须自动解散"
    );

    assert!(panel.select_scope(scope_b.clone()));
    assert_eq!(
        panel
            .items()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["b1", "a1"],
        "追加到目标作用域同一日期末尾"
    );
    assert_eq!(panel.items()[1].group_id, None);
    assert_eq!(panel.items()[1].workspace_key, "/ws/b");

    // 2. 整组移动：将 scope_a 历史日 2026-11-17 的 3 人组整体移往 Global，保留日期与 group_id。
    let group_ids = panel.group_member_ids_for_id("ap2");
    assert_eq!(group_ids, vec!["ap1", "ap2", "ap3"]);
    assert_eq!(
        panel.move_items_to_scope(&group_ids, &TodoScope::Global, false),
        3
    );
    assert_multi_scope_invariants(&panel);
    assert_eq!(panel.group_info_for_id("ap1"), Some(("grp-past".into(), 3)));

    assert!(panel.select_scope(TodoScope::Global));
    assert!(panel.select_date("2026-11-17"));
    assert_eq!(
        panel
            .items()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["ap1", "ap2", "ap3"]
    );
    assert!(
        panel
            .items()
            .iter()
            .all(|r| r.group_id.as_deref() == Some("grp-past"))
    );

    // 3. 移动到自身所属作用域为 no-op。
    assert_eq!(
        panel.move_items_to_scope(&["ap1".into()], &TodoScope::Global, true),
        0
    );
}

#[test]
fn clear_scope_completed_clear_scope_all_and_move_all_to_global() {
    let mut panel = TodoPanel::new();
    panel.set_today_date("2026-11-18");
    assert_eq!(panel.selected_date(), "2026-11-18");

    let scope_a = TodoScope::Workspace(PathBuf::from("/ws/a"));
    let scope_b = TodoScope::Workspace(PathBuf::from("/ws/b"));

    let g1 = item("g1", "", "2026-11-18", "g1", TodoStatus::Todo, 0);
    let mut a1 = item("a1", "/ws/a", "2026-11-18", "a1", TodoStatus::Done, 0);
    a1.group_id = Some("grp-a".into());
    let mut a2 = item("a2", "/ws/a", "2026-11-18", "a2", TodoStatus::Done, 1);
    a2.group_id = Some("grp-a".into());
    let a3 = item("a3", "/ws/a", "2026-11-18", "a3", TodoStatus::Todo, 2);
    let a_past_done = item(
        "apd",
        "/ws/a",
        "2026-11-17",
        "a past done",
        TodoStatus::Done,
        0,
    );
    let mut b1 = item("b1", "/ws/b", "2026-11-18", "b1", TodoStatus::Todo, 0);
    b1.group_id = Some("grp-b".into());
    let mut b2 = item("b2", "/ws/b", "2026-11-18", "b2", TodoStatus::Todo, 1);
    b2.group_id = Some("grp-b".into());
    let b_past = item("bp", "/ws/b", "2026-11-17", "bp", TodoStatus::Done, 0);

    panel.replace(vec![g1, a1, a2, a3, a_past_done, b1, b2, b_past]);
    assert_eq!(panel.scope_completed_count(&scope_a), 3);
    assert_eq!(panel.scope_completed_count(&scope_b), 1);

    // 清理非活跃作用域 scope_a 的已完成项。
    assert_eq!(panel.clear_scope_completed(&scope_a), 3);
    assert_multi_scope_invariants(&panel);
    assert_eq!(panel.scope_completed_count(&scope_a), 0);
    assert_eq!(panel.scope_counts().get(&scope_a), Some(&(1, 1)));

    // 在活跃作用域 Global 下将非活跃作用域 scope_b 全部移入 Global。
    assert_eq!(panel.move_all_scope_todos_to_global(&TodoScope::Global), 0);
    assert_eq!(panel.move_all_scope_todos_to_global(&scope_b), 3);
    assert_multi_scope_invariants(&panel);
    assert!(!panel.scope_counts().contains_key(&scope_b));
    assert_eq!(
        panel
            .items()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["g1", "b1", "b2"]
    );
    assert_eq!(panel.items()[1].group_id.as_deref(), Some("grp-b"));
    assert_eq!(panel.items()[2].group_id.as_deref(), Some("grp-b"));

    // 切到 scope_a 并将其作为活跃作用域移入 Global，然后清空 Global。
    assert!(panel.select_scope(scope_a.clone()));
    assert_eq!(panel.move_all_scope_todos_to_global(&scope_a), 1);
    assert_multi_scope_invariants(&panel);
    assert!(panel.items().is_empty());

    assert!(panel.select_scope(TodoScope::Global));
    assert_eq!(panel.items().len(), 4);
    assert_eq!(panel.clear_scope_completed(&TodoScope::Global), 1);
    assert_eq!(panel.clear_scope_all(&TodoScope::Global), 4);
    assert_multi_scope_invariants(&panel);
    assert!(panel.scope_counts().is_empty());
}

#[test]
fn cross_scope_binding_resolve_set_status_bind_candidates_and_jump() {
    let mut panel = TodoPanel::new();
    panel.set_today_date("2026-11-18");
    assert_eq!(panel.selected_date(), "2026-11-18");

    let scope_a = TodoScope::Workspace(PathBuf::from("/ws/a"));
    let scope_b = TodoScope::Workspace(PathBuf::from("/ws/b"));

    let g_today = item(
        "g-today",
        "",
        "2026-11-18",
        "global today",
        TodoStatus::Todo,
        0,
    );
    let mut a1 = item("a1", "/ws/a", "2026-11-18", "a step 1", TodoStatus::Todo, 0);
    a1.group_id = Some("tgrp-a".into());
    let mut a2 = item("a2", "/ws/a", "2026-11-18", "a step 2", TodoStatus::Todo, 1);
    a2.group_id = Some("tgrp-a".into());
    let a_past = item(
        "a-past",
        "/ws/a",
        "2026-11-17",
        "a past",
        TodoStatus::Todo,
        0,
    );
    let b1 = item("b1", "/ws/b", "2026-11-18", "b today", TodoStatus::Todo, 0);

    panel.replace(vec![g_today, a1, a2, a_past, b1]);
    assert!(panel.select_scope(scope_b.clone()));

    let bind_g = PromptTodoBinding::Item("g-today".into());
    let bind_a_grp = PromptTodoBinding::Group("tgrp-a".into());
    let bind_a_past = PromptTodoBinding::Item("a-past".into());

    assert_eq!(
        panel.resolve_bound_todo_with_scope(&bind_g).map(|(s, _)| s),
        Some(TodoScope::Global)
    );
    assert!(matches!(
        panel.resolve_bound_todo(&bind_a_grp),
        ResolvedTodoBinding::Group { ref records, .. } if records.len() == 2
    ));

    // bind_candidates_for_scope 按指定作用域今日条目构建。
    let c_global = panel.bind_candidates_for_scope(&TodoScope::Global);
    assert_eq!(c_global.len(), 1);
    assert!(
        matches!(&c_global[0], TodoBindCandidate::Item { record, .. } if record.id == "g-today")
    );

    let c_a = panel.bind_candidates_for_scope(&scope_a);
    assert_eq!(c_a.len(), 1);
    assert!(
        matches!(&c_a[0], TodoBindCandidate::Group { group_id, records, .. } if group_id == "tgrp-a" && records.len() == 2)
    );
    assert_eq!(panel.bind_candidates().len(), 1);

    // 跨作用域设定绑定状态，返回记录携带源作用域 workspace_key。
    let updated = panel.set_bound_status(&bind_a_grp, TodoStatus::Done);
    assert_eq!(updated.len(), 2);
    assert!(updated.iter().all(|r| r.workspace_key == "/ws/a"));
    assert!(updated.iter().all(|r| r.status == TodoStatus::Done));

    // 在 ScopeList 视图下跳转：自动退出 ScopeList、切换作用域与日期并选中。
    panel.set_view_mode(TodoViewMode::ScopeList);
    assert!(panel.jump_to_bound(&bind_a_past));
    assert_eq!(panel.view_mode(), TodoViewMode::Items);
    assert_eq!(panel.active_scope(), &scope_a);
    assert_eq!(
        panel.scope_mode(),
        &TodoScopeMode::ExplicitWorkspace(PathBuf::from("/ws/a"))
    );
    assert_eq!(panel.selected_date(), "2026-11-17");
    assert_eq!(panel.selected_item().map(|r| r.id.as_str()), Some("a-past"));

    // 跳转到 Global 待办：scope_mode 设为 PinnedGlobal。
    assert!(panel.jump_to_bound(&bind_g));
    assert_eq!(panel.active_scope(), &TodoScope::Global);
    assert_eq!(panel.scope_mode(), &TodoScopeMode::PinnedGlobal);
    assert_eq!(panel.selected_date(), "2026-11-18");
    assert_eq!(
        panel.selected_item().map(|r| r.id.as_str()),
        Some("g-today")
    );
}
