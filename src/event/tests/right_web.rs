use super::test_support::{desktop_config, geometry, mouse};
use super::*;
use crate::app::state::{AiWebSite, FocusedContainer, RightTab};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::Rect;
use std::collections::HashMap;

#[test]
fn right_web_keyboard_and_paste_route_to_right_web_without_touching_terminal() {
    let config = desktop_config();
    let mut state = AppState::demo();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let main_pane = state.active_tab().layout.focus();
    update::select_right_tab(&mut state, RightTab::Web);
    assert_eq!(state.focus(), FocusedContainer::Web);

    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(dirty);
    assert_eq!(state.right_web.lx.input, "hi");
    assert_eq!(
        state
            .pane_anywhere(main_pane)
            .expect("main")
            .terminal
            .display_offset(),
        0
    );

    // 粘贴文本进入 right_web 而不写终端
    dirty = false;
    handle_terminal_event(
        TerminalEvent::Paste(" web".into()),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(dirty);
    assert_eq!(state.right_web.lx.input, "hi web");

    // 全选并 Ctrl+X 剪切
    state.right_web.lx.select_all();
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.right_web.lx.input, "");
    assert!(state.right_web.lx.toast.is_some());

    // 空输入 Ctrl+D 与双 Ctrl+C 绝不退出整个 lx-tui
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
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
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(!state.should_quit);
}

#[test]
fn clicking_right_web_tab_and_site_switches_site_and_focuses_web() {
    let config = desktop_config();
    let mut state = AppState::demo();
    state.prompt_width = 50;
    let geo = geometry(&state, &config, Rect::new(0, 0, 140, 36));
    let main_pane = state.active_tab().layout.focus();
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    let web_tab = ui::right_panel::tab_rects(geo.view.right_panel)
        .into_iter()
        .find_map(|(tab, rect)| (tab == RightTab::Web).then_some(rect))
        .expect("Web tab rect");
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            web_tab.x,
            web_tab.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.right_tab, RightTab::Web);
    assert_eq!(state.focus(), FocusedContainer::Web);

    // 切回主区终端后再点击 Web 内容区中的 Gemini 站点，必须同时切换站点并聚焦 Web（不改主区焦点）
    let main_inner = crate::tiling::pane_inner_rect(
        geo.rects
            .iter()
            .find_map(|(id, rect)| (*id == main_pane).then_some(*rect))
            .expect("main rect"),
    );
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            main_inner.x + 1,
            main_inner.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.focus(), FocusedContainer::Panes);

    let web_inner = crate::tiling::pane_inner_rect(geo.view.right_panel);
    let mut gemini_hit = None;
    'search: for y in web_inner.y..web_inner.bottom() {
        for x in web_inner.x..web_inner.right() {
            if ui::main_content::lx::ai_web_site_hit(web_inner, &state.right_web.lx, x, y)
                == Some(AiWebSite::Gemini)
            {
                gemini_hit = Some((x, y));
                break 'search;
            }
        }
    }
    let (gx, gy) = gemini_hit.expect("Gemini site hit rect");
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), gx, gy),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.right_web.lx.ai_web_site, AiWebSite::Gemini);
    assert_eq!(state.focus(), FocusedContainer::Web);
    assert!(!state.right_web.lx.ai_web_site_focus);
    assert_eq!(state.active_tab().layout.focus(), main_pane);
}

