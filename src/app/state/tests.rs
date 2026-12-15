//! 单元测试；仅测试构建编译。

use super::*;
use std::path::Path;

use crate::app::markdown::TemplateStatus;
use crate::app::prompt::{PromptItem, PromptPage, PromptPageId, PromptTree};
use crate::app::state::{AgentPromptRef, AgentTitleOverride, LxEntry};
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};

#[test]
fn demo_state_has_expected_shape() {
    let state = AppState::demo();
    assert_eq!(state.workspaces.len(), 1);
    assert_eq!(state.active_workspace().name, workspace_name());
    assert_eq!(state.active_workspace().tabs.len(), 1);
    assert_eq!(state.active_tab().name, None);
    assert_eq!(state.active_tab().layout.pane_ids().len(), 1);
}

#[test]
fn workspace_label_takes_last_segment_and_home() {
    assert_eq!(workspace_label(Path::new("/a/b/lx-tui"), None), "lx-tui");
    assert_eq!(
        workspace_label(Path::new("/Users/me"), Some(Path::new("/Users/me"))),
        "~"
    );
    assert_eq!(workspace_label(Path::new("/"), None), "/");
}

#[test]
fn path_tail_two_keeps_last_two_segments_with_fallbacks() {
    assert_eq!(path_tail_two(Path::new("/a/b/lx-tui")), "b/lx-tui");
    assert_eq!(path_tail_two(Path::new("/lx-tui")), "lx-tui", "单段用全部");
    assert_eq!(path_tail_two(Path::new("/a/b/c/d")), "c/d", "只取末两段");
    assert_eq!(path_tail_two(Path::new("/")), "/", "无段回退完整路径");
}

#[test]
fn agent_title_status_resolves_the_entry_workspace() {
    fn seed_page(workspace: &mut Workspace, item_id: i64, page_id: i64, content: &str) {
        let page = PromptPage::saved_at(page_id, "Status page", content, 100);
        let item = PromptItem {
            id: item_id,
            folder_id: None,
            name: "Prompt".to_string(),
            active_page: page.id,
            pages: vec![page],
        };
        workspace.prompt_panel.tree = PromptTree::new();
        workspace.prompt_panel.tree.replace(Vec::new(), vec![item]);
    }

    let mut state = AppState::demo();
    let first_pane = state.active_tab().layout.focus();
    state.pane_mut_anywhere(first_pane).expect("pane").agent = Some(PaneAgentSnapshot {
        kind: AgentKind::Lx,
        state: AgentState::Idle,
        title: None,
    });
    seed_page(
        state.active_workspace_mut(),
        7,
        9,
        "&&& addTemplate --start\n{title: First}\n&&& addTemplate --end done",
    );
    let kind = AgentKind::Lx;
    state
        .pane_mut_anywhere(first_pane)
        .expect("pane")
        .set_agent_title_override(
            kind,
            Some(AgentTitleOverride {
                text: "First".to_string(),
                prompt: Some(AgentPromptRef {
                    item_id: 7,
                    page_id: PromptPageId::Saved(9),
                }),
            }),
        );

    state.workspaces.push(Workspace::single_terminal(
        "second".to_string(),
        Some(PathBuf::from("/second")),
    ));
    let second_pane = state.workspaces[1].tabs[0].layout.focus();
    state.pane_mut_anywhere(second_pane).expect("pane").agent = Some(PaneAgentSnapshot {
        kind: AgentKind::Lx,
        state: AgentState::Idle,
        title: None,
    });
    seed_page(
        &mut state.workspaces[1],
        8,
        8,
        "&&& addTemplate --start\n{title: Second}\n&&& addTemplate --end in_progress",
    );
    state
        .pane_mut_anywhere(second_pane)
        .expect("pane")
        .set_agent_title_override(
            kind,
            Some(AgentTitleOverride {
                text: "Second".to_string(),
                prompt: Some(AgentPromptRef {
                    item_id: 8,
                    page_id: PromptPageId::Saved(8),
                }),
            }),
        );

    assert_eq!(
        state.agent_title_status(0, first_pane, kind),
        Some(TemplateStatus::Done)
    );
    assert_eq!(
        state.agent_title_status(1, second_pane, kind),
        Some(TemplateStatus::InProgress),
        "必须用条目所属工作区的 Prompt 面板解析"
    );
}

#[test]
fn tab_label_uses_custom_name_or_position() {
    assert_eq!(tab_label(0, None), "tab 1");
    assert_eq!(tab_label(4, None), "tab 5");
    assert_eq!(tab_label(1, Some("dev")), "dev");
    assert_eq!(tab_label(1, Some("  ")), "tab 2");
}

