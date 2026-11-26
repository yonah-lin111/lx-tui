use super::test_support::*;
use super::*;

use crate::app::overlay::{MenuCommand, OverlayTarget};
use crate::app::paste::{FoldedKind, encode_pasted_kind, encode_pasted_text, folded_tokens};
use crate::app::update;
use crate::ui::right_panel::prompt::frame::prompt_main_rect;

fn right_click(
    state: &mut AppState,
    geo: &session::Geometry,
    config: &Config,
    column: u16,
    row: u16,
) {
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Right), column, row),
        state,
        &mut sessions,
        geo,
        config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
}

fn click_menu_command(state: &mut AppState, geo: &session::Geometry, command: MenuCommand) {
    let index = {
        let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
            panic!("menu overlay expected");
        };
        menu.commands
            .iter()
            .position(|&cmd| cmd == command)
            .unwrap_or_else(|| panic!("command {command:?} missing in {:?}", menu.commands))
    };
    let rect = {
        let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
            panic!("menu overlay expected");
        };
        ui::overlay::menu_layout(state, geo.screen, menu).item_rects[index]
    };
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), rect.x + 1, rect.y),
        state,
        &mut sessions,
        geo,
        &desktop_config(),
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
}

#[test]
fn prompt_right_click_inside_and_outside_selection_routes_wrap_or_page_menu() {
    let config = desktop_config();
    let mut state = AppState::demo();
    state.prompt.set_text("hello world\nsecond line");
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let main = prompt_main_rect(geo.view.right_panel, &state);
    state.prompt.resize(main.width, main.height);

    // Drag-select "world" on row 0 (cols 6..10).
    let prompt_id = state.prompt.id();
    update::begin_selection(&mut state, prompt_id, 0, 6);
    update::drag_selection(&mut state, prompt_id, 0, 10);
    update::end_selection_drag(&mut state);
    assert_eq!(
        update::prompt_selection_text(&state).as_deref(),
        Some("world")
    );

    // Right-click inside selection -> 3 wrap items, no Paste raw, selection preserved while open.
    right_click(&mut state, &geo, &config, main.x + 7, main.y);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("wrap menu expected");
    };
    assert!(matches!(
        menu.target,
        OverlayTarget::PromptSelectionWrap { .. }
    ));
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::WrapAsText,
            MenuCommand::WrapAsCode,
            MenuCommand::WrapAsLog,
        ]
    );
    let title = ui::overlay::menu_title(&state, menu);
    assert_eq!(title, ui::text::MENU_TITLE_PASTE_WRAP);
    assert_eq!(title, "Fold");
    assert!(!title.to_ascii_lowercase().contains("paste"));
    let labels = ui::overlay::menu_labels(menu);
    assert_eq!(
        labels,
        vec![
            ui::text::MENU_FOLD_AS_TEXT,
            ui::text::MENU_FOLD_AS_CODE,
            ui::text::MENU_FOLD_AS_LOG,
        ]
    );
    assert_eq!(labels, vec!["Fold as text", "Fold as code", "Fold as log"]);
    assert!(
        labels
            .iter()
            .all(|label| !label.to_ascii_lowercase().contains("paste"))
    );
    assert_eq!(
        update::prompt_selection_text(&state).as_deref(),
        Some("world"),
        "selection stays highlighted while menu is open"
    );

    // Click outside selection -> falls back to Prompt page menu.
    right_click(&mut state, &geo, &config, main.x + 1, main.y + 1);
    let Some(Overlay::Menu(page_menu)) = state.overlay.as_ref() else {
        panic!("page menu expected");
    };
    assert!(matches!(page_menu.target, OverlayTarget::PromptPage { .. }));

    // Re-open wrap menu and activate WrapAsCode -> wraps & clears selection.
    right_click(&mut state, &geo, &config, main.x + 7, main.y);
    click_menu_command(&mut state, &geo, MenuCommand::WrapAsCode);
    assert!(state.overlay.is_none());
    assert!(update::prompt_selection_text(&state).is_none());
    let tokens = folded_tokens(state.prompt.text());
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].kind, FoldedKind::Code);
    assert_eq!(tokens[0].body, "world");

    // Single-step undo restores original text.
    state.prompt.undo();
    assert_eq!(state.prompt.text(), "hello world\nsecond line");
}

