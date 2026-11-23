//! 最近页面抽屉行为测试：开关、滚动钳制与单击跳转。

use super::*;
use crate::app::prompt::{PromptEditing, PromptPage, PromptPageId};
use crate::app::state::{FocusedContainer, Workspace};
use crate::app::update::apply_prompt_tree;
use crate::db::{PromptPageRecord, PromptRecord};
use ratatui::layout::Rect;

fn demo_state() -> AppState {
    let mut state = AppState::demo();
    let prompts = vec![
        PromptRecord {
            id: 10,
            folder_id: None,
            name: "Alpha".into(),
            content: "alpha".into(),
            active_page_id: Some(10),
            pages: vec![PromptPageRecord {
                id: 10,
                position: 0,
                name: "Page 1".into(),
                content: "alpha".into(),
                updated_at: 100,
                todo_binding: None,
            }],
        },
        PromptRecord {
            id: 12,
            folder_id: None,
            name: "Beta".into(),
            content: "beta".into(),
            active_page_id: Some(12),
            pages: vec![PromptPageRecord {
                id: 12,
                position: 0,
                name: "Page 1".into(),
                content: "beta".into(),
                updated_at: 200,
                todo_binding: None,
            }],
        },
    ];
    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/ws"),
        Vec::new(),
        prompts,
    );
    state.prompt.resize(30, 10);
    state
}

#[test]
fn toggle_opens_and_resets_scroll() {
    let mut state = demo_state();
    state.workspaces[0].prompt_panel.recent_scroll = 5;
    assert!(toggle_prompt_recent(&mut state));
    assert!(state.workspaces[0].prompt_panel.recent_open);
    assert_eq!(state.workspaces[0].prompt_panel.recent_scroll, 0);
    assert_eq!(
        state.workspaces[0].prompt_panel.recent_active,
        Some(0),
        "无当前编辑页时默认选中第一条"
    );
    assert!(state.prompt_resize_pending);
    assert!(toggle_prompt_recent(&mut state));
    assert!(!state.workspaces[0].prompt_panel.recent_open);
    assert_eq!(state.workspaces[0].prompt_panel.recent_active, None);
}

#[test]
fn open_recent_page_commits_current_and_switches_target() {
    let mut state = demo_state();
    state.workspaces[0].prompt_panel.recent_open = true;
    state.workspaces[0].prompt_panel.mode = PromptMode::Editor;
    state.workspaces[0].prompt_panel.editing = Some(PromptEditing::Item(10));
    state.prompt.set_text("alpha edited");

    let rows = prompt_recent_rows(&state);
    let index = rows
        .iter()
        .position(|row| row.page_id == PromptPageId::Saved(12))
        .expect("beta in recent rows");
    assert!(open_recent_page(&mut state, index));

    let panel = &state.workspaces[0].prompt_panel;
    assert_eq!(panel.mode, PromptMode::Editor);
    assert_eq!(panel.editing, Some(PromptEditing::Item(12)));
    assert!(!panel.recent_open, "选择后抽屉收起");
    assert_eq!(panel.recent_active, None);
    assert_eq!(panel.recent_scroll, 0);
    assert_eq!(panel.recent_visible, 0);
    assert_eq!(state.prompt.text(), "beta");
    // 旧页正文已提交到内存。
    let alpha = panel
        .tree
        .item(10)
        .and_then(|item| item.page(PromptPageId::Saved(10)))
        .expect("alpha page");
    assert_eq!(alpha.content, "alpha edited");
}

