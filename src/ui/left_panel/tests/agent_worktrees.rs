use std::path::PathBuf;

use super::*;
use crate::app::state::{AgentWorktreeBinding, Direction};
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};

fn setup_mixed_worktree_state() -> (AppState, PaneId, PaneId) {
    let mut state = AppState::demo();
    let pane_a = state.active_tab().layout.focus();
    let pane_b = state
        .active_tab_mut()
        .split_pane(pane_a, Direction::Horizontal)
        .expect("split");

    if let Some(p) = state.pane_mut_anywhere(pane_a) {
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Working,
            title: None,
        });
        p.set_agent_title_override(
            AgentKind::Lx,
            Some(AgentTitleOverride::custom("fix sidebar")),
        );
        p.set_agent_worktree(
            AgentKind::Lx,
            Some(AgentWorktreeBinding {
                path: PathBuf::from("/repo/.worktrees/feat-wt"),
                branch: Some("worktree/feat/wt".to_string()),
                manual: true,
            }),
        );
    }
    if let Some(p) = state.pane_mut_anywhere(pane_b) {
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Idle,
            title: None,
        });
        p.set_agent_title_override(
            AgentKind::Claude,
            Some(AgentTitleOverride::custom("plain task")),
        );
    }
    (state, pane_a, pane_b)
}

#[test]
fn mixed_two_and_three_row_agents_render_connectors_cyan_worktree_and_hover_bg() {
    let (mut state, pane_a, pane_b) = setup_mixed_worktree_state();
    let view = view_for(&state);
    let sections = layout::sidebar_sections(view.left_panel, false).expect("sections");

    // 第 1 条（3 行）：第 2 行用 ├─，第 3 行用 └─ + 青色 worktree 名；第 2 条（2 行）：第 2 行用 └─。
    let row0 = agents_row_text_at(&state, 0);
    let row1 = agents_row_text_at(&state, 1);
    let row2 = agents_row_text_at(&state, 2);
    let row3 = agents_row_text_at(&state, 3);
    let row4 = agents_row_text_at(&state, 4);

    assert!(row0.contains("lx"), "{row0:?}");
    assert!(
        row1.starts_with(&format!("{}fix sidebar", text::AGENT_TREE_BRANCH)),
        "{row1:?}"
    );
    assert!(
        row2.starts_with(&format!("{}wt: feat/wt", text::AGENT_TREE_LEAF)),
        "{row2:?}"
    );
    assert!(row3.contains("claude"), "{row3:?}");
    assert!(
        row4.starts_with(&format!("{}plain task", text::AGENT_TREE_LEAF)),
        "{row4:?}"
    );

    let char_col = |line: &str, needle: &str| {
        line.find(needle)
            .map(|byte| line[..byte].chars().count())
            .expect("needle present")
    };
    let lx_name_col = char_col(&row0, "lx");
    assert_eq!(lx_name_col, 4);
    assert_eq!(char_col(&row1, "├─"), lx_name_col);
    assert_eq!(char_col(&row2, "└─"), lx_name_col);
    let claude_name_col = char_col(&row3, "claude");
    assert_eq!(claude_name_col, 4);
    assert_eq!(char_col(&row4, "└─"), claude_name_col);

    // 验证第 3 行 `wt: ` 保持 muted、worktree 名为青色（同 Workspaces 子项）。
    let buf = render_buffer(&state);
    let line3_y = sections.agents.y + 2;
    let wt_prefix_x = (sections.agents.x..sections.agents.right())
        .find(|&x| buf[(x, line3_y)].symbol() == "w")
        .expect("wt: cell");
    assert!(buf[(wt_prefix_x, line3_y)].modifier.contains(Modifier::DIM));
    let wt_start_x = (wt_prefix_x..sections.agents.right())
        .find(|&x| buf[(x, line3_y)].symbol() == "f")
        .expect("worktree cell");
    assert_eq!(
        buf[(wt_start_x, line3_y)].fg,
        style::workspace_worktree().fg.expect("cyan fg")
    );

    // hover 第 0 条：3 行整块反显且保留 worktree 青色前景。
    state.agent_hover = Some(0);
    let hovered = render_buffer(&state);
    let sel_bg = style::selection().bg.expect("selection bg");
    for offset in 0..3u16 {
        let y = sections.agents.y + offset;
        assert_eq!(hovered[(sections.agents.x + 1, y)].bg, sel_bg);
    }
    assert_eq!(
        hovered[(wt_start_x, line3_y)].fg,
        style::workspace_worktree().fg.expect("cyan fg preserved")
    );
    assert_eq!(hovered[(wt_start_x, line3_y)].bg, sel_bg);

    // 点击第 3 行（row offset 2）命中第 0 条（pane_a），第 4 行命中第 1 条（pane_b）。
    assert_eq!(
        agent_target_at(&view, &state, sections.agents.x + 2, sections.agents.y + 2),
        Some(pane_a)
    );
    assert_eq!(
        agent_target_at(&view, &state, sections.agents.x + 2, sections.agents.y + 3),
        Some(pane_b)
    );
    assert_eq!(
        agent_target_at(&view, &state, sections.agents.x + 2, sections.agents.y + 4),
        Some(pane_b)
    );
}

