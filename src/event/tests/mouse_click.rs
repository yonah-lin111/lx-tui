use super::test_support::*;
use super::*;

#[test]
fn mouse_down_on_swap_button_swaps_sides_without_resize() {
    let config = desktop_config();
    let mut state = demo_terminal();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let mut sessions = HashMap::new();
    let mut dirty = false;
    let button = ui::swap_button(&geo.view).expect("swap button visible");
    // 屏幕 120、侧栏 24：可用 96，右列默认 38。
    let available = geo.view.main_content.width + geo.view.right_panel.width;
    let side = ui::layout::side_width(available, config.min_pane_width);

    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), button.x, button.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(state.prompt_left);
    assert!(!state.resizing_prompt, "swap button must not start resize");
    assert_eq!(
        state.prompt_width,
        available - side,
        "right column resets to side width"
    );
    assert!(dirty);
}

#[test]
fn mouse_down_on_panes_collapse_button_collapses_panes() {
    let config = desktop_config();
    let mut state = demo_terminal();
    update::swap_prompt_side(&mut state, 96, 38);
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let mut sessions = HashMap::new();
    let mut dirty = false;
    let button = ui::collapse_buttons(&geo.view, false)
        .into_iter()
        .find(|button| button.target == ui::CollapseTarget::Panes)
        .expect("panes collapse button visible");
    assert!(!button.collapsed);

    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            button.area.x,
            button.area.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(state.panes_collapsed);

    // 折叠后窗格不参与几何：PTY 不重排，命中集只剩 prompt。
    let collapsed = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    assert!(
        collapsed
            .rects
            .iter()
            .all(|(id, _)| *id == state.prompt.id()),
        "collapsed panes leave the geometry"
    );
    assert!(
        ui::swap_button(&collapsed.view).is_some(),
        "swap button stays clickable"
    );
}

#[test]
fn mouse_click_switches_tab_and_add_creates_one() {
    let config = desktop_config();
    let mut state = demo_terminal();
    crate::app::update::create_tab(&mut state);
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let bar = ui::tab_bar::layout(&geo.view, state.active_workspace(), state.tab_scroll);
    let (_, first) = bar.tabs[0];
    let mut sessions = HashMap::new();
    let mut dirty = false;

    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), first.x, first.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.active_workspace().active_tab, 0);
    assert!(dirty);

    let bar = ui::tab_bar::layout(&geo.view, state.active_workspace(), state.tab_scroll);
    let add = bar.add.expect("add button is visible");
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), add.x, add.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.active_workspace().tabs.len(), 3);
    assert_eq!(state.active_workspace().active_tab, 2);
}

#[test]
fn mouse_click_scroll_buttons_scrolls_tab_bar() {
    let config = desktop_config();
    let mut state = demo_terminal();
    for _ in 1..30 {
        crate::app::update::create_tab(&mut state);
    }
    crate::app::update::set_tab_scroll(&mut state, 0, usize::MAX);
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let mut sessions = HashMap::new();
    let mut dirty = false;

    let bar = ui::tab_bar::layout(&geo.view, state.active_workspace(), state.tab_scroll);
    assert!(bar.max_scroll > 0);
    let right = bar.scroll_right.expect("right button is visible");
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), right.x, right.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(state.tab_scroll > 0);

    let bar = ui::tab_bar::layout(&geo.view, state.active_workspace(), state.tab_scroll);
    let left = bar.scroll_left.expect("left button is visible");
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), left.x, left.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.tab_scroll, 0);
}

#[test]
fn toggle_button_click_flips_view_without_stealing_focus() {
    let config = desktop_config();
    let mut state = AppState::demo();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let pane = state.active_tab().layout.focus();
    let button = toggle_button_of(&geo, pane);
    crate::app::update::focus_prompt(&mut state);
    let mut sessions = HashMap::new();
    let mut dirty = false;

    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), button.x, button.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(dirty);
    assert!(state.prompt_focused(), "按钮是控件，不抢焦点");
    assert_eq!(view_of(&state, pane), PaneView::Terminal);

    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), button.x, button.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(view_of(&state, pane), PaneView::Lx);
}