#[test]
fn recent_rows_for_workspace_ignore_pinned_prompt_panel() {
    let mut state = demo_state();
    state.workspaces.push(Workspace::single_terminal(
        "Second".to_string(),
        Some(std::path::PathBuf::from("/ws2")),
    ));
    apply_prompt_tree(
        &mut state,
        1,
        std::path::Path::new("/ws2"),
        Vec::new(),
        vec![PromptRecord {
            id: 20,
            folder_id: None,
            name: "Pinned".into(),
            content: "pinned".into(),
            active_page_id: Some(20),
            pages: vec![PromptPageRecord {
                id: 20,
                position: 0,
                name: "Pinned page".into(),
                content: "pinned".into(),
                updated_at: 300,
                todo_binding: None,
            }],
        }],
    );
    state.prompt_pinned = Some(1);

    let owner_rows = prompt_recent_rows(&state);
    assert_eq!(owner_rows.len(), 1);
    assert_eq!(owner_rows[0].prompt_name, "Pinned");

    let workspace_rows = prompt_recent_rows_for_workspace(&state, 0);
    assert_eq!(workspace_rows.len(), 2);
    assert!(
        workspace_rows.iter().all(|row| row.prompt_name != "Pinned"),
        "Agents 标题弹窗必须取条目所属工作区的 Recent，而不是钉住的 Prompt 面板"
    );
}

#[test]
fn open_prompt_page_switches_exact_item_and_page() {
    let mut state = demo_state();
    assert!(open_prompt_page(&mut state, 10, PromptPageId::Saved(10)));

    let panel = &state.workspaces[0].prompt_panel;
    assert_eq!(panel.mode, PromptMode::Editor);
    assert_eq!(panel.editing, Some(PromptEditing::Item(10)));
    assert_eq!(state.prompt.text(), "alpha");
    assert_eq!(state.focused, FocusedContainer::Prompt);
}

#[test]
fn opening_current_page_expands_collapsed_prompt() {
    let mut state = demo_state();
    assert!(open_prompt_page(&mut state, 10, PromptPageId::Saved(10)));
    state.prompt_collapsed = true;

    assert!(open_prompt_page(&mut state, 10, PromptPageId::Saved(10)));

    assert!(!state.prompt_collapsed, "当前页也要展开折叠的 Prompt 面板");
    assert!(state.prompt_focused());
}

#[test]
fn open_prompt_page_rejects_missing_and_temp_pages() {
    let mut state = demo_state();
    let editing = state.workspaces[0].prompt_panel.editing;

    assert!(!open_prompt_page(&mut state, 10, PromptPageId::Temp(1)));
    assert!(!open_prompt_page(&mut state, 99, PromptPageId::Saved(99)));

    assert_eq!(state.workspaces[0].prompt_panel.editing, editing);
}

#[test]
fn selecting_current_page_closes_without_reload() {
    let mut state = demo_state();
    state.workspaces[0].prompt_panel.recent_open = true;
    state.workspaces[0].prompt_panel.mode = PromptMode::Editor;
    state.workspaces[0].prompt_panel.editing = Some(PromptEditing::Item(10));
    state.prompt.set_text("alpha edited");
    state.set_focus(FocusedContainer::Panes);
    let cursor = state.prompt.cursor();
    let revision = state.prompt.revision();
    let index = prompt_recent_rows(&state)
        .iter()
        .position(|row| row.page_id == PromptPageId::Saved(10))
        .expect("current page in recent rows");

    assert!(open_recent_page(&mut state, index));

    let panel = &state.workspaces[0].prompt_panel;
    assert!(!panel.recent_open, "当前页也收起抽屉");
    assert_eq!(panel.editing, Some(PromptEditing::Item(10)));
    assert_eq!(state.prompt.text(), "alpha edited", "当前页不重载正文");
    assert_eq!(state.prompt.cursor(), cursor, "当前页不移动光标");
    assert_eq!(state.prompt.revision(), revision, "当前页不重置修订");
    assert!(state.prompt_focused(), "关闭后键盘焦点回到 prompt");
}

