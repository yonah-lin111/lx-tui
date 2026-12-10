use super::test_support::*;
use super::*;

use crate::app::overlay::{MenuCommand, OverlayTarget};
use crate::app::prompt::{PromptEditing, PromptItem, PromptPage, PromptPageId, PromptTree};
use crate::app::state::{
    AgentPromptRef, AgentTitleOverride, FocusedContainer, RightTab, SidebarAgentEntry,
};
use crate::detect::{AgentKind, AgentState};
use crate::event::session::Geometry;
use crate::tiling::PaneId;

/// 两个窗格分别运行 lx 与 Claude 终端 Agent；条目顺序固定为 `[lx, claude]`。
fn dual_agent_state() -> (AppState, Config, Geometry, PaneId) {
    let mut state = demo_terminal();
    let pane = mount_agent(&mut state, AgentKind::Lx, AgentState::Working);
    state
        .active_tab_mut()
        .split_pane(pane, ratatui::layout::Direction::Horizontal)
        .expect("split succeeds");
    mount_agent(&mut state, AgentKind::Claude, AgentState::Working);
    let config = desktop_config();
    let geo = geometry(&state, &config, Rect::new(0, 0, 100, 24));
    (state, config, geo, pane)
}

/// 侧栏 Agents 分区矩形。
fn agents_section(geo: &Geometry, state: &AppState) -> Rect {
    ui::layout::sidebar_sections(geo.view.left_panel, state.agents_collapsed)
        .expect("sections are visible")
        .agents
}

/// 投递一次鼠标事件并返回是否置脏。
fn send_mouse(
    state: &mut AppState,
    geo: &Geometry,
    config: &Config,
    kind: MouseEventKind,
    column: u16,
    row: u16,
) -> bool {
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_terminal_event(
        mouse(kind, column, row),
        state,
        &mut sessions,
        geo,
        config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    dirty
}

/// 断言当前菜单精确指向给定 Agent 条目，命令与锚点符合预期。
fn assert_agent_menu(
    state: &AppState,
    entry: SidebarAgentEntry,
    anchor: (u16, u16),
    commands: &[MenuCommand],
) {
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("agent menu overlay expected");
    };
    assert_eq!(
        menu.target,
        OverlayTarget::Agent {
            workspace: 0,
            tab: entry.tab_index,
            pane: entry.pane_id,
            kind: entry.kind,
            bound: state.agent_title_has_binding(entry.pane_id, entry.kind),
        },
        "右键 Agents 条目必须命中 Agent 目标，不得误开工作区/Tab/Pane 菜单"
    );
    assert_eq!(menu.anchor, anchor);
    assert_eq!(menu.commands.as_slice(), commands);
    assert!(!menu.confirming, "菜单打开时不处于确认态");
}

#[test]
fn right_click_agent_first_row_opens_agent_menu() {
    let (mut state, config, geo, pane) = dual_agent_state();
    let agents = agents_section(&geo, &state);
    let expected = state.agent_entries()[0];
    assert_eq!(expected.pane_id, pane);
    assert_eq!(expected.kind, AgentKind::Lx);
    let anchor = (agents.x + 1, agents.y);

    let dirty = send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Down(MouseButton::Right),
        anchor.0,
        anchor.1,
    );

    assert!(dirty);
    assert_agent_menu(
        &state,
        expected,
        anchor,
        &[
            MenuCommand::EditAgentTitle,
            MenuCommand::BindAgentSession,
            MenuCommand::RestartAgent,
            MenuCommand::CloseAgent,
        ],
    );
}

#[test]
fn right_click_agent_second_row_opens_same_agent_menu() {
    let (mut state, config, geo, _pane) = dual_agent_state();
    let agents = agents_section(&geo, &state);
    let expected = state.agent_entries()[0];
    let anchor = (agents.x + 1, agents.y + 1);

    let dirty = send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Down(MouseButton::Right),
        anchor.0,
        anchor.1,
    );

    assert!(dirty);
    assert_agent_menu(
        &state,
        expected,
        anchor,
        &[
            MenuCommand::EditAgentTitle,
            MenuCommand::BindAgentSession,
            MenuCommand::RestartAgent,
            MenuCommand::CloseAgent,
        ],
    );
}

#[test]
fn right_click_terminal_agent_opens_agent_menu_not_pane_menu() {
    let (mut state, config, geo, _pane) = dual_agent_state();
    let agents = agents_section(&geo, &state);
    let expected = state.agent_entries()[1];
    assert_eq!(expected.kind, AgentKind::Claude);
    let anchor = (agents.x + 1, agents.y + 2);

    let dirty = send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Down(MouseButton::Right),
        anchor.0,
        anchor.1,
    );

    assert!(dirty);
    assert_agent_menu(
        &state,
        expected,
        anchor,
        &[
            MenuCommand::EditAgentTitle,
            MenuCommand::BindAgentSession,
            MenuCommand::RestartAgent,
            MenuCommand::CloseAgent,
        ],
    );
    assert_eq!(state.active_workspace, 0);
    assert_eq!(state.active_workspace().active_tab, 0);
}

#[test]
fn terminal_agent_in_sole_pane_offers_edit_title_and_close() {
    let mut state = demo_terminal();
    let pane = mount_agent(&mut state, AgentKind::Codex, AgentState::Idle);
    let config = desktop_config();
    let geo = geometry(&state, &config, Rect::new(0, 0, 100, 24));
    let agents = agents_section(&geo, &state);
    let expected = state.agent_entries()[0];
    assert_eq!(state.active_tab().layout.pane_ids(), vec![pane]);
    let anchor = (agents.x + 1, agents.y);

    let dirty = send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Down(MouseButton::Right),
        anchor.0,
        anchor.1,
    );

    assert!(dirty);
    assert_agent_menu(
        &state,
        expected,
        anchor,
        &[
            MenuCommand::EditAgentTitle,
            MenuCommand::BindAgentSession,
            MenuCommand::RestartAgent,
            MenuCommand::CloseAgent,
        ],
    );
}

