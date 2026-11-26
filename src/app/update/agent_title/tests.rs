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

fn seed_bound_live_editor(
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
fn live_edit_debounces_300ms_and_syncs_without_touching_osc_or_effects() {
    let (mut state, pane, prompt) = seed_bound_live_editor(
        "&&& plan\n{title: Alpha}\nbody\n&&& plan --end",
        Some("Claude OSC"),
    );
    let t0 = Instant::now();
    // 把光标放到 `{title: Alpha}` 的 `Alpha` 末尾。
    let pos = state.prompt.text().find("Alpha").unwrap() + "Alpha".len();
    state.prompt.set_cursor_offset_for_test(pos);
    crate::app::update::apply_editor(
        &mut state,
        crate::app::actions::EditorCommand::InsertChar('2'),
    );
    let pending = state
        .agent_title_sync
        .expect("live edit must schedule debounce");
    assert_eq!(pending.workspace, 0);
    assert_eq!(pending.prompt, prompt);
    assert_eq!(
        crate::app::update::next_deadline(&state),
        Some(pending.due_at)
    );

    // 光标移动不得新设或重置已到期的防抖。
    let saved_due = pending.due_at;
    crate::app::update::apply_editor(&mut state, crate::app::actions::EditorCommand::Left);
    assert_eq!(state.agent_title_sync.map(|p| p.due_at), Some(saved_due));

    // 使用确定性基准时刻验证 299ms 前不触发、300ms 到期触发。
    schedule_agent_title_sync(&mut state, t0);
    assert_eq!(
        crate::app::update::next_deadline(&state),
        Some(t0 + AGENT_TITLE_SYNC_DELAY)
    );
    assert!(!crate::app::update::tick(
        &mut state,
        t0 + Duration::from_millis(299)
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("Alpha")
    );
    assert!(!state.workspaces[0].layout_dirty);

    state.effects.clear();
    assert!(crate::app::update::tick(
        &mut state,
        t0 + AGENT_TITLE_SYNC_DELAY
    ));
    assert_eq!(state.agent_title_sync, None);
    let p = state.pane_anywhere(pane).unwrap();
    assert_eq!(p.agent_display_title(AgentKind::Claude), Some("Alpha2"));
    assert_eq!(
        p.agent.as_ref().and_then(|s| s.title.as_deref()),
        Some("Claude OSC"),
        "不得修改 OSC 快照"
    );
    assert!(state.workspaces[0].layout_dirty);
    assert!(state.effects.is_empty(), "标题同步不得产生 Effect");
}

#[test]
fn continuous_typing_resets_300ms_trailing_edge_deadline() {
    let (mut state, pane, _) =
        seed_bound_live_editor("&&& plan\n{title: V1}\n&&& plan --end", None);
    let t0 = Instant::now();
    state
        .prompt
        .set_text("&&& plan\n{title: V2}\n&&& plan --end");
    schedule_agent_title_sync(&mut state, t0);

    // 200ms 时继续输入，尾沿重新顺延 300ms 到 t0 + 500ms。
    state
        .prompt
        .set_text("&&& plan\n{title: V3}\n&&& plan --end");
    schedule_agent_title_sync(&mut state, t0 + Duration::from_millis(200));
    assert_eq!(
        crate::app::update::next_deadline(&state),
        Some(t0 + Duration::from_millis(500))
    );

    assert!(!crate::app::update::tick(
        &mut state,
        t0 + Duration::from_millis(300)
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("V1")
    );
    assert!(!crate::app::update::tick(
        &mut state,
        t0 + Duration::from_millis(499)
    ));
    assert!(crate::app::update::tick(
        &mut state,
        t0 + Duration::from_millis(500)
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("V3")
    );
}

#[test]
fn clearing_title_falls_back_through_command_page_name_and_page_n() {
    let (mut state, pane, prompt) = seed_bound_live_editor(
        "&&& deploy_plan\n{title: Old Title}\nstep\n&&& deploy_plan --end",
        None,
    );
    let t0 = Instant::now();

    // 1. 清空 {title:} -> 回退模板命令名 `deploy_plan`。
    state
        .prompt
        .set_text("&&& deploy_plan\n{title: }\nstep\n&&& deploy_plan --end");
    schedule_agent_title_sync(&mut state, t0);
    assert!(crate::app::update::tick(
        &mut state,
        t0 + AGENT_TITLE_SYNC_DELAY
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("deploy_plan")
    );

    // 2. 移除模板块 -> 回退页名 `Custom Page`。
    state.prompt.set_text("plain text body");
    schedule_agent_title_sync(&mut state, t0);
    assert!(crate::app::update::tick(
        &mut state,
        t0 + AGENT_TITLE_SYNC_DELAY
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("Custom Page")
    );

    // 3. 页名为空且无模板块 -> 回退 `Page N`（第 2 页为 `Page 2`）。
    let page2 = PromptPage::saved_at(10, "   ", "plain body", 101);
    let page1 = PromptPage::saved_at(9, "First", "first", 100);
    let item = PromptItem {
        id: 7,
        folder_id: None,
        name: "Prompt".to_string(),
        active_page: PromptPageId::Saved(10),
        pages: vec![page1, page2],
    };
    state.workspaces[0]
        .prompt_panel
        .tree
        .replace(Vec::new(), vec![item]);
    state.prompt.set_text("plain body");
    let p2_ref = AgentPromptRef {
        item_id: 7,
        page_id: PromptPageId::Saved(10),
    };
    state.workspaces[0].tabs[0]
        .pane_mut(pane)
        .unwrap()
        .set_agent_title_override(
            AgentKind::Claude,
            Some(bound_override("Old", prompt.item_id, 10)),
        );
    schedule_agent_title_sync(&mut state, t0);
    assert!(crate::app::update::tick(
        &mut state,
        t0 + AGENT_TITLE_SYNC_DELAY
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("Page 2")
    );
    let _ = p2_ref;
}

#[test]
fn body_only_edit_does_not_mark_layout_dirty_or_redraw_on_tick() {
    let (mut state, pane, _) =
        seed_bound_live_editor("&&& plan\n{title: Stable}\nbody\n&&& plan --end", None);
    let t0 = Instant::now();
    state
        .prompt
        .set_text("&&& plan\n{title: Stable}\nbody edited\n&&& plan --end");
    schedule_agent_title_sync(&mut state, t0);
    state.workspaces[0].layout_dirty = false;
    state.effects.clear();

    assert!(!crate::app::update::tick(
        &mut state,
        t0 + AGENT_TITLE_SYNC_DELAY
    ));
    assert_eq!(state.agent_title_sync, None);
    assert!(!state.workspaces[0].layout_dirty);
    assert!(state.effects.is_empty());
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("Stable")
    );
}

#[test]
fn page_switch_manual_save_and_commit_flush_title_before_300ms() {
    // 1. 切页前立即 flush 并清除防抖。
    let mut state = AppState::demo();
    let p1 = PromptPage::saved_at(9, "P1", "&&& plan\n{title: Before}\n&&& plan --end", 100);
    let p2 = PromptPage::saved_at(10, "P2", "second page", 101);
    let item = PromptItem {
        id: 7,
        folder_id: None,
        name: "Prompt".to_string(),
        active_page: p1.id,
        pages: vec![p1, p2],
    };
    state.workspaces[0]
        .prompt_panel
        .tree
        .replace(Vec::new(), vec![item]);
    let pane = state.workspaces[0].tabs[0].layout.focus();
    {
        let p = state.workspaces[0].tabs[0].pane_mut(pane).unwrap();
        p.agent = Some(snap(AgentKind::Claude));
        p.set_agent_title_override(AgentKind::Claude, Some(bound_override("Before", 7, 9)));
    }
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, 7));
    state
        .prompt
        .set_text("&&& plan\n{title: FlushedOnSwitch}\n&&& plan --end");
    schedule_agent_title_sync(&mut state, Instant::now());
    assert!(state.agent_title_sync.is_some());

    assert!(crate::app::update::select_prompt_page(
        &mut state,
        PromptPageId::Saved(10)
    ));
    assert_eq!(state.agent_title_sync, None);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("FlushedOnSwitch")
    );

    // 2. 手动保存（Ctrl+S / 工具栏圆点）在 300ms 前立即 flush。
    let (mut state, pane, _) =
        seed_bound_live_editor("&&& plan\n{title: Initial}\n&&& plan --end", None);
    let pos = state.prompt.text().find("Initial").unwrap();
    state.prompt.set_cursor_offset_for_test(pos);
    crate::app::update::apply_editor(
        &mut state,
        crate::app::actions::EditorCommand::InsertText("New".into()),
    );
    assert!(state.agent_title_sync.is_some());
    crate::app::update::save_prompt_now(&mut state);
    assert_eq!(state.agent_title_sync, None);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("NewInitial")
    );

    // 3. 即使 `page.content == content && !pending` 命中早退路径，commit_editing_prompt 仍必须 flush。
    let (mut state, pane, _) =
        seed_bound_live_editor("&&& plan\n{title: AlreadyInPage}\n&&& plan --end", None);
    state.workspaces[0].tabs[0]
        .pane_mut(pane)
        .unwrap()
        .set_agent_title_override(AgentKind::Claude, Some(bound_override("StaleAgent", 7, 9)));
    schedule_agent_title_sync(&mut state, Instant::now());
    crate::app::update::commit_editing_prompt(&mut state);
    assert_eq!(state.agent_title_sync, None);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("AlreadyInPage")
    );
}

#[test]
fn cut_and_undo_redo_schedule_300ms_title_sync() {
    let (mut state, pane, _) =
        seed_bound_live_editor("&&& plan\n{title: CutMe}\nbody\n&&& plan --end", None);
    state.prompt.resize(80, 10);
    let (start, end) = state
        .prompt
        .cell_range_for_byte_span(
            state.prompt.text().find("CutMe").unwrap(),
            state.prompt.text().find("CutMe").unwrap() + "CutMe".len(),
        )
        .unwrap();
    state.selection = Some(crate::app::selection::Selection::programmatic_range(
        state.prompt.id(),
        start,
        end,
    ));
    let cut = crate::app::update::cut_prompt_selection(&mut state).expect("cut text");
    assert_eq!(cut, "CutMe");
    assert!(!state.prompt.text().contains("CutMe"));
    let due = state
        .agent_title_sync
        .expect("cut must schedule sync")
        .due_at;
    assert!(crate::app::update::tick(&mut state, due));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("plan")
    );

    // 工具栏撤销还原 `{title: CutMe}` 后再次调度并同步。
    assert!(crate::app::update::undo_prompt_editor(&mut state));
    let due = state
        .agent_title_sync
        .expect("undo must schedule sync")
        .due_at;
    assert!(crate::app::update::tick(&mut state, due));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("CutMe")
    );
}