#[test]
fn unique_workspace_name_appends_smallest_free_suffix() {
    let taken = |candidate: &str| candidate == "lx-tui";
    assert_eq!(unique_workspace_name("api", taken), "api");
    assert_eq!(unique_workspace_name("lx-tui", taken), "lx-tui 2");
    let taken = |candidate: &str| candidate == "lx-tui" || candidate == "lx-tui 2";
    assert_eq!(unique_workspace_name("lx-tui", taken), "lx-tui 3");
}

#[test]
fn demo_active_tab_is_terminal() {
    let state = AppState::demo();
    let tab = state.active_tab();
    let focus = tab.layout.focus();
    assert!(
        tab.pane(focus)
            .is_some_and(|pane| pane.kind == PaneKind::Terminal)
    );
}

#[test]
fn prompt_starts_empty_and_is_editable() {
    let mut state = AppState::demo();
    let id = state.prompt.id();
    assert!(state.pane_anywhere(id).is_none());
    assert_eq!(state.prompt.text(), "");
    state.prompt.insert_str("hello");
    assert_eq!(state.prompt.text(), "hello");
}

#[test]
fn all_pane_ids_exclude_global_prompt() {
    let state = AppState::demo();
    let layout_ids: usize = state
        .workspaces
        .iter()
        .flat_map(|workspace| workspace.tabs.iter())
        .map(|tab| tab.layout.pane_ids().len())
        .sum();
    assert_eq!(state.all_pane_ids().len(), layout_ids);
    assert!(!state.all_pane_ids().contains(&state.prompt.id()));
}

#[test]
fn pane_lookup_does_not_reach_prompt() {
    let mut state = AppState::demo();
    let id = state.prompt.id();
    assert!(state.pane_mut_anywhere(id).is_none());
}

#[test]
fn demo_starts_without_overlay_or_scroll() {
    let state = AppState::demo();
    assert!(state.overlay.is_none());
    assert!(state.prompt_root.is_none());
    assert_eq!(state.tab_scroll, 0);
    assert_eq!(state.workspace_scroll, 0);
    assert!(state.workspace_scroll_drag.is_none());
    assert!(state.workspace_drag.is_none());
    assert!(!state.workspaces[0].name_is_manual);
    assert!(state.workspaces[0].cwd.is_some());
    assert!(state.workspaces[0].is_initial);
    assert_eq!(state.sidebar_width, DEFAULT_SIDEBAR_WIDTH);
    assert!(!state.resizing_sidebar);
    assert!(!state.sidebar_hover);
}

#[test]
fn single_terminal_workspace_is_auto_named_with_root_pane() {
    let workspace = Workspace::single_terminal("workspace 7".to_string(), None);
    assert_eq!(workspace.name, "workspace 7");
    assert_eq!(workspace.active_tab, 0);
    assert_eq!(workspace.tabs.len(), 1);
    assert_eq!(workspace.tabs[0].name, None);
    assert_eq!(workspace.tabs[0].layout.pane_ids().len(), 1);
    assert!(!workspace.name_is_manual);
    assert!(!workspace.is_initial);
    assert_eq!(
        workspace.root_pane(),
        Some(workspace.tabs[0].layout.focus())
    );
}

#[test]
fn panes_default_to_terminal_view() {
    let state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    assert_eq!(
        state.pane_anywhere(pane).expect("pane exists").view,
        PaneView::Terminal
    );
}

#[test]
fn split_pane_keeps_terminal_view_and_focuses_new_pane() {
    let mut state = AppState::demo();
    let source = state.active_tab().layout.focus();
    state.pane_mut_anywhere(source).expect("pane exists").view = PaneView::Lx;

    let tab = state.active_tab_mut();
    let new_id = tab
        .split_pane(source, Direction::Horizontal)
        .expect("split succeeds");
    assert_eq!(tab.layout.pane_ids().len(), 2);
    assert_eq!(tab.layout.focus(), new_id);
    assert_eq!(tab.pane(new_id).expect("new pane").view, PaneView::Terminal);
}

#[test]
fn split_pane_rejects_unknown_source() {
    let mut state = AppState::demo();
    let foreign = PaneId::alloc();
    let tab = state.active_tab_mut();
    assert!(tab.split_pane(foreign, Direction::Vertical).is_none());
    assert_eq!(tab.layout.pane_ids().len(), 1);
}