#[test]
fn selecting_current_page_from_pages_returns_to_editor() {
    let mut state = demo_state();
    state.workspaces[0].prompt_panel.recent_open = true;
    state.workspaces[0].prompt_panel.mode = PromptMode::Pages;
    state.workspaces[0].prompt_panel.editing = Some(PromptEditing::Item(10));
    state.prompt.set_text("alpha");
    state.set_focus(FocusedContainer::Panes);
    let index = prompt_recent_rows(&state)
        .iter()
        .position(|row| row.page_id == PromptPageId::Saved(10))
        .expect("current page in recent rows");

    assert!(open_recent_page(&mut state, index));

    let panel = &state.workspaces[0].prompt_panel;
    assert_eq!(
        panel.mode,
        PromptMode::Editor,
        "从页列表选中当前页也要回到编辑视图"
    );
    assert!(!panel.recent_open, "选择后抽屉收起");
    assert_eq!(state.prompt.text(), "alpha", "当前页不重载正文");
    assert!(state.prompt_focused(), "选择后键盘焦点回到 prompt");
}

#[test]
fn opening_page_without_edit_keeps_recent_order() {
    let mut state = demo_state();
    state.workspaces[0].prompt_panel.recent_open = true;
    state.workspaces[0].prompt_panel.mode = PromptMode::Editor;
    state.workspaces[0].prompt_panel.editing = Some(PromptEditing::Item(10));
    state.prompt.set_text("alpha");

    let before: Vec<i64> = prompt_recent_rows(&state)
        .iter()
        .filter_map(|row| row.page_id.saved())
        .collect();
    assert_eq!(before, vec![12, 10], "Beta 更新时间更晚，应排在前");

    let beta = prompt_recent_rows(&state)
        .iter()
        .position(|row| row.page_id == PromptPageId::Saved(12))
        .expect("beta in recent rows");
    assert!(open_recent_page(&mut state, beta));
    assert_eq!(state.prompt.text(), "beta");

    let after: Vec<i64> = prompt_recent_rows(&state)
        .iter()
        .filter_map(|row| row.page_id.saved())
        .collect();
    assert_eq!(after, before, "仅打开不修改不得重排 recent");
    let panel = &state.workspaces[0].prompt_panel;
    assert_eq!(
        panel
            .tree
            .item(10)
            .and_then(|item| item.page(PromptPageId::Saved(10)))
            .map(|page| page.updated_at),
        Some(100),
        "未修改页的 updated_at 不变"
    );
    assert_eq!(
        panel
            .tree
            .item(12)
            .and_then(|item| item.page(PromptPageId::Saved(12)))
            .map(|page| page.updated_at),
        Some(200),
        "仅打开目标页也不刷新 updated_at"
    );
}

#[test]
fn sync_uses_cached_visible_entries() {
    let mut state = demo_state();
    state.workspaces[0]
        .prompt_panel
        .tree
        .item_mut(12)
        .expect("beta item")
        .pages
        .push(PromptPage::saved_at(13, "Page 2", "gamma", 300));
    {
        let panel = &mut state.workspaces[0].prompt_panel;
        panel.recent_open = true;
        panel.recent_visible = 2;
        panel.recent_active = Some(0);
        panel.recent_scroll = 0;
    }

    sync_prompt_recent_selection(&mut state, Some((10, PromptPageId::Saved(10))));

    let panel = &state.workspaces[0].prompt_panel;
    assert_eq!(panel.recent_active, Some(2), "选中项跟随目标页");
    assert_eq!(
        panel.recent_scroll, 0,
        "自动同步只钳制偏移，不把选中项滚入视口"
    );
}

#[test]
fn toggle_reduces_editor_viewport_after_resize() {
    let mut state = demo_state();
    let prompt = state.prompt.id();
    let panel = Rect::new(0, 0, 40, 20);
    crate::app::update::resize_panes(&mut state, &[(prompt, panel)]);
    let full_height = state.prompt.size().1;
    assert!(toggle_prompt_recent(&mut state));
    crate::app::update::resize_panes(&mut state, &[(prompt, panel)]);
    assert!(
        state.prompt.size().1 < full_height,
        "抽屉展开后编辑器视口必须收缩：{} -> {}",
        full_height,
        state.prompt.size().1
    );
    assert_eq!(
        state.workspaces[0].prompt_panel.recent_visible, 2,
        "resize 后缓存实际可见条目数"
    );
    assert!(!state.prompt_resize_pending, "resize 后清除待重算标记");

    assert!(close_prompt_recent(&mut state));
    crate::app::update::resize_panes(&mut state, &[(prompt, panel)]);
    assert_eq!(state.workspaces[0].prompt_panel.recent_visible, 0);
    assert_eq!(
        state.prompt.size().1,
        full_height,
        "收起抽屉后编辑器视口恢复完整高度"
    );
}