#[test]
fn ai_title_completion_on_displayed_and_background_page_syncs_immediately() {
    // 1. 前台显示页完成 `/title`。
    let (mut state, pane, _) = seed_bound_live_editor(
        &format!(
            "&&& plan\n{{title: {}}}\nbody\n&&& plan --end",
            crate::ui::text::PROMPT_TITLE_GENERATING
        ),
        None,
    );
    schedule_agent_title_sync(&mut state, Instant::now());
    assert!(crate::app::update::on_prompt_block_title_generated(
        &mut state,
        0,
        0,
        PromptEditing::Item(7),
        PromptPageId::Saved(9),
        0,
        Some("BeforeGen"),
        Some("AI Display Title"),
    ));
    assert_eq!(state.agent_title_sync, None);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("AI Display Title")
    );

    // 2. 后台停泊页（切到其他工作区后）完成 `/title` 立即同步到工作区 0 的 Agent。
    let (mut state, pane, _) = seed_bound_live_editor(
        &format!(
            "&&& plan\n{{title: {}}}\nbody\n&&& plan --end",
            crate::ui::text::PROMPT_TITLE_GENERATING
        ),
        None,
    );
    crate::app::update::create_workspace(&mut state);
    assert_eq!(state.active_workspace, 1);
    state.workspaces[0].layout_dirty = false;

    assert!(crate::app::update::on_prompt_block_title_generated(
        &mut state,
        0,
        0,
        PromptEditing::Item(7),
        PromptPageId::Saved(9),
        0,
        Some("Old"),
        Some("AI Background Title"),
    ));
    assert!(state.workspaces[0].layout_dirty);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("AI Background Title")
    );

    // 3. `/title` 生成失败回滚时，同样立即恢复为原标题。
    state.workspaces[0].workspaces_test_set_generating_back();
    assert!(crate::app::update::on_prompt_block_title_generated(
        &mut state,
        0,
        0,
        PromptEditing::Item(7),
        PromptPageId::Saved(9),
        0,
        Some("Restored Title"),
        None,
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("Restored Title")
    );
}

