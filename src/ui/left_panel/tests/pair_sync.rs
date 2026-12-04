use super::*;
use crate::app::state::AgentPromptPairState;

fn agent_name_cell(state: &AppState, item_index: usize) -> (Color, Modifier, Color) {
    let view = view_for(state);
    let sections = layout::sidebar_sections(view.left_panel, false).expect("sections are visible");
    let buffer = render_buffer(state);
    let y = sections.agents.y + u16::try_from(item_index * 2).expect("row fits u16");
    // 2 列选中标记 + 2 列状态圆点，第 1 行 Agent 名称从 x + 4 开始。
    let cell = &buffer[(sections.agents.x + 4, y)];
    (cell.fg, cell.modifier, cell.bg)
}

#[test]
fn bound_agent_hides_sync_icon_and_colors_name_purple_only_when_synced() {
    // 1. 未绑定 Agent 不绘制 `[⇄]`，名称使用默认强前景色。
    let mut unbound = AppState::demo();
    add_agent(&mut unbound, AgentKind::Claude, AgentState::Idle);
    assert!(!agent_item_line(&unbound, 0, 1).contains(text::AGENT_PROMPT_SYNC_ICON));
    assert_eq!(agent_items(&unbound)[0].pair_state, None);
    let (fg, _, _) = agent_name_cell(&unbound, 0);
    assert_ne!(fg, Color::Magenta);
    assert_ne!(fg, Color::Indexed(139));

    // 2. 已绑定但 Prompt 未打开该页（Bound）：第 2 行不绘制 `[⇄]`，名称不变紫。
    let mut state = state_with_bound_title(Some(TemplateStatus::Todo));
    assert_eq!(
        agent_items(&state)[0].pair_state,
        Some(AgentPromptPairState::Bound)
    );
    let line0 = agent_item_line(&state, 0, 0);
    let line = agent_item_line(&state, 0, 1);
    assert!(line.starts_with(text::AGENT_TREE_LEAF), "{line:?}");
    assert!(!line.contains(text::AGENT_PROMPT_SYNC_ICON), "{line:?}");
    let name_col = line0[..line0.find("lx").expect("agent name")]
        .chars()
        .count();
    let leaf_col = line[..line.find("└─").expect("leaf")].chars().count();
    assert_eq!(name_col, 4);
    assert_eq!(leaf_col, name_col);
    let (fg, _, _) = agent_name_cell(&state, 0);
    assert_ne!(fg, Color::Magenta, "未同步时名称不变紫");
    assert_ne!(fg, Color::Indexed(139));

    // 3. 右侧同时打开该绑定页（Synced）：活跃条目第 1 行名称亮品红加粗，无 DIM。
    assert!(update::open_prompt_page(
        &mut state,
        7,
        PromptPageId::Saved(9)
    ));
    assert_eq!(
        agent_items(&state)[0].pair_state,
        Some(AgentPromptPairState::Synced)
    );
    let (fg, modifier, _) = agent_name_cell(&state, 0);
    assert_eq!(fg, Color::Magenta, "已同步活跃名称亮品红高亮");
    assert!(modifier.contains(Modifier::BOLD), "已同步活跃名称加粗");
    assert!(!modifier.contains(Modifier::DIM));

    // 4. 悬停该行：保留灰底与品红前景。
    state.agent_hover = Some(0);
    let (fg, modifier, bg) = agent_name_cell(&state, 0);
    assert_eq!(fg, Color::Magenta, "悬停不得覆盖品红同步色");
    assert!(modifier.contains(Modifier::BOLD));
    assert_eq!(
        bg,
        style::selection().bg.expect("selection background"),
        "悬停底色保留"
    );

    // 5. 已退出（exited）且 Synced 的条目：非悬停与悬停态均使用柔和灰紫色（139）且不加粗。
    let pane = state.active_tab().layout.focus();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .terminal_agent_exited = true;
    state.pane_mut_anywhere(pane).expect("pane").agent = None;
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .set_agent_title_override(
            AgentKind::Claude,
            Some(AgentTitleOverride {
                text: "Auth Flow".to_string(),
                prompt: Some(AgentPromptRef {
                    item_id: 7,
                    page_id: PromptPageId::Saved(9),
                }),
            }),
        );
    assert_eq!(
        agent_items(&state)[0].pair_state,
        Some(AgentPromptPairState::Synced)
    );
    assert!(agent_items(&state)[0].exited);
    state.agent_hover = None;
    let (fg, modifier, _) = agent_name_cell(&state, 0);
    assert_eq!(
        fg,
        Color::Indexed(139),
        "非悬停已退出同步名称使用柔和灰紫色"
    );
    assert!(
        !modifier.contains(Modifier::BOLD),
        "非悬停已退出同步名称不加粗"
    );
    assert!(!modifier.contains(Modifier::DIM));

    state.agent_hover = Some(0);
    let (fg, modifier, bg) = agent_name_cell(&state, 0);
    assert_eq!(fg, Color::Indexed(139), "悬停已退出同步名称保留柔和灰紫色");
    assert!(
        !modifier.contains(Modifier::BOLD),
        "悬停已退出同步名称不加粗"
    );
    assert!(!modifier.contains(Modifier::DIM));
    assert_eq!(bg, style::selection().bg.expect("selection background"));
}

#[test]
fn narrow_sidebar_uses_full_line2_width_without_sync_icon() {
    use unicode_width::UnicodeWidthStr;

    let mut state = state_with_bound_title(Some(TemplateStatus::Todo));
    let pane = state.active_tab().layout.focus();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .set_agent_title_override(
            AgentKind::Lx,
            Some(AgentTitleOverride {
                text: "Very long prompt title that uses full line2 width without icon".to_string(),
                prompt: Some(AgentPromptRef {
                    item_id: 7,
                    page_id: PromptPageId::Saved(9),
                }),
            }),
        );
    let view = view_for(&state);
    let sections = layout::sidebar_sections(view.left_panel, false).expect("sections");
    let line = agent_item_line(&state, 0, 1);
    assert_eq!(line.width(), usize::from(sections.agents.width));
    assert!(line.starts_with(text::AGENT_TREE_LEAF), "{line:?}");
    assert!(!line.contains(text::AGENT_PROMPT_SYNC_ICON), "{line:?}");
    assert!(line.contains('…'), "超宽标题截断: {line:?}");

    // 缩窄到最小侧栏宽度（18 列）仍保留 4 格前缀并完整占用剩余列显示截断标题。
    state.sidebar_width = 18;
    let narrow_view = view_for(&state);
    let narrow_sections =
        layout::sidebar_sections(narrow_view.left_panel, false).expect("narrow sections");
    let narrow_line = agent_item_line(&state, 0, 1);
    assert_eq!(
        narrow_line.width(),
        usize::from(narrow_sections.agents.width)
    );
    assert!(
        narrow_line.starts_with(text::AGENT_TREE_LEAF),
        "最小侧栏宽度下保持 4 格前缀: {narrow_line:?}"
    );
    assert!(!narrow_line.contains(text::AGENT_PROMPT_SYNC_ICON));
    assert!(narrow_line.contains('…'), "{narrow_line:?}");
}