#[test]
fn remove_pane_keeps_at_least_one() {
    let mut state = AppState::demo();
    let only = state.active_tab().layout.focus();
    let tab = state.active_tab_mut();
    assert!(!tab.remove_pane(only));
    assert_eq!(tab.layout.pane_ids(), vec![only]);
    assert!(tab.pane(only).is_some());
}

#[test]
fn remove_pane_drops_payload_and_promotes_sibling() {
    let mut state = AppState::demo();
    let tab = state.active_tab_mut();
    let first = tab.layout.focus();
    let second = tab
        .split_pane(first, Direction::Horizontal)
        .expect("split succeeds");

    assert!(tab.remove_pane(second));
    assert_eq!(tab.layout.pane_ids(), vec![first]);
    assert_eq!(tab.layout.focus(), first);
    assert!(tab.pane(second).is_none());
}

#[test]
fn workspace_cwd_for_pane_finds_owning_workspace_only() {
    let state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    assert_eq!(
        state.workspace_cwd_for_pane(pane),
        state.workspaces[0].cwd.clone()
    );
    assert_eq!(state.workspace_cwd_for_pane(state.prompt.id()), None);
    assert_eq!(state.workspace_cwd_for_pane(PaneId::alloc()), None);
}

/// 工作区 git 元数据（分组行测试用）。
fn git_info(repo_root: &str, checkout: &str, linked: bool, branch: Option<&str>) -> WorkspaceGit {
    WorkspaceGit {
        repo_root: PathBuf::from(repo_root),
        checkout_path: PathBuf::from(checkout),
        is_linked: linked,
        branch: branch.map(str::to_string),
        main_branch: branch.map(str::to_string),
    }
}

/// 追加带 git 元数据的工作区。
fn push_git_workspace(state: &mut AppState, name: &str, cwd: &str, git: WorkspaceGit) {
    let mut workspace = Workspace::single_terminal(name.to_string(), Some(PathBuf::from(cwd)));
    workspace.git = Some(git);
    state.workspaces.push(workspace);
}

#[test]
fn workspace_rows_group_parent_with_linked_children() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    push_git_workspace(
        &mut state,
        "feat",
        "/repo/.worktrees/feat",
        git_info("/repo", "/repo/.worktrees/feat", true, Some("feature/x")),
    );
    push_git_workspace(
        &mut state,
        "notes",
        "/repo/.worktrees/notes",
        git_info("/repo", "/repo/.worktrees/notes", true, Some("notes")),
    );

    let rows = state.workspace_rows();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].open_index(), Some(0));
    assert!(rows[0].is_parent() && !rows[0].is_child() && !rows[0].is_collapsed());
    assert_eq!(rows[1].open_index(), Some(1));
    assert!(rows[1].is_child() && !rows[1].is_parent());
    assert_eq!(rows[2].open_index(), Some(2));
    assert!(rows[2].is_child());
}

#[test]
fn workspace_rows_hide_collapsed_children_except_active() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    push_git_workspace(
        &mut state,
        "feat",
        "/repo/.worktrees/feat",
        git_info("/repo", "/repo/.worktrees/feat", true, Some("feature/x")),
    );
    push_git_workspace(
        &mut state,
        "notes",
        "/repo/.worktrees/notes",
        git_info("/repo", "/repo/.worktrees/notes", true, Some("notes")),
    );
    state.collapsed_groups.push(PathBuf::from("/repo"));

    let rows = state.workspace_rows();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].is_parent() && rows[0].is_collapsed());

    state.active_workspace = 2;
    let rows = state.workspace_rows();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].is_parent() && rows[0].is_collapsed());
    assert_eq!(rows[1].open_index(), Some(2));
    assert!(rows[1].is_child());
}

#[test]
fn workspace_rows_keep_linked_only_group_flat() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo/one", true, Some("one")));
    push_git_workspace(
        &mut state,
        "two",
        "/repo/two",
        git_info("/repo", "/repo/two", true, Some("two")),
    );

    let rows = state.workspace_rows();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| !row.is_parent() && !row.is_child()));
}

#[test]
fn workspace_rows_keep_children_before_parent_flat() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo/wt", true, Some("wt")));
    push_git_workspace(
        &mut state,
        "main",
        "/repo",
        git_info("/repo", "/repo", false, Some("main")),
    );

    let rows = state.workspace_rows();
    assert_eq!(rows.len(), 2);
    assert!(!rows[0].is_parent() && !rows[0].is_child());
    assert!(rows[1].is_parent() && !rows[1].is_child());
}

#[test]
fn workspace_rows_keep_single_git_workspace_flat() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));

    let rows = state.workspace_rows();
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].is_parent() && !rows[0].is_child());
}