#[test]
fn mixed_height_truncation_leaves_partial_bottom_unhittable_and_line2_has_no_sync_icon() {
    let (mut state, pane_a, _pane_b) = setup_mixed_worktree_state();
    // 给第 1 条绑定一个 Prompt 页，确认第 2 行不再绘制 `[⇄]` 按钮。
    let page = PromptPage::saved_at(11, "Prompt WT", "body", 100);
    let item = PromptItem {
        id: 21,
        folder_id: None,
        name: "Prompt WT".to_string(),
        active_page: page.id,
        pages: vec![page],
    };
    let panel = &mut state.active_workspace_mut().prompt_panel;
    panel.tree = PromptTree::new();
    panel.tree.replace(Vec::new(), vec![item]);
    state
        .pane_mut_anywhere(pane_a)
        .expect("pane")
        .set_agent_title_override(
            AgentKind::Lx,
            Some(AgentTitleOverride {
                text: "Prompt WT".to_string(),
                prompt: Some(AgentPromptRef {
                    item_id: 21,
                    page_id: PromptPageId::Saved(11),
                }),
            }),
        );

    let view = layout::ViewLayout {
        // 构造 agents 高度 = 4：第 0 条占 3 行，第 1 条占 2 行放不下，第 4 行留空不命中！
        left_panel: Rect::new(0, 0, 40, 11),
        ..view_for(&state)
    };
    let sections = layout::sidebar_sections(view.left_panel, false).expect("sections");
    assert_eq!(sections.agents.height, 4);
    assert_eq!(agent_list_rows(&view, &state), Some(1));
    assert_eq!(
        agent_item_index_at(&view, &state, sections.agents.x + 2, sections.agents.y + 3),
        None,
        "剩余 1 行不足第 1 条高度（2 行），不得命中残缺条目"
    );

    assert!(!agent_item_line(&state, 0, 1).contains(text::AGENT_PROMPT_SYNC_ICON));
}

#[test]
fn variable_height_scroll_bounds_and_scrollbar_math_match_visual_rows() {
    let heights = vec![3, 2, 3, 2];
    // list_height = 5：末尾 [3, 2] 刚好占 5 行，最大滚动起点 = 2。
    assert_eq!(update::max_agent_scroll(&heights, 5), 2);
    // list_height = 4：末尾只有 [2]（[3, 2] = 5 > 4），最大滚动起点 = 3。
    assert_eq!(update::max_agent_scroll(&heights, 4), 3);

    let mut state = AppState::demo();
    add_agent_tabs(&mut state, 7);
    for (idx, (_, pane_id)) in state.agent_panes().into_iter().enumerate() {
        if idx % 2 == 0
            && let Some(p) = state.pane_mut_anywhere(pane_id)
        {
            p.set_agent_worktree(
                AgentKind::Lx,
                Some(AgentWorktreeBinding {
                    path: PathBuf::from(format!("/repo/.worktrees/wt-{idx}")),
                    branch: Some(format!("feat/wt-{idx}")),
                    manual: false,
                }),
            );
        }
    }
    let view = view_for(&state);
    let list_h = agents_list_height(&view, &state).expect("list height");
    let bar = agent_scrollbar(&view, &state).expect("scrollbar visible");
    assert_eq!(
        bar.total,
        state
            .agent_entries()
            .iter()
            .map(|e| if e.has_worktree { 3 } else { 2 })
            .sum::<usize>()
    );

    // 滚动到最大起点后再 clamp 不会越界，且最后一条完整可见。
    assert!(update::scroll_agent_list(&mut state, 100, list_h));
    assert!(!update::clamp_agent_scroll(&mut state, list_h));
    let slots = visible_agent_slots(
        &state
            .agent_entries()
            .into_iter()
            .map(|e| agent_item_height(e.has_worktree))
            .collect::<Vec<_>>(),
        state.agent_scroll,
        list_h,
    );
    assert_eq!(
        slots.last().map(|s| s.index),
        Some(state.agent_entries().len() - 1)
    );
}

