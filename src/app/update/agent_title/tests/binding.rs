//! Agent 标题 1:1 绑定、反查、跳转与解绑单元测试。

use super::super::*;
use crate::app::overlay::{AgentTitleDialog, Overlay, TextInput};
use crate::app::prompt::{PromptItem, PromptPage, PromptPanel, PromptTree};
use crate::app::state::{FocusedContainer, Workspace};
use crate::detect::{AgentState, PaneAgentSnapshot};

pub(super) fn snap(kind: AgentKind) -> PaneAgentSnapshot {
    PaneAgentSnapshot {
        kind,
        state: AgentState::Idle,
        title: None,
    }
}

pub(super) fn bound_override(text: &str, item_id: i64, page_id: i64) -> AgentTitleOverride {
    AgentTitleOverride {
        text: text.to_string(),
        prompt: Some(AgentPromptRef {
            item_id,
            page_id: PromptPageId::Saved(page_id),
        }),
    }
}

pub(super) fn seed_saved_page_content(
    panel: &mut PromptPanel,
    item_id: i64,
    page_id: i64,
    page_name: &str,
    content: &str,
) {
    let page = PromptPage::saved_at(page_id, page_name, content, 100);
    let item = PromptItem {
        id: item_id,
        folder_id: None,
        name: "Prompt".to_string(),
        active_page: page.id,
        pages: vec![page],
    };
    panel.tree = PromptTree::new();
    panel.tree.replace(Vec::new(), vec![item]);
}

fn seed_saved_page(panel: &mut PromptPanel, item_id: i64, page_id: i64, title: &str) {
    seed_saved_page_content(
        panel,
        item_id,
        page_id,
        title,
        &format!("{{title: {title}}}"),
    );
}

pub(super) fn bind_pane(
    state: &mut AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
    kind: AgentKind,
    title: &str,
    item_id: i64,
    page_id: i64,
) {
    let p = state.workspaces[workspace].tabs[tab]
        .pane_mut(pane)
        .expect("pane");
    p.agent = Some(snap(kind));
    p.set_agent_title_override(kind, Some(bound_override(title, item_id, page_id)));
}

pub(super) fn agent_title(state: &AppState, pane: PaneId, kind: AgentKind) -> Option<&str> {
    state
        .pane_anywhere(pane)
        .and_then(|p| p.agent_display_title(kind))
}

pub(super) fn test_title_models() -> crate::app::state::ModelsSnapshot {
    use crate::config::ai::{
        AiSettings, ModelConfig, ModelSelection, ProviderConfig, ProviderOptions, ProviderTransport,
    };
    let mut models = std::collections::BTreeMap::new();
    models.insert(
        "m".into(),
        ModelConfig {
            id: "m".into(),
            name: "M".into(),
            transport: None,
            limit: None,
            modalities: None,
            variants: Default::default(),
            variant: None,
            pricing: None,
            extra: Default::default(),
        },
    );
    let mut providers = std::collections::BTreeMap::new();
    providers.insert(
        "p".into(),
        ProviderConfig {
            id: "p".into(),
            kind: ProviderTransport::OpenaiCompatible,
            name: "P".into(),
            options: ProviderOptions {
                api_key: Some("k".into()),
                base_url: "https://api.example.invalid/v1".into(),
            },
            models,
            extra: Default::default(),
        },
    );
    let mut settings = AiSettings::empty();
    settings.enabled_providers.push("p".into());
    settings.providers = providers;
    settings.default_model = Some(ModelSelection {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    });
    crate::app::state::ModelsSnapshot { settings }
}

fn open_and_commit_binding(
    state: &mut AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
    kind: AgentKind,
    item_id: i64,
    page_id: i64,
    title: &str,
) {
    state.overlay = Some(Overlay::AgentTitle(AgentTitleDialog::new(
        workspace,
        tab,
        pane,
        kind,
        TextInput::new(title),
        Some(AgentPromptRef {
            item_id,
            page_id: PromptPageId::Saved(page_id),
        }),
        Vec::new(),
    )));
    commit_agent_title(state);
    assert!(state.overlay.is_none());
}