#[test]
fn workspace_rows_index_duplicate_child_labels() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    push_git_workspace(
        &mut state,
        "feat",
        "/repo/.worktrees/feat",
        git_info("/repo", "/repo/.worktrees/feat", true, Some("feature/x")),
    );
    push_git_workspace(
        &mut state,
        "feat2",
        "/repo/.worktrees/feat2",
        git_info(
            "/repo",
            "/repo/.worktrees/feat2",
            true,
            Some("worktree/feature/x"),
        ),
    );
    push_git_workspace(
        &mut state,
        "other",
        "/repo/.worktrees/other",
        git_info("/repo", "/repo/.worktrees/other", true, Some("other")),
    );

    let rows = state.workspace_rows();
    assert_eq!(rows[0].child_index(), None);
    assert_eq!(rows[1].child_index(), None);
    assert_eq!(rows[2].child_index(), Some(2), "重复标签第 2 个带序号");
    assert_eq!(rows[3].child_index(), None);

    state.collapsed_groups.push(PathBuf::from("/repo"));
    state.active_workspace = 2;
    let rows = state.workspace_rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].open_index(), Some(2));
    assert_eq!(rows[1].child_index(), Some(2), "隐藏首个重复后序号仍稳定");
}

#[test]
fn workspace_block_covers_group_members_only() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    push_git_workspace(
        &mut state,
        "feat",
        "/repo/.worktrees/feat",
        git_info("/repo", "/repo/.worktrees/feat", true, Some("feature/x")),
    );
    push_git_workspace(
        &mut state,
        "notes",
        "/repo/.worktrees/notes",
        git_info("/repo", "/repo/.worktrees/notes", true, Some("notes")),
    );
    state
        .workspaces
        .push(Workspace::single_terminal("tmp".to_string(), None));

    assert_eq!(state.workspace_block(0), vec![0, 1, 2]);
    assert_eq!(state.workspace_block(2), vec![0, 1, 2]);
    assert_eq!(state.workspace_block(3), vec![3]);
}

#[test]
fn workspace_block_excludes_linked_member_before_parent() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo/wt", true, Some("wt")));
    push_git_workspace(
        &mut state,
        "main",
        "/repo",
        git_info("/repo", "/repo", false, Some("main")),
    );

    assert_eq!(state.workspace_block(0), vec![0]);
    assert_eq!(state.workspace_block(1), vec![1]);
}

#[test]
fn workspace_rows_keep_duplicate_main_checkout_top_level() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    push_git_workspace(
        &mut state,
        "repo 2",
        "/repo",
        git_info("/repo", "/repo", false, Some("main")),
    );
    push_git_workspace(
        &mut state,
        "feat",
        "/repo/.worktrees/feat",
        git_info("/repo", "/repo/.worktrees/feat", true, Some("feature/x")),
    );

    let rows = state.workspace_rows();
    assert_eq!(rows.len(), 3);
    assert!(rows[0].is_parent() && !rows[0].is_child());
    assert!(
        !rows[1].is_child() && !rows[1].is_parent(),
        "重复主 checkout 为独立顶层项"
    );
    assert!(rows[2].is_child());
    assert_eq!(
        state.workspace_block(0),
        vec![0, 2],
        "树块只含根与 linked 子项"
    );
    assert_eq!(
        state.workspace_block(1),
        vec![1],
        "重复主 checkout 独立拖动"
    );
    assert_eq!(state.workspace_block(2), vec![0, 2]);

    // 重复项被拖到根之前：根身份按创建序不变，子项仍挂在根下。
    state.workspaces.swap(0, 1);
    let rows = state.workspace_rows();
    assert_eq!(rows[0].open_index(), Some(0));
    assert!(
        !rows[0].is_parent() && !rows[0].is_child(),
        "重复项仍为普通项"
    );
    assert_eq!(rows[1].open_index(), Some(1));
    assert!(rows[1].is_parent(), "创建最早的主项仍是树根");
    assert_eq!(rows[2].open_index(), Some(2));
    assert!(rows[2].is_child());
    assert_eq!(state.workspace_block(1), vec![1, 2]);
}

#[test]
fn workspace_rows_keep_duplicate_mains_flat_without_linked() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    push_git_workspace(
        &mut state,
        "repo 2",
        "/repo",
        git_info("/repo", "/repo", false, Some("main")),
    );

    let rows = state.workspace_rows();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| !row.is_parent() && !row.is_child()));
}

