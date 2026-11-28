use super::{select_right_tab, web_panel_active};
use crate::app::overlay::{Overlay, ResumeSessionEdit, TextInput};
use crate::app::selection::Selection;
use crate::app::state::{AiWebSite, AppState, FocusedContainer, RightTab};
use crate::app::update::{
    clear_selection, discard_stale_resume_edit, focus_lx_pane, has_visible_selection,
    sync_compact_layout, toggle_compact_right,
};
use crate::config::Config;

#[test]
fn select_right_tab_web_preserves_chat_and_clears_only_transient_state() {
    let mut state = AppState::demo();
    let web_id = state.right_web_id;
    let main_focus = state.active_tab().layout.focus();

    assert!(select_right_tab(&mut state, RightTab::Web));
    assert_eq!(state.right_tab, RightTab::Web);
    assert_eq!(state.focus(), FocusedContainer::Web);
    assert!(web_panel_active(&state));

    // 写入草稿、切换站点、挂起选区与斜杠面板
    state.right_web.lx.ai_web_site = AiWebSite::Grok;
    state.right_web.lx.sync_ai_web_status();
    state.right_web.lx.insert_str("hello web");
    state.right_web.lx.select_all();
    state.lx_selection = Some(Selection::full(web_id, 2, 10));
    state.lx_input_drag = Some(web_id);
    assert!(has_visible_selection(&state));

    // 切走再切回：瞬态选区/拖拽清除，但草稿、站点与主区焦点不丢
    assert!(select_right_tab(&mut state, RightTab::Prompt));
    assert_eq!(state.focus(), FocusedContainer::Prompt);
    assert!(state.lx_selection.is_none());
    assert!(state.lx_input_drag.is_none());
    assert_eq!(state.right_web.lx.text_selection_range(), None);
    assert_eq!(state.right_web.lx.input, "hello web");
    assert_eq!(state.right_web.lx.ai_web_site, AiWebSite::Grok);
    assert_eq!(state.active_tab().layout.focus(), main_focus);

    assert!(select_right_tab(&mut state, RightTab::Web));
    assert_eq!(state.focus(), FocusedContainer::Web);
    assert_eq!(state.right_web.lx.input, "hello web");
    assert_eq!(state.right_web.lx.ai_web_site, AiWebSite::Grok);
}

#[test]
fn focus_lx_pane_routes_right_web_without_changing_main_pane_focus() {
    let mut state = AppState::demo();
    let web_id = state.right_web_id;
    let main_focus = state.active_tab().layout.focus();
    select_right_tab(&mut state, RightTab::Web);
    state.set_focus(FocusedContainer::Panes);

    focus_lx_pane(&mut state, web_id);
    assert_eq!(state.focus(), FocusedContainer::Web);
    assert_eq!(state.active_tab().layout.focus(), main_focus);

    focus_lx_pane(&mut state, main_focus);
    assert_eq!(state.focus(), FocusedContainer::Panes);
}

#[test]
fn compact_layout_preserves_and_toggles_web_focus() {
    let mut state = AppState::demo();
    let config = Config::default();
    select_right_tab(&mut state, RightTab::Web);

    sync_compact_layout(&mut state, config.narrow_width, &config);
    assert_eq!(state.right_tab, RightTab::Web);
    assert_eq!(state.focus(), FocusedContainer::Web);

    toggle_compact_right(&mut state);
    assert_eq!(state.focus(), FocusedContainer::Panes);

    toggle_compact_right(&mut state);
    assert_eq!(state.focus(), FocusedContainer::Web);
    assert_eq!(state.right_tab, RightTab::Web);

    sync_compact_layout(&mut state, config.narrow_width + 20, &config);
    assert!(!state.prompt_collapsed);
}

#[test]
fn clear_selection_clears_right_web_input_selection() {
    let mut state = AppState::demo();
    select_right_tab(&mut state, RightTab::Web);
    state.right_web.lx.insert_str("abc");
    state.right_web.lx.select_all();
    assert!(has_visible_selection(&state));

    clear_selection(&mut state);
    assert!(!has_visible_selection(&state));
    assert_eq!(state.right_web.lx.text_selection_range(), None);
}

#[test]
fn discard_stale_resume_edit_keeps_right_web_modal_only_on_web_tab() {
    let mut state = AppState::demo();
    select_right_tab(&mut state, RightTab::Web);
    state.overlay = Some(Overlay::ResumeSessionEdit(ResumeSessionEdit {
        pane: state.right_web_id,
        workspace: Default::default(),
        session_id: "ai-web-ds-123".to_string(),
        input: TextInput::new("Session".to_string()),
        confirming_delete: false,
        hint: None,
    }));

    assert!(!discard_stale_resume_edit(&mut state));
    assert!(state.overlay.is_some());

    select_right_tab(&mut state, RightTab::Todo);
    assert!(discard_stale_resume_edit(&mut state));
    assert!(state.overlay.is_none());
}
