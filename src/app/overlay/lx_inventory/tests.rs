use super::*;
use crate::app::state::{AgentsMdSourceEntry, Direction, McpCatalogEntry, WorkspaceGit};
use crate::config::mcp::McpScope;
use crate::skills::{SkillEntry, SkillScope, SkillSource};
use crate::tiling::PaneId;

#[test]
fn build_items_for_agents_md_preserves_global_and_project_paths() {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    let cwd = PathBuf::from("/work/my-repo");
    state.workspaces[0].cwd = Some(cwd.clone());
    state.workspaces[0].git = None;
    state.agents_md_sources.insert(
        Some(cwd.clone()),
        vec![
            AgentsMdSourceEntry {
                path: PathBuf::from("/tmp/global/AGENTS.md"),
                is_global: true,
                is_empty: true,
            },
            AgentsMdSourceEntry {
                path: cwd.join("AGENTS.override.md"),
                is_global: false,
                is_empty: false,
            },
        ],
    );

    let items = build_lx_inventory_items(&state, pane, LxInventoryKind::AgentsMd);
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].name, "AGENTS.md");
    assert_eq!(items[0].scope, "global");
    assert_eq!(items[0].status.as_deref(), Some("empty"));
    assert_eq!(
        items[0].reveal_path,
        Some(PathBuf::from("/tmp/global/AGENTS.md"))
    );
    assert_eq!(items[1].name, "AGENTS.override.md");
    assert_eq!(items[1].scope, "project");
    assert_eq!(items[1].status, None);
    assert_eq!(items[1].reveal_path, Some(cwd.join("AGENTS.override.md")));
}

#[test]
fn build_items_for_mcp_maps_scopes_config_paths_and_pane_disabled_state() {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    let root = PathBuf::from("/work/mcp-repo");
    state.workspaces[0].cwd = Some(root.clone());
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: root.clone(),
        checkout_path: root.clone(),
        branch: Some("dev".into()),
        main_branch: Some("dev".into()),
        is_linked: false,
    });
    state.mcp_catalog.insert(
        root,
        vec![
            McpCatalogEntry {
                name: "ctx7".into(),
                summary: "stdio · npx ctx7".into(),
                config_enabled: true,
                runtime: McpRuntimeState::Ready { tools: 2 },
                scope: McpScope::User,
                config_path: PathBuf::from("/tmp/user/mcp.json"),
            },
            McpCatalogEntry {
                name: "broken".into(),
                summary: "http · https://127.0.0.1:9000".into(),
                config_enabled: true,
                runtime: McpRuntimeState::Failed {
                    error: "\x1b[31mbad handshake\x1b[0m\ntrace".into(),
                },
                scope: McpScope::Project,
                config_path: PathBuf::from("/tmp/project/repo.json"),
            },
            McpCatalogEntry {
                name: "muted".into(),
                summary: "stdio · muted".into(),
                config_enabled: true,
                runtime: McpRuntimeState::Ready { tools: 1 },
                scope: McpScope::User,
                config_path: PathBuf::from("/tmp/user/mcp.json"),
            },
            McpCatalogEntry {
                name: "off".into(),
                summary: "stdio · off".into(),
                config_enabled: false,
                runtime: McpRuntimeState::Connecting,
                scope: McpScope::Project,
                config_path: PathBuf::new(),
            },
        ],
    );
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .set_mcp_server_disabled("muted", true);

    let items = build_lx_inventory_items(&state, pane, LxInventoryKind::Mcp);
    assert_eq!(items.len(), 4);

    assert_eq!(items[0].name, "ctx7");
    assert_eq!(items[0].scope, "");
    assert_eq!(items[0].detail, "2 tools");
    assert_eq!(
        items[0].status.as_deref(),
        Some(crate::ui::text::LX_MCP_STATUS_CONNECTED)
    );
    assert!(!items[0].is_error);
    assert_eq!(
        items[0].reveal_path,
        Some(PathBuf::from("/tmp/user/mcp.json"))
    );

    assert_eq!(items[1].name, "broken");
    assert_eq!(items[1].scope, "");
    assert_eq!(items[1].detail, "-");
    assert_eq!(
        items[1].status.as_deref(),
        Some(crate::ui::text::LX_MCP_STATUS_FAILED)
    );
    assert!(items[1].is_error);
    assert_eq!(
        items[1].reveal_path,
        Some(PathBuf::from("/tmp/project/repo.json"))
    );

    assert_eq!(items[2].detail, "-");
    assert_eq!(
        items[2].status.as_deref(),
        Some(crate::ui::text::LX_MCP_STATUS_DISABLED)
    );
    assert!(items[2].is_error);

    assert_eq!(items[3].detail, "-");
    assert_eq!(
        items[3].status.as_deref(),
        Some(crate::ui::text::LX_MCP_STATUS_DISABLED_SETTINGS)
    );
    assert!(items[3].is_error);
    assert_eq!(items[3].reveal_path, None);
}