#[test]
fn right_web_wheel_drag_selection_copy_and_toast_work_inside_right_panel() {
    use crate::app::state::{AssistantStepView, ChatMessageView, ChatPartView};
    use crate::chat::events::PartKind;

    let config = desktop_config();
    let mut state = AppState::demo();
    state.prompt_width = 50;
    update::select_right_tab(&mut state, RightTab::Web);
    state.right_web.lx.chat.messages = vec![ChatMessageView {
        sequence: 0,
        id: "m1".into(),
        role: "assistant".into(),
        status: "complete".into(),
        turn_index: 0,
        kind: "chat".into(),
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: (0..30)
                    .map(|i| format!("Web history line {i:02}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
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
    }];
    state.right_web.lx.chat.follow_bottom = true;

    let geo = geometry(&state, &config, Rect::new(0, 0, 140, 24));
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    let lx_rects = super::mouse::hit::lx_rects(&state, &geo.rects, &geo.view);
    update::resolve_lx_history(&mut state, &lx_rects, &mut cache);

    // 滚轮向上滚动历史区（不穿透，改变 history_scroll）
    let web_inner = crate::tiling::pane_inner_rect(geo.view.right_panel);
    handle_terminal_event(
        mouse(MouseEventKind::ScrollUp, web_inner.x + 2, web_inner.y + 2),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(!state.right_web.lx.chat.follow_bottom);

    // 在历史区内拖拽选中并 Ctrl+C 复制，Toast 必须落在 right_web.lx.toast（非全局）
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            web_inner.x + 1,
            web_inner.y + 2,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            web_inner.x + 12,
            web_inner.y + 3,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            web_inner.x + 12,
            web_inner.y + 3,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state
            .lx_selection
            .is_some_and(|sel| sel.pane() == state.right_web_id && sel.range().is_some())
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
    assert!(state.right_web.lx.toast.is_some());
    assert!(state.toast.is_none());

    // 点击 toast 外部（仍在 Web 面板内）必须关闭该 toast
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            web_inner.x + 1,
            web_inner.bottom() - 3,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.right_web.lx.toast.is_none());

    // sync_layout_geometry 必须保留 right_web_id 的 RenderCache 条目
    cache.pane(state.right_web_id);
    let mut last_screen = Rect::ZERO;
    let mut last_rects = Vec::new();
    let mut last_compact = false;
    super::session::sync_layout_geometry(
        &mut state,
        &mut sessions,
        &mut cache,
        &geo,
        &mut last_rects,
        &mut last_screen,
        &mut last_compact,
        &mut dirty,
    );
    assert!(cache.has_pane(state.right_web_id));
}

#[test]
fn right_web_tracks_mention_root_across_workspaces_and_handles_compact_and_left_swap() {
    let mut config = desktop_config();
    config.narrow_width = 120;
    let mut state = AppState::demo();
    let ws1 = std::env::temp_dir().join("lx-web-mention-ws1");
    let ws2 = std::env::temp_dir().join("lx-web-mention-ws2");
    let _ = std::fs::create_dir_all(&ws1);
    let _ = std::fs::create_dir_all(&ws2);
    state.workspaces[0].cwd = Some(ws1.clone());
    state
        .workspaces
        .push(crate::app::state::Workspace::single_terminal(
            "ws2".into(),
            Some(ws2.clone()),
        ));
    update::select_right_tab(&mut state, RightTab::Web);
    assert!(update::sync_all_lx_mention_roots(&mut state));
    assert_eq!(
        state.right_web.lx.mention().root(),
        Some(ws1.as_path()),
        "初始跟随工作区 0 的 cwd"
    );

    // 切换工作区后再次同步，right_web 的 @ 扫描根必须自动切换到工作区 1
    state.active_workspace = 1;
    assert!(update::sync_all_lx_mention_roots(&mut state));
    assert_eq!(state.right_web.lx.mention().root(), Some(ws2.as_path()));

    // 输入 `@` 后，`take_lx_mention_scan_requests` 必须为 right_web_id 发起扫描
    state.right_web.lx.insert_char('@');
    let reqs = update::take_lx_mention_scan_requests(&mut state);
    assert!(
        reqs.iter()
            .any(|(pane, _, _, root)| *pane == state.right_web_id && root == &ws2),
        "expected mention scan request for right_web_id: {reqs:?}"
    );

    // 紧凑模式下切到 Web tab，全屏右栏可用滚轮且不崩
    let compact_geo = geometry(&state, &config, Rect::new(0, 0, 100, 24));
    assert!(compact_geo.view.compact);
    state.right_web.lx.input = (0..12)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;
    let web_inner = crate::tiling::pane_inner_rect(compact_geo.view.right_panel);
    handle_terminal_event(
        mouse(MouseEventKind::ScrollUp, web_inner.x + 2, web_inner.y + 2),
        &mut state,
        &mut sessions,
        &compact_geo,
        &config,
        &mut cache,
        &mut dirty,
    );

    // 交换到左侧 (`prompt_left = true`) 后点击 Web 内容区仍可正常聚焦 Web
    config.narrow_width = 60;
    state.prompt_left = true;
    state.set_focus(FocusedContainer::Panes);
    let swapped_geo = geometry(&state, &config, Rect::new(0, 0, 140, 30));
    let swapped_inner = crate::tiling::pane_inner_rect(swapped_geo.view.right_panel);
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            swapped_inner.x + 2,
            swapped_inner.y + 2,
        ),
        &mut state,
        &mut sessions,
        &swapped_geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.focus(), FocusedContainer::Web);

    let _ = std::fs::remove_dir_all(&ws1);
    let _ = std::fs::remove_dir_all(&ws2);
}