#[test]
fn mouse_motion_tracks_workspace_and_tab_hover() {
    let config = desktop_config();
    let mut state = demo_terminal();
    crate::app::update::create_workspace(&mut state);
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let sections =
        crate::ui::layout::sidebar_sections(geo.view.left_panel, false).expect("sections visible");
    let mut sessions = HashMap::new();
    let mut dirty = false;

    handle_terminal_event(
        mouse(
            MouseEventKind::Moved,
            sections.workspaces.x + 1,
            sections.workspaces.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.workspace_hover, Some(0));
    assert!(dirty, "悬停变化置脏重绘");

    dirty = false;
    let bar = crate::ui::tab_bar::layout(&geo.view, state.active_workspace(), state.tab_scroll);
    let (index, rect) = bar.tabs[0];
    handle_terminal_event(
        mouse(MouseEventKind::Moved, rect.x + 1, rect.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.tab_hover, Some(index));
    assert!(dirty);

    dirty = false;
    handle_terminal_event(
        mouse(
            MouseEventKind::Moved,
            geo.view.main_content.x + 2,
            geo.view.main_content.y + 2,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.workspace_hover, None);
    assert_eq!(state.tab_hover, None);
    assert!(dirty, "离开条目区同样置脏");

    // 拖动排序期间不产生悬停高亮。
    crate::app::update::begin_workspace_drag(&mut state, 0);
    handle_terminal_event(
        mouse(
            MouseEventKind::Moved,
            sections.workspaces.x + 1,
            sections.workspaces.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.workspace_hover, None, "拖动反显优先于 hover");
}

#[test]
fn workspace_item_click_keeps_prompt_scroll() {
    let config = desktop_config();
    let mut state = demo_terminal();
    crate::app::update::create_workspace(&mut state);
    crate::app::update::switch_workspace(&mut state, 0);
    assert_eq!(state.active_workspace, 0, "前提：回到工作区 0");

    let screen = Rect::new(0, 0, 120, 30);
    let geo = geometry(&state, &config, screen);
    let panel = rect_of(&geo.rects, state.prompt.id());
    let split = crate::app::prompt::geometry::prompt_body_split(panel, false, 0);
    state.prompt.resize(split.main.width, split.main.height);
    let content = (0..50)
        .map(|index| format!("line {index}: content for workspace click"))
        .collect::<Vec<_>>()
        .join("\n");
    state.prompt.set_text(&content);
    state.prompt.scroll_to(0);
    let before = crate::ui::right_panel::prompt::frame::prompt_scrollbar(&geo.view, &state)
        .map(|bar| bar.thumb)
        .expect("长正文显示滚动条");

    let mut sessions = HashMap::new();
    let mut dirty = false;
    let target_slot = state
        .workspace_rows()
        .iter()
        .position(|row| row.open_index() == Some(1))
        .expect("工作区 1 在列表中");
    let sections =
        ui::layout::sidebar_sections(geo.view.left_panel, false).expect("sections visible");
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            sections.workspaces.x + 2,
            sections.workspaces.y + target_slot as u16,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.active_workspace, 1, "点击工作区条目完成切换");

    // 事件循环在下一帧发现 prompt 草稿 id 变化并重排尺寸。
    let geo1 = geometry(&state, &config, screen);
    update::resize_panes(&mut state, &geo1.rects);

    let back_slot = state
        .workspace_rows()
        .iter()
        .position(|row| row.open_index() == Some(0))
        .expect("工作区 0 在列表中");
    let sections =
        ui::layout::sidebar_sections(geo1.view.left_panel, false).expect("sections visible");
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            sections.workspaces.x + 2,
            sections.workspaces.y + back_slot as u16,
        ),
        &mut state,
        &mut sessions,
        &geo1,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.active_workspace, 0, "点击切回工作区 0");

    let geo0 = geometry(&state, &config, screen);
    update::resize_panes(&mut state, &geo0.rects);

    assert_eq!(state.prompt.scroll(), 0, "切换工作区不得改变编辑器视口");
    let after = crate::ui::right_panel::prompt::frame::prompt_scrollbar(&geo0.view, &state)
        .map(|bar| bar.thumb)
        .expect("长正文显示滚动条");
    assert_eq!(after, before, "滚动条 thumb 位置保持不变");
}

#[test]
fn wheel_over_workspace_list_rescrolls_hover() {
    let config = desktop_config();
    let mut state = demo_terminal();
    for _ in 1..30 {
        crate::app::update::create_workspace(&mut state);
    }
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let sections =
        crate::ui::layout::sidebar_sections(geo.view.left_panel, false).expect("sections visible");
    let mut sessions = HashMap::new();
    let mut dirty = false;
    state.workspace_hover = Some(0);

    handle_terminal_event(
        mouse(
            MouseEventKind::ScrollDown,
            sections.workspaces.x + 1,
            sections.workspaces.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.workspace_scroll, 3);
    assert_eq!(state.workspace_hover, Some(3), "滚动后按新偏移重算悬停");
}

#[test]
fn mouse_click_agent_item_switches_tab_and_terminal_view() {
    use crate::detect::{AgentKind, AgentState};

    let mut state = demo_terminal();
    let mut sessions = HashMap::new();
    let config = desktop_config();
    let screen = Rect::new(0, 0, 100, 24);
    let first = mount_agent(&mut state, AgentKind::Claude, AgentState::Working);
    update::create_tab(&mut state);
    mount_agent(&mut state, AgentKind::Codex, AgentState::Idle);
    update::focus_prompt(&mut state);
    if let Some(pane) = state.active_tab_mut().pane_mut(first) {
        pane.view = PaneView::Lx;
    }
    let geo = geometry(&state, &config, screen);
    let sections =
        ui::layout::sidebar_sections(geo.view.left_panel, false).expect("sections are visible");
    assert_eq!(state.active_workspace().active_tab, 1);

    let mut dirty = false;
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            sections.agents.x,
            sections.agents.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert!(dirty);
    assert_eq!(state.active_workspace().active_tab, 0);
    assert_eq!(state.active_tab().layout.focus(), first);
    assert_eq!(
        state.active_tab().pane(first).map(|pane| pane.view),
        Some(PaneView::Terminal)
    );
    assert!(!state.prompt_focused());
}

#[test]
fn clicking_dual_agent_rows_on_same_pane_switches_between_lx_and_terminal_views() {
    use crate::detect::{AgentKind, AgentState};

    let mut state = demo_terminal();
    let mut sessions = HashMap::new();
    let config = desktop_config();
    let screen = Rect::new(0, 0, 100, 24);

    let pane = mount_agent(&mut state, AgentKind::Claude, AgentState::Working);
    if let Some(target) = state.active_tab_mut().pane_mut(pane) {
        target.lx.chat.session_id = Some("ses-dual".to_string());
    }
    assert_eq!(
        state.active_tab().pane(pane).map(|target| target.view),
        Some(PaneView::Terminal)
    );

    let geo = geometry(&state, &config, screen);
    let sections =
        ui::layout::sidebar_sections(geo.view.left_panel, false).expect("sections are visible");
    let mut dirty = false;

    fn set_view(state: &mut AppState, pane: crate::tiling::PaneId, view: PaneView) {
        if let Some(target) = state.active_tab_mut().pane_mut(pane) {
            target.view = view;
        }
    }
    let mut click = |state: &mut AppState, row: u16| {
        handle_terminal_event(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                sections.agents.x + 1,
                row,
            ),
            state,
            &mut sessions,
            &geo,
            &config,
            &mut ui::RenderCache::default(),
            &mut dirty,
        );
    };

    // 条目 0 第一行（lx-native）：切回 PaneView::Lx。
    click(&mut state, sections.agents.y);
    assert_eq!(
        state.active_tab().pane(pane).map(|target| target.view),
        Some(PaneView::Lx)
    );

    // 条目 0 第二行（标题行）：命中同一条目，仍切回 PaneView::Lx。
    set_view(&mut state, pane, PaneView::Terminal);
    click(&mut state, sections.agents.y + 1);
    assert_eq!(
        state.active_tab().pane(pane).map(|target| target.view),
        Some(PaneView::Lx)
    );

    // 条目 1 第一行（claude）：切到 PaneView::Terminal。
    set_view(&mut state, pane, PaneView::Lx);
    click(&mut state, sections.agents.y + 2);
    assert_eq!(
        state.active_tab().pane(pane).map(|target| target.view),
        Some(PaneView::Terminal)
    );

    // 条目 1 第二行（标题行）：命中同一条目，仍切到 PaneView::Terminal。
    set_view(&mut state, pane, PaneView::Lx);
    click(&mut state, sections.agents.y + 3);
    assert_eq!(
        state.active_tab().pane(pane).map(|target| target.view),
        Some(PaneView::Terminal)
    );
}

#[test]
fn mouse_hover_agent_item_tracks_hover() {
    use crate::detect::{AgentKind, AgentState};

    let mut state = demo_terminal();
    let mut sessions = HashMap::new();
    let config = desktop_config();
    let screen = Rect::new(0, 0, 100, 24);
    mount_agent(&mut state, AgentKind::Gemini, AgentState::Blocked);
    let geo = geometry(&state, &config, screen);
    let sections =
        ui::layout::sidebar_sections(geo.view.left_panel, false).expect("sections are visible");

    let mut dirty = false;
    handle_terminal_event(
        mouse(MouseEventKind::Moved, sections.agents.x, sections.agents.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.agent_hover, Some(0));

    handle_terminal_event(
        mouse(
            MouseEventKind::Moved,
            geo.view.main_content.x + 1,
            geo.view.main_content.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.agent_hover, None);
}

#[test]
fn wheel_over_agents_section_scrolls_list() {
    let mut state = demo_terminal();
    let mut sessions = HashMap::new();
    let config = desktop_config();
    let screen = Rect::new(0, 0, 100, 24);
    create_agent_tabs(&mut state, 20);
    let geo = geometry(&state, &config, screen);
    let sections =
        ui::layout::sidebar_sections(geo.view.left_panel, false).expect("sections are visible");

    let mut dirty = false;
    handle_terminal_event(
        mouse(
            MouseEventKind::ScrollDown,
            sections.agents.x,
            sections.agents.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.agent_scroll, 3);
    assert_eq!(state.agent_hover, Some(3), "hover follows the scrolled row");
}

#[test]
fn mouse_drag_agent_scrollbar_thumb_scrolls_list() {
    let mut state = demo_terminal();
    let mut sessions = HashMap::new();
    let config = desktop_config();
    let screen = Rect::new(0, 0, 100, 24);
    create_agent_tabs(&mut state, 20);
    let geo = geometry(&state, &config, screen);
    let bar = ui::agent_scrollbar(&geo.view, &state).expect("scrollbar is visible");

    let mut dirty = false;
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            bar.thumb.x,
            bar.thumb.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.agent_scroll_drag, Some(0));

    handle_terminal_event(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            bar.track.x,
            bar.track.bottom().saturating_sub(1),
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(state.agent_scroll > 0, "dragging thumb scrolls the list");

    handle_terminal_event(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            bar.track.x,
            bar.track.bottom().saturating_sub(1),
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.agent_scroll_drag, None);
}

#[test]
fn poll_active_agents_ignores_plain_shell() {
    let mut state = demo_terminal();
    let pane = state.active_tab().layout.focus();
    let mut sessions = HashMap::new();
    let session = PtySession::spawn(pane, 80, 24, None, |_| {}).expect("shell spawns");
    sessions.insert(pane, session);

    assert!(
        !poll_active_agents(&mut state, &sessions),
        "plain shell must not register an agent"
    );
    assert!(
        state
            .pane_anywhere(pane)
            .and_then(|target| target.agent.as_ref())
            .is_none()
    );
}

#[test]
fn mouse_motion_over_button_arms_tooltip_and_leaving_clears() {
    use crate::app::tooltip::TooltipTarget;

    let config = desktop_config();
    let mut state = demo_terminal();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let mut sessions = HashMap::new();
    let mut dirty = false;
    let button = collapse_sidebar_area(&geo);

    handle_terminal_event(
        mouse(MouseEventKind::Moved, button.x + 1, button.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    let tooltip = state.tooltip.as_ref().expect("tooltip armed");
    assert_eq!(tooltip.target, TooltipTarget::CollapseSidebar);
    assert!(!tooltip.is_visible(), "停留前只计时不显示");
    assert!(dirty, "悬停变化置脏重绘");

    dirty = false;
    handle_terminal_event(
        mouse(
            MouseEventKind::Moved,
            geo.view.main_content.x + 2,
            geo.view.main_content.y + 2,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(state.tooltip.is_none(), "离开按钮立即清除");
    assert!(dirty);
}

#[test]
fn mouse_down_clears_tooltip() {
    let config = desktop_config();
    let mut state = demo_terminal();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let mut sessions = HashMap::new();
    let mut dirty = false;
    let button = collapse_sidebar_area(&geo);

    handle_terminal_event(
        mouse(MouseEventKind::Moved, button.x + 1, button.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(state.tooltip.is_some());

    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            geo.view.main_content.x + 2,
            geo.view.main_content.y + 2,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(state.tooltip.is_none(), "左键按下清空提示");
}

#[test]
fn mouse_motion_during_workspace_drag_does_not_arm_tooltip() {
    let config = desktop_config();
    let mut state = demo_terminal();
    crate::app::update::create_workspace(&mut state);
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let mut sessions = HashMap::new();
    let mut dirty = false;
    crate::app::update::begin_workspace_drag(&mut state, 0);
    let button = collapse_sidebar_area(&geo);

    handle_terminal_event(
        mouse(MouseEventKind::Moved, button.x + 1, button.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(state.tooltip.is_none(), "拖动排序期间不弹提示");
}

#[test]
fn mouse_motion_with_overlay_open_keeps_tooltip_clear() {
    let config = desktop_config();
    let mut state = demo_terminal();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let mut sessions = HashMap::new();
    let mut dirty = false;
    let button = collapse_sidebar_area(&geo);

    handle_terminal_event(
        mouse(MouseEventKind::Moved, button.x + 1, button.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(state.tooltip.is_some());

    crate::app::update::open_tab_menu(&mut state, 0, (2, 2));
    handle_terminal_event(
        mouse(MouseEventKind::Moved, button.x + 1, button.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(state.tooltip.is_none(), "浮层打开时清除且不重新触发");
}

#[test]
fn mouse_motion_over_template_button_arms_tooltip() {
    use crate::app::tooltip::{TemplateButtonKind, TooltipTarget};

    let (mut state, config, geo, area) = template_button_state();
    let copy = crate::ui::right_panel::prompt::template_buttons(&state.prompt, area)
        .into_iter()
        .find(|hit| hit.button == crate::ui::right_panel::prompt::TemplateBlockButton::Copy)
        .expect("copy button visible");
    let mut sessions = HashMap::new();
    let mut dirty = false;

    handle_terminal_event(
        mouse(MouseEventKind::Moved, copy.rect.x, copy.rect.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    let tooltip = state.tooltip.as_ref().expect("template tooltip armed");
    assert_eq!(
        tooltip.target,
        TooltipTarget::TemplateButton {
            line: copy.line,
            button: TemplateButtonKind::Copy,
        }
    );
    assert!(!tooltip.is_visible(), "停留前只计时不显示");
    assert!(dirty);
}

#[test]
fn mouse_click_right_tab_switches_panel() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    state.set_focus(crate::app::state::FocusedContainer::Prompt);
    state.right_tab_hover = Some(RightTab::Prompt);
    let mut sessions = HashMap::new();
    let mut dirty = false;

    let todo = right_tab_rect(&geo, RightTab::Todo);
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), todo.x, todo.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert_eq!(state.right_tab, RightTab::Todo);
    assert!(!state.prompt_focused(), "切到 Todo 时键盘退回聚焦窗格");
    assert_eq!(state.right_tab_hover, None, "切换清空 tab 悬停");
    assert!(dirty);
}

#[test]
fn mouse_motion_tracks_right_tab_hover() {
    let mut state = demo_terminal();
    let (config, geo) = toolbar_geometry(&mut state);
    let mut sessions = HashMap::new();
    let mut dirty = false;

    let todo = right_tab_rect(&geo, RightTab::Todo);
    handle_terminal_event(
        mouse(MouseEventKind::Moved, todo.x + 1, todo.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.right_tab_hover, Some(RightTab::Todo));
    assert!(dirty, "悬停变化置脏重绘");

    dirty = false;
    let text = geometry::prompt_text_rect(geo.view.right_panel);
    handle_terminal_event(
        mouse(MouseEventKind::Moved, text.x + 1, text.y + 1),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.right_tab_hover, None, "离开 tab 清空悬停");
    assert!(dirty);

    // 折叠态：顶边框行不再是 tab 命中区，已有的悬停被清空。
    state.prompt_collapsed = true;
    state.right_tab_hover = Some(RightTab::Todo);
    let collapsed = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    handle_terminal_event(
        mouse(
            MouseEventKind::Moved,
            collapsed.view.right_panel.x,
            collapsed.view.right_panel.y,
        ),
        &mut state,
        &mut sessions,
        &collapsed,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.right_tab_hover, None, "折叠态不产生 tab 悬停");
}

#[test]
fn copy_toast_anchors_to_right_panel_for_template_and_todo_and_global_for_overlay() {
    // 1. 右侧面板模板块 [copy] 按钮：Toast 锚定到右侧面板容器。
    let (mut state, config, geo, area) = template_button_state();
    let copy = crate::ui::right_panel::prompt::template_buttons(&state.prompt, area)
        .into_iter()
        .find(|hit| hit.button == crate::ui::right_panel::prompt::TemplateBlockButton::Copy)
        .expect("copy button visible");
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            copy.rect.x,
            copy.rect.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(
        state.toast.as_ref().and_then(|t| t.anchor),
        Some(state.prompt.id()),
        "模板块复制按钮 toast 锚定到右侧面板"
    );

    // 2. 右侧面板 Todo 行内编辑框选区 Ctrl+C：Toast 锚定到右侧面板容器。
    state.toast = None;
    state.right_tab = RightTab::Todo;
    state.set_focus(crate::app::state::FocusedContainer::Todo);
    assert!(update::begin_todo_edit(
        &mut state,
        crate::app::state::TodoEditTarget::New
    ));
    if let Some(inp) = state.todo.edit_input_mut() {
        inp.insert_str("todo-copy-item");
        inp.select_all();
    }
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(
        state.toast.as_ref().map(|t| (t.message.as_str(), t.anchor)),
        Some(("Copied 14 chars", Some(state.prompt.id()))),
        "Todo 行内编辑框复制 toast 锚定到右侧面板"
    );

    // 3. 居中模态弹窗（如新建工作区）输入框选区 Ctrl+C：Toast 保持全局（anchor = None）。
    state.toast = None;
    update::open_new_workspace_dialog(&mut state);
    if let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_mut() {
        dialog.input.insert_str("/tmp/modal-copy");
        dialog.input.select_all();
    }
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(
        state.toast.as_ref().map(|t| (t.message.as_str(), t.anchor)),
        Some(("Copied 15 chars", None)),
        "居中模态弹窗内复制走全局 toast（anchor = None）"
    );
}

#[test]
fn mouse_down_on_web_button_requests_browser_open() {
    let config = desktop_config();
    let mut state = demo_terminal();
    state.settings_available = true;
    state.sidebar_collapsed = false;
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let mut sessions = HashMap::new();
    let mut dirty = false;

    let web_btn = ui::web_button(&geo.view, &state).expect("[WEB] visible");

    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            web_btn.x,
            web_btn.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(state.web_open_requested);
    assert!(dirty);
}

#[test]
fn ctrl_click_opens_markdown_link_on_both_left_and_macos_ctrl_right_mouse_down() {
    use crate::app::effects::Effect;
    use crate::app::state::{AssistantStepView, ChatMessageView, ChatPartView};
    use crate::chat::events::PartKind;

    let mut state = AppState::demo();
    let config = desktop_config();
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;
    let pane = state.active_tab().layout.focus();

    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.messages.push(ChatMessageView {
            sequence: 0,
            id: "a0".into(),
            role: "assistant".into(),
            status: "complete".into(),
            turn_index: 0,
            kind: "chat".into(),
            shell: None,
            steps: vec![AssistantStepView::Part {
                position: 0,
                part: ChatPartView {
                    kind: PartKind::Text,
                    content: "[OpenNews](https://example.com/news)".into(),
                    provider_metadata_json: None,
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: None,
                },
            }],
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            duration_ms: None,
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_output_tokens: None,
            decode_ms: None,
            turn_context: None,
        });
    }

    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 40));
    let pane_rect = geo
        .rects
        .iter()
        .find(|(id, _)| *id == pane)
        .map(|(_, r)| *r)
        .expect("pane rect");
    let inner = crate::tiling::pane_inner_rect(pane_rect);
    let mut buf = ratatui::buffer::Buffer::empty(inner);
    if let Some(target) = state.pane_anywhere(pane) {
        ui::main_content::lx::render(inner, &mut buf, &target.lx, true, None, cache.pane(pane));
    }
    let click_col = inner.x + 3;
    let click_row = inner.y;

    for button in [MouseButton::Left, MouseButton::Right] {
        state.effects.clear();
        handle_terminal_event(
            TerminalEvent::Mouse(crossterm::event::MouseEvent {
                kind: MouseEventKind::Down(button),
                column: click_col,
                row: click_row,
                modifiers: KeyModifiers::CONTROL,
            }),
            &mut state,
            &mut sessions,
            &geo,
            &config,
            &mut cache,
            &mut dirty,
        );
        assert!(
            state.overlay.is_none(),
            "Ctrl+{button:?} 点击超链接不得弹出右键菜单"
        );
        assert!(
            state.effects.iter().any(|eff| matches!(
                eff,
                Effect::OpenBrowser { url } if url == "https://example.com/news"
            )),
            "Ctrl+{button:?} 点击超链接应立即推入 OpenBrowser：{:?}",
            state.effects
        );
    }
}