#[test]
fn prompt_right_click_collapsed_and_expanded_chip_unwraps_to_original_text() {
    let config = desktop_config();
    let mut state = AppState::demo();
    let token = encode_pasted_kind(FoldedKind::Code, "alpha\n</pasted-code>\ngamma");
    state.prompt.set_text(&format!("pre {token} post"));
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let main = prompt_main_rect(geo.view.right_panel, &state);
    state.prompt.resize(main.width, main.height);

    // 1. Collapsed chip: right-click on `[Pasted ...]` opens Remove tag menu.
    right_click(&mut state, &geo, &config, main.x + 6, main.y);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("chip menu expected");
    };
    assert!(matches!(menu.target, OverlayTarget::PromptPasteChip { .. }));
    assert_eq!(menu.commands, vec![MenuCommand::UnwrapPasteTag]);
    let title = ui::overlay::menu_title(&state, menu);
    assert_eq!(title, ui::text::MENU_TITLE_PASTE_TAG);
    assert_eq!(title, "Folded");
    assert!(!title.to_ascii_lowercase().contains("paste"));
    let labels = ui::overlay::menu_labels(menu);
    assert_eq!(labels, vec![ui::text::MENU_UNWRAP_PASTE_TAG]);
    assert_eq!(labels, vec!["Remove tag"]);
    assert!(
        labels
            .iter()
            .all(|label| !label.to_ascii_lowercase().contains("paste"))
    );
    update::close_overlay(&mut state);

    // 2. Expanded chip: right-click on expanded body row also opens Remove tag and unwraps.
    let parsed = folded_tokens(state.prompt.text()).remove(0);
    assert!(state.prompt.toggle_paste(parsed.id, 0));
    right_click(&mut state, &geo, &config, main.x + 2, main.y + 1);
    let Some(Overlay::Menu(exp_menu)) = state.overlay.as_ref() else {
        panic!("expanded chip menu expected");
    };
    assert!(matches!(
        exp_menu.target,
        OverlayTarget::PromptPasteChip { .. }
    ));
    assert_eq!(exp_menu.commands, vec![MenuCommand::UnwrapPasteTag]);

    click_menu_command(&mut state, &geo, MenuCommand::UnwrapPasteTag);
    assert!(folded_tokens(state.prompt.text()).is_empty());
    assert!(!state.prompt.has_expanded_pastes());
    assert_eq!(state.prompt.text(), "pre alpha\n</pasted-code>\ngamma post");
}

#[test]
fn prompt_right_click_protected_or_fenced_selection_falls_back_to_page_menu() {
    let config = desktop_config();
    let mut state = AppState::demo();
    state
        .prompt
        .set_text("```rust\nlet value = 42;\n```\nplain");
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let main = prompt_main_rect(geo.view.right_panel, &state);
    state.prompt.resize(main.width, main.height);

    let prompt_id = state.prompt.id();
    update::begin_selection(&mut state, prompt_id, 1, 0);
    update::drag_selection(&mut state, prompt_id, 1, 10);
    update::end_selection_drag(&mut state);

    right_click(&mut state, &geo, &config, main.x + 2, main.y + 1);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("page menu fallback expected");
    };
    assert!(matches!(menu.target, OverlayTarget::PromptPage { .. }));
}