#[test]
fn clicking_each_agent_row_focuses_its_pane() {
    let (mut state, config, geo, pane) = dual_agent_state();
    let agents = agents_section(&geo, &state);
    let other = state.agent_entries()[1].pane_id;
    let (column, top) = (agents.x + 1, agents.y);

    // 条目 0 第一行：聚焦 lx 窗格。
    send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Down(MouseButton::Left),
        column,
        top,
    );
    assert_eq!(state.active_tab().layout.focus(), pane);
    assert_eq!(view_of(&state, pane), PaneView::Terminal);

    // 条目 0 第二行（标题行）：同一条目。
    send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Down(MouseButton::Left),
        column,
        top + 1,
    );
    assert_eq!(state.active_tab().layout.focus(), pane);

    // 条目 1 第一行与第二行：都聚焦 Claude 窗格。
    for offset in [2, 3] {
        send_mouse(
            &mut state,
            &geo,
            &config,
            MouseEventKind::Down(MouseButton::Left),
            column,
            top + offset,
        );
        assert_eq!(state.active_tab().layout.focus(), other);
        assert_eq!(view_of(&state, other), PaneView::Terminal);
    }
    assert!(!state.prompt_focused());
}

#[test]
fn wheel_scroll_then_hover_and_right_click_use_new_row_offset() {
    let mut state = demo_terminal();
    create_agent_tabs(&mut state, 20);
    let config = desktop_config();
    let geo = geometry(&state, &config, Rect::new(0, 0, 100, 24));
    let agents = agents_section(&geo, &state);

    let dirty = send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::ScrollDown,
        agents.x,
        agents.y,
    );
    assert!(dirty);
    assert_eq!(state.agent_scroll, 3);
    assert_eq!(state.agent_hover, Some(3), "滚动后按新偏移重算悬停");

    // 第二可见条目的第二行：新偏移下应命中索引 4。
    let row = agents.y + 3;
    send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Moved,
        agents.x + 1,
        row,
    );
    assert_eq!(state.agent_hover, Some(4));

    // 同一坐标右键也应命中索引 4 的条目。
    let expected = state.agent_entries()[4];
    let anchor = (agents.x + 1, row);
    let dirty = send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Down(MouseButton::Right),
        anchor.0,
        anchor.1,
    );
    assert!(dirty);
    assert_agent_menu(
        &state,
        expected,
        anchor,
        &[
            MenuCommand::EditAgentTitle,
            MenuCommand::BindAgentSession,
            MenuCommand::RestartAgent,
            MenuCommand::CloseAgent,
        ],
    );
}

// ===== Agents 标题弹窗与 Open prompt（鼠标路径） =====

/// 已入库页种子：`(page_id, page_title, content, updated_at)`；Recent 按时间倒序。
type SeededPage = (i64, &'static str, &'static str, i64);

/// 带 lx 终端 Agent、Recent 页与几何的标题弹窗测试场景。
struct TitleFixture {
    state: AppState,
    config: Config,
    geo: Geometry,
    pane: PaneId,
    index: usize,
    kind: AgentKind,
}

fn seed_recent_pages(state: &mut AppState, pages: &[SeededPage]) {
    let pages: Vec<PromptPage> = pages
        .iter()
        .map(|(id, title, content, updated_at)| {
            PromptPage::saved_at(*id, *title, *content, *updated_at)
        })
        .collect();
    let item = PromptItem {
        id: 7,
        folder_id: None,
        name: "Backend Prompt".to_string(),
        active_page: pages[0].id,
        pages,
    };
    let panel = &mut state.active_workspace_mut().prompt_panel;
    panel.tree = PromptTree::new();
    panel.tree.replace(Vec::new(), vec![item]);
}

fn title_fixture(pages: &[SeededPage]) -> TitleFixture {
    let mut state = demo_terminal();
    let pane = mount_agent(&mut state, AgentKind::Lx, AgentState::Idle);
    seed_recent_pages(&mut state, pages);
    let config = desktop_config();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let index = state
        .agent_entries()
        .iter()
        .position(|entry| entry.pane_id == pane && entry.kind == AgentKind::Lx)
        .expect("lx agent entry");
    let kind = state.agent_entries()[index].kind;
    TitleFixture {
        state,
        config,
        geo,
        pane,
        index,
        kind,
    }
}

fn set_override(fixture: &mut TitleFixture, title: AgentTitleOverride) {
    fixture
        .state
        .pane_mut_anywhere(fixture.pane)
        .expect("pane")
        .set_agent_title_override(fixture.kind, Some(title));
}

fn bound_title(text: &str, page_id: i64) -> AgentTitleOverride {
    AgentTitleOverride {
        text: text.to_string(),
        prompt: Some(AgentPromptRef {
            item_id: 7,
            page_id: PromptPageId::Saved(page_id),
        }),
    }
}

/// 在真实 Agents 分区坐标右键目标条目；返回锚点。
fn right_click_agent(fixture: &mut TitleFixture) -> (u16, u16) {
    let agents = agents_section(&fixture.geo, &fixture.state);
    let anchor = (agents.x + 1, agents.y + fixture.index as u16 * 2);
    let dirty = send_mouse(
        &mut fixture.state,
        &fixture.geo,
        &fixture.config,
        MouseEventKind::Down(MouseButton::Right),
        anchor.0,
        anchor.1,
    );
    assert!(dirty);
    anchor
}

fn menu_commands(state: &AppState) -> Vec<MenuCommand> {
    match state.overlay.as_ref() {
        Some(Overlay::Menu(menu)) => menu.commands.clone(),
        _ => panic!("expected menu overlay"),
    }
}

/// 用菜单真实几何坐标左键点击指定命令。
fn click_menu_command(fixture: &mut TitleFixture, command: MenuCommand) {
    let item = {
        let Some(Overlay::Menu(menu)) = fixture.state.overlay.as_ref() else {
            panic!("expected menu overlay");
        };
        let layout = ui::overlay::menu_layout(&fixture.state, fixture.geo.screen, menu);
        let index = menu
            .commands
            .iter()
            .position(|candidate| *candidate == command)
            .expect("menu command offered");
        layout.item_rects[index]
    };
    let dirty = send_mouse(
        &mut fixture.state,
        &fixture.geo,
        &fixture.config,
        MouseEventKind::Down(MouseButton::Left),
        item.x + 1,
        item.y,
    );
    assert!(dirty);
}

