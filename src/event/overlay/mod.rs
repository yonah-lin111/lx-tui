//! 浮层对话框点击交互与全局右键上下文菜单激活。

mod bind_session;
mod bind_worktree;
mod inventory;
mod new_workspace;
mod remote_connect;

pub(crate) use inventory::{
    handle_inventory_ctrl_right_click, handle_inventory_key, handle_inventory_wheel,
};

use std::time::Instant;

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use crate::app::actions::OverlayKey;
use crate::app::overlay::Overlay;
use crate::app::prompt::PromptRowKind;
use crate::app::state::{AppState, RightTab};
use crate::app::update;
use crate::tiling::{self, PaneId};
use crate::ui;

use super::mouse::hit::pane_at;

/// 浮层左键点击（纯坐标兼容入口，供既有单测复用）。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn handle_overlay_click(
    state: &mut AppState,
    screen: Rect,
    column: u16,
    row: u16,
) -> Option<(PaneId, Vec<u8>)> {
    let mouse = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    handle_overlay_mouse_down(state, screen, &mouse)
}

/// 浮层左键按下（携带完整 `MouseEvent`，支持 `Ctrl + 点击` 等修饰键交互）：
/// 菜单项与按钮执行命令，其余位置取消。
///
/// 确认切换工作区路径时返回写入目标窗格的 shell 命令。
pub(crate) fn handle_overlay_mouse_down(
    state: &mut AppState,
    screen: Rect,
    mouse: &MouseEvent,
) -> Option<(PaneId, Vec<u8>)> {
    let (column, row) = (mouse.column, mouse.row);
    let input_area = overlay_input_rect(state, screen);
    if let Some(area) = input_area
        && row == area.y
        && column >= area.x
        && column < area.right()
    {
        let char_idx = state
            .overlay
            .as_mut()
            .and_then(Overlay::input_mut)
            .map(|input| {
                let text_x = area.x.saturating_add(2);
                let text_w = area.width.saturating_sub(2);
                let rel_col = column.saturating_sub(text_x);
                ui::widgets::input::char_index_at_col(
                    input.text(),
                    input.cursor(),
                    usize::from(text_w),
                    rel_col,
                )
            })?;
        let clicks = crate::app::selection::next_click_count(
            &mut state.selection_click,
            column,
            row,
            Instant::now(),
        );
        update::clear_selection(state);
        if let Some(input) = state.overlay.as_mut().and_then(Overlay::input_mut) {
            input.begin_selection_with_clicks(char_idx, clicks);
            state.overlay_input_drag = true;
        }
        return None;
    }
    match state.overlay.as_ref() {
        Some(Overlay::Menu(menu)) => {
            let layout = ui::overlay::menu_layout(state, screen, menu);
            match ui::widgets::menu::item_at(&layout, column, row) {
                Some(index) => {
                    if layout.scroll > 0 {
                        update::pin_menu_scroll(state, layout.scroll);
                    }
                    update::set_menu_selection(state, index);
                    return update::activate_menu(state);
                }
                // 点击菜单内部空白保持打开；仅点击菜单之外关闭。
                None => {
                    if !layout.area.contains((column, row).into()) {
                        update::close_overlay(state);
                    }
                }
            }
            None
        }
        Some(Overlay::Rename(_)) => {
            let Some(shell) = ui::overlay::rename_shell(screen) else {
                update::close_overlay(state);
                return None;
            };
            if modal_dismissed(state, &shell, column, row) {
                return None;
            }
            match ui::overlay::rename_button_at(&shell, column, row) {
                Some(ui::overlay::RenameButton::Save) => {
                    update::apply_overlay_key(state, OverlayKey::Enter)
                }
                Some(ui::overlay::RenameButton::Clear) => {
                    update::apply_overlay_key(state, OverlayKey::Clear)
                }
                Some(ui::overlay::RenameButton::Cancel) => {
                    update::close_overlay(state);
                    None
                }
                // 内部空白：保持打开。
                None => None,
            }
        }
        Some(Overlay::NewWorkspace(_)) => {
            new_workspace::handle_new_workspace_click(state, screen, column, row)
        }
        Some(Overlay::ConfirmClose(confirm)) => {
            let Some(layout) = ui::overlay::confirm_close_layout(state, screen, confirm) else {
                update::close_overlay(state);
                return None;
            };
            let shell = layout.shell;
            if modal_dismissed(state, &shell, column, row) {
                return None;
            }
            match ui::overlay::confirm_button_at(&shell, column, row) {
                Some(ui::overlay::ConfirmButton::Confirm) => {
                    update::apply_overlay_key(state, OverlayKey::Enter)
                }
                Some(ui::overlay::ConfirmButton::Cancel) => {
                    update::close_overlay(state);
                    None
                }
                // 内部空白：保持打开。
                None => None,
            }
        }
        Some(Overlay::AgentTitle(dialog)) => {
            let Some(shell) = ui::overlay::agent_title_shell(screen, dialog.rows.len()) else {
                update::close_overlay(state);
                return None;
            };
            if modal_dismissed(state, &shell, column, row) {
                return None;
            }
            let Some(Overlay::AgentTitle(dialog)) = state.overlay.as_ref() else {
                return None;
            };
            if let Some(index) = ui::overlay::agent_title_row_at(&shell, dialog, column, row) {
                update::set_agent_title_selection(state, index);
                return None;
            }
            match ui::overlay::agent_title_button_at(&shell, column, row) {
                Some(ui::overlay::AgentTitleButton::Save) => {
                    update::apply_overlay_key(state, OverlayKey::Enter)
                }
                Some(ui::overlay::AgentTitleButton::Clear) => {
                    update::clear_agent_title_input(state);
                    None
                }
                Some(ui::overlay::AgentTitleButton::Cancel) => {
                    update::close_overlay(state);
                    None
                }
                // 内部空白：保持打开。
                None => None,
            }
        }
        Some(Overlay::NewAgent(dialog)) => {
            let Some(shell) = ui::overlay::new_agent_shell(screen, dialog.agents.len()) else {
                update::close_overlay(state);
                return None;
            };
            if modal_dismissed(state, &shell, column, row) {
                return None;
            }
            let Some(Overlay::NewAgent(dialog)) = state.overlay.as_ref() else {
                return None;
            };
            if let Some(index) = ui::overlay::new_agent_row_at(&shell, dialog, column, row) {
                // 与 Prompt 列表一致：单击只选中，双击立即创建。
                let double = update::new_agent_double_click(state, index, Instant::now());
                update::set_new_agent_selection(state, index);
                if double {
                    return update::apply_overlay_key(state, OverlayKey::Enter);
                }
                return None;
            }
            match ui::overlay::new_agent_button_at(&shell, column, row) {
                Some(ui::overlay::NewAgentButton::Create) => {
                    update::apply_overlay_key(state, OverlayKey::Enter)
                }
                Some(ui::overlay::NewAgentButton::Cancel) => {
                    update::close_overlay(state);
                    None
                }
                // 内部空白：保持打开。
                None => None,
            }
        }
        Some(Overlay::MoveTodo(dialog)) => {
            let Some(shell) = ui::overlay::move_todo_shell(screen, dialog) else {
                update::close_overlay(state);
                return None;
            };
            if modal_dismissed(state, &shell, column, row) {
                return None;
            }
            let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref() else {
                return None;
            };
            if let Some(mode) = ui::overlay::move_todo_mode_at(&shell, dialog, column, row) {
                update::set_move_todo_mode(state, mode);
                return None;
            }
            if let Some(index) = ui::overlay::move_todo_row_at(&shell, dialog, column, row) {
                let double = update::move_todo_double_click(state, index, Instant::now());
                update::set_move_todo_selection(state, index);
                if double {
                    update::confirm_move_todo(state);
                }
                return None;
            }
            match ui::overlay::move_todo_button_at(&shell, column, row) {
                Some(ui::overlay::MoveTodoButton::Move) => {
                    update::confirm_move_todo(state);
                }
                Some(ui::overlay::MoveTodoButton::Cancel) => {
                    update::close_overlay(state);
                }
                // 内部空白：保持打开。
                None => {}
            }
            None
        }
        Some(Overlay::NewNode(_)) => {
            let Some(shell) = ui::overlay::new_node_shell(screen) else {
                update::cancel_new_node(state);
                return None;
            };
            // 浮层之外：取消（来自选择器时恢复选择器）。
            if !shell.area.contains((column, row).into()) {
                update::cancel_new_node(state);
                return None;
            }
            match ui::overlay::new_node_button_at(&shell, column, row) {
                Some(ui::overlay::NewNodeButton::Create) => {
                    update::apply_overlay_key(state, OverlayKey::Enter)
                }
                Some(ui::overlay::NewNodeButton::Clear) => {
                    update::apply_overlay_key(state, OverlayKey::Clear)
                }
                Some(ui::overlay::NewNodeButton::Cancel) => {
                    update::cancel_new_node(state);
                    None
                }
                // 内部空白：保持打开。
                None => None,
            }
        }
        Some(Overlay::SaveDraft(dialog)) => {
            let entry_count = dialog.entries.len();
            let Some(shell) = ui::overlay::save_draft_shell(screen, entry_count) else {
                update::close_overlay(state);
                return None;
            };
            if modal_dismissed(state, &shell, column, row) {
                return None;
            }
            let Some(Overlay::SaveDraft(dialog)) = state.overlay.as_ref() else {
                return None;
            };
            if let Some(index) = ui::overlay::save_draft_entry_at(&shell, dialog, column, row) {
                // 点击文件夹仅选中，不执行；动作行（新建文件夹）点击打开命名浮层。
                let is_add = matches!(
                    dialog.entries.get(index),
                    Some(crate::app::overlay::SaveDraftEntry::AddFolder)
                );
                update::set_save_draft_selection(state, index);
                if is_add {
                    update::open_new_folder_from_draft(state);
                }
                return None;
            }
            match ui::overlay::save_draft_button_at(&shell, column, row) {
                Some(ui::overlay::SaveDraftButton::Save) => {
                    update::apply_overlay_key(state, OverlayKey::Enter)
                }
                Some(ui::overlay::SaveDraftButton::Cancel) => {
                    update::close_overlay(state);
                    None
                }
                // 内部空白：保持打开。
                None => None,
            }
        }
        Some(Overlay::ReferencedFolderMenu(menu)) => {
            let layout = ui::overlay::referenced_menu_layout(screen, menu);
            // 与 prompt 列表一致：记录行单击只选中、双击打开；新建行动作项单击即打开。
            let hit = ui::overlay::referenced_menu_row_at(screen, menu, column, row).map(|index| {
                (
                    index,
                    matches!(
                        menu.rows.get(index),
                        Some(crate::app::overlay::ReferencedFolderMenuRow::Add)
                    ),
                )
            });
            if let Some((index, is_add)) = hit {
                let double = update::referenced_menu_double_click(state, index, Instant::now());
                update::set_referenced_menu_selection(state, index);
                if is_add || double {
                    update::activate_referenced_menu_row(state);
                }
                return None;
            }
            // 点击弹窗内部空白保持打开；仅点击弹窗之外关闭。
            if !layout.area.contains((column, row).into()) {
                update::close_overlay(state);
            }
            None
        }
        Some(Overlay::ReferencedFolderInput(_)) => {
            let Some(shell) = ui::overlay::referenced_input_shell(screen) else {
                update::close_overlay(state);
                return None;
            };
            if modal_dismissed(state, &shell, column, row) {
                return None;
            }
            match ui::overlay::referenced_input_button_at(&shell, column, row) {
                Some(ui::overlay::ReferencedInputButton::Create) => {
                    update::submit_referenced_folder_input(state);
                }
                Some(ui::overlay::ReferencedInputButton::Clear) => {
                    update::clear_referenced_input(state);
                }
                Some(ui::overlay::ReferencedInputButton::Cancel) => {
                    update::close_overlay(state);
                }
                // 内部空白：保持打开。
                None => {}
            }
            None
        }
        Some(Overlay::ReferencedFolderSearch(search)) => {
            if ui::overlay::referenced_search_copy_at(screen, search, column, row) {
                update::copy_referenced_root_path(state);
                return None;
            }
            if let Some(index) = ui::overlay::referenced_search_item_at(screen, search, column, row)
            {
                update::set_referenced_search_selection(state, index);
                update::copy_referenced_entry_reference(state);
                return None;
            }
            // 点击弹窗内部空白保持打开；仅点击弹窗之外关闭并回目录弹窗。
            if ui::overlay::referenced_search_layout(screen, search)
                .is_some_and(|layout| !layout.area.contains((column, row).into()))
            {
                update::referenced_search_escape(state);
            }
            None
        }
        Some(Overlay::ReferencedFolderDelete(delete)) => {
            let path = delete.path.display().to_string();
            let name = delete
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .unwrap_or(path);
            let question = ui::text::referenced_delete_question(&name);
            let Some(shell) = ui::overlay::confirm_shell(screen, &question) else {
                update::close_overlay(state);
                return None;
            };
            if modal_dismissed(state, &shell, column, row) {
                return None;
            }
            match ui::overlay::confirm_button_at(&shell, column, row) {
                Some(ui::overlay::ConfirmButton::Confirm) => {
                    update::apply_overlay_key(state, crate::app::actions::OverlayKey::Enter)
                }
                Some(ui::overlay::ConfirmButton::Cancel) => {
                    update::close_overlay(state);
                    None
                }
                None => None,
            }
        }
        Some(Overlay::TrustWorkspace(_)) => {
            let Some(shell) = ui::overlay::trust_shell(screen) else {
                update::apply_trust_decision(state, false);
                return None;
            };
            // 点击浮层之外视同拒绝信任：不因误触授予访问；内部空白保持打开。
            if !shell.area.contains((column, row).into()) {
                update::apply_trust_decision(state, false);
                return None;
            }
            match ui::overlay::trust_button_at(&shell, column, row) {
                Some(ui::overlay::TrustButton::Trust) => update::apply_trust_decision(state, true),
                Some(ui::overlay::TrustButton::Refuse) => {
                    update::apply_trust_decision(state, false);
                }
                None => {}
            }
            None
        }
        Some(Overlay::Connect(panel)) => {
            let Some(layout) = ui::overlay::connect_layout(screen, panel) else {
                update::close_overlay(state);
                return None;
            };
            let inside = layout.area.contains((column, row).into());
            let hit = inside
                .then(|| ui::overlay::connect_row_at(screen, panel, column, row))
                .flatten();
            let attempt = panel.oauth_attempt_id().map(str::to_string);
            if !inside {
                if let Some(attempt_id) = attempt {
                    state
                        .effects
                        .push(crate::app::effects::Effect::CancelPresetOAuth { attempt_id });
                }
                update::close_overlay(state);
                return None;
            }
            if let Some(index) = hit {
                let was_active = match &state.overlay {
                    Some(Overlay::Connect(panel)) => panel.active_row() == Some(index),
                    _ => false,
                };
                // 单击只移动 `❯`；再次点击已选中的同一行才确认执行，避免误触断开/授权。
                if was_active {
                    update::apply_connect_overlay_key(state, OverlayKey::Enter);
                } else {
                    update::set_connect_selection(state, index);
                }
            }
            None
        }
        Some(Overlay::ResumeSessionEdit(edit)) => {
            let confirming = edit.confirming_delete;
            let Some(shell) = ui::overlay::resume_edit_shell(screen) else {
                update::close_overlay(state);
                return None;
            };
            if modal_dismissed(state, &shell, column, row) {
                return None;
            }
            match ui::overlay::resume_edit_button_at(&shell, confirming, column, row) {
                Some(ui::overlay::ResumeEditButton::Primary) => {
                    update::apply_overlay_key(state, OverlayKey::Enter)
                }
                Some(ui::overlay::ResumeEditButton::Delete) => {
                    update::apply_overlay_key(state, OverlayKey::Remove)
                }
                // 取消：确认态退回编辑态（不关窗），编辑态关闭模态。
                Some(ui::overlay::ResumeEditButton::Cancel) => {
                    update::apply_overlay_key(state, OverlayKey::Esc)
                }
                // 内部空白：保持打开。
                None => None,
            }
        }
        Some(Overlay::OpenClawNotice(dialog)) => {
            let now_ms = ui::main_content::lx::current_epoch_ms();
            let hit = ui::overlay::notice_hit_at(
                screen,
                &state.openclaw_notices,
                dialog,
                now_ms,
                column,
                row,
            );
            match hit {
                ui::overlay::NoticeModalHit::ItemRow(idx) => {
                    let base_scroll = ui::overlay::compute_notice_layout(
                        screen,
                        &state.openclaw_notices,
                        dialog,
                        now_ms,
                    )
                    .map(|layout| layout.scroll);
                    update::select_openclaw_notice_row(state, idx, base_scroll);
                }
                ui::overlay::NoticeModalHit::ScrollbarTrack { ratio } => {
                    if let Some(layout) = ui::overlay::compute_notice_layout(
                        screen,
                        &state.openclaw_notices,
                        dialog,
                        now_ms,
                    ) {
                        let target =
                            ((layout.max_scroll as f32) * ratio.clamp(0.0, 1.0)).round() as usize;
                        update::set_openclaw_notice_scroll(state, target, layout.max_scroll);
                    }
                }
                other => {
                    update::apply_openclaw_notice_hit(state, other);
                }
            }
            None
        }
        Some(Overlay::OpenClawTasks(dialog)) => {
            let now_ms = ui::main_content::lx::current_epoch_ms();
            let hit = ui::overlay::tasks_hit_at(screen, state, dialog, now_ms, column, row);
            let (current_start, max_scroll) =
                ui::overlay::compute_tasks_layout(screen, state, dialog, now_ms)
                    .map(|layout| (layout.start, layout.max_scroll))
                    .unwrap_or((0, 0));
            update::apply_openclaw_tasks_hit(state, hit, current_start, max_scroll);
            None
        }
        Some(Overlay::BindSession(dialog)) => {
            let count = dialog.sessions.len();
            bind_session::handle_bind_session_click(state, count, screen, column, row)
        }
        Some(Overlay::BindWorktree(dialog)) => {
            let count = dialog.worktrees.len();
            bind_worktree::handle_bind_worktree_click(state, count, screen, column, row)
        }
        Some(Overlay::HookReview(dialog)) => {
            if let Some(layout) = ui::overlay::compute_hook_review_layout(screen, dialog)
                && !layout.area.contains((column, row).into())
            {
                update::apply_hook_review_button(
                    state,
                    crate::app::overlay::HookReviewButton::SkipUntrusted,
                );
                return None;
            }
            if let Some(button) = ui::overlay::hook_review_button_at(screen, dialog, column, row) {
                update::apply_hook_review_button(state, button);
            }
            None
        }
        Some(Overlay::RemoteConnect(dialog)) => {
            let count = dialog.rows.len();
            remote_connect::handle_remote_connect_click(state, count, screen, column, row)
        }
        Some(Overlay::LxInventory(_)) => inventory::handle_inventory_click(state, screen, mouse),
        None => None,
    }
}