#[test]
fn lx_workspace_pane_right_click_wraps_selection_and_unwraps_chip_and_respects_shell() {
    let config = desktop_config();
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let inner = pane_inner(&geo, pane);
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.resize(inner.width.saturating_sub(4), 4);
        lx.insert_str("hello world");
    }
    let geom = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        ui::main_content::lx::input_geom(inner, lx).expect("input geom")
    };
    let (ox, oy) = geom.text_origin();
    let (vrow_start, col_start) = geom.cell(ox + 6, oy);
    let (vrow_end, col_end) = geom.cell(ox + 11, oy);
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.begin_text_selection(vrow_start, col_start);
        lx.drag_text_selection(vrow_end, col_end);
        assert_eq!(lx.selected_text().as_deref(), Some("world"));
    }

    // Right-click inside selection -> LxSelectionWrap with 3 items; preserves text selection.
    right_click(&mut state, &geo, &config, ox + 7, oy);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("lx wrap menu expected");
    };
    assert!(matches!(
        menu.target,
        OverlayTarget::LxSelectionWrap { pane: p, .. } if p == pane
    ));
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::WrapAsText,
            MenuCommand::WrapAsCode,
            MenuCommand::WrapAsLog,
        ]
    );
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .text_selection_range()
            .is_some()
    );

    // Right-click outside selection (on "hello") -> falls back to workspace Pane menu.
    right_click(&mut state, &geo, &config, ox + 1, oy);
    let Some(Overlay::Menu(pane_menu)) = state.overlay.as_ref() else {
        panic!("pane menu fallback expected");
    };
    assert!(matches!(
        pane_menu.target,
        OverlayTarget::Pane { pane: p, .. } if p == pane
    ));

    // Re-open wrap menu and activate WrapAsText -> wraps selection.
    right_click(&mut state, &geo, &config, ox + 7, oy);
    click_menu_command(&mut state, &geo, MenuCommand::WrapAsText);
    let tok = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(lx.text_selection_range().is_none());
        let tokens = folded_tokens(&lx.input);
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].kind, FoldedKind::Text);
        assert_eq!(tokens[0].body, "world");
        tokens[0].clone()
    };

    // Right-click on collapsed chip -> Remove tag unwraps back to "hello world".
    right_click(&mut state, &geo, &config, ox + 7, oy);
    let Some(Overlay::Menu(chip_menu)) = state.overlay.as_ref() else {
        panic!("lx chip menu expected");
    };
    assert!(matches!(
        chip_menu.target,
        OverlayTarget::LxPasteChip { pane: p, .. } if p == pane
    ));
    assert_eq!(chip_menu.commands, vec![MenuCommand::UnwrapPasteTag]);
    click_menu_command(&mut state, &geo, MenuCommand::UnwrapPasteTag);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "hello world"
    );

    // Shell mode: selection right-click must NOT open wrap menu (falls back to Pane menu).
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.clear();
        lx.insert_str("!echo hello");
        assert!(lx.shell_mode());
        let (r0, c0) = geom.cell(ox, oy);
        let (r1, c1) = geom.cell(ox + 4, oy);
        lx.begin_text_selection(r0, c0);
        lx.drag_text_selection(r1, c1);
    }
    right_click(&mut state, &geo, &config, ox + 1, oy);
    let Some(Overlay::Menu(shell_menu)) = state.overlay.as_ref() else {
        panic!("pane menu expected in shell mode");
    };
    assert!(matches!(shell_menu.target, OverlayTarget::Pane { .. }));
    let _ = tok;
}

#[test]
fn standalone_lx_right_click_wraps_and_unwraps_but_blank_stays_closed() {
    let config = desktop_config();
    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("standalone pane");
    let screen = Rect::new(0, 0, 80, 24);
    update::resize_standalone_lx(&mut state, screen);
    let geo = session::Geometry {
        screen,
        rects: vec![(pane, screen)],
        view: ui::standalone::view(screen),
    };
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.insert_str("standalone text");
    }
    let geom = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        ui::main_content::lx::input_geom(screen, lx).expect("input geom")
    };
    let (ox, oy) = geom.text_origin();

    // No selection / no chip -> standalone does NOT open any menu.
    right_click(&mut state, &geo, &config, ox + 1, oy);
    assert!(state.overlay.is_none());

    // Select "standalone" -> opens wrap menu and wraps as Log.
    let (r0, c0) = geom.cell(ox, oy);
    let (r1, c1) = geom.cell(ox + 9, oy);
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.begin_text_selection(r0, c0);
        lx.drag_text_selection(r1, c1);
    }
    right_click(&mut state, &geo, &config, ox + 2, oy);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("standalone wrap menu expected");
    };
    assert!(matches!(
        menu.target,
        OverlayTarget::LxSelectionWrap { pane: p, .. } if p == pane
    ));
    click_menu_command(&mut state, &geo, MenuCommand::WrapAsLog);
    assert_eq!(
        folded_tokens(&state.pane_anywhere(pane).expect("pane").lx.input).len(),
        1
    );

    // Right-click on chip -> Remove tag unwraps.
    right_click(&mut state, &geo, &config, ox + 2, oy);
    let Some(Overlay::Menu(chip_menu)) = state.overlay.as_ref() else {
        panic!("standalone chip menu expected");
    };
    assert_eq!(chip_menu.commands, vec![MenuCommand::UnwrapPasteTag]);
    click_menu_command(&mut state, &geo, MenuCommand::UnwrapPasteTag);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "standalone text"
    );
}