fn open_title_dialog(fixture: &mut TitleFixture) {
    right_click_agent(fixture);
    click_menu_command(fixture, MenuCommand::EditAgentTitle);
    assert!(
        matches!(fixture.state.overlay, Some(Overlay::AgentTitle(_))),
        "Edit title 激活后必须打开标题弹窗"
    );
}

fn title_shell(fixture: &TitleFixture) -> ui::widgets::modal::ModalShell {
    let Some(Overlay::AgentTitle(dialog)) = fixture.state.overlay.as_ref() else {
        panic!("expected agent title dialog");
    };
    ui::overlay::agent_title_shell(fixture.geo.screen, dialog.rows.len()).expect("title shell")
}

/// 扫描弹窗内容区，取命中指定 Recent 行的真实屏幕坐标。
fn row_point(fixture: &TitleFixture, index: usize) -> (u16, u16) {
    let shell = title_shell(fixture);
    let Some(Overlay::AgentTitle(dialog)) = fixture.state.overlay.as_ref() else {
        panic!("expected agent title dialog");
    };
    for row in shell.inner.y..shell.inner.bottom() {
        for column in shell.inner.x..shell.inner.right() {
            if ui::overlay::agent_title_row_at(&shell, dialog, column, row) == Some(index) {
                return (column, row);
            }
        }
    }
    panic!("recent row {index} not hit");
}

/// 扫描弹窗按钮行，取指定按钮的真实屏幕坐标。
fn button_point(fixture: &TitleFixture, button: ui::overlay::AgentTitleButton) -> (u16, u16) {
    let shell = title_shell(fixture);
    for row in shell.inner.y..shell.inner.bottom() {
        for column in shell.inner.x..shell.inner.right() {
            if ui::overlay::agent_title_button_at(&shell, column, row) == Some(button) {
                return (column, row);
            }
        }
    }
    panic!("title button {button:?} not hit");
}

fn click_at(fixture: &mut TitleFixture, point: (u16, u16)) -> bool {
    send_mouse(
        &mut fixture.state,
        &fixture.geo,
        &fixture.config,
        MouseEventKind::Down(MouseButton::Left),
        point.0,
        point.1,
    )
}

fn dialog(fixture: &TitleFixture) -> &crate::app::overlay::AgentTitleDialog {
    match fixture.state.overlay.as_ref() {
        Some(Overlay::AgentTitle(dialog)) => dialog,
        _ => panic!("expected agent title dialog"),
    }
}

#[test]
fn right_click_edit_title_opens_dialog_with_prefilled_title_and_recent_rows() {
    let mut fixture = title_fixture(&[(9, "Auth Flow", "Auth content", 100)]);
    set_override(&mut fixture, AgentTitleOverride::custom("Manual title"));

    open_title_dialog(&mut fixture);

    let dialog = dialog(&fixture);
    assert_eq!(
        (dialog.workspace, dialog.tab, dialog.pane, dialog.kind),
        (0, 0, fixture.pane, fixture.kind)
    );
    assert_eq!(dialog.input.text(), "Manual title");
    assert_eq!(dialog.binding, None);
    assert_eq!(dialog.selected, None);
    assert_eq!(dialog.rows.len(), 1);
    assert_eq!(dialog.rows[0].item_id, 7);
    assert_eq!(dialog.rows[0].page_title, "Auth Flow");
    assert_eq!(dialog.rows[0].prompt_name, "Backend Prompt");
}

#[test]
fn clicking_recent_rows_fills_title_and_binds_page() {
    // 三条页保证弹窗高度可容纳两行可见 Recent 条目。
    let mut fixture = title_fixture(&[
        (9, "Auth Flow", "Auth content", 100),
        (10, "Deploy Plan", "Deploy content", 200),
        (11, "Hotfix", "Hotfix content", 50),
    ]);
    open_title_dialog(&mut fixture);

    let first = row_point(&fixture, 0);
    assert!(click_at(&mut fixture, first));
    {
        let dialog = dialog(&fixture);
        assert_eq!(dialog.input.text(), "Deploy Plan");
        assert_eq!(dialog.selected, Some(0));
        assert_eq!(
            dialog.binding,
            Some(AgentPromptRef {
                item_id: 7,
                page_id: PromptPageId::Saved(10),
            })
        );
    }

    let second = row_point(&fixture, 1);
    assert!(click_at(&mut fixture, second));
    let dialog = dialog(&fixture);
    assert_eq!(dialog.input.text(), "Auth Flow");
    assert_eq!(dialog.selected, Some(1));
    assert_eq!(
        dialog.binding,
        Some(AgentPromptRef {
            item_id: 7,
            page_id: PromptPageId::Saved(9),
        })
    );
    assert!(
        matches!(fixture.state.overlay, Some(Overlay::AgentTitle(_))),
        "点选 Recent 行只回填输入，不关闭弹窗"
    );
}

#[test]
fn save_commits_title_and_menu_offers_open_prompt() {
    let mut fixture = title_fixture(&[
        (9, "Auth Flow", "Auth content", 100),
        (10, "Deploy Plan", "Deploy content", 200),
        (11, "Hotfix", "Hotfix content", 50),
    ]);
    open_title_dialog(&mut fixture);
    let first = row_point(&fixture, 0);
    assert!(click_at(&mut fixture, first));

    let save = button_point(&fixture, ui::overlay::AgentTitleButton::Save);
    assert!(click_at(&mut fixture, save));

    assert!(fixture.state.overlay.is_none());
    let target = fixture.state.pane_anywhere(fixture.pane).expect("pane");
    let title = target
        .agent_title_override(fixture.kind)
        .expect("committed title");
    assert_eq!(title.text, "Deploy Plan");
    assert_eq!(
        title.prompt,
        Some(AgentPromptRef {
            item_id: 7,
            page_id: PromptPageId::Saved(10),
        })
    );
    assert_eq!(
        target.agent_display_title(fixture.kind),
        Some("Deploy Plan")
    );

    let anchor = right_click_agent(&mut fixture);
    let entry = fixture.state.agent_entries()[fixture.index];
    assert_agent_menu(
        &fixture.state,
        entry,
        anchor,
        &[
            MenuCommand::SyncBoundPrompt,
            MenuCommand::EditAgentTitle,
            MenuCommand::RemoveAgentTitle,
            MenuCommand::BindAgentSession,
            MenuCommand::RestartAgent,
            MenuCommand::CloseAgent,
        ],
    );
}