trait WorkspaceTestExt {
    fn workspaces_test_set_generating_back(&mut self);
}

impl WorkspaceTestExt for Workspace {
    fn workspaces_test_set_generating_back(&mut self) {
        if let Some(page) = self
            .prompt_panel
            .tree
            .item_mut(7)
            .and_then(|item| item.page_mut(PromptPageId::Saved(9)))
        {
            page.content = format!(
                "&&& plan\n{{title: {}}}\nbody\n&&& plan --end",
                crate::ui::text::PROMPT_TITLE_GENERATING
            );
        }
    }
}

#[test]
fn apply_prompt_tree_syncs_all_bound_agent_titles_in_workspace() {
    let mut state = AppState::demo();
    let pane_a = state.workspaces[0].tabs[0].layout.focus();
    let pane_b = crate::app::update::create_agent_tab(&mut state, 0, "codex").expect("pane_b");
    {
        let p = state.workspaces[0].tabs[0].pane_mut(pane_a).unwrap();
        p.agent = Some(snap(AgentKind::Claude));
        p.set_agent_title_override(AgentKind::Claude, Some(bound_override("Old A", 7, 9)));
    }
    {
        let p = state.workspaces[0].tabs[1].pane_mut(pane_b).unwrap();
        p.agent = Some(snap(AgentKind::Codex));
        p.set_agent_title_override(
            AgentKind::Codex,
            Some(AgentTitleOverride::custom("Custom B")),
        );
    }
    state.workspaces[0].layout_dirty = false;

    let key = state.workspaces[0]
        .repo_key()
        .expect("repo key")
        .to_path_buf();
    let prompts = vec![crate::db::PromptRecord {
        id: 7,
        folder_id: None,
        name: "Prompt".into(),
        content: "&&& plan\n{title: Reloaded Title}\n&&& plan --end".into(),
        active_page_id: Some(9),
        pages: vec![crate::db::PromptPageRecord {
            id: 9,
            position: 0,
            name: "Page 1".into(),
            content: "&&& plan\n{title: Reloaded Title}\n&&& plan --end".into(),
            updated_at: 200,
            todo_binding: None,
        }],
    }];
    assert!(crate::app::update::apply_prompt_tree(
        &mut state,
        0,
        &key,
        Vec::new(),
        prompts
    ));
    assert!(state.workspaces[0].layout_dirty);
    assert_eq!(
        state
            .pane_anywhere(pane_a)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("Reloaded Title")
    );
    assert_eq!(
        state
            .pane_anywhere(pane_b)
            .unwrap()
            .agent_display_title(AgentKind::Codex),
        Some("Custom B")
    );
}