#[test]
fn select_all_prompt_covers_full_text() {
    let mut state = AppState::demo();
    state.prompt.resize(5, 3);
    state.prompt.insert_str("abcdefgh");
    state.select_all_prompt();

    let selection = state.selection.expect("selection created");
    assert_eq!(selection.pane(), state.prompt.id());
    let (start, end) = selection.range().expect("non-empty range");
    assert_eq!((start, end), ((0, 0), (1, 4)));
    let start = (u16::try_from(start.0).expect("row fits"), start.1);
    let end = (u16::try_from(end.0).expect("row fits"), end.1);
    assert_eq!(
        state.prompt.selection_text(start, end).as_deref(),
        Some("abcdefgh")
    );
}

#[test]
fn select_all_prompt_empty_text_has_no_bounds_and_stays_saved() {
    let mut state = AppState::demo();
    state.prompt.resize(5, 3);
    state.select_all_prompt();

    let selection = state.selection.expect("selection created");
    assert_eq!(selection.pane(), state.prompt.id());
    assert_eq!(selection.range(), None);
    assert!(state.prompt.is_saved(), "全选不得产生脏状态");
}

#[test]
fn status_branch_prefers_main_checkout_branch_for_linked() {
    let mut linked = git_info("/repo", "/repo/.worktrees/x", true, Some("feat/x"));
    linked.main_branch = Some("dev".to_string());
    assert_eq!(linked.status_branch(), Some("dev"));
    assert_eq!(linked.short_branch(), Some("feat/x"));

    let main = git_info("/repo", "/repo", false, Some("dev"));
    assert_eq!(main.status_branch(), Some("dev"));

    // 主 checkout 分支缺失时回退自身分支。
    let mut fallback = git_info("/repo", "/repo/.worktrees/x", true, Some("feat/x"));
    fallback.main_branch = None;
    assert_eq!(fallback.status_branch(), Some("feat/x"));
}

#[test]
fn lx_editing_undo_redo_and_wide_chars() {
    let mut lx = Lx::new();
    assert_eq!(lx.entry, LxEntry::Native);
    assert_eq!(lx.input, "");

    // 宽字符插入与光标
    lx.insert_char('你');
    lx.insert_char('好');
    assert_eq!(lx.input, "你好");
    assert_eq!(lx.cursor, 6); // 2 个 3 字节 UTF-8 字符

    // 移动光标
    lx.move_left();
    assert_eq!(lx.cursor, 3);
    lx.insert_char('，');
    assert_eq!(lx.input, "你，好");
    assert_eq!(lx.cursor, 6);

    // 撤销一次
    lx.undo();
    assert_eq!(lx.input, "你好");
    assert_eq!(lx.cursor, 3);

    // 重做一次
    lx.redo();
    assert_eq!(lx.input, "你，好");
    assert_eq!(lx.cursor, 6);

    // 删除与行移动
    lx.home();
    assert_eq!(lx.cursor, 0);
    lx.end();
    assert_eq!(lx.cursor, 9);
    lx.clear();
    assert_eq!(lx.input, "");
    assert_eq!(lx.cursor, 0);
    lx.undo();
    assert_eq!(lx.input, "你，好");
}

/// chat 会话键按仓库根共享：linked worktree 与主 checkout 指向同一路径。
#[test]
fn chat_session_key_for_pane_shares_repo_root() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo/main"));
    state.workspaces[0].git = Some(git_info("/repo/main", "/repo/main", false, Some("dev")));
    let main_pane = state.active_tab().layout.focus();

    let mut linked = Workspace::single_terminal("feat".into(), Some(PathBuf::from("/repo/wt")));
    linked.git = Some(git_info("/repo/main", "/repo/wt", true, Some("feat/x")));
    let linked_pane = linked.root_pane().expect("root pane");
    state.workspaces.push(linked);

    assert_eq!(
        state.chat_session_key_for_pane(main_pane),
        Some(PathBuf::from("/repo/main"))
    );
    assert_eq!(
        state.chat_session_key_for_pane(linked_pane),
        Some(PathBuf::from("/repo/main")),
        "worktree 与会话键共享仓库根"
    );
    // 执行 cwd 仍是各自 checkout，绝不能被共享键覆盖。
    assert_eq!(
        state.workspace_cwd_for_pane(linked_pane),
        Some(PathBuf::from("/repo/wt"))
    );
    assert_eq!(state.chat_session_key_for_pane(PaneId::alloc()), None);
}

/// 非 git 工作区回退 cwd 作为会话键。
#[test]
fn chat_session_key_falls_back_to_cwd_without_git() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/plain/ws"));
    state.workspaces[0].git = None;
    let pane = state.active_tab().layout.focus();
    assert_eq!(
        state.chat_session_key_for_pane(pane),
        Some(PathBuf::from("/plain/ws"))
    );
}