#[test]
fn clear_then_save_removes_title_override_and_binding() {
    let mut fixture = title_fixture(&[
        (9, "Auth Flow", "Auth content", 100),
        (10, "Deploy Plan", "Deploy content", 200),
    ]);
    set_override(&mut fixture, bound_title("Auth Flow", 9));
    open_title_dialog(&mut fixture);
    assert_eq!(dialog(&fixture).input.text(), "Auth Flow");

    let clear = button_point(&fixture, ui::overlay::AgentTitleButton::Clear);
    assert!(click_at(&mut fixture, clear));
    {
        let dialog = dialog(&fixture);
        assert_eq!(dialog.input.text(), "");
        assert_eq!(dialog.binding, None);
        assert_eq!(dialog.selected, None);
    }

    let save = button_point(&fixture, ui::overlay::AgentTitleButton::Save);
    assert!(click_at(&mut fixture, save));

    assert!(fixture.state.overlay.is_none());
    let target = fixture.state.pane_anywhere(fixture.pane).expect("pane");
    assert_eq!(target.agent_title_override(fixture.kind), None);
    assert_eq!(
        target.agent_display_title(fixture.kind),
        None,
        "空标题必须回落到 UI 的 (no title) 展示"
    );
}

#[test]
fn outside_click_dismisses_title_dialog_without_committing() {
    let mut fixture = title_fixture(&[(9, "Auth Flow", "Auth content", 100)]);
    set_override(&mut fixture, AgentTitleOverride::custom("Manual title"));
    open_title_dialog(&mut fixture);

    assert!(click_at(&mut fixture, (0, 0)));

    assert!(fixture.state.overlay.is_none());
    let target = fixture.state.pane_anywhere(fixture.pane).expect("pane");
    let title = target
        .agent_title_override(fixture.kind)
        .expect("title unchanged");
    assert_eq!(title.text, "Manual title");
    assert_eq!(title.prompt, None);
}

#[test]
fn sync_prompt_menu_item_syncs_pane_and_opens_bound_page_end_to_end() {
    use crate::app::state::AgentPromptPairState;

    let mut fixture = title_fixture(&[(9, "Auth Flow", "Auth content", 100)]);
    let bound_pane = fixture.pane;
    let kind = fixture.kind;
    set_override(&mut fixture, bound_title("Auth Flow", 9));

    update::create_tab(&mut fixture.state);
    assert_eq!(fixture.state.active_workspace().active_tab, 1);

    right_click_agent(&mut fixture);
    assert_eq!(
        menu_commands(&fixture.state),
        vec![
            MenuCommand::SyncBoundPrompt,
            MenuCommand::EditAgentTitle,
            MenuCommand::RemoveAgentTitle,
            MenuCommand::BindAgentSession,
            MenuCommand::RestartAgent,
            MenuCommand::CloseAgent,
        ]
    );

    click_menu_command(&mut fixture, MenuCommand::SyncBoundPrompt);

    assert!(fixture.state.overlay.is_none());
    assert_eq!(fixture.state.active_workspace().active_tab, 0);
    assert_eq!(fixture.state.active_tab().layout.focus(), bound_pane);
    let panel = &fixture.state.prompt_owner().prompt_panel;
    assert_eq!(panel.editing, Some(PromptEditing::Item(7)));
    assert_eq!(
        panel.tree.item(7).map(|item| item.active_page),
        Some(PromptPageId::Saved(9))
    );
    assert_eq!(fixture.state.prompt.text(), "Auth content");
    assert_eq!(fixture.state.right_tab, RightTab::Prompt);
    assert_eq!(fixture.state.focused, FocusedContainer::Prompt);
    assert_eq!(
        fixture
            .state
            .agent_prompt_pair_state(0, 0, bound_pane, kind),
        Some(AgentPromptPairState::Synced)
    );
}

#[test]
fn unbind_recent_menu_item_clears_title_and_binding() {
    let mut fixture = title_fixture(&[(9, "Auth Flow", "Auth content", 100)]);
    set_override(&mut fixture, bound_title("Auth Flow", 9));

    right_click_agent(&mut fixture);
    assert_eq!(
        menu_commands(&fixture.state),
        vec![
            MenuCommand::SyncBoundPrompt,
            MenuCommand::EditAgentTitle,
            MenuCommand::RemoveAgentTitle,
            MenuCommand::BindAgentSession,
            MenuCommand::RestartAgent,
            MenuCommand::CloseAgent,
        ]
    );

    click_menu_command(&mut fixture, MenuCommand::RemoveAgentTitle);

    let Some(Overlay::Menu(menu)) = fixture.state.overlay.as_ref() else {
        panic!("first unbind click must keep the menu open");
    };
    assert!(menu.confirming, "第一次点击只进入行内确认态");
    assert!(
        fixture
            .state
            .pane_anywhere(fixture.pane)
            .and_then(|target| target.agent_title_override(fixture.kind))
            .is_some(),
        "第一次点击不得解绑"
    );

    click_menu_command(&mut fixture, MenuCommand::RemoveAgentTitle);

    assert!(fixture.state.overlay.is_none());
    let target = fixture.state.pane_anywhere(fixture.pane).expect("pane");
    assert_eq!(target.agent_title_override(fixture.kind), None);
    assert_eq!(
        target.agent_display_title(fixture.kind),
        None,
        "解绑后第二行回到 (no title)"
    );

    let entry = fixture.state.agent_entries()[fixture.index];
    let anchor = right_click_agent(&mut fixture);
    assert_agent_menu(
        &fixture.state,
        entry,
        anchor,
        &[
            MenuCommand::EditAgentTitle,
            MenuCommand::BindAgentSession,
            MenuCommand::RestartAgent,
            MenuCommand::CloseAgent,
        ],
    );
}

