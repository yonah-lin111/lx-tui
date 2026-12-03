use super::*;
use crate::app::state::AgentPromptPairState;

fn sync_icon_span(state: &AppState, item_index: usize) -> (String, Color, Modifier, Color) {
    use unicode_width::UnicodeWidthStr;
    let view = view_for(state);
    let sections = layout::sidebar_sections(view.left_panel, false).expect("sections are visible");
    let buffer = render_buffer(state);
    let y = sections.agents.y + u16::try_from(item_index * 2 + 1).expect("row fits u16");
    let has_bar = agent_scrollbar(&view, state).is_some();
    let content_right = view
        .left_panel
        .right()
        .saturating_sub(1 + u16::from(has_bar));
    let width = u16::try_from(text::AGENT_PROMPT_SYNC_ICON.width()).expect("icon width");
    let start_x = content_right.saturating_sub(width);
    let text: String = (start_x..content_right)
        .map(|x| buffer[(x, y)].symbol())
        .collect();
    let cell = &buffer[(start_x + 1, y)];
    (text, cell.fg, cell.modifier, cell.bg)
}

#[test]
fn bound_agent_renders_sync_icon_at_line2_right_and_highlights_magenta_when_synced() {
    // 1. 未绑定 Agent 不绘制 `[⇄]`。
    let mut unbound = AppState::demo();
    add_agent(&mut unbound, AgentKind::Claude, AgentState::Idle);
    assert!(!agent_item_line(&unbound, 0, 1).contains(text::AGENT_PROMPT_SYNC_ICON));
    assert_eq!(agent_items(&unbound)[0].pair_state, None);

    // 2. 已绑定但 Prompt 未打开该页：第 2 行最右侧绘制默认前景色 `[⇄]`（同未打开 `[rec]`）。
    let mut state = state_with_bound_title(Some(TemplateStatus::Todo));
    assert_eq!(
        agent_items(&state)[0].pair_state,
        Some(AgentPromptPairState::Bound)
    );
    let line0 = agent_item_line(&state, 0, 0);
    let line = agent_item_line(&state, 0, 1);
    assert!(line.starts_with(text::AGENT_TREE_LEAF), "{line:?}");
    assert!(line.ends_with(text::AGENT_PROMPT_SYNC_ICON), "{line:?}");
    let name_col = line0[..line0.find("lx").expect("agent name")]
        .chars()
        .count();
    let leaf_col = line[..line.find("└─").expect("leaf")].chars().count();
    assert_eq!(name_col, 4);
    assert_eq!(leaf_col, name_col);
    let (sym, fg, modifier, _) = sync_icon_span(&state, 0);
    assert_eq!(sym, text::AGENT_PROMPT_SYNC_ICON);
    assert_eq!(fg, Color::Reset, "未同步时使用默认前景色");
    assert!(!modifier.contains(Modifier::DIM));
    assert!(!modifier.contains(Modifier::BOLD));

    // 3. 右侧同时打开该绑定页：两侧配对，`[⇄]` 亮品红加粗。
    assert!(update::open_prompt_page(
        &mut state,
        7,
        PromptPageId::Saved(9)
    ));
    assert_eq!(
        agent_items(&state)[0].pair_state,
        Some(AgentPromptPairState::Synced)
    );
    let (sym, fg, modifier, _) = sync_icon_span(&state, 0);
    assert_eq!(sym, text::AGENT_PROMPT_SYNC_ICON);
    assert_eq!(fg, Color::Magenta, "已同步时品红色高亮");
    assert!(modifier.contains(Modifier::BOLD), "已同步时加粗");
    assert!(!modifier.contains(Modifier::DIM));

    // 4. 悬停该行：保留灰底与品红前景。
    state.agent_hover = Some(0);
    let (sym, fg, modifier, bg) = sync_icon_span(&state, 0);
    assert_eq!(sym, text::AGENT_PROMPT_SYNC_ICON);
    assert_eq!(fg, Color::Magenta, "悬停不得覆盖品红同步色");
    assert!(modifier.contains(Modifier::BOLD));
    assert_eq!(
        bg,
        style::selection().bg.expect("selection background"),
        "悬停底色保留"
    );
}

#[test]
fn narrow_sidebar_truncates_title_before_sync_icon() {
    use unicode_width::UnicodeWidthStr;

    let mut state = state_with_bound_title(Some(TemplateStatus::Todo));
    let pane = state.active_tab().layout.focus();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .set_agent_title_override(
            AgentKind::Lx,
            Some(AgentTitleOverride {
                text: "Very long prompt title that must ellipsize before icon".to_string(),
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
    assert!(
        line.ends_with(text::AGENT_PROMPT_SYNC_ICON),
        "窄宽下优先保留最右侧同步图标: {line:?}"
    );
    assert!(line.contains('…'), "标题优先截断: {line:?}");

    // 缩窄到最小侧栏宽度（18 列）仍保留 4 格前缀、截断标题与最右侧 `[⇄]`。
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
    assert!(
        narrow_line.ends_with(text::AGENT_PROMPT_SYNC_ICON),
        "最小侧栏宽度下保留最右侧 `[⇄]`: {narrow_line:?}"
    );
    assert!(narrow_line.contains('…'), "{narrow_line:?}");
}

#[test]
fn agent_sync_at_hits_line2_icon_only_and_accounts_for_scrollbar() {
    use unicode_width::UnicodeWidthStr;

    let mut state = state_with_bound_title(Some(TemplateStatus::Todo));
    let view = view_for(&state);
    let sections = layout::sidebar_sections(view.left_panel, false).expect("sections");
    let icon_w = u16::try_from(text::AGENT_PROMPT_SYNC_ICON.width()).expect("icon width");
    let icon_start = sections.agents.right().saturating_sub(icon_w);
    let line1_y = sections.agents.y;
    let line2_y = sections.agents.y + 1;

    for offset in 0..icon_w {
        assert_eq!(
            agent_sync_at(&view, &state, icon_start + offset, line2_y),
            Some(0),
            "`[⇄]` 第 {offset} 列应命中"
        );
    }
    assert_eq!(
        agent_sync_at(&view, &state, icon_start.saturating_sub(1), line2_y),
        None,
        "标题/空白列不命中 `[⇄]`"
    );
    assert_eq!(
        agent_sync_at(&view, &state, icon_start, line1_y),
        None,
        "第 1 行不命中 `[⇄]`"
    );

    // 溢出出现滚动条时：`[⇄]` 自动左移一列避开滚动条，命中区同步对齐。
    add_agent_tabs(&mut state, 15);
    update::switch_tab(&mut state, 0);
    let bar = agent_scrollbar(&view, &state).expect("scrollbar visible");
    assert_eq!(bar.track.x, sections.agents.right().saturating_sub(1));
    assert_eq!(
        agent_sync_at(&view, &state, bar.track.x, line2_y),
        None,
        "滚动条列不命中 `[⇄]`"
    );
    let bar_icon_start = bar.track.x.saturating_sub(icon_w);
    for offset in 0..icon_w {
        assert_eq!(
            agent_sync_at(&view, &state, bar_icon_start + offset, line2_y),
            Some(0),
            "滚动条左邻 `[⇄]` 第 {offset} 列应命中"
        );
    }
    assert_eq!(
        agent_sync_at(&view, &state, bar_icon_start.saturating_sub(1), line2_y),
        None,
        "`[⇄]` 左侧空白不命中"
    );
}
