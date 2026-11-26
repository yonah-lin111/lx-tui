//! Agent 标题 1:1 绑定、反查、跳转与解绑单元测试。

use super::*;
use crate::app::overlay::{AgentTitleDialog, Overlay, TextInput};
use crate::app::prompt::{PromptItem, PromptPage, PromptPanel, PromptTree};
use crate::app::state::{FocusedContainer, Workspace};
use crate::detect::{AgentState, PaneAgentSnapshot};

fn snap(kind: AgentKind) -> PaneAgentSnapshot {
    PaneAgentSnapshot {
        kind,
        state: AgentState::Idle,
        title: None,
    }
}

fn bound_override(text: &str, item_id: i64, page_id: i64) -> AgentTitleOverride {
    AgentTitleOverride {
        text: text.to_string(),
        prompt: Some(AgentPromptRef {
            item_id,
            page_id: PromptPageId::Saved(page_id),
        }),
    }
}

fn seed_saved_page(panel: &mut PromptPanel, item_id: i64, page_id: i64, title: &str) {
    let page = PromptPage::saved_at(page_id, title, format!("{{title: {title}}}"), 100);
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
        .agent = Some(snap(AgentKind::Pi));
    state.workspaces[0].layout_dirty = false;

    // 绑定正在运行的 Pane B 到 (7, 9)：清除运行中 Pane A 的标题覆盖，但不改动其 agent 快照。
    open_and_commit_binding(&mut state, 0, 0, pane_b, AgentKind::Pi, 7, 9, "Auth Flow");
    let pane_a_ref = state.pane_anywhere(pane_a).expect("pane_a");
    assert_eq!(pane_a_ref.terminal_agent_title, None);
    assert_eq!(pane_a_ref.agent, Some(snap(AgentKind::Claude)));
    assert!(state.workspaces[0].layout_dirty);

    // 对同一个窗格 Pane B 再次提交相同绑定，必须保留自身绑定。
    state.workspaces[0].layout_dirty = false;
    open_and_commit_binding(&mut state, 0, 0, pane_b, AgentKind::Pi, 7, 9, "Auth Flow");
    assert_eq!(
        state
            .pane_anywhere(pane_b)
            .expect("pane_b")
            .terminal_agent_title,
        Some((AgentKind::Pi, bound_override("Auth Flow", 7, 9)))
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
        right_pane.agent = Some(snap(AgentKind::Gemini));
        right_pane.set_agent_title_override(
            AgentKind::Gemini,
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
        Some((1, right, AgentKind::Gemini))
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