#[test]
fn lx_btw_composer_right_click_wraps_and_unwraps_via_active_editor() {
    let config = desktop_config();
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let inner = pane_inner(&geo, pane);
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.task = Some(crate::app::state::TaskPage {
            tab: crate::app::state::TaskTab::Btw,
            ..Default::default()
        });
        lx.btw.ensure_thread("qa-1");
        lx.btw.editing = true;
        lx.btw.qa_loaded = true;
        let tok = encode_pasted_text("row1\nrow2");
        lx.with_active_editor(|ed| {
            ed.insert_str(&format!("prefix {tok} tail"));
        });
    }
    let geom = {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        ui::main_content::lx::input_geom(inner, lx).expect("composer geom")
    };
    let (ox, oy) = geom.text_origin();

    // Right-click without selection/chip inside BTW composer -> returns false (no pane menu).
    right_click(&mut state, &geo, &config, ox + 1, oy);
    assert!(state.overlay.is_none());

    // Right-click on chip inside BTW composer -> unwraps in active_editor.
    right_click(&mut state, &geo, &config, ox + 8, oy);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("btw chip menu expected");
    };
    assert_eq!(menu.commands, vec![MenuCommand::UnwrapPasteTag]);
    click_menu_command(&mut state, &geo, MenuCommand::UnwrapPasteTag);
    let active_input = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .active_editor()
        .input
        .clone();
    assert_eq!(active_input, "prefix row1\nrow2 tail");
}

#[test]
fn nested_lx_in_terminal_pane_forwards_right_click_inside_zone_and_falls_back_outside() {
    use crate::input::encode::encode_mouse_button;

    let config = desktop_config();
    let mut state = demo_terminal();
    // 拆出第二个窗格，验证未聚焦的嵌套 lx 窗格被右键命中时也能聚焦并转发（且不弹出外层 Pane 菜单）。
    let first_pane = state.active_tab().layout.focus();
    let ws = state.active_workspace;
    let tab = state.active_workspace().active_tab;
    assert!(update::split_pane(
        &mut state,
        ws,
        tab,
        first_pane,
        ratatui::layout::Direction::Horizontal,
    ));
    let other_pane = state.active_tab().layout.focus();
    assert_ne!(first_pane, other_pane);

    let geo = geometry(&state, &config, Rect::new(0, 0, 140, 30));
    let inner = pane_inner(&geo, first_pane);
    let zone_x = 2u16;
    let zone_y = inner.height.saturating_sub(4);
    let zone_w = inner.width.saturating_sub(4).max(1);
    let zone_h = 2u16;
    {
        let target = state.pane_mut_anywhere(first_pane).expect("terminal pane");
        let seq = format!(
            "\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b]777;lx-rc;{zone_x},{zone_y},{zone_w},{zone_h}\x07"
        );
        target.terminal.feed(seq.as_bytes());
    }

    // 1. 落在 zone 内：转发右键给子 PTY（不弹出外层 Pane 菜单），并聚焦目标窗格。
    let click_col = inner.x + zone_x + 1;
    let click_row = inner.y + zone_y;
    right_click(&mut state, &geo, &config, click_col, click_row);
    assert!(
        state.overlay.is_none(),
        "right-click inside nested lx zone must not open outer Pane menu"
    );
    assert_eq!(state.active_tab().layout.focus(), first_pane);
    let mode = state
        .pane_anywhere(first_pane)
        .expect("pane")
        .terminal
        .mode();
    assert_eq!(
        encode_mouse_button(
            MouseEventKind::Down(MouseButton::Right),
            click_col - inner.x,
            click_row - inner.y,
            KeyModifiers::NONE,
            mode,
        ),
        Some(format!("\x1b[<2;{};{}M", zone_x + 2, zone_y + 1).into_bytes())
    );

    // 2. 落在 zone 外：回落到外层工作区 Pane 右键菜单。
    right_click(&mut state, &geo, &config, inner.x + 1, inner.y + 1);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("outer pane menu expected outside nested lx zone");
    };
    assert!(matches!(
        menu.target,
        OverlayTarget::Pane { pane, .. } if pane == first_pane
    ));

    // 3. 外层 Menu 打开期间再次右键 zone 内：关闭外层 Menu 并转发，不重开外层菜单。
    right_click(&mut state, &geo, &config, click_col, click_row);
    assert!(state.overlay.is_none());

    // 4. 子进程退出备用屏后 zone 自动清除，再右键原 zone 位置恢复外层 Pane 菜单。
    state
        .pane_mut_anywhere(first_pane)
        .expect("pane")
        .terminal
        .feed(b"\x1b[?1049l");
    right_click(&mut state, &geo, &config, click_col, click_row);
    let Some(Overlay::Menu(after_exit)) = state.overlay.as_ref() else {
        panic!("outer pane menu expected after alt-screen exit");
    };
    assert!(matches!(
        after_exit.target,
        OverlayTarget::Pane { pane, .. } if pane == first_pane
    ));
}