/// 身份标签：主 checkout 无 `wt:`，linked worktree 有；项目名取仓库根目录名。
#[test]
fn workspace_identity_follows_git_shape() {
    let mut state = AppState::demo();
    state.workspaces[0].name = "renamed".into();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo/lx-tui"));
    state.workspaces[0].git = Some(git_info("/repo/lx-tui", "/repo/lx-tui", false, Some("dev")));
    let main = state.workspaces[0].identity();
    assert_eq!(
        main.project, "lx-tui",
        "项目名取仓库根目录名，不取工作区显示名"
    );
    assert_eq!(main.branch.as_deref(), Some("dev"));
    assert_eq!(main.worktree, None, "主 checkout 无工作区名段");

    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: PathBuf::from("/repo/lx-tui"),
        checkout_path: PathBuf::from("/repo/wt"),
        is_linked: true,
        branch: Some("feat/x".into()),
        main_branch: Some("dev".into()),
    });
    let linked = state.workspaces[0].identity();
    assert_eq!(linked.project, "lx-tui");
    assert_eq!(
        linked.branch.as_deref(),
        Some("dev"),
        "b: 取主 checkout 分支"
    );
    assert_eq!(
        linked.worktree.as_deref(),
        Some("renamed"),
        "wt: 取工作区显示名"
    );

    state.workspaces[0].git = None;
    let plain = state.workspaces[0].identity();
    assert_eq!(plain.project, "lx-tui", "非 git 取 cwd 末段");
    assert_eq!(plain.branch, None);
    assert_eq!(plain.worktree, None);
}

#[test]
fn inventory_sync_fills_new_panes_from_project_map() {
    let mut state = AppState::demo();
    let root = state
        .active_workspace()
        .repo_key()
        .map(Path::to_path_buf)
        .expect("workspace root");
    state.agents_md_inventory.insert(Some(root.clone()), 2);
    state.mcp_inventory.insert(
        root.clone(),
        StartupCount {
            total: 4,
            ready: 3,
            errors: 1,
            loading: false,
        },
    );
    state.skill_inventory.insert(
        Some(root.clone()),
        StartupCount {
            total: 2,
            ready: 2,
            errors: 0,
            loading: false,
        },
    );
    assert!(state.sync_lx_inventory());
    let first = state.active_tab().layout.focus();
    let second = state
        .active_tab_mut()
        .split_pane(first, Direction::Horizontal)
        .expect("split");
    state
        .pane_mut_anywhere(second)
        .expect("new pane")
        .lx
        .startup = StartupCounts::default();
    assert!(state.sync_lx_inventory());
    let counts = state.pane_anywhere(second).expect("new pane").lx.startup;
    assert_eq!(counts.agents_md, 2);
    assert_eq!(counts.mcp.ready, 3);
    assert_eq!(counts.mcp.errors, 1);
    assert_eq!(counts.skills.ready, 2);
}

#[test]
fn inventory_sync_keeps_workspace_counts_separate() {
    let mut state = AppState::demo();
    let first_root = state
        .active_workspace()
        .repo_key()
        .map(Path::to_path_buf)
        .expect("workspace root");
    let second_root = PathBuf::from("/tmp/lx-inventory-other");
    state.workspaces.push(Workspace::single_terminal(
        "other".into(),
        Some(second_root.clone()),
    ));
    state.mcp_inventory.insert(
        first_root,
        StartupCount {
            total: 4,
            ready: 4,
            errors: 0,
            loading: false,
        },
    );
    state.mcp_inventory.insert(
        second_root.clone(),
        StartupCount {
            total: 1,
            ready: 0,
            errors: 1,
            loading: false,
        },
    );
    assert!(state.sync_lx_inventory());
    assert_eq!(
        state.workspaces[0].tabs[0].root_pane(),
        Some(state.workspaces[0].tabs[0].layout.focus())
    );
    let first = state.workspaces[0].tabs[0]
        .root_pane()
        .and_then(|id| state.workspaces[0].tabs[0].pane(id))
        .expect("first")
        .lx
        .startup
        .mcp
        .total;
    let second = state.workspaces[1].tabs[0]
        .root_pane()
        .and_then(|id| state.workspaces[1].tabs[0].pane(id))
        .expect("second")
        .lx
        .startup
        .mcp
        .total;
    assert_eq!(first, 4);
    assert_eq!(second, 1);
}