pub(super) fn seed_bound_live_editor(
    content: &str,
    osc_title: Option<&str>,
) -> (AppState, PaneId, AgentPromptRef) {
    let mut state = AppState::demo();
    let page = PromptPage::saved_at(9, "Custom Page", content, 100);
    let item = PromptItem {
        id: 7,
        folder_id: None,
        name: "Prompt".to_string(),
        active_page: page.id,
        pages: vec![page],
    };
    state.workspaces[0].prompt_panel.tree = PromptTree::new();
    state.workspaces[0]
        .prompt_panel
        .tree
        .replace(Vec::new(), vec![item]);
    let prompt = AgentPromptRef {
        item_id: 7,
        page_id: PromptPageId::Saved(9),
    };
    let initial = crate::app::prompt::page_display_title(
        state.workspaces[0]
            .prompt_panel
            .tree
            .item(7)
            .unwrap()
            .page(prompt.page_id)
            .unwrap(),
        0,
        content,
    );
    let pane = state.workspaces[0].tabs[0].layout.focus();
    {
        let p = state.workspaces[0].tabs[0].pane_mut(pane).expect("pane");
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Idle,
            title: osc_title.map(str::to_string),
        });
        p.set_agent_title_override(
            AgentKind::Claude,
            Some(bound_override(&initial, prompt.item_id, 9)),
        );
    }
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, 7));
    state.effects.clear();
    state.workspaces[0].layout_dirty = false;
    (state, pane, prompt)
}

#[test]
fn commit_agent_title_enforces_workspace_one_to_one_and_clears_exited_retained_agent() {
    let mut state = AppState::demo();
    seed_saved_page(&mut state.workspaces[0].prompt_panel, 7, 9, "Auth Flow");

    // 工作区 0：Tab 0 的 Pane A 处于已退出保留态且绑定 (7, 9)；Tab 1 的 Pane B 为运行中 Agent。
    let pane_a = state.workspaces[0].tabs[0].layout.focus();
    {
        let target = state.workspaces[0].tabs[0]
            .pane_mut(pane_a)
            .expect("pane_a");
        target.agent = Some(snap(AgentKind::Claude));
        target.terminal_agent_command = Some("claude".into());
        target.set_agent_title_override(AgentKind::Claude, Some(bound_override("Auth Flow", 7, 9)));
        target.agent = None;
        target.terminal_agent_exited = true;
    }
    let pane_b = crate::app::update::create_agent_tab(&mut state, 0, "codex").expect("pane_b");
    state.workspaces[0].tabs[1]
        .pane_mut(pane_b)
        .expect("pane_b")
        .agent = Some(snap(AgentKind::Codex));

    // 工作区 1：Pane C 也绑定 (7, 9)，验证 1:1 约束严格限定在工作区内。
    state
        .workspaces
        .push(Workspace::single_terminal("ws-1".into(), None));
    seed_saved_page(&mut state.workspaces[1].prompt_panel, 7, 9, "Auth Flow");
    let pane_c = state.workspaces[1].tabs[0].layout.focus();
    {
        let target = state.workspaces[1].tabs[0]
            .pane_mut(pane_c)
            .expect("pane_c");
        target.agent = Some(snap(AgentKind::Lx));
        target.set_agent_title_override(AgentKind::Lx, Some(bound_override("Auth Flow", 7, 9)));
    }
    state.workspaces[0].layout_dirty = false;
    state.workspaces[1].layout_dirty = false;

    // 在工作区 0 把 Pane B 绑定到同一页 (7, 9)。
    open_and_commit_binding(
        &mut state,
        0,
        1,
        pane_b,
        AgentKind::Codex,
        7,
        9,
        "Auth Flow",
    );

    // Pane B 写入绑定；Pane A 的标题覆盖与退出保留态一并清空；工作区 0 标脏。
    let pane_b_ref = state.pane_anywhere(pane_b).expect("pane_b");
    assert_eq!(
        pane_b_ref.terminal_agent_title,
        Some((AgentKind::Codex, bound_override("Auth Flow", 7, 9)))
    );
    let pane_a_ref = state.pane_anywhere(pane_a).expect("pane_a");
    assert_eq!(pane_a_ref.terminal_agent_title, None);
    assert!(!pane_a_ref.terminal_agent_exited);
    assert_eq!(pane_a_ref.terminal_agent_command, None);
    assert!(state.workspaces[0].layout_dirty);

    // 工作区 1 的 Pane C 绑定保持不受影响。
    let pane_c_ref = state.pane_anywhere(pane_c).expect("pane_c");
    assert_eq!(
        pane_c_ref.terminal_agent_title,
        Some((AgentKind::Lx, bound_override("Auth Flow", 7, 9)))
    );
    assert!(!state.workspaces[1].layout_dirty);
}

