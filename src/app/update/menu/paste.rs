//! Prompt 与 `lx` 输入框选区包裹 & `[Pasted ...]` 芯片解包右键菜单。

use std::ops::Range;

use crate::app::overlay::{Menu, MenuCommand, Overlay, OverlayTarget};
use crate::app::paste::FoldedKind;
use crate::app::state::AppState;
use crate::tiling::PaneId;

use super::super::focus_prompt;
use super::super::prompt::sync_bound_todo_after_prompt_edit;
use super::super::selection::clear_selection;

/// 打开 Prompt `[Pasted ...]` 芯片右键解包菜单（仅 `Remove tag`）。
pub fn open_prompt_paste_chip_menu(
    state: &mut AppState,
    raw_range: Range<usize>,
    anchor: (u16, u16),
) {
    state.drag_autoscroll = None;
    state.selection_autoscroll = None;
    state.prompt_drag = None;
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::PromptPasteChip { raw_range },
        commands: vec![MenuCommand::UnwrapPasteTag],
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// 打开 Docs `[Pasted ...]` 芯片右键解包菜单（仅 `Remove tag`）。
pub fn open_docs_paste_chip_menu(
    state: &mut AppState,
    raw_range: Range<usize>,
    anchor: (u16, u16),
) {
    state.drag_autoscroll = None;
    state.selection_autoscroll = None;
    state.docs_drag = None;
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::DocsPasteChip { raw_range },
        commands: vec![MenuCommand::UnwrapPasteTag],
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// 打开 Docs 选区右键包裹菜单（内置 `text` / `code` / `log` + 自定义项）。
pub fn open_docs_selection_wrap_menu(
    state: &mut AppState,
    range: Range<usize>,
    anchor: (u16, u16),
) {
    state.drag_autoscroll = None;
    state.selection_autoscroll = None;
    state.docs_drag = None;
    let custom_names: Vec<String> = state
        .paste_config
        .custom_names()
        .into_iter()
        .filter(|name| FoldedKind::from_name(name).is_some())
        .collect();
    let commands = wrap_menu_commands(custom_names.len());
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::DocsSelectionWrap {
            range,
            custom_names,
        },
        commands,
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// 打开 Prompt 选区右键包裹菜单（内置 `text` / `code` / `log` + 自定义项）。
pub fn open_prompt_selection_wrap_menu(
    state: &mut AppState,
    range: Range<usize>,
    anchor: (u16, u16),
) {
    state.drag_autoscroll = None;
    state.selection_autoscroll = None;
    state.prompt_drag = None;
    let custom_names: Vec<String> = state
        .paste_config
        .custom_names()
        .into_iter()
        .filter(|name| FoldedKind::from_name(name).is_some())
        .collect();
    let commands = wrap_menu_commands(custom_names.len());
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::PromptSelectionWrap {
            range,
            custom_names,
        },
        commands,
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// 打开 `lx` 输入框 `[Pasted ...]` 芯片右键解包菜单（仅 `Remove tag`）。
pub fn open_lx_paste_chip_menu(
    state: &mut AppState,
    pane: PaneId,
    raw_range: Range<usize>,
    anchor: (u16, u16),
) {
    state.lx_input_drag = None;
    state.lx_selection_autoscroll = None;
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::LxPasteChip { pane, raw_range },
        commands: vec![MenuCommand::UnwrapPasteTag],
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// 打开 `lx` 输入框选区右键包裹菜单（内置 `text` / `code` / `log` + 自定义项）。
pub fn open_lx_selection_wrap_menu(
    state: &mut AppState,
    pane: PaneId,
    range: Range<usize>,
    anchor: (u16, u16),
) {
    state.lx_input_drag = None;
    state.lx_selection_autoscroll = None;
    let custom_names: Vec<String> = state
        .paste_config
        .custom_names()
        .into_iter()
        .filter(|name| FoldedKind::from_name(name).is_some())
        .collect();
    let commands = wrap_menu_commands(custom_names.len());
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::LxSelectionWrap {
            pane,
            range,
            custom_names,
        },
        commands,
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// 组装选区包裹右键菜单命令列表（内置 3 项 + N 个自定义项）。
fn wrap_menu_commands(custom_count: usize) -> Vec<MenuCommand> {
    let mut commands = Vec::with_capacity(3 + custom_count);
    commands.push(MenuCommand::WrapAsText);
    commands.push(MenuCommand::WrapAsCode);
    commands.push(MenuCommand::WrapAsLog);
    for idx in 0..custom_count {
        commands.push(MenuCommand::WrapAsCustom(idx));
    }
    commands
}

/// 执行选区包裹与芯片解包菜单命令；命中对应目标即返回 `true`。
pub(super) fn activate_paste_menu(
    state: &mut AppState,
    command: Option<MenuCommand>,
    target: &OverlayTarget,
) -> bool {
    match (command, target) {
        (
            Some(cmd),
            OverlayTarget::PromptSelectionWrap {
                range,
                custom_names,
            },
        ) => {
            if let Some(kind) = wrap_kind(cmd, custom_names) {
                let prev_status = state.prompt.first_template_status();
                let before_blank = state.prompt.text().trim().is_empty();
                let recent_target = super::super::prompt::current_recent_target(state);
                if state.prompt.wrap_range_as_pasted(range.clone(), kind) {
                    clear_selection(state);
                    focus_prompt(state);
                    crate::app::update::flush_prompt_todo_action(state);
                    sync_bound_todo_after_prompt_edit(state, prev_status);
                    super::super::editor::sync_recent_after_live_edit(
                        state,
                        before_blank,
                        recent_target,
                    );
                }
            }
            true
        }
        (Some(MenuCommand::UnwrapPasteTag), OverlayTarget::PromptPasteChip { raw_range }) => {
            let prev_status = state.prompt.first_template_status();
            let before_blank = state.prompt.text().trim().is_empty();
            let recent_target = super::super::prompt::current_recent_target(state);
            if state.prompt.unwrap_paste_at(raw_range.clone()) {
                clear_selection(state);
                focus_prompt(state);
                crate::app::update::flush_prompt_todo_action(state);
                sync_bound_todo_after_prompt_edit(state, prev_status);
                super::super::editor::sync_recent_after_live_edit(
                    state,
                    before_blank,
                    recent_target,
                );
            }
            true
        }
        (
            Some(cmd),
            OverlayTarget::LxSelectionWrap {
                pane,
                range,
                custom_names,
            },
        ) => {
            if let Some(kind) = wrap_kind(cmd, custom_names)
                && state.pane_mut_anywhere(*pane).is_some_and(|p| {
                    p.lx.with_active_editor(|ed| ed.wrap_range_as_pasted(range.clone(), kind))
                })
            {
                state.lx_input_drag = None;
            }
            true
        }
        (Some(MenuCommand::UnwrapPasteTag), OverlayTarget::LxPasteChip { pane, raw_range }) => {
            if state.pane_mut_anywhere(*pane).is_some_and(|p| {
                p.lx.with_active_editor(|ed| ed.unwrap_paste_at(raw_range.clone()))
            }) {
                state.lx_input_drag = None;
            }
            true
        }
        (
            Some(cmd),
            OverlayTarget::DocsSelectionWrap {
                range,
                custom_names,
            },
        ) => {
            if let Some(kind) = wrap_kind(cmd, custom_names)
                && state.docs.wrap_range_as_pasted(range.clone(), kind)
            {
                clear_selection(state);
                super::super::docs::focus_docs(state);
            }
            true
        }
        (Some(MenuCommand::UnwrapPasteTag), OverlayTarget::DocsPasteChip { raw_range }) => {
            if state.docs.unwrap_paste_at(raw_range.clone()) {
                clear_selection(state);
                super::super::docs::focus_docs(state);
            }
            true
        }
        _ => false,
    }
}

fn wrap_kind(command: MenuCommand, custom_names: &[String]) -> Option<FoldedKind> {
    match command {
        MenuCommand::WrapAsText => Some(FoldedKind::Text),
        MenuCommand::WrapAsCode => Some(FoldedKind::Code),
        MenuCommand::WrapAsLog => Some(FoldedKind::Log),
        MenuCommand::WrapAsCustom(idx) => custom_names
            .get(idx)
            .and_then(|name| FoldedKind::from_name(name)),
        _ => None,
    }
}
