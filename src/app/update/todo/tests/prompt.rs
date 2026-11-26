//! Todo 右键菜单的 Prompt 动作：绑定可见性、跨工作区 `Open prompt` 与二次确认解绑。

use std::path::PathBuf;

use super::*;
use crate::app::overlay::{Menu, MenuCommand, Overlay, OverlayTarget};
use crate::app::prompt::{PromptEditing, PromptPageId};
use crate::app::state::{PendingTodoPromptOpen, RightTab, Workspace};
use crate::app::update::apply_prompt_tree;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};
use crate::db::{PromptPageRecord, PromptRecord, PromptTodoBinding, PromptTodoPageBinding};
use crate::ui::text;

fn menu_commands(state: &AppState) -> Vec<MenuCommand> {
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("todo menu should be open");
    };
    menu.commands.clone()
}

fn set_workspace_cwd(state: &mut AppState, index: usize, path: &str) {
    state.workspaces[index].cwd = Some(PathBuf::from(path));
    state.workspaces[index].git = None;
}

fn prompt_record(
    id: i64,
    page_id: i64,
    content: &str,
    binding: Option<PromptTodoBinding>,
    updated_at: i64,
) -> PromptRecord {
    PromptRecord {
        id,
        folder_id: None,
        name: format!("Prompt {id}"),
        content: content.to_string(),
        active_page_id: Some(page_id),
        pages: vec![PromptPageRecord {
            id: page_id,
            position: 0,
            name: "Page 1".into(),
            content: content.to_string(),
            updated_at,
            todo_binding: binding,
        }],
    }
}

fn index_binding(binding: PromptTodoBinding) -> PromptTodoPageBinding {
    PromptTodoPageBinding {
        workspace_path: PathBuf::from("/tmp/lx-closed-workspace"),
        prompt_id: 99,
        page_id: 999,
        binding,
        updated_at: 5,
    }
}

fn group_state() -> (AppState, String, String) {
    let mut state = todo_state(&["group a", "group b"]);
    let today = state.todo.today_date().to_string();
    let mut first = TodoRecord::new_on(&today, "group a", TodoStatus::Todo, TodoPriority::P1, 0)
        .with_group_id(Some("grp-menu".into()))
        .with_workspace_key(state.todo.active_scope().to_db_key());
    first.id = "group-a".into();
    let mut second = TodoRecord::new_on(&today, "group b", TodoStatus::Todo, TodoPriority::P2, 1)
        .with_group_id(Some("grp-menu".into()))
        .with_workspace_key(state.todo.active_scope().to_db_key());
    second.id = "group-b".into();
    apply_todo_list(&mut state, vec![first, second]);
    (state, "group-a".into(), "group-b".into())
}

#[test]
fn unbound_todo_menu_omits_prompt_commands() {
    let mut state = todo_state(&["plain"]);
    let id = state.todo.items()[0].id.clone();
    open_todo_item_menu(&mut state, id, (1, 1));
    let commands = menu_commands(&state);
    assert!(!commands.contains(&MenuCommand::OpenPrompt));
    assert!(!commands.contains(&MenuCommand::UnbindTodoPrompt));
}

#[test]
fn bound_todo_menu_opens_prompt_and_unbinds_before_delete() {
    let mut state = todo_state(&["bound"]);
    let id = state.todo.items()[0].id.clone();
    state
        .todo
        .replace_saved_prompt_bindings(vec![index_binding(PromptTodoBinding::Item(id.clone()))]);
    open_todo_item_menu(&mut state, id, (1, 1));
    let commands = menu_commands(&state);
    assert_eq!(commands.first(), Some(&MenuCommand::OpenPrompt));
    let unbind = commands
        .iter()
        .position(|command| *command == MenuCommand::UnbindTodoPrompt)
        .expect("bound todo offers unbind");
    let delete = commands
        .iter()
        .position(|command| *command == MenuCommand::DeleteTodo)
        .expect("delete item");
    assert!(unbind < delete, "Unbind prompt 必须排在 Delete 之前");
}

#[test]
fn group_anchor_menu_is_bound_when_only_a_member_is_bound() {
    let (mut state, anchor, member) = group_state();
    state
        .todo
        .replace_saved_prompt_bindings(vec![index_binding(PromptTodoBinding::Item(
            member.clone(),
        ))]);
    assert!(state.is_todo_record_bound(&state.todo.items()[0]));
    open_todo_item_menu(&mut state, anchor, (1, 1));
    let commands = menu_commands(&state);
    assert!(commands.contains(&MenuCommand::OpenPrompt));
    assert!(commands.contains(&MenuCommand::UnbindTodoPrompt));
}