#[test]
fn commit_agent_title_clears_other_running_agent_override_and_keeps_same_pane_rebind() {
    let mut state = AppState::demo();
    seed_saved_page(&mut state.workspaces[0].prompt_panel, 7, 9, "Auth Flow");

    let pane_a = state.workspaces[0].tabs[0].layout.focus();
    let pane_b = state.workspaces[0].tabs[0]
        .split_pane(pane_a, crate::app::state::Direction::Horizontal)
        .expect("split");
    {
        let target = state.workspaces[0].tabs[0]
            .pane_mut(pane_a)
            .expect("pane_a");
        target.agent = Some(snap(AgentKind::Claude));
        target.set_agent_title_override(AgentKind::Claude, Some(bound_override("Auth Flow", 7, 9)));
    }
    state.workspaces[0].tabs[0]
        .pane_mut(pane_b)
        .expect("pane_b")
        .agent = Some(snap(AgentKind::Codex));
    state.workspaces[0].layout_dirty = false;

    // 绑定正在运行的 Pane B 到 (7, 9)：清除运行中 Pane A 的标题覆盖，但不改动其 agent 快照。
    open_and_commit_binding(
        &mut state,
        0,
        0,
        pane_b,
        AgentKind::Codex,
        7,
        9,
        "Auth Flow",
    );
    let pane_a_ref = state.pane_anywhere(pane_a).expect("pane_a");
    assert_eq!(pane_a_ref.terminal_agent_title, None);
    assert_eq!(pane_a_ref.agent, Some(snap(AgentKind::Claude)));
    assert!(state.workspaces[0].layout_dirty);

    // 对同一个窗格 Pane B 再次提交相同绑定，必须保留自身绑定。
    state.workspaces[0].layout_dirty = false;
    open_and_commit_binding(
        &mut state,
        0,
        0,
        pane_b,
        AgentKind::Codex,
        7,
        9,
        "Auth Flow",
    );
    assert_eq!(
        state
            .pane_anywhere(pane_b)
            .expect("pane_b")
            .terminal_agent_title,
        Some((AgentKind::Codex, bound_override("Auth Flow", 7, 9)))
    );
    assert!(state.workspaces[0].layout_dirty);
}

#[test]
fn find_agent_bound_to_prompt_scans_tabs_and_panes_in_order() {
    let mut state = AppState::demo();
    let pane0 = state.workspaces[0].tabs[0].layout.focus();
    state.workspaces[0].tabs[0]
        .pane_mut(pane0)
        .expect("pane0")
        .agent = Some(snap(AgentKind::Lx));

    crate::app::update::create_tab(&mut state);
    let left = state.workspaces[0].tabs[1].layout.focus();
    let right = state.workspaces[0].tabs[1]
        .split_pane(left, crate::app::state::Direction::Horizontal)
        .expect("split");
    {
        let right_pane = state.workspaces[0].tabs[1].pane_mut(right).expect("right");
        right_pane.agent = Some(snap(AgentKind::OpenCode));
        right_pane.set_agent_title_override(
            AgentKind::OpenCode,
            Some(bound_override("Deploy Plan", 7, 10)),
        );
    }

    assert_eq!(
        find_agent_bound_to_prompt(
            &state,
            0,
            AgentPromptRef {
                item_id: 7,
                page_id: PromptPageId::Saved(10),
            }
        ),
        Some((1, right, AgentKind::OpenCode))
    );
    assert_eq!(
        find_agent_bound_to_prompt(
            &state,
            0,
            AgentPromptRef {
                item_id: 7,
                page_id: PromptPageId::Saved(99),
            }
        ),
        None
    );
    assert_eq!(
        find_agent_bound_to_prompt(
            &state,
            99,
            AgentPromptRef {
                item_id: 7,
                page_id: PromptPageId::Saved(10),
            }
        ),
        None
    );
}