#[test]
fn scroll_is_clamped_to_entry_window() {
    let mut state = demo_state();
    state.workspaces[0].prompt_panel.recent_open = true;
    state.workspaces[0].prompt_panel.recent_active = Some(0);
    assert!(scroll_prompt_recent(&mut state, 1, 1, 3));
    assert_eq!(state.workspaces[0].prompt_panel.recent_scroll, 1);
    assert_eq!(
        state.workspaces[0].prompt_panel.recent_active,
        Some(1),
        "滚动后键盘选中项收进可见窗口"
    );
    assert!(scroll_prompt_recent(&mut state, 5, 1, 3));
    assert_eq!(
        state.workspaces[0].prompt_panel.recent_scroll, 2,
        "越界钳制到 total - visible"
    );
    assert_eq!(state.workspaces[0].prompt_panel.recent_active, Some(2));
    assert!(!scroll_prompt_recent(&mut state, 1, 1, 3));
    assert!(
        !set_prompt_recent_scroll(&mut state, 9, 1, 3),
        "已钳制在末尾"
    );
    assert_eq!(state.workspaces[0].prompt_panel.recent_scroll, 2);
}

#[test]
fn recent_auto_sync_does_not_scroll_to_active_row() {
    let mut state = demo_state();
    let rows = prompt_recent_rows(&state);
    let target = rows
        .iter()
        .position(|row| row.item_id == 10)
        .expect("目标页在最近列表中");
    assert!(target > 0, "前提：目标行不在首行");

    state.workspaces[0].prompt_panel.recent_open = true;
    state.workspaces[0].prompt_panel.recent_visible = 1;
    state.workspaces[0].prompt_panel.recent_scroll = 0;
    state.workspaces[0].prompt_panel.recent_active = Some(0);

    sync_prompt_recent_selection(&mut state, Some((10, PromptPageId::Saved(10))));

    assert_eq!(
        state.workspaces[0].prompt_panel.recent_active,
        Some(target),
        "自动同步更新键盘选中项"
    );
    assert_eq!(
        state.workspaces[0].prompt_panel.recent_scroll, 0,
        "自动同步不得为让选中项可见而滚动"
    );
}

#[test]
fn newly_created_empty_page_is_excluded_from_recent() {
    let mut state = demo_state();
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, 10));
    state.effects.clear();

    assert!(crate::app::update::open_new_page(&mut state));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::CreatePage { id: 10, content, .. } if content.is_empty()
    )));

    // 模拟数据库创建空页回报并切换到该新建空白页。
    state.workspaces[0]
        .prompt_panel
        .tree
        .item_mut(10)
        .expect("alpha item")
        .pages
        .push(PromptPage::saved_at(11, "Page 2", "", 300));
    assert!(open_prompt_page(&mut state, 10, PromptPageId::Saved(11)));
    assert_eq!(state.prompt.text(), "");

    let rows = prompt_recent_rows(&state);
    assert_eq!(prompt_recent_count(&state), 2);
    assert!(
        rows.iter()
            .all(|row| row.page_id != PromptPageId::Saved(11)),
        "新建空白页不得出现在 recent"
    );
}