#[test]
fn open_prompt_menu_command_opens_bound_page() {
    let mut state = todo_state(&["task"]);
    let id = state.todo.items()[0].id.clone();
    set_workspace_cwd(&mut state, 0, "/tmp/lx-menu-open-ws");
    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/tmp/lx-menu-open-ws"),
        Vec::new(),
        vec![prompt_record(
            60,
            600,
            "menu opened",
            Some(PromptTodoBinding::Item(id.clone())),
            1,
        )],
    );
    open_todo_item_menu(&mut state, id, (1, 1));
    assert_eq!(
        menu_commands(&state).first(),
        Some(&MenuCommand::OpenPrompt)
    );

    assert!(crate::app::update::activate_menu(&mut state).is_none());
    assert!(state.overlay.is_none());
    assert_eq!(state.right_tab, RightTab::Prompt);
    assert_eq!(
        state.workspaces[0].prompt_panel.editing,
        Some(PromptEditing::Item(60))
    );
    assert_eq!(state.prompt.text(), "menu opened");
}

#[test]
fn open_todo_prompt_opens_bound_temp_prompt_page() {
    let mut state = todo_state(&["task"]);
    let id = state.todo.items()[0].id.clone();
    let temp_id = match state.workspaces[0].prompt_panel.editing {
        Some(PromptEditing::Temp(id)) => id,
        _ => panic!("default temp bound"),
    };
    {
        let page = state.workspaces[0]
            .prompt_panel
            .temp_mut(temp_id)
            .expect("temp")
            .active_page_mut()
            .expect("temp page");
        page.todo_binding = Some(PromptTodoBinding::Item(id.clone()));
    }
    state.prompt.set_text("temp body");

    assert!(open_todo_prompt(&mut state, &id));

    assert_eq!(
        state.workspaces[0].prompt_panel.editing,
        Some(PromptEditing::Temp(temp_id))
    );
    assert_eq!(state.right_tab, RightTab::Prompt);
    assert_eq!(state.prompt.text(), "temp body");
}

#[test]
fn open_todo_prompt_prefers_current_workspace_latest_page() {
    let mut state = todo_state(&["task"]);
    let id = state.todo.items()[0].id.clone();
    set_workspace_cwd(&mut state, 0, "/tmp/lx-open-ws-0");
    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/tmp/lx-open-ws-0"),
        Vec::new(),
        vec![
            prompt_record(
                10,
                100,
                "older",
                Some(PromptTodoBinding::Item(id.clone())),
                10,
            ),
            prompt_record(
                11,
                110,
                "newest local",
                Some(PromptTodoBinding::Item(id.clone())),
                20,
            ),
        ],
    );
    let other = Workspace::single_terminal(
        "other".to_string(),
        Some(PathBuf::from("/tmp/lx-open-ws-1")),
    );
    state.workspaces.push(other);
    apply_prompt_tree(
        &mut state,
        1,
        std::path::Path::new("/tmp/lx-open-ws-1"),
        Vec::new(),
        vec![prompt_record(
            20,
            200,
            "other workspace",
            Some(PromptTodoBinding::Item(id.clone())),
            999,
        )],
    );
    state.right_tab = RightTab::Todo;
    state.prompt_collapsed = true;

    assert!(open_todo_prompt(&mut state, &id));

    assert_eq!(state.active_workspace, 0, "当前工作区优先于更新的外部页");
    assert_eq!(state.right_tab, RightTab::Prompt);
    assert!(!state.prompt_collapsed, "打开 Prompt 必须展开右栏");
    assert!(state.prompt_focused());
    let panel = &state.workspaces[0].prompt_panel;
    assert_eq!(panel.editing, Some(PromptEditing::Item(11)));
    assert_eq!(
        panel.tree.item(11).expect("item").active_page,
        PromptPageId::Saved(110),
        "同工作区取 updated_at 最新的页"
    );
    assert_eq!(state.prompt.text(), "newest local");
}