#[test]
fn unbind_agent_for_prompt_clears_all_matching_panes_and_ignores_temp_or_unsaved() {
    let mut state = AppState::demo();
    let prompt = AgentPromptRef {
        item_id: 7,
        page_id: PromptPageId::Saved(9),
    };
    let pane_a = state.workspaces[0].tabs[0].layout.focus();
    {
        let p = state.workspaces[0].tabs[0]
            .pane_mut(pane_a)
            .expect("pane_a");
        p.agent = Some(snap(AgentKind::Claude));
        p.set_agent_title_override(AgentKind::Claude, Some(bound_override("Auth Flow", 7, 9)));
    }
    let pane_b = crate::app::update::create_agent_tab(&mut state, 0, "codex").expect("pane_b");
    {
        let p = state.workspaces[0].tabs[1]
            .pane_mut(pane_b)
            .expect("pane_b");
        p.agent = Some(snap(AgentKind::Codex));
        p.terminal_agent_command = Some("codex".into());
        p.set_agent_title_override(AgentKind::Codex, Some(bound_override("Auth Flow", 7, 9)));
        p.agent = None;
        p.terminal_agent_exited = true;
    }
    state.workspaces[0].layout_dirty = false;

    assert!(!unbind_agent_for_prompt(
        &mut state,
        0,
        PromptEditing::Temp(1),
        PromptPageId::Saved(9)
    ));
    assert!(!unbind_agent_for_prompt(
        &mut state,
        0,
        PromptEditing::Item(7),
        PromptPageId::Temp(9)
    ));
    assert!(!state.workspaces[0].layout_dirty);

    assert!(unbind_agent_for_prompt(
        &mut state,
        0,
        PromptEditing::Item(7),
        prompt.page_id
    ));
    assert!(state.workspaces[0].layout_dirty);
    assert_eq!(
        state.pane_anywhere(pane_a).unwrap().terminal_agent_title,
        None
    );
    let pane_b_ref = state.pane_anywhere(pane_b).unwrap();
    assert_eq!(pane_b_ref.terminal_agent_title, None);
    assert!(!pane_b_ref.terminal_agent_exited);
    assert_eq!(pane_b_ref.terminal_agent_command, None);

    // 再次调用为纯 no-op。
    state.workspaces[0].layout_dirty = false;
    assert!(!unbind_agent_for_prompt(
        &mut state,
        0,
        PromptEditing::Item(7),
        prompt.page_id
    ));
    assert!(!state.workspaces[0].layout_dirty);
}

#[test]
fn open_bound_agent_for_prompt_handles_invalid_and_exited_targets() {
    let mut state = AppState::demo();
    let pane = state.workspaces[0].tabs[0].layout.focus();
    {
        let p = state.workspaces[0].tabs[0].pane_mut(pane).expect("pane");
        p.agent = Some(snap(AgentKind::Claude));
        p.terminal_agent_command = Some("claude".into());
        p.set_agent_title_override(AgentKind::Claude, Some(bound_override("Auth Flow", 7, 9)));
        p.agent = None;
        p.terminal_agent_exited = true;
    }
    crate::app::update::create_tab(&mut state);
    crate::app::update::create_workspace(&mut state);
    state.panes_collapsed = true;
    state.set_focus(FocusedContainer::Prompt);

    assert!(!open_bound_agent_for_prompt(
        &mut state,
        0,
        PromptEditing::Temp(1),
        PromptPageId::Saved(9)
    ));
    assert!(!open_bound_agent_for_prompt(
        &mut state,
        0,
        PromptEditing::Item(7),
        PromptPageId::Temp(9)
    ));
    assert!(!open_bound_agent_for_prompt(
        &mut state,
        0,
        PromptEditing::Item(7),
        PromptPageId::Saved(99)
    ));

    assert!(open_bound_agent_for_prompt(
        &mut state,
        0,
        PromptEditing::Item(7),
        PromptPageId::Saved(9)
    ));
    assert_eq!(state.active_workspace, 0);
    assert_eq!(state.workspaces[0].active_tab, 0);
    assert_eq!(state.workspaces[0].tabs[0].layout.focus(), pane);
    assert!(!state.panes_collapsed);
    assert_eq!(state.focused, FocusedContainer::Panes);
}