/// 失效工作区确认弹窗的滚动条按下：命中轨道/thumb 时更新视口或登记拖拽锚点。
///
/// 返回 `true` 表示事件已被滚动条消费，调用方不再继续浮层点击分派。
pub(crate) fn confirm_close_scrollbar_press(
    state: &mut AppState,
    screen: Rect,
    column: u16,
    row: u16,
) -> bool {
    let Some(Overlay::ConfirmClose(confirm)) = state.overlay.as_ref() else {
        return false;
    };
    let Some(layout) = ui::overlay::confirm_close_layout(state, screen, confirm) else {
        return false;
    };
    let Some(bar) = layout.scrollbar else {
        return false;
    };
    if !bar.track.contains((column, row).into()) {
        return false;
    }
    match ui::widgets::scrollbar::thumb_grab_offset(&bar, row) {
        Some(grab) => {
            if let Some(Overlay::ConfirmClose(confirm)) = state.overlay.as_mut() {
                confirm.scroll_drag = Some(grab);
            }
        }
        None => {
            let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, row);
            update::set_confirm_close_scroll_with_rows(state, offset, layout.visible_rows);
        }
    }
    true
}

/// 获取当前浮层中单行输入框的屏幕矩形区域；无输入框或处于锁定态时返回 None。
pub(crate) fn overlay_input_rect(state: &AppState, screen: Rect) -> Option<Rect> {
    match state.overlay.as_ref()? {
        Overlay::Rename(_) => {
            let shell = ui::overlay::rename_shell(screen)?;
            Some(Rect::new(
                shell.inner.x,
                shell.inner.y,
                shell.inner.width,
                1,
            ))
        }
        Overlay::ConfirmClose(confirm) => {
            ui::overlay::confirm_close_layout(state, screen, confirm).map(|layout| layout.input)
        }
        Overlay::NewWorkspace(d) => {
            let shell = ui::overlay::new_workspace_shell(screen, d)?;
            ui::overlay::new_workspace_input_rect(&shell)
        }
        Overlay::NewNode(_) => {
            let shell = ui::overlay::new_node_shell(screen)?;
            Some(Rect::new(
                shell.inner.x,
                shell.inner.y,
                shell.inner.width,
                1,
            ))
        }
        Overlay::SaveDraft(d) => {
            let shell = ui::overlay::save_draft_shell(screen, d.entries.len())?;
            Some(Rect::new(
                shell.inner.x,
                shell.inner.y,
                shell.inner.width,
                1,
            ))
        }
        Overlay::AgentTitle(d) => {
            let shell = ui::overlay::agent_title_shell(screen, d.rows.len())?;
            Some(Rect::new(
                shell.inner.x,
                shell.inner.y,
                shell.inner.width,
                1,
            ))
        }
        Overlay::NewAgent(d) => {
            let shell = ui::overlay::new_agent_shell(screen, d.agents.len())?;
            ui::overlay::new_agent_search_rect(&shell)
        }
        Overlay::BindSession(d) => {
            let shell = ui::overlay::bind_session_shell(screen, d.sessions.len())?;
            ui::overlay::bind_session_search_rect(&shell)
        }
        Overlay::BindWorktree(d) => {
            let shell = ui::overlay::bind_worktree_shell(screen, d.worktrees.len())?;
            ui::overlay::bind_worktree_search_rect(&shell)
        }
        Overlay::MoveTodo(d) => {
            let shell = ui::overlay::move_todo_shell(screen, d)?;
            ui::overlay::move_todo_search_rect(&shell, d)
        }
        Overlay::RemoteConnect(d) => {
            let shell = ui::overlay::remote_connect_shell(screen, d.rows.len())?;
            ui::overlay::remote_connect_search_rect(&shell)
        }
        Overlay::ReferencedFolderInput(i) if !i.validating => {
            let shell = ui::overlay::referenced_input_shell(screen)?;
            Some(Rect::new(
                shell.inner.x,
                shell.inner.y,
                shell.inner.width,
                1,
            ))
        }
        Overlay::ReferencedFolderSearch(s) => {
            let layout = ui::overlay::referenced_search_layout(screen, s)?;
            Some(layout.query)
        }
        Overlay::ResumeSessionEdit(r) if !r.confirming_delete => {
            let shell = ui::overlay::resume_edit_shell(screen)?;
            Some(Rect::new(
                shell.inner.x,
                shell.inner.y,
                shell.inner.width,
                1,
            ))
        }
        Overlay::Connect(panel) if panel.has_text_input() && !panel.validating => {
            let layout = ui::overlay::connect_layout(screen, panel)?;
            Some(layout.input_rect)
        }
        _ => None,
    }
}