#[test]
fn template_block_lifecycle_syncs_recent_and_saves_empty_content() {
    let mut state = demo_state();
    // 把 page 10 置为空白页，仅保留 page 12（"beta"）在 recent 中。
    state.workspaces[0]
        .prompt_panel
        .tree
        .item_mut(10)
        .expect("alpha item")
        .page_mut(PromptPageId::Saved(10))
        .expect("alpha page")
        .content
        .clear();
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, 10));
    assert_eq!(prompt_recent_count(&state), 1);
    assert!(
        prompt_recent_rows(&state)
            .iter()
            .all(|row| row.page_id != PromptPageId::Saved(10))
    );

    // 1. 插入模板块并提交保存：进入 recent。
    let (template, _) =
        crate::app::markdown::slash_template_content(crate::app::markdown::SlashCommandId::Add);
    crate::app::update::apply_editor(
        &mut state,
        crate::app::actions::EditorCommand::InsertText(template.to_string()),
    );
    state.effects.clear();
    crate::app::update::commit_prompt_buffer(&mut state, 0);
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::SavePromptContent { id: 10, page_id: 10, content, .. }
            if !content.trim().is_empty()
    )));
    assert_eq!(prompt_recent_count(&state), 2);
    assert!(
        prompt_recent_rows(&state)
            .iter()
            .any(|row| row.page_id == PromptPageId::Saved(10))
    );

    // 2. 展开 recent 抽屉并完成布局计算，清零 prompt_resize_pending。
    assert!(toggle_prompt_recent(&mut state));
    let prompt_id = state.prompt.id();
    crate::app::update::resize_panes(&mut state, &[(prompt_id, Rect::new(0, 0, 60, 24))]);
    assert!(!state.prompt_resize_pending);
    assert!(state.workspaces[0].prompt_panel.recent_active.is_some());

    // 3. 删除模板块使当前页变空：立即从 recent 消失，置位 resize_pending 并收敛选中项。
    assert!(crate::app::update::delete_template_block(&mut state, 0));
    assert!(state.prompt.text().trim().is_empty());
    assert_eq!(prompt_recent_count(&state), 1);
    assert!(
        prompt_recent_rows(&state)
            .iter()
            .all(|row| row.page_id != PromptPageId::Saved(10))
    );
    assert!(state.prompt_resize_pending);
    assert_eq!(state.workspaces[0].prompt_panel.recent_active, Some(0));

    // 4. 随后自动保存仍发出空串落库，且落库后仍排除在 recent 之外。
    state.effects.clear();
    crate::app::update::commit_prompt_buffer(&mut state, 0);
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::SavePromptContent { id: 10, page_id: 10, content, .. }
            if content.is_empty()
    )));
    assert_eq!(prompt_recent_count(&state), 1);
    assert!(
        prompt_recent_rows(&state)
            .iter()
            .all(|row| row.page_id != PromptPageId::Saved(10))
    );
}

#[test]
fn undo_prompt_editor_restores_template_and_reenters_recent() {
    let mut state = demo_state();
    let (template, _) =
        crate::app::markdown::slash_template_content(crate::app::markdown::SlashCommandId::Add);
    state.workspaces[0]
        .prompt_panel
        .tree
        .item_mut(10)
        .expect("alpha item")
        .page_mut(PromptPageId::Saved(10))
        .expect("alpha page")
        .content = template.to_string();
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, 10));
    assert!(toggle_prompt_recent(&mut state));
    let prompt_id = state.prompt.id();
    crate::app::update::resize_panes(&mut state, &[(prompt_id, Rect::new(0, 0, 60, 24))]);

    assert!(crate::app::update::delete_template_block(&mut state, 0));
    assert_eq!(prompt_recent_count(&state), 1);
    crate::app::update::resize_panes(&mut state, &[(prompt_id, Rect::new(0, 0, 60, 24))]);
    assert!(!state.prompt_resize_pending);

    assert!(crate::app::update::undo_prompt_editor(&mut state));
    assert!(state.prompt.text().contains("&&& addTemplate --start"));
    assert_eq!(prompt_recent_count(&state), 2);
    assert!(
        prompt_recent_rows(&state)
            .iter()
            .any(|row| row.page_id == PromptPageId::Saved(10))
    );
    assert!(state.prompt_resize_pending);
}

