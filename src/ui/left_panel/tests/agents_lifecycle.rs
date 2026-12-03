use super::*;
use crate::app::state::{AgentSessionBinding, AgentTitleOverride};
use crate::app::update;
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};

#[test]
fn exited_retained_agent_renders_muted_original_agent_name_and_title_priority() {
    let mut state = AppState::demo();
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
            Some(AgentTitleOverride::custom("Auth Flow")),
        );
        p.set_agent_session(
            AgentKind::Claude,
            Some(AgentSessionBinding {
                session_id: "ses_c1".into(),
                title: Some("Session fallback".into()),
                manual: false,
            }),
        );
    }

    let line1_running = agent_item_line(&state, 0, 0);
    assert!(line1_running.contains("● claude"), "{line1_running:?}");
    assert!(line1_running.contains("[T1 P1]"), "{line1_running:?}");

    // Agent exits -> first line displays muted `○ exited` (forgetting old agent name), line 2 keeps custom title.
    assert!(update::update_pane_agent(&mut state, pane, None));
    let items = agent_items(&state);
    assert_eq!(items.len(), 1);
    assert!(items[0].exited);
    assert_eq!(items[0].label, text::AGENT_EXITED_LABEL);
    assert_eq!(state.agent_entry_count(), 1);

    let view = view_for(&state);
    let sections =
        layout::sidebar_sections(view.left_panel, state.agents_collapsed).expect("agents section");
    assert_eq!(
        agent_item_index_at(&view, &state, sections.agents.x + 2, sections.agents.y),
        Some(0),
        "retained exited agent must remain hit-testable via agent_entry_count()"
    );
    assert_eq!(
        crate::ui::agent_target_at(&view, &state, sections.agents.x + 2, sections.agents.y),
        Some(pane)
    );

    let line1_exited = agent_item_line(&state, 0, 0);
    let line2_exited = agent_item_line(&state, 0, 1);
    assert!(
        line1_exited.contains(&format!(
            "{} {}",
            text::AGENT_STATUS_RING,
            text::AGENT_EXITED_LABEL
        )),
        "exited agent item shows muted exited label on line 1: {line1_exited:?}"
    );
    assert!(
        !line1_exited.contains("claude"),
        "exited agent must not display previous agent name: {line1_exited:?}"
    );
    assert!(line1_exited.contains("[T1 P1]"), "{line1_exited:?}");
    assert!(
        line2_exited.starts_with(&format!("{}Auth Flow", text::AGENT_TREE_LEAF)),
        "{line2_exited:?}"
    );
    let exited_col = line1_exited[..line1_exited.find(text::AGENT_EXITED_LABEL).expect("exited")]
        .chars()
        .count();
    let leaf_col = line2_exited[..line2_exited.find("└─").expect("leaf")]
        .chars()
        .count();
    assert_eq!(exited_col, 4);
    assert_eq!(leaf_col, exited_col);

    let buf = render_buffer(&state);
    let label_x = line1_exited[..line1_exited
        .find(text::AGENT_EXITED_LABEL)
        .expect("label col")]
        .chars()
        .count() as u16;
    assert!(
        buf[(label_x, sections.agents.y)]
            .modifier
            .contains(Modifier::DIM),
        "exited agent label uses muted style"
    );

    // Removing custom title after exit: session was already cleared on exit, so the exited item disappears cleanly.
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .bound_session(AgentKind::Claude),
        None
    );
    update::remove_agent_title(&mut state, 0, 0, pane, AgentKind::Claude);
    assert!(
        agent_items(&state).is_empty(),
        "exited item without custom title or worktree must not retain old session title"
    );

    // Launching a new agent in the same pane restores live agent label on line 1.
    assert!(update::update_pane_agent(
        &mut state,
        pane,
        Some(PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Working,
            title: None,
        }),
    ));
    let line1_relaunched = agent_item_line(&state, 0, 0);
    assert!(line1_relaunched.contains("● codex"), "{line1_relaunched:?}");
}