#[test]
fn exited_terminal_pane_with_stale_lx_zone_opens_outer_pane_menu_instead_of_forwarding() {
    let config = desktop_config();
    let mut state = demo_terminal();
    let pane = state.active_tab().layout.focus();
    let geo = geometry(&state, &config, Rect::new(0, 0, 100, 30));
    let inner = pane_inner(&geo, pane);
    let zone_x = 1u16;
    let zone_y = 2u16;
    let zone_w = inner.width.saturating_sub(2).max(1);
    let zone_h = 3u16;

    {
        let target = state.pane_mut_anywhere(pane).expect("terminal pane");
        let seq = format!(
            "\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b]777;lx-rc;{zone_x},{zone_y},{zone_w},{zone_h}\x07"
        );
        target.terminal.feed(seq.as_bytes());
        assert!(target.terminal.lx_right_click_zone().is_some());
        // Simulate stale zone remaining while pane is marked exited.
        target.exited = true;
    }

    let click_col = inner.x + zone_x + 1;
    let click_row = inner.y + zone_y;
    right_click(&mut state, &geo, &config, click_col, click_row);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("outer pane menu expected when terminal pane is exited");
    };
    assert!(matches!(
        menu.target,
        OverlayTarget::Pane { pane: p, .. } if p == pane
    ));

    // Also verify mark_pane_exited clears lx_right_click_zone directly.
    update::close_overlay(&mut state);
    {
        let target = state.pane_mut_anywhere(pane).expect("terminal pane");
        target.exited = false;
        let seq = format!(
            "\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b]777;lx-rc;{zone_x},{zone_y},{zone_w},{zone_h}\x07"
        );
        target.terminal.feed(seq.as_bytes());
        assert!(target.terminal.lx_right_click_zone().is_some());
    }
    update::mark_pane_exited(&mut state, pane);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .terminal
            .lx_right_click_zone(),
        None
    );
    right_click(&mut state, &geo, &config, click_col, click_row);
    let Some(Overlay::Menu(after_mark)) = state.overlay.as_ref() else {
        panic!("outer pane menu expected after mark_pane_exited");
    };
    assert!(matches!(
        after_mark.target,
        OverlayTarget::Pane { pane: p, .. } if p == pane
    ));
}

#[test]
fn custom_paste_items_appear_in_selection_wrap_menu_and_wrap_as_custom_tag() {
    let config = desktop_config();
    let mut state = AppState::demo_lx();
    state.paste_config.custom_items = vec![crate::config::paste::CustomPasteItem {
        name: "sql".into(),
        color: crate::config::paste::PasteItemColor::Purple,
    }];
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));

    // Prompt 选区右键菜单应包含内置 3 项 + 自定义项 `WrapAsCustom(0)`，点击后包裹为 `<pasted-sql>`。
    state.set_focus(crate::app::state::FocusedContainer::Prompt);
    let text_rect =
        crate::ui::right_panel::prompt::geometry::prompt_text_rect(geo.view.right_panel);
    state.prompt.resize(text_rect.width, text_rect.height);
    state.prompt.set_text("SELECT 1\nFROM users");
    state.select_all_prompt();
    right_click(&mut state, &geo, &config, text_rect.x + 2, text_rect.y);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("prompt wrap menu expected");
    };
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::WrapAsText,
            MenuCommand::WrapAsCode,
            MenuCommand::WrapAsLog,
            MenuCommand::WrapAsCustom(0),
        ]
    );
    click_menu_command(&mut state, &geo, MenuCommand::WrapAsCustom(0));
    let tokens = folded_tokens(state.prompt.text());
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].kind, FoldedKind::Custom("sql".into()));
    assert_eq!(tokens[0].body, "SELECT 1\nFROM users");
}