#[test]
fn agent_title_dialog_recent_snapshot_excludes_blank_and_whitespace_pages() {
    let mut state = demo_state();
    let pages = &mut state.workspaces[0]
        .prompt_panel
        .tree
        .item_mut(10)
        .expect("alpha item")
        .pages;
    pages.push(PromptPage::saved_at(13, "Empty", "", 400));
    pages.push(PromptPage::saved_at(14, "Whitespace", " \n\t ", 500));

    let pane = state.active_tab().layout.focus();
    let target = state.pane_mut_anywhere(pane).expect("pane");
    target.lx.chat.session_id = Some("session-1".to_string());
    target.agent = Some(crate::detect::PaneAgentSnapshot {
        kind: crate::detect::AgentKind::Lx,
        state: crate::detect::AgentState::Idle,
        title: None,
    });

    crate::app::update::open_agent_title_dialog(
        &mut state,
        0,
        0,
        pane,
        crate::detect::AgentKind::Lx,
    );

    let Some(crate::app::overlay::Overlay::AgentTitle(dialog)) = state.overlay.as_ref() else {
        panic!("agent title dialog expected");
    };
    let ids: Vec<PromptPageId> = dialog.rows.iter().map(|row| row.page_id).collect();
    assert_eq!(
        ids,
        vec![PromptPageId::Saved(12), PromptPageId::Saved(10)],
        "Agents Edit title 弹窗快照必须排除空白页"
    );
}

#[test]
fn select_slash_emptying_live_text_removes_page_from_recent_and_sets_resize_pending() {
    let mut state = demo_state();
    {
        let page = state.workspaces[0]
            .prompt_panel
            .tree
            .item_mut(10)
            .expect("alpha item")
            .page_mut(PromptPageId::Saved(10))
            .expect("alpha page");
        page.content.clear();
        page.todo_binding = Some(crate::db::PromptTodoBinding::Item("todo-1".into()));
    }
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, 10));
    crate::app::update::apply_editor(
        &mut state,
        EditorCommand::InsertText("/removeTod".to_string()),
    );
    assert_eq!(prompt_recent_count(&state), 2);

    assert!(toggle_prompt_recent(&mut state));
    let prompt_id = state.prompt.id();
    crate::app::update::resize_panes(&mut state, &[(prompt_id, Rect::new(0, 0, 60, 24))]);
    assert!(!state.prompt_resize_pending);
    assert_eq!(
        state.workspaces[0].prompt_panel.recent_active,
        Some(1),
        "Alpha 排在第二条，应被默认选中"
    );

    // 抽屉展开后再触发斜杠候选面板，验证鼠标点选 select_slash(&mut state, 0) 会同步 recent。
    state.prompt.set_page_todo_bound(true);
    state.prompt.insert_str("o");
    assert!(
        state.prompt.slash_panel().is_some(),
        "输入 /removeTodo 后应打开斜杠候选面板"
    );

    crate::app::update::select_slash(&mut state, 0);

    assert!(state.prompt.text().trim().is_empty());
    assert_eq!(prompt_recent_count(&state), 1);
    assert!(
        prompt_recent_rows(&state)
            .iter()
            .all(|row| row.page_id != PromptPageId::Saved(10)),
        "斜杠命令清空正文后，DB 为空的当前页必须立即从 recent 消失"
    );
    assert_eq!(
        state.workspaces[0].prompt_panel.recent_active,
        Some(0),
        "recent_active 必须收敛到剩余行数内"
    );
    assert!(state.prompt_resize_pending);
}