#[test]
fn paste_proposal_suppresses_scheduling_and_firing_until_resolved() {
    let (mut state, pane, _) =
        seed_bound_live_editor("&&& plan\n{title: Alpha}\n&&& plan --end", None);
    let t0 = Instant::now();

    // 1. 路径粘贴提案期间不得调度也不得触发旧定时器，且 next_deadline 不返回过期时间避免忙转。
    state
        .prompt
        .set_text("&&& plan\n{title: PendingEdit}\n&&& plan --end");
    schedule_agent_title_sync(&mut state, t0);
    let anchor = crate::app::prompt::PasteAnchor::at_cursor(state.prompt.cursor());
    let req = state.prompt.begin_paste_read(anchor);
    let cand = crate::app::prompt::PasteCandidate::external(
        std::path::PathBuf::from("/tmp/example.txt"),
        crate::app::prompt::PasteCandidateKind::File,
    );
    assert!(state.prompt.paste_stage(req, vec![cand]));
    assert!(state.prompt.paste_proposal_open());
    assert!(crate::app::update::next_deadline(&state).is_none());
    assert!(!crate::app::update::tick(
        &mut state,
        t0 + AGENT_TITLE_SYNC_DELAY
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("Alpha")
    );

    // 确认路径粘贴后恢复调度。
    crate::app::update::select_paste(&mut state, 1);
    assert!(!state.prompt.paste_proposal_open());
    let due = state
        .agent_title_sync
        .expect("paste confirm schedules sync")
        .due_at;
    assert!(crate::app::update::tick(&mut state, due));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("PendingEdit")
    );

    // 2. 长文本粘贴提案打开期间不调度占位；点击确认原文后调度并更新标题。
    state.prompt.set_text("");
    state.prompt.mark_saved();
    state.agent_title_sync = None;
    let anchor = crate::app::prompt::PasteAnchor::at_cursor(0);
    assert!(state.prompt.begin_text_paste(
        "&&& plan\n{title: PastedTitle}\nline 2\n&&& plan --end".into(),
        "&&& plan\n{title: PastedTitle}\nline 2\n&&& plan --end".into(),
        anchor,
    ));
    schedule_agent_title_sync(&mut state, t0);
    assert_eq!(state.agent_title_sync, None);
    assert!(crate::app::update::next_deadline(&state).is_none());

    // TextPastePanel index 3 is `Raw` (0=Text, 1=Code, 2=Log, 3=Raw).
    let raw_idx = state
        .prompt
        .text_paste_panel()
        .unwrap()
        .actions
        .iter()
        .position(|a| *a == crate::app::paste::TextPasteAction::Raw)
        .unwrap();
    crate::app::update::select_paste(&mut state, raw_idx);
    let due = state
        .agent_title_sync
        .expect("confirming text paste must schedule sync")
        .due_at;
    assert!(crate::app::update::tick(&mut state, due));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("PastedTitle")
    );
}