#[test]
fn pair_state_tracks_strict_sync_and_peer_worktrees() {
    use crate::app::state::AgentPromptPairState;

    let mut state = AppState::demo();
    let pane = state.workspaces[0].tabs[0].layout.focus();
    state.workspaces[0].tabs[0]
        .pane_mut(pane)
        .expect("pane")
        .agent = Some(snap(AgentKind::Claude));

    // 未绑定时左右均返回 None。
    assert_eq!(
        state.agent_prompt_pair_state(0, 0, pane, AgentKind::Claude),
        None
    );
    assert_eq!(state.prompt_agent_pair_state(), None);

    // 写入保存页并绑定。
    let item = PromptItem::single(7, None, "Auth", "Prompt body");
    state.workspaces[0]
        .prompt_panel
        .tree
        .replace(vec![], vec![item]);
    state.workspaces[0].tabs[0]
        .pane_mut(pane)
        .expect("pane")
        .set_agent_title_override(AgentKind::Claude, Some(bound_override("Auth", 7, 7)));

    // 右侧尚未打开该页：两端均为 Bound。
    assert_eq!(
        state.agent_prompt_pair_state(0, 0, pane, AgentKind::Claude),
        Some(AgentPromptPairState::Bound)
    );
    assert_eq!(state.prompt_agent_pair_state(), None);

    // 右侧打开绑定页：两端同时为 Synced。
    assert!(crate::app::update::open_prompt_page(
        &mut state,
        7,
        PromptPageId::Saved(7)
    ));
    assert_eq!(
        state.agent_prompt_pair_state(0, 0, pane, AgentKind::Claude),
        Some(AgentPromptPairState::Synced)
    );
    assert_eq!(
        state.prompt_agent_pair_state(),
        Some(AgentPromptPairState::Synced)
    );

    // 切到 Todo / 折叠右侧 / 切到 Pages / 切后台 Tab / 紧凑模式：退回 Bound。
    state.right_tab = crate::app::state::RightTab::Todo;
    assert_eq!(
        state.agent_prompt_pair_state(0, 0, pane, AgentKind::Claude),
        Some(AgentPromptPairState::Bound)
    );
    assert_eq!(
        state.prompt_agent_pair_state(),
        Some(AgentPromptPairState::Bound)
    );
    state.right_tab = crate::app::state::RightTab::Prompt;
    state.prompt_collapsed = true;
    assert_eq!(
        state.agent_prompt_pair_state(0, 0, pane, AgentKind::Claude),
        Some(AgentPromptPairState::Bound)
    );
    state.prompt_collapsed = false;
    state.workspaces[0].prompt_panel.mode = PromptMode::Pages;
    assert_eq!(
        state.agent_prompt_pair_state(0, 0, pane, AgentKind::Claude),
        Some(AgentPromptPairState::Bound)
    );
    assert_eq!(state.prompt_agent_pair_state(), None);
    state.workspaces[0].prompt_panel.mode = PromptMode::Editor;

    crate::app::update::create_tab(&mut state);
    assert_eq!(
        state.agent_prompt_pair_state(0, 0, pane, AgentKind::Claude),
        Some(AgentPromptPairState::Bound)
    );
    assert_eq!(
        state.prompt_agent_pair_state(),
        Some(AgentPromptPairState::Bound)
    );
    crate::app::update::switch_tab(&mut state, 0);
    state.panes_collapsed = true;
    assert_eq!(
        state.agent_prompt_pair_state(0, 0, pane, AgentKind::Claude),
        Some(AgentPromptPairState::Bound)
    );
    state.panes_collapsed = false;
    state.compact_restore = Some(crate::app::state::CompactRestore {
        sidebar_collapsed: false,
        prompt_collapsed: false,
        panes_collapsed: false,
    });
    assert_eq!(
        state.agent_prompt_pair_state(0, 0, pane, AgentKind::Claude),
        Some(AgentPromptPairState::Bound)
    );
    state.compact_restore = None;

    // 回到完全对齐：恢复 Synced。
    assert_eq!(
        state.agent_prompt_pair_state(0, 0, pane, AgentKind::Claude),
        Some(AgentPromptPairState::Synced)
    );
}