#[test]
fn selection_wrap_menu_filters_invalid_and_reserved_custom_names() {
    let config = desktop_config();
    let mut state = AppState::demo_lx();
    state.paste_config.custom_items = vec![
        crate::config::paste::CustomPasteItem {
            name: "subagent-report".into(),
            color: crate::config::paste::PasteItemColor::Purple,
        },
        crate::config::paste::CustomPasteItem {
            name: "bad name!".into(),
            color: crate::config::paste::PasteItemColor::Red,
        },
        crate::config::paste::CustomPasteItem {
            name: "sql".into(),
            color: crate::config::paste::PasteItemColor::Cyan,
        },
    ];
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));

    // 1. Prompt 选区右键菜单只保留合法自定义名 `sql`。
    state.set_focus(crate::app::state::FocusedContainer::Prompt);
    let text_rect =
        crate::ui::right_panel::prompt::geometry::prompt_text_rect(geo.view.right_panel);
    state.prompt.resize(text_rect.width, text_rect.height);
    state.prompt.set_text("hello world");
    state.select_all_prompt();
    right_click(&mut state, &geo, &config, text_rect.x + 2, text_rect.y);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("prompt wrap menu expected");
    };
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::WrapAsText,
            MenuCommand::WrapAsCode,
            MenuCommand::WrapAsLog,
            MenuCommand::WrapAsCustom(0),
        ]
    );
    assert_eq!(
        ui::overlay::menu_labels(menu),
        vec!["Fold as text", "Fold as code", "Fold as log", "Fold as sql"]
    );
    update::close_overlay(&mut state);

    // 2. Lx 选区右键菜单同样只保留合法自定义名 `sql`。
    let pane = state.active_tab().layout.focus();
    let inner = pane_inner(&geo, pane);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.resize(inner.width.saturating_sub(4), 4);
        target.lx.insert_str("hello world");
        target.lx.select_all();
    }
    let geom = ui::main_content::lx::input_geom(inner, &state.pane_anywhere(pane).unwrap().lx)
        .expect("lx input geom");
    let (ox, oy) = geom.text_origin();
    right_click(&mut state, &geo, &config, ox + 1, oy);
    let Some(Overlay::Menu(lx_menu)) = state.overlay.as_ref() else {
        panic!("lx wrap menu expected");
    };
    assert_eq!(
        lx_menu.commands,
        vec![
            MenuCommand::WrapAsText,
            MenuCommand::WrapAsCode,
            MenuCommand::WrapAsLog,
            MenuCommand::WrapAsCustom(0),
        ]
    );
    assert_eq!(
        ui::overlay::menu_labels(lx_menu),
        vec!["Fold as text", "Fold as code", "Fold as log", "Fold as sql"]
    );
}

#[test]
fn text_paste_panel_wheel_scrolls_prompt_and_lx_without_moving_active() {
    let config = desktop_config();
    let mut state = AppState::demo_lx();
    let custom_names: Vec<String> = (0..12).map(|i| format!("c{i}")).collect();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 24));

    // 1. Prompt TextPastePanel 溢出时滚轮向下滚动视口、保持 active 不变。
    let main = prompt_main_rect(geo.view.right_panel, &state);
    state.prompt.resize(main.width, main.height);
    assert!(state.prompt.begin_text_paste_with_custom(
        "1\n2\n3\n4\n5".into(),
        "1\n2\n3\n4\n5".into(),
        crate::app::paste::PasteAnchor::at_cursor(0),
        &custom_names,
    ));
    let panel_layout =
        ui::right_panel::prompt::paste_layout(&state.prompt, main).expect("prompt paste layout");
    assert!(panel_layout.visible < 16, "面板在 24 行屏幕下应溢出");
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_terminal_event(
        mouse(
            MouseEventKind::ScrollDown,
            panel_layout.rect.x + 1,
            panel_layout.rect.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(dirty);
    let prompt_panel = state.prompt.text_paste_panel().expect("panel");
    assert_eq!(prompt_panel.active(), 0);
    assert_eq!(prompt_panel.viewport(), Some(update::WHEEL_LINES as usize));

    // 2. Lx TextPastePanel 溢出时滚轮向下滚动视口、保持 active 不变。
    let pane = state.active_tab().layout.focus();
    let inner = pane_inner(&geo, pane);
    assert!(
        state
            .pane_mut_anywhere(pane)
            .expect("pane")
            .lx
            .begin_text_paste_with_custom(
                "1\n2\n3\n4\n5".into(),
                "1\n2\n3\n4\n5".into(),
                &custom_names,
            )
    );
    let lx_layout =
        ui::main_content::lx::paste_layout(inner, &state.pane_anywhere(pane).unwrap().lx)
            .expect("lx paste layout");
    assert!(lx_layout.visible < 16, "lx 面板在 24 行屏幕下应溢出");
    dirty = false;
    handle_terminal_event(
        mouse(
            MouseEventKind::ScrollDown,
            lx_layout.rect.x + 1,
            lx_layout.rect.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(dirty);
    let lx_panel = state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .text_paste_panel()
        .expect("lx panel");
    assert_eq!(lx_panel.active(), 0);
    assert_eq!(lx_panel.viewport(), Some(update::WHEEL_LINES as usize));
}