#[test]
fn exiting_agent_clears_session_title_and_removes_unpinned_item_while_keeping_worktree_as_no_title()
{
    use crate::app::state::AgentWorktreeBinding;
    use std::path::PathBuf;

    // 1. 仅绑定会话的 lx 退出回到 shell：清空会话绑定与 lx_session_id，侧栏整条移除，不残留旧标题。
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    update::update_pane_agent(
        &mut state,
        pane,
        Some(PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Idle,
            title: Some("lx-native · 桌面新建文件夹".into()),
        }),
    );
    update::feed_pane(
        &mut state,
        pane,
        b"\x1b]0;lx-native \xc2\xb7 \xe6\xa1\x8c\xe9\x9d\xa2\xe6\x96\xb0\xe5\xbb\xba\xe6\x96\x87\xe4\xbb\xb6\xe5\xa4\xb9\x07\x1b]777;lx-session;ses_lx_1\x07",
    );
    assert_eq!(agent_items(&state).len(), 1);
    assert_eq!(agent_items(&state)[0].session_title, Some("桌面新建文件夹"));

    assert!(update::update_pane_agent(&mut state, pane, None));
    assert!(
        agent_items(&state).is_empty(),
        "退出仅绑定会话的 lx 后，左侧 Agents 不应残留旧条目与旧标题"
    );
    let p = state.pane_anywhere(pane).expect("pane");
    assert!(!p.terminal_agent_exited);
    assert_eq!(p.bound_session(AgentKind::Lx), None);
    assert_eq!(p.terminal.lx_session_id(), None);

    // 2. 绑定了 worktree（但无手动标题）的 Agent 退出：保留灰色条目，第二行显示 `(no title)` 而非旧会话标题。
    update::update_pane_agent(
        &mut state,
        pane,
        Some(PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Idle,
            title: None,
        }),
    );
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.set_agent_session(
            AgentKind::Lx,
            Some(AgentSessionBinding {
                session_id: "ses_lx_2".into(),
                title: Some("Old session title".into()),
                manual: false,
            }),
        );
        p.set_agent_worktree(
            AgentKind::Lx,
            Some(AgentWorktreeBinding {
                path: PathBuf::from("/repo/.worktrees/feat"),
                branch: Some("feat".into()),
                manual: true,
            }),
        );
    }
    assert!(update::update_pane_agent(&mut state, pane, None));
    let items = agent_items(&state);
    assert_eq!(items.len(), 1);
    assert!(items[0].exited);
    assert_eq!(items[0].session_title, None);
    let line1 = agent_item_line(&state, 0, 0);
    let line2 = agent_item_line(&state, 0, 1);
    let line3 = agents_row_text_at(&state, 2);
    assert!(
        line2.starts_with(&format!(
            "{}{}",
            text::AGENT_TREE_BRANCH,
            text::AGENT_NO_TITLE
        )),
        "有 worktree 绑定但无手动标题的退出项第二行应显示 4 格 ├─ 与 (no title): {line2:?}"
    );
    assert!(
        line3.starts_with(&format!("{}wt: feat", text::AGENT_TREE_LEAF)),
        "有 worktree 绑定的退出项第三行应显示 4 格 └─ wt:: {line3:?}"
    );
    let exited_col = line1[..line1.find(text::AGENT_EXITED_LABEL).expect("exited")]
        .chars()
        .count();
    assert_eq!(exited_col, 4);
    assert_eq!(
        line2[..line2.find("├─").expect("branch")].chars().count(),
        exited_col
    );
    assert_eq!(
        line3[..line3.find("└─").expect("leaf")].chars().count(),
        exited_col
    );
}

#[test]
fn opencode_background_shell_highlights_sidebar_dot_until_idle() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();

    let working_lines = vec![
        "Ask anything".to_string(),
        ".../pane-remote-termi... design.md ↓ 1 shell · 226.9K (22%) · $10.02 ctrl+p commands"
            .to_string(),
    ];
    let snapshot = crate::detect::pane_agent_snapshot("opencode", &working_lines, None);
    update::update_pane_agent(&mut state, pane, snapshot);

    let view = view_for(&state);
    let sections =
        layout::sidebar_sections(view.left_panel, state.agents_collapsed).expect("agents section");
    let dot_pos = (sections.agents.x + 2, sections.agents.y);

    let buf = render_buffer(&state);
    let cell = &buf[dot_pos];
    assert_eq!(cell.symbol(), text::AGENT_STATUS_DOT);
    assert_eq!(cell.fg, Color::Green);
    assert!(cell.modifier.contains(Modifier::BOLD));

    let idle_lines = vec![
        "Ask anything".to_string(),
        "~/proj 226.9K (22%) · $10.02 ctrl+p commands".to_string(),
    ];
    let idle_snapshot = crate::detect::pane_agent_snapshot("opencode", &idle_lines, None);
    update::update_pane_agent(&mut state, pane, idle_snapshot);

    let idle_buf = render_buffer(&state);
    let idle_cell = &idle_buf[dot_pos];
    assert_eq!(idle_cell.symbol(), text::AGENT_STATUS_RING);
    assert_eq!(idle_cell.fg, Color::Reset);
    assert!(idle_cell.modifier.contains(Modifier::DIM));
}