/// New agent 场景：终端视图、注入的安装列表与固定屏幕几何。
fn new_agent_state() -> (AppState, Config, Geometry) {
    let mut state = demo_terminal();
    state.installed_agents = vec![
        crate::detect::InstalledAgent {
            kind: AgentKind::Claude,
            command: "claude".to_string(),
        },
        crate::detect::InstalledAgent {
            kind: AgentKind::OpenCode,
            command: "opencode2".to_string(),
        },
    ];
    let config = desktop_config();
    let geo = geometry(&state, &config, Rect::new(0, 0, 100, 24));
    (state, config, geo)
}

fn new_agent_shell(state: &AppState, geo: &Geometry) -> ui::widgets::modal::ModalShell {
    let Some(Overlay::NewAgent(dialog)) = state.overlay.as_ref() else {
        panic!("expected new agent dialog");
    };
    ui::overlay::new_agent_shell(geo.screen, dialog.agents.len()).expect("new agent shell")
}

/// 扫描弹窗内容区，取命中指定候选行的真实屏幕坐标。
fn new_agent_row_point(state: &AppState, geo: &Geometry, index: usize) -> (u16, u16) {
    let shell = new_agent_shell(state, geo);
    let Some(Overlay::NewAgent(dialog)) = state.overlay.as_ref() else {
        panic!("expected new agent dialog");
    };
    for row in shell.inner.y..shell.inner.bottom() {
        for column in shell.inner.x..shell.inner.right() {
            if ui::overlay::new_agent_row_at(&shell, dialog, column, row) == Some(index) {
                return (column, row);
            }
        }
    }
    panic!("new agent row {index} not hit");
}

/// 扫描弹窗按钮行，取指定按钮的真实屏幕坐标。
fn new_agent_button_point(
    state: &AppState,
    geo: &Geometry,
    button: ui::overlay::NewAgentButton,
) -> (u16, u16) {
    let shell = new_agent_shell(state, geo);
    for row in shell.inner.y..shell.inner.bottom() {
        for column in shell.inner.x..shell.inner.right() {
            if ui::overlay::new_agent_button_at(&shell, column, row) == Some(button) {
                return (column, row);
            }
        }
    }
    panic!("new agent button {button:?} not hit");
}

fn send_click(state: &mut AppState, geo: &Geometry, config: &Config, point: (u16, u16)) -> bool {
    send_mouse(
        state,
        geo,
        config,
        MouseEventKind::Down(MouseButton::Left),
        point.0,
        point.1,
    )
}

#[test]
fn right_click_agents_blank_menu_opens_new_agent_dialog() {
    let (mut state, config, geo) = new_agent_state();
    let agents = agents_section(&geo, &state);
    let anchor = (agents.x, agents.y);
    assert!(
        send_mouse(
            &mut state,
            &geo,
            &config,
            MouseEventKind::Down(MouseButton::Right),
            anchor.0,
            anchor.1,
        ),
        "右键空白区域必须置脏"
    );
    assert_eq!(menu_commands(&state), vec![MenuCommand::NewAgent]);

    let item = {
        let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
            panic!("expected agents blank menu");
        };
        ui::overlay::menu_layout(&state, geo.screen, menu).item_rects[0]
    };
    assert!(send_click(&mut state, &geo, &config, (item.x + 1, item.y)));

    let Some(Overlay::NewAgent(dialog)) = state.overlay.as_ref() else {
        panic!("New agent 菜单项必须打开弹窗");
    };
    assert_eq!(dialog.workspace, 0);
    assert_eq!(
        dialog.agents, state.installed_agents,
        "弹窗候选来自本次右键刷新的安装快照"
    );
}

#[test]
fn right_click_agents_scrollbar_track_does_not_open_menu() {
    let (mut state, config, geo) = new_agent_state();
    create_agent_tabs(&mut state, 20);
    let bar = ui::agent_scrollbar(&geo.view, &state).expect("agents scrollbar");
    let point = (bar.track.x, bar.track.y + 1);
    assert!(ui::agents_section_at(&geo.view, &state, point.0, point.1));

    send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Down(MouseButton::Right),
        point.0,
        point.1,
    );

    assert!(state.overlay.is_none(), "滚动条列不属于空白区域");
}

#[test]
fn new_agent_dialog_click_selects_and_double_click_creates() {
    let (mut state, config, geo) = new_agent_state();
    update::open_new_agent_dialog(&mut state, 0);
    let point = new_agent_row_point(&state, &geo, 1);

    assert!(send_click(&mut state, &geo, &config, point));
    match state.overlay.as_ref() {
        Some(Overlay::NewAgent(dialog)) => assert_eq!(dialog.selected, 1),
        _ => panic!("单击只选中，不创建"),
    }
    assert_eq!(state.workspaces[0].tabs.len(), 1);

    assert!(send_click(&mut state, &geo, &config, point));
    assert!(state.overlay.is_none(), "双击立即创建并关闭弹窗");
    assert_eq!(state.workspaces[0].tabs.len(), 2);
    let pane = state.active_tab().layout.focus();
    assert_eq!(
        state
            .pane_anywhere(pane)
            .and_then(|target| target.pending_launch.as_ref())
            .map(|launch| launch.command.as_str()),
        Some("opencode2")
    );
}

#[test]
fn new_agent_dialog_buttons_create_or_cancel() {
    let (mut state, config, geo) = new_agent_state();
    update::open_new_agent_dialog(&mut state, 0);
    let cancel = new_agent_button_point(&state, &geo, ui::overlay::NewAgentButton::Cancel);
    send_click(&mut state, &geo, &config, cancel);
    assert!(state.overlay.is_none(), "Cancel 关闭弹窗");
    assert_eq!(state.workspaces[0].tabs.len(), 1);

    update::open_new_agent_dialog(&mut state, 0);
    let create = new_agent_button_point(&state, &geo, ui::overlay::NewAgentButton::Create);
    send_click(&mut state, &geo, &config, create);
    assert!(state.overlay.is_none());
    assert_eq!(state.workspaces[0].tabs.len(), 2);
}