#[test]
fn two_row_viewport_skips_oversized_three_row_item_and_clamps_max_scroll() {
    assert_eq!(
        visible_agent_slots(&[3, 2], 0, 2),
        vec![VisibleAgentSlot {
            index: 1,
            y_offset: 0,
            height: 2,
        }]
    );
    assert_eq!(visible_agent_slots(&[3], 0, 2), Vec::new());
    assert_eq!(update::max_agent_scroll(&[2, 3], 2), 0);
    assert_eq!(update::max_agent_scroll(&[3, 2, 3], 2), 1);
    assert_eq!(update::max_agent_scroll(&[3, 3], 2), 0);

    let (mut state, _pane_a, pane_b) = setup_mixed_worktree_state();
    let view = layout::ViewLayout {
        // 构造 agents 高度 = 2：inner.height = 6 -> divider_row = 3 -> agents.height = 2。
        left_panel: Rect::new(0, 0, 40, 8),
        ..view_for(&state)
    };
    let sections = layout::sidebar_sections(view.left_panel, false).expect("sections");
    assert_eq!(sections.agents.height, 2);
    assert_eq!(agent_list_rows(&view, &state), Some(1));
    assert_eq!(
        agent_target_at(&view, &state, sections.agents.x + 2, sections.agents.y),
        Some(pane_b)
    );
    state.agent_scroll = 0;
    let config = crate::ui::test_support::desktop_config();
    let real_view = layout::compute(
        Rect::new(0, 0, 100, 8),
        &config,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    );
    let real_sections = layout::sidebar_sections(real_view.left_panel, false).expect("sections");
    assert_eq!(real_sections.agents.height, 2);
    let mut terminal =
        RatatuiTerminal::new(TestBackend::new(100, 8)).expect("test backend is infallible");
    terminal
        .draw(|frame| {
            crate::ui::left_panel::render(frame, real_view.left_panel, &state);
        })
        .expect("draw succeeds");
    let buf = terminal.backend().buffer();
    let row0: String = (real_sections.agents.x..real_sections.agents.right())
        .map(|x| buf[(x, real_sections.agents.y)].symbol())
        .collect();
    assert!(
        row0.contains("claude"),
        "skipped 3-row item, drew 2-row item: {row0:?}"
    );
}

#[test]
fn narrow_sidebar_truncates_worktree_line_safely_with_four_space_indent() {
    use unicode_width::UnicodeWidthStr;

    let (mut state, _pane_a, _pane_b) = setup_mixed_worktree_state();
    state.sidebar_width = 18;
    let view = view_for(&state);
    let sections = layout::sidebar_sections(view.left_panel, false).expect("sections");
    let width = usize::from(sections.agents.width);

    let row1 = agents_row_text_at(&state, 1);
    let row2 = agents_row_text_at(&state, 2);
    assert!(row1.starts_with(text::AGENT_TREE_BRANCH), "{row1:?}");
    assert!(row2.starts_with(text::AGENT_TREE_LEAF), "{row2:?}");
    assert_eq!(row1.width(), width, "{row1:?}");
    assert_eq!(row2.width(), width, "{row2:?}");
    assert!(
        row2.contains("wt:") && row2.contains('…'),
        "narrow sidebar keeps wt: prefix and truncates branch: {row2:?}"
    );
}

#[test]
fn bound_agent_context_menu_renders_copy_worktree_path_after_unbind_worktree() {
    let (mut state, _pane_a, _pane_b) = setup_mixed_worktree_state();
    // 条目 0 已绑定 worktree；打开其右键菜单并渲染浮层，核实英文文案与紧跟顺序。
    update::open_agent_menu(&mut state, 0, (4, 2));
    let mut terminal =
        RatatuiTerminal::new(TestBackend::new(80, 24)).expect("test backend is infallible");
    terminal
        .draw(|frame| {
            crate::ui::overlay::render(frame, frame.area(), &state);
        })
        .expect("draw succeeds");
    let buf = terminal.backend().buffer();
    let lines: Vec<String> = (0..24)
        .map(|y| (0..80).map(|x| buf[(x, y)].symbol()).collect::<String>())
        .collect();
    let unbind_row = lines
        .iter()
        .position(|line| line.contains(text::MENU_UNBIND_WORKTREE))
        .expect("menu renders Unbind worktree");
    let copy_row = lines
        .iter()
        .position(|line| line.contains(text::MENU_COPY_AGENT_WORKTREE_PATH))
        .expect("menu renders Copy worktree path");
    assert_eq!(
        copy_row,
        unbind_row + 1,
        "rendered menu must place 'Copy worktree path' directly after 'Unbind worktree'"
    );
}