#[test]
fn sync_agent_with_prompt_activates_pane_and_opens_bound_page() {
    use crate::app::state::AgentPromptPairState;

    let mut state = AppState::demo();
    let first = state.workspaces[0].tabs[0].layout.focus();
    let second = state.workspaces[0].tabs[0]
        .split_pane(first, crate::app::state::Direction::Horizontal)
        .expect("split pane");
    {
        let p = state.workspaces[0].tabs[0].pane_mut(second).expect("pane");
        p.agent = Some(snap(AgentKind::Codex));
        p.set_agent_title_override(AgentKind::Codex, Some(bound_override("Auth", 7, 7)));
    }
    let item = PromptItem::single(7, None, "Auth", "Prompt body");
    state.workspaces[0]
        .prompt_panel
        .tree
        .replace(vec![], vec![item]);

    // 让另一个 tab、另一个窗格处于激活态，且主区/右侧均折叠。
    crate::app::update::create_tab(&mut state);
    state.panes_collapsed = true;
    state.prompt_collapsed = true;
    state.right_tab = crate::app::state::RightTab::Todo;

    let index = state
        .agent_entries()
        .iter()
        .position(|entry| entry.pane_id == second)
        .expect("agent entry");
    assert!(crate::app::update::sync_agent_with_prompt(
        &mut state, index
    ));

    assert!(!state.panes_collapsed);
    assert!(!state.prompt_collapsed);
    assert_eq!(state.workspaces[0].active_tab, 0);
    assert_eq!(state.workspaces[0].tabs[0].layout.focus(), second);
    assert_eq!(state.right_tab, crate::app::state::RightTab::Prompt);
    assert_eq!(state.focused, FocusedContainer::Prompt);
    assert_eq!(
        state.agent_prompt_pair_state(0, 0, second, AgentKind::Codex),
        Some(AgentPromptPairState::Synced)
    );
    assert_eq!(
        state.prompt_agent_pair_state(),
        Some(AgentPromptPairState::Synced)
    );
}

#[test]
fn pair_state_and_sync_work_across_peer_worktrees_and_isolate_other_repos() {
    use std::path::PathBuf;

    use crate::app::state::{AgentPromptPairState, WorkspaceGit};

    let git = |repo_root: &str, checkout_path: &str, is_linked: bool, branch: Option<&str>| {
        WorkspaceGit {
            repo_root: PathBuf::from(repo_root),
            checkout_path: PathBuf::from(checkout_path),
            is_linked,
            branch: branch.map(str::to_string),
            main_branch: Some("main".to_string()),
        }
    };

    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo-a"));
    state.workspaces[0].git = Some(git("/repo-a", "/repo-a", false, Some("main")));
    seed_saved_page_content(
        &mut state.workspaces[0].prompt_panel,
        7,
        9,
        "Auth",
        "Repo A body",
    );
    state.workspaces[0].prompt_panel.loaded = true;

    let mut peer = Workspace::single_terminal("peer".into(), Some(PathBuf::from("/repo-a-wt")));
    peer.git = Some(git("/repo-a", "/repo-a-wt", true, Some("feat")));
    let peer_pane = peer.tabs[0].layout.focus();
    peer.tabs[0].pane_mut(peer_pane).expect("pane").agent = Some(snap(AgentKind::Claude));
    peer.tabs[0]
        .pane_mut(peer_pane)
        .expect("pane")
        .set_agent_title_override(AgentKind::Claude, Some(bound_override("Auth", 7, 9)));
    state.workspaces.push(peer);

    let mut other_repo = Workspace::single_terminal("other".into(), Some(PathBuf::from("/repo-b")));
    other_repo.git = Some(git("/repo-b", "/repo-b", false, Some("main")));
    seed_saved_page_content(&mut other_repo.prompt_panel, 7, 9, "Auth", "Repo B body");
    other_repo.prompt_panel.loaded = true;
    state.workspaces.push(other_repo);

    // 1. 即使 ws 1（peer）自身尚未加载树，由于同仓 ws 0 已加载，ws 1 的绑定 Agent 仍显示 Bound。
    assert_eq!(
        state.agent_prompt_pair_state(1, 0, peer_pane, AgentKind::Claude),
        Some(AgentPromptPairState::Bound)
    );

    // 2. 在 ws 0 打开绑定页并把 Prompt 钉在 ws 0，同时活动工作区切到 peer（ws 1）：
    //    同仓 peer 作用域共享，左右两侧同时进入 Synced！
    assert!(crate::app::update::open_prompt_page(
        &mut state,
        7,
        PromptPageId::Saved(9)
    ));
    state.prompt_pinned = Some(0);
    crate::app::update::switch_workspace(&mut state, 1);
    assert_eq!(
        state.agent_prompt_pair_state(1, 0, peer_pane, AgentKind::Claude),
        Some(AgentPromptPairState::Synced)
    );
    assert_eq!(
        state.prompt_agent_pair_state(),
        Some(AgentPromptPairState::Synced)
    );

    // 3. 把 Prompt 钉到不同仓库 ws 2（同 item/page id）：严格隔离，两侧均为 Bound 而非 Synced。
    state.prompt_pinned = Some(2);
    assert!(crate::app::update::open_prompt_page(
        &mut state,
        7,
        PromptPageId::Saved(9)
    ));
    assert_eq!(
        state.agent_prompt_pair_state(1, 0, peer_pane, AgentKind::Claude),
        Some(AgentPromptPairState::Bound)
    );
    assert_eq!(state.prompt_agent_pair_state(), None);

    // 4. 在未钉住的情况下从 ws 0 打开绑定页并点击右侧 `[⇄]`（`sync_prompt_with_agent`）：
    //    自动切回绑定 Agent 所在的 peer ws 1、保留并同步打开该绑定页，使两侧进入 Synced！
    state.prompt_pinned = None;
    crate::app::update::switch_workspace(&mut state, 0);
    assert!(crate::app::update::open_prompt_page(
        &mut state,
        7,
        PromptPageId::Saved(9)
    ));
    assert_eq!(
        state.prompt_agent_pair_state(),
        Some(AgentPromptPairState::Bound)
    );
    assert!(sync_prompt_with_agent(&mut state));
    assert_eq!(state.active_workspace, 1);
    assert_eq!(state.workspaces[1].tabs[0].layout.focus(), peer_pane);
    assert_eq!(state.focused, FocusedContainer::Panes);
    assert_eq!(
        state.prompt_agent_pair_state(),
        Some(AgentPromptPairState::Synced)
    );
    assert_eq!(
        state.agent_prompt_pair_state(1, 0, peer_pane, AgentKind::Claude),
        Some(AgentPromptPairState::Synced)
    );

    // 5. 切回 ws 0 并打开同一页后执行 `unbind_agent_for_prompt`：跨 peer worktree 清除 ws 1 绑定。
    crate::app::update::switch_workspace(&mut state, 0);
    assert!(unbind_agent_for_prompt(
        &mut state,
        0,
        PromptEditing::Item(7),
        PromptPageId::Saved(9)
    ));
    assert_eq!(
        state.workspaces[1].tabs[0]
            .pane(peer_pane)
            .expect("pane")
            .terminal_agent_title,
        None
    );
    assert_eq!(state.prompt_agent_pair_state(), None);
}