#[test]
fn open_todo_prompt_switches_to_other_open_workspace() {
    let mut state = todo_state(&["task"]);
    let id = state.todo.items()[0].id.clone();
    set_workspace_cwd(&mut state, 0, "/tmp/lx-open-only-0");
    let other = Workspace::single_terminal(
        "other".to_string(),
        Some(PathBuf::from("/tmp/lx-open-only-1")),
    );
    state.workspaces.push(other);
    apply_prompt_tree(
        &mut state,
        1,
        std::path::Path::new("/tmp/lx-open-only-1"),
        Vec::new(),
        vec![prompt_record(
            30,
            300,
            "remote page",
            Some(PromptTodoBinding::Item(id.clone())),
            1,
        )],
    );

    assert!(open_todo_prompt(&mut state, &id));

    assert_eq!(
        state.active_workspace, 1,
        "绑定页在另一已打开工作区时切换过去"
    );
    assert_eq!(state.right_tab, RightTab::Prompt);
    let panel = &state.workspaces[1].prompt_panel;
    assert_eq!(panel.editing, Some(PromptEditing::Item(30)));
    assert_eq!(
        panel.tree.item(30).expect("item").active_page,
        PromptPageId::Saved(300)
    );
    assert_eq!(state.prompt.text(), "remote page");
}

#[test]
fn open_todo_prompt_defers_until_target_tree_loads() {
    let mut state = todo_state(&["task"]);
    let id = state.todo.items()[0].id.clone();
    let other = Workspace::single_terminal(
        "unloaded".to_string(),
        Some(PathBuf::from("/tmp/lx-open-unloaded")),
    );
    state.workspaces.push(other);
    // 只有 DB 快照，目标工作区树尚未载入。
    state
        .todo
        .replace_saved_prompt_bindings(vec![PromptTodoPageBinding {
            workspace_path: PathBuf::from("/tmp/lx-open-unloaded"),
            prompt_id: 40,
            page_id: 400,
            binding: PromptTodoBinding::Item(id.clone()),
            updated_at: 1,
        }]);

    assert!(open_todo_prompt(&mut state, &id));
    assert_eq!(state.active_workspace, 1);
    assert_eq!(
        state.pending_todo_prompt_open,
        Some(PendingTodoPromptOpen {
            workspace: 1,
            prompt_id: 40,
            page_id: 400,
        })
    );
    assert!(
        !apply_pending_todo_prompt_open(&mut state),
        "树未载入前保持等待"
    );

    apply_prompt_tree(
        &mut state,
        1,
        std::path::Path::new("/tmp/lx-open-unloaded"),
        Vec::new(),
        vec![prompt_record(40, 400, "loaded", None, 1)],
    );
    assert!(apply_pending_todo_prompt_open(&mut state));
    assert!(state.pending_todo_prompt_open.is_none());
    assert_eq!(
        state.workspaces[1].prompt_panel.editing,
        Some(PromptEditing::Item(40))
    );
    assert_eq!(state.prompt.text(), "loaded");
}

#[test]
fn open_todo_prompt_toasts_when_only_unopened_workspace_is_bound() {
    let mut state = todo_state(&["task"]);
    let id = state.todo.items()[0].id.clone();
    state
        .todo
        .replace_saved_prompt_bindings(vec![index_binding(PromptTodoBinding::Item(id.clone()))]);

    assert!(!open_todo_prompt(&mut state, &id));
    let toast = state.toast.as_ref().expect("warning toast");
    assert_eq!(toast.message, text::TOAST_TODO_PROMPT_WORKSPACE_CLOSED);
}