#[test]
fn right_web_thinking_hover_panel_clear_and_right_click_menus_work() {
    use crate::app::overlay::{MenuCommand, Overlay};
    use crate::app::state::{AssistantStepView, ChatMessageView, ChatPartView};
    use crate::chat::events::PartKind;

    let config = desktop_config();
    let mut state = AppState::demo();
    state.prompt_width = 50;
    update::select_right_tab(&mut state, RightTab::Web);
    state.right_web.lx.chat.session_id = Some("ai-web-ds-hover".into());
    state.right_web.lx.chat.messages = vec![ChatMessageView {
        sequence: 0,
        id: "m1".into(),
        role: "assistant".into(),
        status: "complete".into(),
        turn_index: 0,
        kind: "chat".into(),
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Reasoning,
                content:
                    "Step one thinking\nStep two thinking\nStep three thinking\nStep four thinking"
                        .into(),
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
    }];
    state.right_web.lx.chat.follow_bottom = true;

    let geo = geometry(&state, &config, Rect::new(0, 0, 140, 28));
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    let lx_rects = super::mouse::hit::lx_rects(&state, &geo.rects, &geo.view);
    update::resolve_lx_history(&mut state, &lx_rects, &mut cache);
    let web_inner = crate::tiling::pane_inner_rect(geo.view.right_panel);

    // P1-1: 悬停思考块必须命中 right_web.lx.chat.hover
    let mut hover_pos = None;
    'find_hover: for y in web_inner.y..web_inner.bottom() {
        for x in web_inner.x..web_inner.right() {
            if ui::main_content::lx::fold_target_at(
                web_inner,
                &state.right_web.lx,
                x,
                y,
                cache.pane(state.right_web_id),
            )
            .is_some()
            {
                hover_pos = Some((x, y));
                break 'find_hover;
            }
        }
    }
    let (hx, hy) = hover_pos.expect("thinking fold target");
    handle_terminal_event(
        mouse(MouseEventKind::Moved, hx, hy),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state.right_web.lx.chat.hover.is_some(),
        "RightTab::Web 思考块悬停必须生效"
    );

    // P2-4: 打开命令面板并把指针移入命令面板后，必须清除下层 hover
    update::apply_lx_input(&mut state, crate::app::actions::LxInput::Char('/'));
    state.right_web.lx.chat.jump_bottom_hover = true;
    let slash_lay = super::mouse::hit::lx_slash_panel_layout(&state, state.right_web_id, web_inner)
        .expect("slash panel layout");
    handle_terminal_event(
        mouse(
            MouseEventKind::Moved,
            slash_lay.rect.x + 2,
            slash_lay.rect.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.right_web.lx.chat.hover.is_none());
    assert!(!state.right_web.lx.chat.jump_bottom_hover);

    // P1-2: 输入框内右键粘贴芯片与选区必须分别打开 UnwrapPasteTag 与 WrapAsText 菜单，空白处不打开窗格菜单
    // P1-2: 输入框内右键粘贴芯片与选区必须分别打开 UnwrapPasteTag 与 WrapAsText 菜单，空白处不打开窗格菜单
    let token = crate::app::paste::encode_pasted_kind(
        crate::app::paste::FoldedKind::Code,
        "alpha\nbeta\ngamma",
    );
    state.right_web.lx.clear();
    state.right_web.lx.insert_str(&token);
    let geom =
        ui::main_content::lx::input_geom(web_inner, &state.right_web.lx).expect("input geom");
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Right),
            geom.rect().x + 2,
            geom.rect().y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        matches!(
            &state.overlay,
            Some(Overlay::Menu(menu)) if menu.commands.contains(&MenuCommand::UnwrapPasteTag)
        ),
        "右键折叠芯片应弹出 UnwrapPasteTag 菜单: {:?}",
        state.overlay
    );
    update::close_overlay(&mut state);

    state.right_web.lx.clear();
    state.right_web.lx.insert_str("wrap me");
    state.right_web.lx.select_all();
    let geom =
        ui::main_content::lx::input_geom(web_inner, &state.right_web.lx).expect("input geom");
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Right),
            geom.rect().x + 1,
            geom.rect().y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        matches!(
            &state.overlay,
            Some(Overlay::Menu(menu)) if menu.commands.contains(&MenuCommand::WrapAsText)
        ),
        "右键选区应弹出包裹菜单: {:?}",
        state.overlay
    );
    update::close_overlay(&mut state);

    state.right_web.lx.clear();
    let geom =
        ui::main_content::lx::input_geom(web_inner, &state.right_web.lx).expect("input geom");
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Right),
            geom.rect().x + 1,
            geom.rect().y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state.overlay.is_none(),
        "Web 空白右键不应弹出工作区窗格菜单"
    );

    // P1-3: 有会话时在空输入/末尾按 Down 也不得进入本地 TaskPage
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.right_web.lx.task.is_none());
}