#[test]
fn sync_agent_with_prompt_clears_compact_restore_collapsed_flags() {
    let mut state = AppState::demo();
    let pane = state.workspaces[0].tabs[0].layout.focus();
    state.workspaces[0].tabs[0]
        .pane_mut(pane)
        .expect("pane")
        .agent = Some(snap(AgentKind::Claude));
    state.workspaces[0].tabs[0]
        .pane_mut(pane)
        .expect("pane")
        .set_agent_title_override(AgentKind::Claude, Some(bound_override("Auth", 7, 9)));
    seed_saved_page_content(
        &mut state.workspaces[0].prompt_panel,
        7,
        9,
        "Auth",
        "Prompt body",
    );
    state.panes_collapsed = true;
    state.prompt_collapsed = true;
    state.compact_restore = Some(crate::app::state::CompactRestore {
        sidebar_collapsed: false,
        prompt_collapsed: true,
        panes_collapsed: true,
    });

    assert!(sync_agent_with_prompt(&mut state, 0));
    let restore = state.compact_restore.expect("compact restore kept");
    assert!(!restore.panes_collapsed);
    assert!(!restore.prompt_collapsed);
}

#[test]
fn agent_item_double_click_respects_window_and_identity() {
    use std::time::{Duration, Instant};

    let mut state = AppState::demo();
    let pane_a = PaneId::from_raw_for_test(10);
    let pane_b = PaneId::from_raw_for_test(11);
    let t0 = Instant::now();

    assert!(!agent_item_double_click(&mut state, pane_a, t0));
    assert!(agent_item_double_click(
        &mut state,
        pane_a,
        t0 + Duration::from_millis(400)
    ));
    // 双击命中后复位记录，第三次紧跟点击不得再误判为双击。
    assert!(!agent_item_double_click(
        &mut state,
        pane_a,
        t0 + Duration::from_millis(450)
    ));
    // 超过 400ms 窗口不触发双击。
    assert!(!agent_item_double_click(
        &mut state,
        pane_a,
        t0 + Duration::from_millis(851)
    ));
    // 不同 pane 或不同工作区不互判为双击。
    assert!(!agent_item_double_click(
        &mut state,
        pane_b,
        t0 + Duration::from_millis(900)
    ));
    state.active_workspace = 1;
    assert!(!agent_item_double_click(
        &mut state,
        pane_b,
        t0 + Duration::from_millis(950)
    ));
}