#[test]
fn unbind_todo_prompt_requires_inline_confirm_and_clears_all_pages() {
    let (mut state, anchor, member) = group_state();
    let record = state.todo.items()[0].clone();
    set_workspace_cwd(&mut state, 0, "/tmp/lx-unbind-ws-0");
    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/tmp/lx-unbind-ws-0"),
        Vec::new(),
        vec![
            prompt_record(
                50,
                500,
                "group bound",
                Some(PromptTodoBinding::Group("grp-menu".into())),
                10,
            ),
            prompt_record(
                51,
                510,
                "member bound",
                Some(PromptTodoBinding::Item(member.clone())),
                10,
            ),
        ],
    );
    let temp_id = match state.workspaces[0].prompt_panel.editing {
        Some(PromptEditing::Temp(id)) => id,
        _ => panic!("default temp bound"),
    };
    state.workspaces[0]
        .prompt_panel
        .temp_mut(temp_id)
        .expect("temp")
        .active_page_mut()
        .expect("temp page")
        .todo_binding = Some(PromptTodoBinding::Item(member.clone()));
    state
        .todo
        .replace_saved_prompt_bindings(vec![index_binding(PromptTodoBinding::Group(
            "grp-menu".into(),
        ))]);
    assert!(state.is_todo_record_bound(&record));

    state.overlay = Some(Overlay::Menu(Menu {
        anchor: (1, 1),
        target: OverlayTarget::TodoItem { id: anchor.clone() },
        commands: vec![MenuCommand::UnbindTodoPrompt],
        selected: 0,
        confirming: false,
        scroll: None,
    }));
    assert!(crate::app::update::activate_menu(&mut state).is_none());
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("first activation keeps menu open");
    };
    assert!(menu.confirming, "第一次触发进入行内确认");
    assert!(state.is_todo_record_bound(&record), "确认前绑定保持不变");

    assert!(crate::app::update::activate_menu(&mut state).is_none());
    assert!(state.overlay.is_none(), "第二次触发执行并关闭菜单");
    assert!(!state.is_todo_record_bound(&record), "索引立即清除");
    assert!(state.todo.saved_prompt_bindings().is_empty());
    for item in state.workspaces[0].prompt_panel.tree.items() {
        for page in &item.pages {
            assert_eq!(page.todo_binding, None, "内存树页立即解绑");
        }
    }
    for temp in state.workspaces[0].prompt_panel.temps() {
        for page in &temp.pages {
            assert_eq!(page.todo_binding, None, "临时页立即解绑");
        }
    }
    assert!(
        crate::app::update::current_editing_page_todo_binding(&state).is_none(),
        "当前页解绑后 Prompt 底部 Todo 栏立即清空"
    );
    let targets = state
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::UnbindAllPromptTodoPages { targets } => Some(targets.clone()),
            _ => None,
        })
        .expect("bulk unbind effect");
    assert!(targets.contains(&PromptTodoBinding::Group("grp-menu".into())));
    assert!(targets.contains(&PromptTodoBinding::Item(member)));
    assert!(targets.contains(&PromptTodoBinding::Item(anchor)));
}

#[test]
fn open_todo_prompt_same_page_preserves_undo_and_cursor() {
    let mut state = todo_state(&["saved task", "temp task"]);
    let saved_todo_id = state.todo.items()[0].id.clone();
    let temp_todo_id = state.todo.items()[1].id.clone();
    set_workspace_cwd(&mut state, 0, "/tmp/lx-same-page-ws");
    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/tmp/lx-same-page-ws"),
        Vec::new(),
        vec![prompt_record(
            70,
            700,
            "base",
            Some(PromptTodoBinding::Item(saved_todo_id.clone())),
            10,
        )],
    );
    assert!(crate::app::update::open_prompt_item_page(
        &mut state, 0, 70, 700
    ));
    state.prompt.insert_str(" edit");
    state.prompt.move_left();
    let saved_cursor = state.prompt.cursor();
    assert_eq!(state.prompt.text(), "base edit");

    // 切到 Todo 再点 Open prompt 打开同一已保存页：不重载缓冲，撤销栈与光标原样保留。
    crate::app::update::select_right_tab(&mut state, RightTab::Todo);
    assert!(open_todo_prompt(&mut state, &saved_todo_id));
    assert_eq!(state.right_tab, RightTab::Prompt);
    assert_eq!(state.prompt.text(), "base edit");
    assert_eq!(state.prompt.cursor(), saved_cursor);
    state.prompt.undo();
    assert_eq!(
        state.prompt.text(),
        "base",
        "已保存页同页短路必须保留撤销栈"
    );

    // 临时页同样适用同页短路：保留撤销栈与光标。
    assert!(crate::app::update::open_temp_prompt(&mut state));
    let Some(PromptEditing::Temp(temp_id)) = state.workspaces[0].prompt_panel.editing else {
        panic!("temp prompt should be editing");
    };
    state.workspaces[0]
        .prompt_panel
        .temp_mut(temp_id)
        .expect("temp")
        .active_page_mut()
        .expect("temp page")
        .todo_binding = Some(PromptTodoBinding::Item(temp_todo_id.clone()));
    state.prompt.insert_str("draft");
    state.prompt.move_left();
    let temp_cursor = state.prompt.cursor();
    crate::app::update::select_right_tab(&mut state, RightTab::Todo);
    assert!(open_todo_prompt(&mut state, &temp_todo_id));
    assert_eq!(state.prompt.text(), "draft");
    assert_eq!(state.prompt.cursor(), temp_cursor);
    state.prompt.undo();
    assert_eq!(state.prompt.text(), "", "临时页同页短路必须保留撤销栈");
}