#[test]
fn session_cwd_for_pane_prefers_active_cwd_and_falls_back_to_workspace_cwd() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    let workspace_cwd = state.workspaces[0].cwd.clone();

    assert_eq!(state.session_cwd_for_pane(pane), workspace_cwd);
    assert_eq!(state.session_cwd_for_pane(state.prompt.id()), None);
    assert_eq!(state.session_cwd_for_pane(PaneId::alloc()), None);

    let override_dir = PathBuf::from("/tmp/lx-session-override");
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .cwd_switch
        .active_cwd = Some(override_dir.clone());
    assert_eq!(state.session_cwd_for_pane(pane), Some(override_dir));

    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .cwd_switch
        .reset();
    assert_eq!(state.session_cwd_for_pane(pane), workspace_cwd);
}

#[test]
fn right_web_pane_is_isolated_from_workspace_panes_and_reachable_via_lx_helpers() {
    let mut state = AppState::demo();
    let web_id = state.right_web_id;

    assert!(state.is_right_web_pane(web_id));
    assert!(state.is_lx_pane(web_id));
    assert!(!state.all_pane_ids().contains(&web_id));
    assert!(!state.all_active_pty_pane_ids().contains(&web_id));
    assert!(state.all_lx_pane_ids().contains(&web_id));
    assert!(state.workspace_for_pane(web_id).is_none());
    assert!(state.workspace_cwd_for_pane(web_id).is_none());

    let pane = state.pane_anywhere(web_id).expect("right web pane");
    assert_eq!(pane.kind, PaneKind::Placeholder);
    assert_eq!(pane.view, PaneView::Lx);
    assert!(pane.lx.web_only);
    assert_eq!(pane.lx.entry, LxEntry::AiWeb);
    assert_eq!(
        pane.lx.chat.status.model_name.as_deref(),
        Some(crate::ui::text::AI_WEB_SITE_DEEPSEEK)
    );

    assert!(state.pane_mut_anywhere(web_id).is_some());

    // active_lx_pane_id 仅在 Web Tab 且焦点在 Web 时返回 right_web_id
    assert_eq!(state.active_lx_pane_id(), None);
    state.right_tab = RightTab::Web;
    state.set_focus(FocusedContainer::Web);
    assert!(state.web_focused());
    assert_eq!(state.active_lx_pane_id(), Some(web_id));
    assert_eq!(state.compact_panel(), Some(CompactPanel::Right));

    // web_reference_root_for_pane 跟随当前激活工作区/焦点终端 cwd
    let ws1_cwd = PathBuf::from("/tmp/lx-web-ws-one");
    let ws2_cwd = PathBuf::from("/tmp/lx-web-ws-two");
    let term_cwd = PathBuf::from("/tmp/lx-web-term-cwd");
    state.workspaces[0].cwd = Some(ws1_cwd.clone());
    state.workspaces.push(Workspace::single_terminal(
        "second".into(),
        Some(ws2_cwd.clone()),
    ));
    assert_eq!(state.web_reference_root_for_pane(web_id), Some(ws1_cwd));
    let focus = state.active_tab().layout.focus();
    state.pane_mut_anywhere(focus).expect("focus").cwd = Some(term_cwd.clone());
    assert_eq!(state.web_reference_root_for_pane(web_id), Some(term_cwd));
    state.active_workspace = 1;
    assert_eq!(state.web_reference_root_for_pane(web_id), Some(ws2_cwd));

    // 独立 lx 模式下不暴露 right_web
    let standalone = AppState::standalone_lx();
    assert!(!standalone.is_right_web_pane(standalone.right_web_id));
    assert!(
        !standalone
            .all_lx_pane_ids()
            .contains(&standalone.right_web_id)
    );
}

