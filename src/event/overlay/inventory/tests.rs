use std::collections::HashMap;
use std::path::PathBuf;

use crossterm::event::{
    Event as TerminalEvent, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::effects::Effect;
use crate::app::overlay::{LxInventoryItem, LxInventoryKind, LxInventoryOverlay, Overlay};
use crate::app::state::{AgentsMdSourceEntry, AppState, McpCatalogEntry};
use crate::app::toast::ToastKind;
use crate::config::mcp::McpScope;
use crate::event::handle_terminal_event;
use crate::event::tests::test_support::{desktop_config, geometry};
use crate::skills::{SkillEntry, SkillScope, SkillSource};
use crate::ui;

fn make_overlay_state(items: Vec<LxInventoryItem>) -> (AppState, Rect) {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    state.overlay = Some(Overlay::LxInventory(LxInventoryOverlay::new(
        LxInventoryKind::AgentsMd,
        pane,
        None,
        items,
    )));
    (state, Rect::new(0, 0, 120, 40))
}

fn sample_items() -> Vec<LxInventoryItem> {
    vec![
        LxInventoryItem {
            name: "AGENTS.md".into(),
            scope: "global".into(),
            status: None,
            is_error: false,
            detail: "~/.lx-t-dev/AGENTS.md".into(),
            reveal_path: Some(PathBuf::from("/tmp/global/AGENTS.md")),
        },
        LxInventoryItem {
            name: "AGENTS.override.md".into(),
            scope: "project".into(),
            status: None,
            is_error: false,
            detail: "/repo/AGENTS.override.md".into(),
            reveal_path: Some(PathBuf::from("/repo/AGENTS.override.md")),
        },
        LxInventoryItem {
            name: "missing".into(),
            scope: "project".into(),
            status: Some("disabled".into()),
            is_error: false,
            detail: "no path".into(),
            reveal_path: None,
        },
    ]
}

#[test]
fn home_inventory_click_opens_respective_modal_for_agents_md_mcp_and_skills() {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    let root = PathBuf::from("/tmp/lx-home-click-test");
    state.workspaces[0].cwd = Some(root.clone());
    state.workspaces[0].git = None;
    state.agents_md_inventory.insert(Some(root.clone()), 1);
    state.agents_md_sources.insert(
        Some(root.clone()),
        vec![AgentsMdSourceEntry {
            path: root.join("AGENTS.md"),
            is_global: false,
            is_empty: false,
        }],
    );
    state.mcp_catalog.insert(
        root.clone(),
        vec![McpCatalogEntry {
            name: "ctx7".into(),
            summary: "stdio · npx ctx7".into(),
            config_enabled: true,
            runtime: crate::app::state::McpRuntimeState::Ready { tools: 2 },
            scope: McpScope::User,
            config_path: PathBuf::from("/tmp/mcp.json"),
        }],
    );
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .set_mention_skills(vec![SkillEntry {
            name: "skill-a".into(),
            description: "desc".into(),
            path: PathBuf::from("/tmp/skill-a/SKILL.md"),
            scope: SkillScope::User,
            source: SkillSource::Lx,
            enabled: true,
            shadowed_by: None,
        }]);
    state.skill_inventory.insert(
        Some(root),
        crate::app::state::lx::StartupCount {
            total: 1,
            ready: 1,
            errors: 0,
            loading: false,
        },
    );
    state.sync_lx_inventory();

    let config = desktop_config();
    let geo = geometry(&state, &config, Rect::new(0, 0, 140, 40));
    let pane_rect = geo
        .rects
        .iter()
        .find(|(id, _)| *id == pane)
        .map(|(_, r)| *r)
        .expect("pane rect");
    let inner = crate::tiling::pane_inner_rect(pane_rect);
    let mut buf = Buffer::empty(inner);
    ui::main_content::lx::render(
        inner,
        &mut buf,
        &state.pane_anywhere(pane).expect("pane").lx,
        true,
        None,
        &mut ui::PaneCache::default(),
    );

    // 从渲染缓冲区反查三段实际坐标，验证所见即所点。
    let inv_row = (inner.y..inner.bottom())
        .find(|&y| {
            let line: String = (inner.x..inner.right())
                .map(|x| buf[(x, y)].symbol())
                .collect();
            line.contains("AGENTS.md") && line.contains("mcp") && line.contains("skills")
        })
        .expect("inventory row");
    let line_str: String = (inner.x..inner.right())
        .map(|x| buf[(x, inv_row)].symbol())
        .collect();
    let agents_col = inner.x + u16::try_from(line_str.find("AGENTS.md").expect("agents")).unwrap();
    let mcp_col = inner.x + u16::try_from(line_str.find("mcp").expect("mcp")).unwrap();
    let skills_col = inner.x + u16::try_from(line_str.find("skills").expect("skills")).unwrap();
    let sep_col = inner.x + u16::try_from(line_str.find('·').expect("sep")).unwrap();

    let mut sessions = HashMap::new();
    let mut dirty = false;

    // 点分隔符不打开弹窗。
    handle_terminal_event(
        TerminalEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: sep_col,
            row: inv_row,
            modifiers: KeyModifiers::NONE,
        }),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(state.overlay.is_none(), "separator must not open overlay");

    for (col, expected_kind) in [
        (agents_col, LxInventoryKind::AgentsMd),
        (mcp_col, LxInventoryKind::Mcp),
        (skills_col, LxInventoryKind::Skills),
    ] {
        state.overlay = None;
        handle_terminal_event(
            TerminalEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: col,
                row: inv_row,
                modifiers: KeyModifiers::NONE,
            }),
            &mut state,
            &mut sessions,
            &geo,
            &config,
            &mut ui::RenderCache::default(),
            &mut dirty,
        );
        match state.overlay.as_ref() {
            Some(Overlay::LxInventory(dialog)) => {
                assert_eq!(dialog.kind, expected_kind);
                assert_eq!(dialog.items.len(), 1);
            }
            other => panic!("expected LxInventory({expected_kind:?}), got {other:?}"),
        }
    }
}