#[test]
fn click_outside_new_agent_dialog_closes_it_without_creating() {
    let (mut state, config, geo) = new_agent_state();
    update::open_new_agent_dialog(&mut state, 0);
    let shell = new_agent_shell(&state, &geo);
    let outside = (shell.area.x.saturating_sub(1), shell.area.y);

    send_click(&mut state, &geo, &config, outside);

    assert!(state.overlay.is_none());
    assert_eq!(state.workspaces[0].tabs.len(), 1);
}

#[test]
fn new_agent_search_supports_click_drag_copy_esc_clear_and_wheel_scroll() {
    use crossterm::event::{KeyCode, KeyEvent};

    let (mut state, config, _) = new_agent_state();
    state.installed_agents = crate::detect::ALL_AGENT_KINDS
        .iter()
        .map(|kind| crate::detect::InstalledAgent {
            kind: *kind,
            command: ui::text::agent_label(*kind).to_string(),
        })
        .collect();
    let short_geo = geometry(&state, &config, Rect::new(0, 0, 100, 11));
    update::open_new_agent_dialog(&mut state, 0);

    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    for ch in ['c', 'l', 'a', 'u'] {
        handle_terminal_event(
            TerminalEvent::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
            &mut state,
            &mut sessions,
            &short_geo,
            &config,
            &mut cache,
            &mut dirty,
        );
    }
    let shell = new_agent_shell(&state, &short_geo);
    let search = ui::overlay::new_agent_search_rect(&shell).expect("search rect");
    // 从前缀 `> ` 右侧第 0 个字符拖选到末尾，命中框内文本选区。
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            search.x + 2,
            search.y,
        ),
        &mut state,
        &mut sessions,
        &short_geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            search.x + 6,
            search.y,
        ),
        &mut state,
        &mut sessions,
        &short_geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            search.x + 6,
            search.y,
        ),
        &mut state,
        &mut sessions,
        &short_geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state
            .overlay
            .as_ref()
            .and_then(|o| o.input())
            .is_some_and(|i| i.has_selection()),
        "鼠标拖拽在搜索框建立选区"
    );

    // Ctrl+C 有选区时复制选区而不是清空搜索框。
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        &mut state,
        &mut sessions,
        &short_geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(
        state
            .overlay
            .as_ref()
            .and_then(|o| o.input())
            .map(|i| i.text()),
        Some("clau"),
        "有选区时 Ctrl+C 不得清空输入"
    );

    // 首次 Esc 先清选区并保留弹窗；再按 Esc 才关闭弹窗。
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &short_geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(matches!(state.overlay, Some(Overlay::NewAgent(_))));
    assert!(
        !state
            .overlay
            .as_ref()
            .and_then(|o| o.input())
            .is_some_and(|i| i.has_selection()),
        "首次 Esc 清除搜索框选区"
    );

    // 清空过滤词后在短屏（8 项、可视 3 行）内用滚轮向下滚视口。
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        &mut state,
        &mut sessions,
        &short_geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        mouse(
            MouseEventKind::ScrollDown,
            shell.area.x + 2,
            shell.area.y + 4,
        ),
        &mut state,
        &mut sessions,
        &short_geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    match state.overlay.as_ref() {
        Some(Overlay::NewAgent(dialog)) => {
            assert_eq!(dialog.selected, 0, "滚轮不移动高亮");
            assert!(dialog.viewport.is_some_and(|v| v > 0), "滚轮滚动弹窗视口");
        }
        other => panic!("expected NewAgent, got {other:?}"),
    }

    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &short_geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.overlay.is_none());
}

#[test]
fn enter_in_new_agent_reveals_newly_created_tab_when_tab_bar_overflows() {
    use crossterm::event::{KeyCode, KeyEvent};

    let (mut state, config, _) = new_agent_state();
    for _ in 0..16 {
        update::create_tab(&mut state);
    }
    update::switch_tab(&mut state, 0);
    state.tab_scroll = 0;
    let narrow_geo = geometry(&state, &config, Rect::new(0, 0, 90, 24));
    assert!(!narrow_geo.view.compact);
    update::open_new_agent_dialog(&mut state, 0);

    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &narrow_geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.overlay.is_none());
    assert!(
        state.tab_scroll > 0,
        "键盘 Enter 新建 Agent 标签后自动滚入标签栏可视区"
    );
}

#[test]
fn right_click_agents_scrollbar_does_not_open_menu_or_rescan_path() {
    let (mut state, config, geo) = new_agent_state();
    create_agent_tabs(&mut state, 20);
    // 写入哨兵：右键滚动条轨道不应触发无用的 PATH 扫描。
    let sentinel = vec![crate::detect::InstalledAgent {
        kind: AgentKind::Codex,
        command: "sentinel-codex".into(),
    }];
    state.installed_agents = sentinel.clone();
    let bar = ui::agent_scrollbar(&geo.view, &state).expect("scrollbar");
    assert!(!send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Down(MouseButton::Right),
        bar.track.x,
        bar.track.y,
    ));
    assert!(state.overlay.is_none());
    assert_eq!(state.installed_agents, sentinel);
}