#[test]
fn remote_workspace_key_roundtrip_and_queries() {
    use crate::app::state::{
        WorkspaceRemote, is_remote_workspace_key, parse_remote_workspace_key, remote_workspace_key,
    };

    let key = remote_workspace_key("host-1");
    assert_eq!(key, PathBuf::from("remote://host-1"));
    assert!(is_remote_workspace_key(&key));
    assert_eq!(parse_remote_workspace_key(&key), Some("host-1"));

    assert!(!is_remote_workspace_key(Path::new("/tmp/local")));
    assert_eq!(parse_remote_workspace_key(Path::new("remote://")), None);

    let mut state = AppState::demo();
    let local_pane = state.active_tab().layout.focus();
    assert!(!state.pane_belongs_to_remote_workspace(local_pane));
    assert_eq!(state.remote_workspace_host_for_pane(local_pane), None);

    let remote_ws = Workspace::single_remote(
        "prod-box".into(),
        WorkspaceRemote {
            host_id: "host-1".into(),
            display_target: "root@10.0.0.5:2222".into(),
            scope_key: key.clone(),
            host_available: true,
        },
    );
    let remote_pane = remote_ws.root_pane().expect("remote root pane");
    assert!(remote_ws.is_remote());
    assert!(remote_ws.is_remote_available());
    assert_eq!(remote_ws.cwd, None);
    assert_eq!(remote_ws.persistence_key(), Some(key.as_path()));
    assert_eq!(remote_ws.repo_key(), Some(key.as_path()));
    assert_eq!(
        remote_ws.identity(),
        WorkspaceIdentity {
            project: "prod-box".into(),
            branch: None,
            worktree: None,
            remote: Some("root@10.0.0.5:2222".into()),
        }
    );

    state.workspaces.push(remote_ws);
    assert_eq!(state.find_remote_workspace_index("host-1"), Some(1));
    assert_eq!(state.find_remote_workspace_index("missing"), None);
    assert!(state.opened_remote_host_ids().contains("host-1"));
    assert!(state.pane_belongs_to_remote_workspace(remote_pane));
    assert_eq!(
        state.remote_workspace_host_for_pane(remote_pane),
        Some("host-1")
    );
    assert_eq!(state.workspace_cwd_for_pane(remote_pane), None);
    assert_eq!(
        state.chat_session_key_for_pane(remote_pane),
        Some(key.clone())
    );

    let persisted = state.to_persisted_active_workspaces();
    assert!(persisted.open.iter().any(|item| item.path == key));
}

#[test]
fn pane_remote_disconnected_and_history_remote_availability() {
    use crate::config::remote::{RemoteHostConfig, RemoteSettings};

    let mut pane = Pane::new();
    assert!(!pane.has_remote_state());
    assert!(!pane.is_remote_disconnected());
    assert_eq!(pane.remote_header_target(), None);

    pane.remote = Some(PaneRemoteState {
        host_id: "h1".into(),
        display_target: "root@10.0.0.1".into(),
        status: PaneRemoteStatus::Connecting { connect_id: 7 },
        remote_cwd: Some("D:/stale".into()),
    });
    assert!(pane.has_remote_state());
    assert!(pane.is_remote_connecting());
    assert!(!pane.is_remote_disconnected());
    assert_eq!(pane.remote_display_target(), None);
    assert_eq!(pane.remote_cwd(), None);
    assert_eq!(pane.remote_header_target(), Some("root@10.0.0.1"));

    pane.remote = Some(PaneRemoteState {
        host_id: "h1".into(),
        display_target: "root@10.0.0.1".into(),
        status: PaneRemoteStatus::Disconnected {
            reason: Some("connection reset".into()),
        },
        remote_cwd: Some("D:/stale".into()),
    });
    assert!(pane.has_remote_state());
    assert!(pane.is_remote_disconnected());
    assert!(!pane.is_remote_connected());
    assert_eq!(pane.remote_display_target(), None);
    assert_eq!(pane.remote_cwd(), None);
    assert_eq!(pane.remote_header_target(), Some("root@10.0.0.1"));

    pane.remote = Some(PaneRemoteState {
        host_id: "h1".into(),
        display_target: "root@10.0.0.1".into(),
        status: PaneRemoteStatus::Connected,
        remote_cwd: Some("D:/project".into()),
    });
    assert_eq!(pane.remote_cwd(), Some("D:/project"));

    let mut panel = WorkspaceHistoryPanel::new();
    panel.entries = vec![
        WorkspaceHistoryEntry {
            name: "old-target".into(),
            path: PathBuf::from("remote://h1"),
            exists: false,
            name_is_manual: false,
            position: 0,
            trusted: true,
            git: None,
            remote_host_id: Some("h1".into()),
        },
        WorkspaceHistoryEntry {
            name: "my-box".into(),
            path: PathBuf::from("remote://h2"),
            exists: true,
            name_is_manual: true,
            position: 1,
            trusted: true,
            git: None,
            remote_host_id: Some("h2".into()),
        },
    ];

    // refresh_existence 不应把远程工作区标为不存在。
    assert!(!panel.refresh_existence());

    let settings = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: "h1".into(),
            name: String::new(),
            os: None,
            ip: "10.0.0.9:2222".into(),
            username: "deploy".into(),
            password: "secret".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    assert!(panel.refresh_remote_availability(&settings));
    assert!(panel.entries[0].exists);
    assert_eq!(panel.entries[0].name, "deploy@10.0.0.9:2222");
    assert!(!panel.entries[1].exists);
    assert_eq!(panel.entries[1].name, "my-box");
}