#[test]
fn plain_click_selects_row_ctrl_click_does_not_reveal_and_outside_closes() {
    let (mut state, screen) = make_overlay_state(sample_items());
    let config = desktop_config();
    let geo = geometry(&state, &config, screen);
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    let shell =
        ui::overlay::lx_inventory_shell(screen, LxInventoryKind::AgentsMd, 3).expect("shell");
    let rows_rect = ui::overlay::lx_inventory_rows_rect(&shell).expect("rows_rect");

    // 1. 普通左键点击第 2 条（位于 rows_rect.y + 2..4）：仅选中不触发 Reveal。
    handle_terminal_event(
        TerminalEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rows_rect.x + 2,
            row: rows_rect.y + 2,
            modifiers: KeyModifiers::NONE,
        }),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    let Some(Overlay::LxInventory(dialog)) = state.overlay.as_ref() else {
        panic!("overlay should stay open");
    };
    assert_eq!(dialog.selected, 1);
    assert!(state.effects.is_empty());

    // 2. Ctrl + 左键点击第 1 条（rows_rect.y）：仅选中，不再触发 RevealInFileManager。
    handle_terminal_event(
        TerminalEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rows_rect.x + 2,
            row: rows_rect.y,
            modifiers: KeyModifiers::CONTROL,
        }),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::LxInventory(d)) if d.selected == 0
    ));
    assert!(state.effects.is_empty());

    // 3. macOS Ctrl + 右键点击第 2 条：不再触发 RevealInFileManager。
    handle_terminal_event(
        TerminalEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: rows_rect.x + 2,
            row: rows_rect.y + 3,
            modifiers: KeyModifiers::CONTROL,
        }),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.effects.is_empty());

    // 4. 点击弹窗内部底栏提示（非列表行）：保持打开。
    handle_terminal_event(
        TerminalEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: shell.inner.x + 1,
            row: shell.inner.bottom().saturating_sub(1),
            modifiers: KeyModifiers::NONE,
        }),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.overlay.is_some());

    // 5. 点击弹窗之外：关闭弹窗。
    handle_terminal_event(
        TerminalEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        }),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.overlay.is_none());
}

#[test]
fn keyboard_navigation_reveal_missing_path_toast_and_esc_close() {
    let (mut state, screen) = make_overlay_state(sample_items());
    let config = desktop_config();
    let geo = geometry(&state, &config, screen);
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    // j / Down 移至第 3 项（无 reveal_path）。
    for code in [KeyCode::Char('j'), KeyCode::Down] {
        handle_terminal_event(
            TerminalEvent::Key(KeyEvent::new(code, KeyModifiers::NONE)),
            &mut state,
            &mut sessions,
            &geo,
            &config,
            &mut cache,
            &mut dirty,
        );
    }
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::LxInventory(d)) if d.selected == 2
    ));

    // 按 Shift+Enter 触发定位缺失路径：弹窗保持打开，并弹出全局 Warning Toast。
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.overlay.is_some(), "missing path keeps overlay open");
    assert!(state.effects.is_empty());
    let toast = state.toast.as_ref().expect("global warning toast");
    assert_eq!(toast.kind, ToastKind::Warning);
    assert_eq!(toast.anchor, None);
    assert_eq!(toast.message, ui::text::LX_INVENTORY_PATH_NOT_FOUND);

    // k 回到第 2 项，按 Shift+Enter 派发 RevealInFileManager，Ctrl+C 复制路径。
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(
        state.effects.pop(),
        Some(Effect::RevealInFileManager {
            path: PathBuf::from("/repo/AGENTS.override.md"),
        })
    );
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(
        state.effects.pop(),
        Some(Effect::CopyToClipboard {
            text: "/repo/AGENTS.override.md".to_string(),
            anchor: None,
        })
    );

    // Esc 关闭弹窗。
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.overlay.is_none());
}