#[test]
fn right_and_left_click_retained_exited_agent_in_sidebar_works_end_to_end() {
    use crate::app::state::{AgentTitleOverride, PaneView};
    use crate::app::update;
    use crate::detect::PaneAgentSnapshot;

    let (mut state, config, geo) = new_agent_state();
    let pane = state.active_tab().layout.focus();
    update::update_pane_agent(
        &mut state,
        pane,
        Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Working,
            title: None,
        }),
    );
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.set_agent_title_override(
            AgentKind::Claude,
            Some(AgentTitleOverride::custom("Exited Clickable")),
        );
        p.set_agent_worktree(
            AgentKind::Claude,
            Some(crate::app::state::AgentWorktreeBinding {
                path: std::path::PathBuf::from("/tmp/wt-exited-click"),
                branch: Some("feat/click".into()),
                manual: true,
            }),
        );
    }
    // Agent exits -> title cleared, worktree keeps retained exited item as the ONLY entry in workspace.
    assert!(update::update_pane_agent(&mut state, pane, None));
    assert_eq!(state.agent_entry_count(), 1);

    let sections = ui::layout::sidebar_sections(geo.view.left_panel, state.agents_collapsed)
        .expect("agents section");
    let col = sections.agents.x + 2;
    let row = sections.agents.y;

    // Right click hits the retained exited agent item (NOT blank agents area) and omits Restart / Bind session.
    assert!(send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Down(MouseButton::Right),
        col,
        row,
    ));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("agent context menu expected");
    };
    assert!(
        matches!(menu.target, OverlayTarget::Agent { pane: target, .. } if target == pane),
        "must target the exited agent, got {:?}",
        menu.target
    );
    assert!(!menu.commands.contains(&MenuCommand::NewAgent));
    assert!(menu.commands.contains(&MenuCommand::EditAgentTitle));
    assert!(!menu.commands.contains(&MenuCommand::RemoveAgentTitle));
    assert!(menu.commands.contains(&MenuCommand::UnbindAgentWorktree));
    assert!(menu.commands.contains(&MenuCommand::CloseAgent));
    assert!(
        !menu.commands.contains(&MenuCommand::RestartAgent),
        "exited agent menu must not offer Restart"
    );
    assert!(
        !menu.commands.contains(&MenuCommand::BindAgentSession),
        "exited agent menu must not offer Bind session"
    );

    // Close menu, switch to another tab, then left click the retained exited item -> jumps back.
    state.overlay = None;
    update::create_tab(&mut state);
    assert_eq!(state.active_workspace().active_tab, 1);
    assert!(send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Down(MouseButton::Left),
        col,
        row,
    ));
    assert_eq!(state.active_workspace().active_tab, 0);
    assert_eq!(state.active_tab().layout.focus(), pane);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").view,
        PaneView::Terminal
    );
}

#[test]
fn left_click_exited_session_bound_agent_and_bind_session_modal_work_end_to_end() {
    use crate::agent_session::AgentSessionSummary;
    use crate::app::state::AgentSessionBinding;
    use crate::app::update;
    use crate::detect::PaneAgentSnapshot;

    let (mut state, config, geo) = new_agent_state();
    let pane = state.active_tab().layout.focus();
    update::update_pane_agent(
        &mut state,
        pane,
        Some(PaneAgentSnapshot {
            kind: AgentKind::OpenCode,
            state: AgentState::Idle,
            title: None,
        }),
    );
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.terminal_agent_command = Some("opencode".into());
        p.set_agent_session(
            AgentKind::OpenCode,
            Some(AgentSessionBinding {
                session_id: "ses_old".into(),
                title: Some("Old session".into()),
                manual: false,
            }),
        );
    }
    // 模拟重启恢复出的休眠已退出绑定会话条目（运行中直接退出回到 shell 会清空会话绑定）。
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.agent = None;
        p.terminal_agent_exited = true;
    }

    let sections = ui::layout::sidebar_sections(geo.view.left_panel, state.agents_collapsed)
        .expect("agents section");
    let col = sections.agents.x + 2;
    let row = sections.agents.y;

    // 1. 左键点击已退出绑 session 条目：切回并直接下发 resume 命令。
    update::create_tab(&mut state);
    assert!(send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Down(MouseButton::Left),
        col,
        row,
    ));
    assert_eq!(state.active_workspace().active_tab, 0);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .and_then(|p| p.pending_launch.as_ref())
            .map(|l| l.command.as_str()),
        Some("opencode -s ses_old")
    );

    // 2. 模拟重拉起后进入运行态：先 Unbind session（互斥单行），再 Bind session 选 ses_new。
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::OpenCode,
            state: AgentState::Idle,
            title: None,
        });
        p.terminal_agent_exited = false;
    }
    assert!(send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Down(MouseButton::Right),
        col,
        row,
    ));
    let unbind_idx = match state.overlay.as_ref() {
        Some(Overlay::Menu(menu)) => {
            assert!(!menu.commands.contains(&MenuCommand::BindAgentSession));
            menu.commands
                .iter()
                .position(|c| *c == MenuCommand::UnbindAgentSession)
                .expect("UnbindAgentSession in menu")
        }
        _ => panic!("expected menu"),
    };
    if let Some(Overlay::Menu(menu)) = state.overlay.as_mut() {
        menu.selected = unbind_idx;
    }
    assert_eq!(update::activate_menu(&mut state), None);
    assert_eq!(update::activate_menu(&mut state), None);
    assert!(state.overlay.is_none());

    assert!(send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Down(MouseButton::Right),
        col,
        row,
    ));
    let bind_idx = match state.overlay.as_ref() {
        Some(Overlay::Menu(menu)) => {
            assert!(!menu.commands.contains(&MenuCommand::UnbindAgentSession));
            menu.commands
                .iter()
                .position(|c| *c == MenuCommand::BindAgentSession)
                .expect("BindAgentSession in menu")
        }
        _ => panic!("expected menu"),
    };
    if let Some(Overlay::Menu(menu)) = state.overlay.as_mut() {
        menu.selected = bind_idx;
    }
    assert_eq!(update::activate_menu(&mut state), None);
    let req_id = match state.overlay.as_ref() {
        Some(Overlay::BindSession(d)) => d.request_id,
        _ => panic!("expected BindSession dialog"),
    };
    assert!(update::on_agent_sessions_listed(
        &mut state,
        req_id,
        pane,
        AgentKind::OpenCode,
        vec![
            AgentSessionSummary {
                id: "ses_old".into(),
                title: Some("Old session".into()),
                updated_at_ms: 1000,
                viewed_at_ms: None,
            },
            AgentSessionSummary {
                id: "ses_new".into(),
                title: Some("New session".into()),
                updated_at_ms: 2000,
                viewed_at_ms: None,
            },
        ],
    ));

    let shell = ui::overlay::bind_session_shell(geo.screen, 2).expect("shell");
    let rows_rect = ui::overlay::bind_session_rows_rect(&shell).expect("rows");
    // 点击第 2 项并确认（双击或点击 Bind 按钮）。
    send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Down(MouseButton::Left),
        rows_rect.x + 1,
        rows_rect.y + 2,
    );
    let btns = ui::widgets::modal::button_row(
        shell.inner,
        &[ui::text::BUTTON_BIND, ui::text::BUTTON_CANCEL],
        2,
        shell.inner.height.saturating_sub(1),
    );
    send_mouse(
        &mut state,
        &geo,
        &config,
        MouseEventKind::Down(MouseButton::Left),
        btns[0].x + 1,
        btns[0].y,
    );
    assert!(state.overlay.is_none());
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .bound_session_id(AgentKind::OpenCode),
        Some("ses_new")
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .and_then(|p| p.pending_launch.as_ref())
            .map(|l| l.command.as_str()),
        Some("opencode -s ses_new")
    );
}