#[test]
fn undo_and_redo_prompt_editor_clear_prompt_selection_without_clearing_terminal_selection() {
    let mut state = demo_state();
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, 10));
    crate::app::update::apply_editor(&mut state, EditorCommand::InsertText(" edited".to_string()));
    assert_eq!(state.prompt.text(), "alpha edited");

    state.select_all_prompt();
    assert!(state.selection.is_some());
    assert!(crate::app::update::undo_prompt_editor(&mut state));
    assert_eq!(state.prompt.text(), "alpha");
    assert!(
        state.selection.is_none(),
        "undo_prompt_editor 应清除 Prompt 文本选区"
    );

    state.select_all_prompt();
    assert!(state.selection.is_some());
    assert!(crate::app::update::redo_prompt_editor(&mut state));
    assert_eq!(state.prompt.text(), "alpha edited");
    assert!(
        state.selection.is_none(),
        "redo_prompt_editor 应清除 Prompt 文本选区"
    );

    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = crate::app::state::PaneView::Terminal;
        target.terminal.feed(b"hello terminal world\r\n");
    }
    crate::app::update::begin_terminal_selection_with_clicks(&mut state, pane, 0, 0, 1);
    crate::app::update::drag_terminal_selection(&mut state, pane, 0, 4);
    crate::app::update::end_terminal_selection_drag(&mut state);
    assert!(state.selection.is_none());
    assert_eq!(
        crate::app::update::terminal_selection_text(&state, pane).as_deref(),
        Some("hello")
    );

    assert!(crate::app::update::undo_prompt_editor(&mut state));
    assert_eq!(state.prompt.text(), "alpha");
    assert_eq!(
        crate::app::update::terminal_selection_text(&state, pane).as_deref(),
        Some("hello"),
        "undo_prompt_editor 不得误清终端窗格选区"
    );
}

#[test]
fn unwrap_paste_tag_to_whitespace_excludes_page_from_recent_and_sets_resize_pending() {
    let mut state = demo_state();
    let token = "<pasted-text lines=\"1\">   </pasted-text>".to_string();
    state.workspaces[0]
        .prompt_panel
        .tree
        .item_mut(10)
        .expect("alpha item")
        .page_mut(PromptPageId::Saved(10))
        .expect("alpha page")
        .content = token.clone();
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, 10));
    assert_eq!(prompt_recent_count(&state), 2);

    assert!(toggle_prompt_recent(&mut state));
    let prompt_id = state.prompt.id();
    crate::app::update::resize_panes(&mut state, &[(prompt_id, Rect::new(0, 0, 60, 24))]);
    assert!(!state.prompt_resize_pending);
    assert_eq!(state.workspaces[0].prompt_panel.recent_active, Some(1));

    let raw_range = crate::app::paste::folded_tokens(state.prompt.text())
        .into_iter()
        .next()
        .expect("folded paste token")
        .range;
    crate::app::update::open_prompt_paste_chip_menu(&mut state, raw_range, (0, 0));
    crate::app::update::activate_menu(&mut state);

    assert_eq!(state.prompt.text(), "   ");
    assert_eq!(prompt_recent_count(&state), 1);
    assert!(
        prompt_recent_rows(&state)
            .iter()
            .all(|row| row.page_id != PromptPageId::Saved(10)),
        "解包后正文仅剩空白，必须立即从 recent 排除"
    );
    assert_eq!(state.workspaces[0].prompt_panel.recent_active, Some(0));
    assert!(state.prompt_resize_pending);
}

#[test]
fn editing_temp_prompt_to_empty_does_not_set_resize_pending() {
    let mut state = demo_state();
    let temp_id = state.workspaces[0].prompt_panel.ensure_blank_temp();
    assert!(crate::app::update::edit_prompt_temp(&mut state, 0, temp_id));
    assert!(matches!(
        state.workspaces[0].prompt_panel.editing,
        Some(PromptEditing::Temp(_))
    ));

    let (template, _) =
        crate::app::markdown::slash_template_content(crate::app::markdown::SlashCommandId::Add);
    crate::app::update::apply_editor(&mut state, EditorCommand::InsertText(template.to_string()));
    assert!(!state.prompt.text().trim().is_empty());

    assert!(toggle_prompt_recent(&mut state));
    let prompt_id = state.prompt.id();
    crate::app::update::resize_panes(&mut state, &[(prompt_id, Rect::new(0, 0, 60, 24))]);
    assert!(!state.prompt_resize_pending);
    let recent_before = prompt_recent_count(&state);

    assert!(crate::app::update::delete_template_block(&mut state, 0));
    assert!(state.prompt.text().trim().is_empty());
    assert_eq!(prompt_recent_count(&state), recent_before);
    assert!(
        !state.prompt_resize_pending,
        "Temp 提示词不参与 recent，空/非空切换不得置位 prompt_resize_pending"
    );
}