#[test]
fn build_items_for_skills_maps_scopes_statuses_and_skill_md_paths() {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .set_mention_skills(vec![
            SkillEntry {
                name: "grill-me".into(),
                description: "Grill design".into(),
                path: PathBuf::from("/tmp/skills/grill-me/SKILL.md"),
                scope: SkillScope::User,
                source: SkillSource::Lx,
                enabled: true,
                shadowed_by: None,
            },
            SkillEntry {
                name: "helper".into(),
                description: "Project agent skill".into(),
                path: PathBuf::from("/repo/.agents/skills/helper/SKILL.md"),
                scope: SkillScope::Project,
                source: SkillSource::Agents,
                enabled: false,
                shadowed_by: None,
            },
            SkillEntry {
                name: "sys".into(),
                description: "Builtin skill".into(),
                path: PathBuf::from("/tmp/system/sys/SKILL.md"),
                scope: SkillScope::User,
                source: SkillSource::System,
                enabled: true,
                shadowed_by: Some(PathBuf::from("/repo/sys/SKILL.md")),
            },
        ]);

    let items = build_lx_inventory_items(&state, pane, LxInventoryKind::Skills);
    assert_eq!(items.len(), 3);

    assert_eq!(items[0].scope, "user");
    assert_eq!(items[0].status.as_deref(), Some("ready"));
    assert_eq!(
        items[0].reveal_path,
        Some(PathBuf::from("/tmp/skills/grill-me/SKILL.md"))
    );

    assert_eq!(items[1].scope, "project · agents");
    assert_eq!(items[1].status.as_deref(), Some("disabled"));

    assert_eq!(items[2].scope, "system");
    assert_eq!(items[2].status.as_deref(), Some("shadowed"));
}

#[test]
fn pane_badge_omits_single_pane_and_formats_multi_pane_and_multi_tab() {
    let mut state = AppState::demo_lx();
    let p1 = state.active_tab().layout.focus();
    assert_eq!(pane_badge_for(&state, p1), None, "单标签单窗格省略徽标");

    let p2 = state
        .active_tab_mut()
        .split_pane(p1, Direction::Horizontal)
        .expect("split");
    assert_eq!(pane_badge_for(&state, p1).as_deref(), Some("[T1 P1]"));
    assert_eq!(pane_badge_for(&state, p2).as_deref(), Some("[T1 P2]"));

    // 单个标签仅 1 窗格但工作区有多个标签时，仍应显示徽标。
    let mut multi_tab = AppState::demo_lx();
    let t1_p1 = multi_tab.active_tab().layout.focus();
    multi_tab
        .active_workspace_mut()
        .tabs
        .push(crate::app::state::Tab::single_terminal());
    let t2_p1 = multi_tab.active_workspace().tabs[1].layout.focus();
    assert_eq!(
        pane_badge_for(&multi_tab, t1_p1).as_deref(),
        Some("[T1 P1]")
    );
    assert_eq!(
        pane_badge_for(&multi_tab, t2_p1).as_deref(),
        Some("[T2 P1]")
    );

    // 独立 lx 模式下恒为 None。
    let standalone = AppState::standalone_lx();
    let sp = standalone.standalone_pane_id().expect("standalone pane");
    assert_eq!(pane_badge_for(&standalone, sp), None);

    // 未知窗格返回 None。
    assert_eq!(pane_badge_for(&state, PaneId::alloc()), None);
}

#[test]
fn overlay_navigation_tracks_window_smoothly_without_jumping() {
    let items: Vec<LxInventoryItem> = (0..10)
        .map(|i| LxInventoryItem {
            name: format!("item-{i}"),
            scope: "user".into(),
            status: None,
            is_error: false,
            detail: format!("/tmp/{i}"),
            reveal_path: Some(PathBuf::from(format!("/tmp/{i}"))),
        })
        .collect();
    let mut overlay =
        LxInventoryOverlay::new(LxInventoryKind::Skills, PaneId::alloc(), None, items);
    let visible = 4;

    assert_eq!(overlay.effective_start(visible), 0);
    // 向下到第 4 项（下标 3）：仍在 [0..4) 内，窗口不动。
    for _ in 0..3 {
        assert!(overlay.move_selection(1, visible));
    }
    assert_eq!(overlay.selected, 3);
    assert_eq!(overlay.effective_start(visible), 0);

    // 再向下到下标 4：窗口推进到 [1..5)。
    assert!(overlay.move_selection(1, visible));
    assert_eq!(overlay.selected, 4);
    assert_eq!(overlay.effective_start(visible), 1);

    // 向上回下标 3：仍在 [1..5) 内，窗口保持 1（不跳回 0）。
    assert!(overlay.move_selection(-1, visible));
    assert_eq!(overlay.selected, 3);
    assert_eq!(overlay.effective_start(visible), 1);

    // 滚轮滚动解锁跟随：manual_scroll 为 true，选中项不动。
    assert!(overlay.scroll_viewport(2, 1, visible));
    assert!(overlay.manual_scroll);
    assert_eq!(overlay.effective_start(visible), 3);
    assert_eq!(overlay.selected, 3);

    // 键盘移动后解除 manual_scroll 并重新对齐。
    assert!(overlay.move_selection(-1, visible));
    assert!(!overlay.manual_scroll);
    assert_eq!(overlay.selected, 2);
    assert_eq!(overlay.effective_start(visible), 2);
}