#[test]
fn wheel_scroll_and_page_keys_navigate_overflowing_inventory_overlay() {
    let items: Vec<LxInventoryItem> = (0..12)
        .map(|i| LxInventoryItem {
            name: format!("skill-{i}"),
            scope: "user".into(),
            status: Some("ready".into()),
            is_error: false,
            detail: format!("/tmp/skills/{i}/SKILL.md"),
            reveal_path: Some(PathBuf::from(format!("/tmp/skills/{i}/SKILL.md"))),
        })
        .collect();
    let (mut state, screen) = make_overlay_state(items);
    let config = desktop_config();
    let geo = geometry(&state, &config, screen);
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    let shell =
        ui::overlay::lx_inventory_shell(screen, LxInventoryKind::AgentsMd, 12).expect("shell");
    let visible = ui::overlay::lx_inventory_max_items(&shell, LxInventoryKind::AgentsMd);
    assert_eq!(visible, 7);

    // PageDown 翻页并高亮第 8 项（索引 7）。
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::LxInventory(d)) if d.selected == 7 && d.scroll == 1
    ));

    // PageUp 回到首项（索引 0）。
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::LxInventory(d)) if d.selected == 0 && d.scroll == 0
    ));

    // 鼠标滚轮向下滚动视口（高亮仍在 0，manual_scroll 锁定视口）。
    handle_terminal_event(
        TerminalEvent::Mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: shell.area.x + 2,
            row: shell.area.y + 4,
            modifiers: KeyModifiers::NONE,
        }),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::LxInventory(d)) if d.selected == 0 && d.manual_scroll && d.scroll == 3
    ));
}

#[test]
fn mcp_modal_toggles_connect_disconnect_with_enter_or_space_and_reveals_with_shift_enter() {
    let mut state = AppState::demo_lx();
    let root = PathBuf::from("/repo/mcp-modal");
    state.workspaces[0].cwd = Some(root.clone());
    state.workspaces[0].git = None;
    state.mcp_catalog.insert(
        root.clone(),
        vec![McpCatalogEntry {
            name: "ctx7".into(),
            summary: "stdio · npx ctx7".into(),
            config_enabled: true,
            runtime: crate::app::state::McpRuntimeState::Ready { tools: 2 },
            scope: McpScope::User,
            config_path: PathBuf::from("/tmp/mcp.json"),
        }],
    );
    state.sync_lx_inventory();
    let pane = state.active_tab().layout.focus();
    crate::app::update::open_lx_inventory_modal(&mut state, pane, LxInventoryKind::Mcp);

    let screen = Rect::new(0, 0, 100, 30);
    let config = desktop_config();
    let geo = geometry(&state, &config, screen);
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    // 1. Space 断开当前窗格中的 ctx7，弹窗保持打开并立即更新为 disabled。
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::LxInventory(d))
            if d.kind == LxInventoryKind::Mcp
                && d.items.first().and_then(|i| i.status.as_deref()) == Some(ui::text::LX_MCP_STATUS_DISABLED)
    ));

    // 2. Enter 重新启用 ctx7，状态恢复 ready (2 tools)。
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::LxInventory(d))
            if d.kind == LxInventoryKind::Mcp
                && d.items.first().and_then(|i| i.status.as_deref()) == Some(ui::text::LX_MCP_STATUS_CONNECTED)
    ));

    // 3. MCP 弹窗不再支持 Shift+Enter 打开文件管理器；Ctrl+C 仍可复制配置路径。
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.effects.is_empty());

    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(
        state.effects.pop(),
        Some(Effect::CopyToClipboard {
            text: "/tmp/mcp.json".to_string(),
            anchor: None,
        })
    );

    // 4. reveal_path 为 None 时按 Ctrl+C 不得回退复制 detail（如 "3 tools" / "-"），应提示路径不存在。
    let pane = state.workspaces[0].tabs[0].layout.focus();
    state.overlay = Some(Overlay::LxInventory(LxInventoryOverlay::new(
        LxInventoryKind::Mcp,
        pane,
        None,
        vec![LxInventoryItem {
            name: "no-path-mcp".into(),
            scope: String::new(),
            status: Some("Disabled in settings".into()),
            is_error: true,
            detail: "-".into(),
            reveal_path: None,
        }],
    )));
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::CopyToClipboard { .. })),
        "must not copy non-path detail when reveal_path is None"
    );
    let toast = state.toast.as_ref().expect("global path-not-found toast");
    assert_eq!(toast.message, crate::ui::text::LX_INVENTORY_PATH_NOT_FOUND);
    assert_eq!(toast.anchor, None);
}