/// 模态浮层通用点击前置：点击浮层之外时关闭；返回是否已处理。
fn modal_dismissed(
    state: &mut AppState,
    shell: &ui::widgets::modal::ModalShell,
    column: u16,
    row: u16,
) -> bool {
    if !shell.area.contains((column, row).into()) {
        update::close_overlay(state);
        return true;
    }
    false
}

/// 提示词树右键命中目标；分区标签行不打开菜单。
enum PromptHit {
    Folder(i64),
    Item(i64),
    Temp(u64),
    Section,
}

/// 命中标签、工作区项、工作区列表空白区域或主区窗格时打开对应右键菜单；返回是否打开。
///
/// prompt 右栏、边框与切换按钮不参与：`pane_at` 只用窗格内容区，
/// 且目标必须在当前标签的窗格载荷中。
pub(crate) fn open_right_click_menu(
    state: &mut AppState,
    rects: &[(PaneId, Rect)],
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> bool {
    let tab_bar = ui::tab_bar::layout(view, state.active_workspace(), state.tab_scroll);
    if let Some(index) = ui::tab_bar::tab_at(&tab_bar, column, row) {
        update::open_tab_menu(state, index, (column, row));
        return true;
    }
    if let Some(vis_row) = ui::workspace_history_row_at(view, state, column, row) {
        update::open_workspace_history_menu(state, vis_row, (column, row));
        return true;
    }
    if ui::workspace_history_blank_at(view, state, column, row) {
        update::open_workspace_list_menu(state, (column, row));
        return true;
    }
    if let Some(index) = ui::workspace_item_at(view, state, column, row) {
        update::open_workspace_menu(state, index, (column, row));
        return true;
    }
    if let Some(target) = ui::workspace_unopened_at(view, state, column, row) {
        update::open_unopened_worktree_menu(state, target, (column, row));
        return true;
    }
    // 工作区列表空白区域：打开公共新建菜单。
    if ui::workspace_list_blank_at(view, state, column, row) {
        update::open_workspace_list_menu(state, (column, row));
        return true;
    }
    // 侧栏 Agents 条目：两行命中同一条目，打开编辑标题/关闭菜单。
    if let Some(index) = ui::agent_item_index_at(view, state, column, row) {
        // 仅在真正打开 Agents 菜单时刷新安装快照，避免右键滚动条列触发无效 PATH 扫描。
        state.installed_agents = crate::detect::installed_agents_with_builtin_lx();
        update::open_agent_menu(state, index, (column, row));
        return true;
    }
    // Agents 列表空白区域：只提供 `New agent`；远程工作区禁用；滚动条列与折叠按钮不算空白。
    if ui::agents_blank_at(view, state, column, row) {
        if state.active_workspace().is_remote() {
            return false;
        }
        state.installed_agents = crate::detect::installed_agents_with_builtin_lx();
        update::open_agents_blank_menu(state, state.active_workspace, (column, row));
        return true;
    }
    if let Some(opened) = super::mouse::docs::open_docs_right_click_menu(state, view, column, row) {
        return opened;
    }
    // 底部 recent 抽屉区域：右键一律吞掉，不穿透打开上方树/页列表/编辑器菜单。
    if ui::right_panel::prompt::frame::prompt_recent_contains(view.right_panel, state, column, row)
    {
        return false;
    }
    // 底部固定 Todo 栏区域：右键一律吞掉，不穿透打开上方编辑器或窗格菜单。
    if ui::right_panel::prompt::frame::prompt_todo_contains(view.right_panel, state, column, row) {
        return false;
    }
    // 提示词树：行上打开节点菜单，空白区域打开新建菜单；分区标签行不响应。
    if update::prompt_panel_active(state) && update::prompt_tree_mode(state) {
        let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
        if area.contains((column, row).into()) {
            let hit = {
                let panel = &state.prompt_owner().prompt_panel;
                ui::right_panel::prompt::tree::row_at(area, panel, column, row).and_then(|index| {
                    let row_data = panel.rows().get(index).copied()?;
                    match row_data.kind {
                        PromptRowKind::Folder => panel
                            .tree
                            .folder_of_row(row_data)
                            .map(|folder| PromptHit::Folder(folder.id)),
                        PromptRowKind::Item => panel
                            .tree
                            .item_of_row(row_data)
                            .map(|item| PromptHit::Item(item.id)),
                        PromptRowKind::Temp => panel
                            .temp_of_row(row_data)
                            .map(|temp| PromptHit::Temp(temp.id)),
                        PromptRowKind::Section(_) => Some(PromptHit::Section),
                    }
                })
            };
            match hit {
                Some(PromptHit::Folder(folder_id)) => {
                    update::open_prompt_folder_menu(state, folder_id, (column, row));
                }
                Some(PromptHit::Item(item_id)) => {
                    update::open_prompt_item_menu(state, item_id, (column, row));
                }
                Some(PromptHit::Temp(temp_id)) => {
                    update::open_prompt_temp_menu(state, temp_id, (column, row));
                }
                Some(PromptHit::Section) => {}
                None => update::open_prompt_tree_menu(state, (column, row)),
            }
            return true;
        }
    }
    // Todo 列表：列表管理视图在作用域行上打开管理菜单；常规视图在条目上打开条目菜单，空白区域打开空白菜单。
    if (!state.prompt_collapsed || (view.compact && view.right_panel.width > 0))
        && state.right_tab == RightTab::Todo
    {
        if state.todo.view_mode() == crate::app::state::todo::TodoViewMode::ScopeList {
            if let Some(index) =
                ui::right_panel::todo::scope_list::row_at(view.right_panel, state, column, row)
                && let Some(item) = update::build_todo_scope_rows(state).into_iter().nth(index)
            {
                update::focus_todo(state);
                update::open_todo_scope_menu(state, item.scope, item.label, column, row);
                return true;
            }
            if view.right_panel.contains((column, row).into()) {
                return false;
            }
        } else {
            if ui::right_panel::todo::todo_type_panel_rect(view.right_panel, state)
                .is_some_and(|rect| rect.contains((column, row).into()))
            {
                return false;
            }
            let list_rect = ui::right_panel::todo::effective_list_rect(view.right_panel, state);
            if list_rect.contains((column, row).into()) {
                let display = ui::right_panel::todo::row_at(view.right_panel, state, column, row);
                update::right_click_todo_list(state, display, (column, row));
                return true;
            }
        }
    }
    // 页列表视图：行上打开页菜单，空白区域打开新建页菜单。
    if update::prompt_panel_active(state) && update::prompt_pages_mode(state) {
        let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
        if area.contains((column, row).into()) {
            match ui::right_panel::prompt::pages::page_row_at(
                area,
                &state.prompt_owner().prompt_panel,
                column,
                row,
            )
            .and_then(|index| update::page_id_at_row(state, index))
            {
                Some(page) => update::open_page_menu(state, page, (column, row)),
                None => update::open_pages_blank_menu(state, (column, row)),
            }
            return true;
        }
    }
    // 编辑视图：正文区右键优先判定芯片解包、选区包裹，最后回落页菜单（全选/复制/重命名/新建/Fork/删除）。
    if update::prompt_panel_active(state)
        && !update::prompt_tree_mode(state)
        && !update::prompt_pages_mode(state)
    {
        // 已打开的候选面板优先拦截：右键落在面板内不得穿透关闭面板。
        if super::mouse::hit::prompt_command_panel_contains(state, view, column, row) {
            return false;
        }
        // 命中区域含主滚动条列（不含底部 recent 抽屉）；候选面板只关面板，待确认的粘贴提案必须保留。
        let main = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
        let inner = tiling::pane_inner_rect(view.right_panel);
        let area = ratatui::layout::Rect::new(inner.x, main.y, inner.width, main.height);
        if area.contains((column, row).into()) {
            update::focus_prompt(state);
            state.prompt.dismiss_completion_panels();
            if main.contains((column, row).into()) {
                let vp_row = row - main.y;
                let vp_col = column - main.x;
                if !state.prompt.row_in_padding(vp_row) {
                    if let Some(hit) = state.prompt.paste_hit_at(vp_row, vp_col) {
                        update::open_prompt_paste_chip_menu(state, hit.raw_range, (column, row));
                        return true;
                    }
                    let content_row = i32::from(vp_row) + state.prompt.scroll() as i32;
                    let inside_sel = state.selection.is_some_and(|sel| {
                        sel.pane() == state.prompt.id() && sel.contains(content_row, vp_col)
                    });
                    if inside_sel
                        && state.prompt.preview_selection().is_none()
                        && let Some((start, end)) = update::prompt_selection_bounds(state)
                        && state.prompt.can_wrap_range(start..end)
                    {
                        update::open_prompt_selection_wrap_menu(state, start..end, (column, row));
                        return true;
                    }
                }
            }
            return update::open_prompt_editor_menu(state, (column, row));
        }
    }
    // `lx` 输入框右键菜单：优先命中 `[Pasted ...]` 芯片解包，其次激活选区包裹；
    // 必须位于 `!state.standalone_lx` 判定之前，以同时覆盖工作区窗格、独立 `lx` 窗口与右侧 `Web` 面板。
    if let Some((pane, inner)) = super::mouse::hit::lx_pane_at(state, rects, view, column, row)
        && state.is_lx_pane(pane)
        && let Some(target) = state.pane_anywhere(pane)
    {
        let in_cmd = ui::main_content::lx::command_panel_contains(inner, &target.lx, column, row);
        let in_ask = target.lx.task.is_none()
            && !ui::main_content::lx::approval_visible(&target.lx)
            && ui::main_content::lx::ask_rect(inner, &target.lx)
                .is_some_and(|rect| rect.contains((column, row).into()));
        if in_cmd || in_ask {
            return false;
        }
        if let Some(geom) = ui::main_content::lx::input_geom(inner, &target.lx)
            .filter(|geom| geom.contains(column, row))
        {
            let (visual_row, col) = geom.cell(column, row);
            let editor = target.lx.active_editor();
            if let Some(hit) = editor.paste_hit_at(visual_row, col) {
                update::open_lx_paste_chip_menu(state, pane, hit.raw_range, (column, row));
                return true;
            }
            if editor.preview_selection().is_none()
                && let Some((start, end)) = editor.text_selection_range()
                && editor.selection_contains_cell(visual_row, col, start..end)
                && editor.can_wrap_range(start..end)
            {
                update::open_lx_selection_wrap_menu(state, pane, start..end, (column, row));
                return true;
            }
            if state.standalone_lx
                || state.is_right_web_pane(pane)
                || target.lx.btw_editing()
                || target.lx.agents_editing()
            {
                return false;
            }
        }
        if state.is_right_web_pane(pane) {
            return false;
        }
    }
    if !state.standalone_lx
        && let Some((pane, _)) = pane_at(state, rects, column, row)
        && state.active_tab().pane(pane).is_some()
    {
        update::open_pane_menu(state, pane, (column, row));
        return true;
    }
    false
}