#[test]
fn open_todo_prompt_closes_recent_drawer_on_same_and_different_page() {
    let mut state = todo_state(&["task a", "task b"]);
    let id_a = state.todo.items()[0].id.clone();
    let id_b = state.todo.items()[1].id.clone();
    set_workspace_cwd(&mut state, 0, "/tmp/lx-recent-close-ws");
    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/tmp/lx-recent-close-ws"),
        Vec::new(),
        vec![
            prompt_record(
                80,
                800,
                "page a",
                Some(PromptTodoBinding::Item(id_a.clone())),
                10,
            ),
            prompt_record(
                81,
                810,
                "page b",
                Some(PromptTodoBinding::Item(id_b.clone())),
                20,
            ),
        ],
    );
    assert!(crate::app::update::open_prompt_item_page(
        &mut state, 0, 80, 800
    ));
    // 同页路径：Recent 抽屉展开后切到 Todo，再 Open prompt 必须关闭抽屉。
    assert!(crate::app::update::toggle_prompt_recent(&mut state));
    assert!(crate::app::update::prompt_recent_open(&state));
    crate::app::update::select_right_tab(&mut state, RightTab::Todo);
    assert!(open_todo_prompt(&mut state, &id_a));
    assert!(
        !crate::app::update::prompt_recent_open(&state),
        "同页 Open prompt 必须关闭 Recent 抽屉"
    );

    // 切页路径：Recent 抽屉展开后切到 Todo，再 Open prompt 打开另一页也必须关闭抽屉。
    assert!(crate::app::update::toggle_prompt_recent(&mut state));
    assert!(crate::app::update::prompt_recent_open(&state));
    crate::app::update::select_right_tab(&mut state, RightTab::Todo);
    assert!(open_todo_prompt(&mut state, &id_b));
    assert!(
        !crate::app::update::prompt_recent_open(&state),
        "切页 Open prompt 必须关闭 Recent 抽屉"
    );
    assert_eq!(state.prompt.text(), "page b");
}

#[test]
fn delete_prompt_folder_evicts_nested_bindings_and_clears_todo_selection() {
    let mut state = todo_state(&["nested task"]);
    let todo_id = state.todo.items()[0].id.clone();
    let record = state.todo.items()[0].clone();
    set_workspace_cwd(&mut state, 0, "/tmp/lx-del-folder-ws");
    let folders = vec![
        crate::db::FolderRecord {
            id: 1,
            parent_id: None,
            name: "Outer".into(),
        },
        crate::db::FolderRecord {
            id: 2,
            parent_id: Some(1),
            name: "Inner".into(),
        },
    ];
    let mut prompt = prompt_record(
        90,
        900,
        "inside inner",
        Some(PromptTodoBinding::Item(todo_id.clone())),
        10,
    );
    prompt.folder_id = Some(2);
    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/tmp/lx-del-folder-ws"),
        folders,
        vec![prompt],
    );
    assert!(crate::app::update::open_prompt_item_page(
        &mut state, 0, 90, 900
    ));
    state.prompt_todo_selection =
        Some(crate::app::prompt::todo_selection::TodoBarSelection::begin(
            PromptTodoBinding::Item(todo_id),
            crate::app::prompt::todo_selection::TodoTextPos { row: 0, col: 0 },
        ));
    state.prompt_todo_scroll_drag = Some(1);
    assert_eq!(state.todo.saved_prompt_bindings().len(), 1);
    assert!(state.is_todo_record_bound(&record));

    crate::app::update::delete_prompt_folder(&mut state, 0, 1);
    assert!(
        state.todo.saved_prompt_bindings().is_empty(),
        "删除文件夹须立即从内存快照驱逐所有子孙 Prompt 绑定"
    );
    assert!(!state.is_todo_record_bound(&record));
    assert!(state.prompt_todo_selection.is_none());
    assert!(state.prompt_todo_scroll_drag.is_none());
}