#[test]
fn unbinding_or_removing_agent_title_clears_pending_sync() {
    let (mut state, pane, prompt) =
        seed_bound_live_editor("&&& plan\n{title: Alpha}\n&&& plan --end", None);
    let t0 = Instant::now();
    state
        .prompt
        .set_text("&&& plan\n{title: Beta}\n&&& plan --end");
    schedule_agent_title_sync(&mut state, t0);
    assert!(state.agent_title_sync.is_some());

    assert!(unbind_agent_for_prompt(
        &mut state,
        0,
        PromptEditing::Item(prompt.item_id),
        prompt.page_id
    ));
    assert_eq!(state.agent_title_sync, None);
    assert!(crate::app::update::next_deadline(&state).is_none());

    // 重新绑定并调度后，通过 remove_agent_title 同样清除挂起定时器。
    state.workspaces[0].tabs[0]
        .pane_mut(pane)
        .unwrap()
        .set_agent_title_override(AgentKind::Claude, Some(bound_override("Alpha", 7, 9)));
    schedule_agent_title_sync(&mut state, t0);
    assert!(state.agent_title_sync.is_some());
    remove_agent_title(&mut state, 0, 0, pane, AgentKind::Claude);
    assert_eq!(state.agent_title_sync, None);
}

#[test]
fn workspace_close_and_reorder_keep_pending_agent_title_sync_index_valid() {
    let (mut state, pane, prompt) =
        seed_bound_live_editor("&&& plan\n{title: Alpha}\n&&& plan --end", None);
    state
        .workspaces
        .push(Workspace::single_terminal("ws-1".into(), None));
    state.active_workspace = 1;
    state.prompt_pinned = Some(0);
    // 在被钉住的工作区 0 实时缓冲中更新标题并调度待同步。
    let t0 = Instant::now();
    state
        .prompt
        .set_text("&&& plan\n{title: MovedTitle}\n&&& plan --end");
    state.agent_title_sync = Some(AgentTitleSyncPending {
        workspace: 0,
        prompt,
        due_at: t0 + AGENT_TITLE_SYNC_DELAY,
    });
    // 重排工作区顺序 0 <-> 1：挂起同步的 workspace 下标随工作区迁移。
    state.workspace_drag = Some(0);
    assert!(crate::app::update::drag_workspace_to(&mut state, 1));
    crate::app::update::end_workspace_drag(&mut state);
    assert_eq!(state.agent_title_sync.map(|p| p.workspace), Some(1));
    assert_eq!(state.prompt_pinned, Some(1));

    // 关闭无关工作区 0（剩余原工作区前移回 0）：挂起同步下移到 0，到期正常刷新。
    crate::app::update::close_workspace(&mut state, 0);
    assert_eq!(state.agent_title_sync.map(|p| p.workspace), Some(0));
    assert!(crate::app::update::tick(
        &mut state,
        t0 + AGENT_TITLE_SYNC_DELAY
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .agent_display_title(AgentKind::Claude),
        Some("MovedTitle")
    );
}