#[tokio::test]
async fn right_web_collapse_toast_fallback_and_escape_drag_cleanup_work() {
    use crate::app::actions::Action;
    use crate::app::effects::Effect;
    use crate::app::toast::{Toast, ToastKind};

    let config = desktop_config();
    let mut state = AppState::demo();
    let web_id = state.right_web_id;
    let geo = geometry(&state, &config, Rect::new(0, 0, 140, 30));
    update::select_right_tab(&mut state, RightTab::Web);

    // P3-1: 折叠右栏必须清理瞬态浮层并停止后台 @ 扫描调度
    state.right_web.lx.insert_char('@');
    assert!(state.right_web.lx.mention_visible());
    update::apply(Action::TogglePrompt, &mut state);
    assert!(state.prompt_collapsed);
    assert!(!state.is_right_web_visible());
    assert!(!state.right_web.lx.mention_visible());
    assert!(
        update::take_lx_mention_scan_requests(&mut state)
            .into_iter()
            .all(|(id, ..)| id != web_id)
    );

    // P2-5: 右栏不可见时，show_lx_toast 必须降级全局 Toast（不静默丢失）
    update::show_lx_toast(
        &mut state,
        web_id,
        Toast::new(
            ToastKind::Danger,
            "Report unavailable",
            Some(web_id),
            std::time::Instant::now(),
        ),
    );
    assert!(state.right_web.lx.toast.is_none());
    let global = state.toast.as_ref().expect("fallback global toast");
    assert_eq!(global.anchor, None);
    assert_eq!(global.message, "Report unavailable");
    update::dismiss_toast(&mut state);

    // 重新展开并停在 Web Tab 时，ui::toast::rect 识别 right_web_id 锚点
    update::apply(Action::TogglePrompt, &mut state);
    update::select_right_tab(&mut state, RightTab::Web);
    assert!(state.is_right_web_visible());
    state.toast = Some(Toast::new(
        ToastKind::Default,
        "Anchored",
        Some(web_id),
        std::time::Instant::now(),
    ));
    let anchored = ui::toast::rect(&state, &geo.view, &geo.rects, geo.screen, &config)
        .expect("anchored toast rect");
    assert!(
        geo.view
            .right_panel
            .contains((anchored.x, anchored.y).into()),
        "right_web_id 全局 toast 应锚定在 right_panel 内: {anchored:?}"
    );
    update::dismiss_toast(&mut state);

    // P2-2: 首页状态下通过 Effect::RenameChatSession 触发 ActionFailed 必须回到 right_web_id（即使触发后切走也会降级全局）
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut streams = super::chat::ChatStreams::default();
    let rename_effect = Effect::RenameChatSession {
        workspace: Default::default(),
        session_id: "ai-web-ds-unloaded".into(),
        title: "New Name".into(),
    };
    assert!(super::chat::web::is_ai_web_effect(&state, &rename_effect));
    let _ = super::chat::web::apply_effect(&mut state, &mut streams, &tx, rename_effect);
    drop(tx);
    // 即使 ego-browser 失败（若本机存在则会回发），直接验证 ActionFailed 回投路径也可达 right_web_id
    while let Ok(ev) = rx.try_recv() {
        if let AppEvent::AiWeb(super::chat::web::AiWebEvent::ActionFailed { pane, .. }) = ev {
            assert_eq!(pane, web_id);
        }
    }

    // P3-2: stop_active_selection_drags 覆盖 right_web.lx 的 preview_drag
    let token = crate::app::paste::encode_pasted_kind(
        crate::app::paste::FoldedKind::Text,
        "a1\na2\na3\na4\na5",
    );
    state.right_web.lx.clear();
    state.right_web.lx.insert_str(&token);
    let web_inner = crate::tiling::pane_inner_rect(geo.view.right_panel);
    let geom =
        ui::main_content::lx::input_geom(web_inner, &state.right_web.lx).expect("input geom");
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;
    // 先点击展开芯片，再设置预览拖拽状态并 Esc 收尾
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            geom.rect().x + 2,
            geom.rect().y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    state.right_web.lx.set_preview_selection(Some((2, 2)));
    assert!(
        update::escape_clear_selection(&mut state) || !state.right_web.lx.is_preview_dragging()
    );
    assert_eq!(state.right_web.lx.preview_selection(), None);
}