#[test]
fn show_prompt_pages_and_apply_todo_list_clear_prompt_todo_selection() {
    let mut state = todo_state(&["bound task"]);
    let todo_id = state.todo.items()[0].id.clone();
    set_workspace_cwd(&mut state, 0, "/tmp/lx-clear-sel-ws");
    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/tmp/lx-clear-sel-ws"),
        Vec::new(),
        vec![prompt_record(
            91,
            910,
            "body",
            Some(PromptTodoBinding::Item(todo_id.clone())),
            10,
        )],
    );
    assert!(crate::app::update::open_prompt_item_page(
        &mut state, 0, 91, 910
    ));
    let sample_selection = || {
        Some(crate::app::prompt::todo_selection::TodoBarSelection::begin(
            PromptTodoBinding::Item(todo_id.clone()),
            crate::app::prompt::todo_selection::TodoTextPos { row: 0, col: 0 },
        ))
    };

    state.prompt_todo_selection = sample_selection();
    state.prompt_todo_scroll_drag = Some(2);
    assert!(crate::app::update::show_prompt_pages(&mut state));
    assert!(
        state.prompt_todo_selection.is_none(),
        "show_prompt_pages 必须清理 prompt_todo_selection"
    );
    assert!(state.prompt_todo_scroll_drag.is_none());

    state.prompt_todo_selection = sample_selection();
    state.prompt_todo_scroll_drag = Some(3);
    apply_todo_list(&mut state, Vec::new());
    assert!(
        state.prompt_todo_selection.is_none(),
        "apply_todo_list 必须清理 prompt_todo_selection"
    );
    assert!(state.prompt_todo_scroll_drag.is_none());
}

#[test]
fn is_todo_record_bound_respects_authoritative_tree_shadowing() {
    let mut state = todo_state(&["shadow task"]);
    let todo_id = state.todo.items()[0].id.clone();
    let record = state.todo.items()[0].clone();
    set_workspace_cwd(&mut state, 0, "/tmp/lx-shadow-ws");
    // 树已载入但无绑定，快照里人为保留同工作区陈旧项：权威树覆盖后必须判定为未绑定。
    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/tmp/lx-shadow-ws"),
        Vec::new(),
        vec![prompt_record(92, 920, "unbound", None, 10)],
    );
    state
        .todo
        .replace_saved_prompt_bindings(vec![PromptTodoPageBinding {
            workspace_path: PathBuf::from("/tmp/lx-shadow-ws"),
            prompt_id: 92,
            page_id: 920,
            binding: PromptTodoBinding::Item(todo_id),
            updated_at: 10,
        }]);
    assert!(
        !state.is_todo_record_bound(&record),
        "已载入权威树覆盖同工作区陈旧快照"
    );
    assert!(state.todo_prompt_target(&record).is_none());
}

#[test]
fn pending_todo_prompt_open_cleared_on_open_target_and_synced_on_close_workspace() {
    let mut state = todo_state(&["task"]);
    let id = state.todo.items()[0].id.clone();
    set_workspace_cwd(&mut state, 0, "/tmp/lx-pending-ws-0");
    state.workspaces.push(Workspace::single_terminal(
        "ws1".into(),
        Some(PathBuf::from("/tmp/lx-pending-ws-1")),
    ));
    state.workspaces.push(Workspace::single_terminal(
        "ws2".into(),
        Some(PathBuf::from("/tmp/lx-pending-ws-2")),
    ));

    // 关闭前序工作区时，待打开工作区索引应同步前移。
    state.pending_todo_prompt_open = Some(PendingTodoPromptOpen {
        workspace: 2,
        prompt_id: 10,
        page_id: 100,
    });
    crate::app::update::close_workspace(&mut state, 1);
    assert_eq!(
        state.pending_todo_prompt_open,
        Some(PendingTodoPromptOpen {
            workspace: 1,
            prompt_id: 10,
            page_id: 100,
        })
    );

    // 关闭目标工作区本身时，待打开请求应清空。
    crate::app::update::close_workspace(&mut state, 1);
    assert!(state.pending_todo_prompt_open.is_none());

    // 再次调用 open_todo_prompt（例如命中未打开工作区）必须先清空旧 pending。
    state.pending_todo_prompt_open = Some(PendingTodoPromptOpen {
        workspace: 0,
        prompt_id: 99,
        page_id: 999,
    });
    state
        .todo
        .replace_saved_prompt_bindings(vec![index_binding(PromptTodoBinding::Item(id.clone()))]);
    assert!(!open_todo_prompt(&mut state, &id));
    assert!(
        state.pending_todo_prompt_open.is_none(),
        "open_target 入口必须清理陈旧 pending_todo_prompt_open"
    );
}