#[test]
fn double_click_bound_agent_syncs_pane_and_prompt_end_to_end() {
    use crate::app::state::AgentPromptPairState;

    let mut fixture = title_fixture(&[(9, "Auth Flow", "Auth content", 100)]);
    let bound_pane = fixture.pane;
    let kind = fixture.kind;
    set_override(&mut fixture, bound_title("Auth Flow", 9));

    // 新增第二个 tab 且停在第二个 tab，并折叠 Prompt、切去 Todo。
    update::create_tab(&mut fixture.state);
    assert_eq!(fixture.state.active_workspace().active_tab, 1);
    fixture.state.prompt_collapsed = true;
    fixture.state.right_tab = RightTab::Todo;

    let geo = geometry(&fixture.state, &fixture.config, Rect::new(0, 0, 100, 24));
    let sections = agents_section(&geo, &fixture.state);
    let item_x = sections.x + 2;
    let line2_y = sections.y + 1;
    assert_eq!(
        ui::agent_item_index_at(&geo.view, &fixture.state, item_x, line2_y),
        Some(0)
    );

    // 1. 第一次单击：只聚焦到绑定窗格，不展开右侧 Prompt。
    assert!(send_click(
        &mut fixture.state,
        &geo,
        &fixture.config,
        (item_x, line2_y),
    ));
    assert_eq!(fixture.state.active_workspace().active_tab, 0);
    assert_eq!(fixture.state.active_tab().layout.focus(), bound_pane);
    assert!(fixture.state.prompt_collapsed);

    // 2. 400ms 内第二次单击同一条目：同步打开绑定 Prompt 页并聚焦右侧编辑器。
    assert!(send_click(
        &mut fixture.state,
        &geo,
        &fixture.config,
        (item_x, line2_y),
    ));

    assert_eq!(fixture.state.active_workspace().active_tab, 0);
    assert_eq!(fixture.state.active_tab().layout.focus(), bound_pane);
    assert!(!fixture.state.prompt_collapsed);
    assert_eq!(fixture.state.right_tab, RightTab::Prompt);
    assert_eq!(fixture.state.focused, FocusedContainer::Prompt);
    let panel = &fixture.state.prompt_owner().prompt_panel;
    assert_eq!(panel.editing, Some(PromptEditing::Item(7)));
    assert_eq!(
        panel.tree.item(7).map(|item| item.active_page),
        Some(PromptPageId::Saved(9))
    );
    assert_eq!(
        fixture
            .state
            .agent_prompt_pair_state(0, 0, bound_pane, kind),
        Some(AgentPromptPairState::Synced)
    );
    assert_eq!(
        fixture.state.prompt_agent_pair_state(),
        Some(AgentPromptPairState::Synced)
    );

    // 悬停条目第 2 行不再挂载左侧 `[⇄]` tooltip。
    let _ = send_mouse(
        &mut fixture.state,
        &geo,
        &fixture.config,
        MouseEventKind::Moved,
        sections.right().saturating_sub(2),
        line2_y,
    );
    assert!(fixture.state.tooltip.is_none());

    // 右键打开条目菜单，`SyncBoundPrompt` 置顶为第 1 项。
    assert!(send_mouse(
        &mut fixture.state,
        &geo,
        &fixture.config,
        MouseEventKind::Down(MouseButton::Right),
        item_x,
        line2_y,
    ));
    assert!(matches!(
        fixture.state.overlay,
        Some(Overlay::Menu(ref menu)) if menu.commands.first() == Some(&MenuCommand::SyncBoundPrompt)
    ));
    // 右键点击必须清空双击记录，避免关掉菜单后再单击误判为双击。
    assert!(fixture.state.agent_row_click.is_none());
}

#[test]
fn double_clicking_unbound_or_switching_items_does_not_open_prompt() {
    let mut fixture = title_fixture(&[(9, "Auth Flow", "Auth content", 100)]);
    let unbound_pane = fixture.pane;
    set_override(
        &mut fixture,
        AgentTitleOverride {
            text: "No prompt".to_string(),
            prompt: None,
        },
    );
    fixture.state.prompt_collapsed = true;
    let geo = geometry(&fixture.state, &fixture.config, Rect::new(0, 0, 100, 24));
    let sections = agents_section(&geo, &fixture.state);
    let item_x = sections.x + 2;
    let item_y = sections.y + 1;

    // 连续两次单击未绑定条目：只聚焦窗格，不展开右侧 Prompt。
    assert!(send_click(
        &mut fixture.state,
        &geo,
        &fixture.config,
        (item_x, item_y),
    ));
    assert!(send_click(
        &mut fixture.state,
        &geo,
        &fixture.config,
        (item_x, item_y),
    ));
    assert_eq!(fixture.state.active_tab().layout.focus(), unbound_pane);
    assert!(fixture.state.prompt_collapsed);

    // 单击空白区必须清空 agent_row_click。
    fixture.state.agent_row_click = Some(((0, unbound_pane), std::time::Instant::now()));
    let _ = send_click(
        &mut fixture.state,
        &geo,
        &fixture.config,
        (sections.x + 2, sections.bottom().saturating_sub(1)),
    );
    assert!(fixture.state.agent_row_click.is_none());
}
