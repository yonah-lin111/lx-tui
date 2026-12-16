//! prompt 编辑器命令、二级面板路由、草稿切换与模板块操作。

use crate::app::actions::EditorCommand;
use crate::app::markdown::MentionEntry;
use crate::app::prompt::{PromptEditing, PromptMode, page_rows};
use crate::app::state::{AppState, FocusedContainer};
use crate::tiling::PaneId;

use super::prompt::{
    activate_prompt_row, apply_page_search, apply_prompt_search, clamp_page_view,
    commit_prompt_buffer, hide_prompt_pages, move_page_selection, move_prompt_selection,
    open_selected_page, prompt_pages_mode, prompt_tree_mode, prompt_tree_visible_rows,
    select_prompt_item, show_prompt_tree, toggle_prompt_pages, toggle_prompt_panel_mode,
};
use super::selection::{
    WHEEL_LINES, clear_selection, prompt_selection_bounds, scroll_prompt_selection,
};

/// 终端粘贴的普通文本：与 `InsertText` 一致，但插入后压制补全面板直到下一次编辑/移动。
///
/// 粘贴不是“正在输入”：若粘贴文本尾部凑巧是候选触发词，面板一旦打开，
/// 紧跟的 Enter 会把这段正文替换成候选原文（把刚粘贴的路径吃掉）。
pub fn apply_pasted_text(state: &mut AppState, text: String) {
    apply_editor(state, EditorCommand::InsertText(text));
    if !prompt_tree_mode(state) && !prompt_pages_mode(state) {
        state.prompt.suppress_completion_panels();
    }
}

/// 按键产生的编辑命令；仅当 prompt 聚焦时由事件循环调用。
///
/// prompt 存在选区时：输入类命令用新内容替换选区，Backspace/Delete 删除选区，
/// 其余命令先清除选区再执行（选区删除/替换作为一步撤销）。
pub fn apply_editor(state: &mut AppState, command: EditorCommand) {
    if command == EditorCommand::Escape && super::escape_clear_selection(state) {
        return;
    }
    if command == EditorCommand::ToggleRecentPages {
        state.prompt.clear_panel();
        crate::app::update::toggle_prompt_recent(state);
        return;
    }
    // 抽屉展开时键盘归 recent（事件层负责导航与打开）；这里兜底吞掉，
    // 防止直接调用编辑命令时改到被抽屉遮住的上方视图。
    if crate::app::update::prompt_recent_open(state) {
        return;
    }
    match command {
        EditorCommand::TogglePromptList => {
            state.prompt.clear_panel();
            if prompt_pages_mode(state) {
                hide_prompt_pages(state);
                show_prompt_tree(state);
            } else {
                toggle_prompt_panel_mode(state);
            }
            return;
        }
        EditorCommand::TogglePageList => {
            state.prompt.clear_panel();
            toggle_prompt_pages(state);
            return;
        }
        _ => {}
    }
    // 树视图轻量接管按键：上下移动、回车激活、左右展开折叠，其余进入搜索框。
    if prompt_tree_mode(state) {
        route_prompt_tree(state, &command);
        return;
    }
    // 页列表视图接管按键：上下移动、回车打开、Esc 返回编辑，其余进入页搜索框。
    if prompt_pages_mode(state) {
        route_prompt_pages(state, &command);
        return;
    }
    sync_mention_root(state);
    super::prompt::sync_prompt_todo_bound_flag(state);
    let snap = capture_live_edit(state);
    let route = route_panel(state, &command);
    if route != PanelRoute::Unhandled {
        let edited = match route {
            PanelRoute::PasteConfirmed => true,
            PanelRoute::PasteCanceled => false,
            PanelRoute::Handled | PanelRoute::Unhandled => {
                state.prompt.revision() != snap.before_revision
            }
        };
        finish_prompt_live_edit(state, snap, edited);
        return;
    }
    if let Some((start, end)) = prompt_selection_bounds(state) {
        // 写入类命令替换选区。
        let write = match &command {
            EditorCommand::InsertChar(ch) => Some(ch.to_string()),
            EditorCommand::InsertText(text) => Some(text.clone()),
            EditorCommand::Newline | EditorCommand::NewlineBelow | EditorCommand::EnterFolder => {
                Some("\n".to_string())
            }
            EditorCommand::Backspace | EditorCommand::Delete => Some(String::new()),
            _ => None,
        };
        if let Some(insert) = write {
            if state.prompt.replace_range(start, end, &insert) {
                clear_selection(state);
            }
            let edited = state.prompt.revision() != snap.before_revision;
            finish_prompt_live_edit(state, snap, edited);
            return;
        }
        clear_selection(state);
    } else if super::prompt_selection_range(state).is_some() {
        clear_selection(state);
    }
    let is_undo_redo = matches!(command, EditorCommand::Undo | EditorCommand::Redo);
    match command {
        EditorCommand::InsertChar(ch) => state.prompt.insert_char(ch),
        EditorCommand::InsertText(text) => state.prompt.insert_str(&text),
        EditorCommand::Newline => state.prompt.newline(),
        EditorCommand::NewlineBelow => state.prompt.newline_below(),
        EditorCommand::EnterFolder => state.prompt.newline_below(),
        EditorCommand::Backspace => state.prompt.backspace(),
        EditorCommand::Delete => state.prompt.delete(),
        EditorCommand::Left => state.prompt.move_left(),
        EditorCommand::Right => state.prompt.move_right(),
        EditorCommand::Up => state.prompt.move_up(),
        EditorCommand::Down => state.prompt.move_down(),
        EditorCommand::Home => state.prompt.move_home(),
        EditorCommand::End => state.prompt.move_end(),
        EditorCommand::LineStart => state.prompt.move_line_start(),
        EditorCommand::LineEnd => state.prompt.move_line_end(),
        EditorCommand::SelectAll => {
            clear_selection(state);
            state.select_all_prompt();
        }
        EditorCommand::WordLeft => state.prompt.move_word_backward(),
        EditorCommand::WordRight => state.prompt.move_word_forward(),
        EditorCommand::DeleteToLineStart => state.prompt.delete_to_line_start(),
        EditorCommand::DeleteToLineEnd => state.prompt.delete_to_line_end(),
        EditorCommand::DeleteWordBackward => state.prompt.delete_word_backward(),
        EditorCommand::DeleteWordForward => state.prompt.delete_word_forward(),
        EditorCommand::Indent => state.prompt.indent(),
        EditorCommand::Outdent => {
            if !state.prompt.cycle_template_status() {
                state.prompt.outdent();
            }
        }
        EditorCommand::PagePrev => {
            state.prompt.clear_panel();
            super::switch_prompt_page(state, -1);
            return;
        }
        EditorCommand::PageNext => {
            state.prompt.clear_panel();
            super::switch_prompt_page(state, 1);
            return;
        }
        EditorCommand::NewPage => {
            super::advance_or_create_prompt_page(state);
            return;
        }
        EditorCommand::Undo => state.prompt.undo(),
        EditorCommand::Redo => state.prompt.redo(),
        EditorCommand::Escape => {
            if !state.prompt.clear_preview_selection() {
                state.prompt.clear_expanded_pastes();
            }
        }
        EditorCommand::TogglePromptList
        | EditorCommand::TogglePageList
        | EditorCommand::ToggleRecentPages => {}
    }
    crate::app::update::flush_prompt_todo_action(state);
    if snap.target.is_some() && snap.target == current_editing_page_key(state) {
        if is_undo_redo {
            super::prompt::sync_bound_todo_for_undo(state);
        } else {
            super::prompt::sync_bound_todo_after_prompt_edit(state, snap.prev_status);
        }
        let edited = state.prompt.revision() != snap.before_revision;
        sync_after_live_edit(state, snap.before_blank, snap.recent_target, edited);
    }
}

/// 当前正在编辑的 `(工作区, 编辑目标, 当前页 id)` 身份键；仅用于区分原地编辑与切页。
fn current_editing_page_key(
    state: &AppState,
) -> Option<(usize, PromptEditing, crate::app::prompt::PromptPageId)> {
    let ws = state.prompt_workspace();
    let panel = &state.workspaces.get(ws)?.prompt_panel;
    if panel.mode == PromptMode::Tree {
        return None;
    }
    let editing = panel.editing?;
    let active_page = match editing {
        PromptEditing::Item(id) => panel.tree.item(id).map(|item| item.active_page),
        PromptEditing::Temp(id) => panel.temp(id).map(|temp| temp.active_page),
    }?;
    Some((ws, editing, active_page))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelRoute {
    Unhandled,
    Handled,
    PasteConfirmed,
    PasteCanceled,
}

/// 块命令面板打开时的按键优先：上下选择、回车确认、Esc 关闭；返回是否消费。
///
/// 优先级：粘贴选择 > 文件提及 > 字母快捷 > 斜杠命令 > 块命令；互斥面板同一时刻只可能
/// 打开一个；粘贴面板打开时其余按键按面板策略吞掉。
fn route_panel(state: &mut AppState, command: &EditorCommand) -> PanelRoute {
    let paste = route_paste_panel(state, command);
    if paste != PanelRoute::Unhandled {
        return paste;
    }
    let handled = route_mention_panel(state, command)
        || route_refer_panel(state, command)
        || route_slash_panel(state, command)
        || match command {
            EditorCommand::Up => state.prompt.panel_move(-1),
            EditorCommand::Down => state.prompt.panel_move(1),
            EditorCommand::Newline | EditorCommand::Indent => state.prompt.panel_confirm(),
            EditorCommand::Outdent => state.prompt.panel().is_some(),
            EditorCommand::Escape => state.prompt.panel_escape(),
            _ => false,
        };
    if handled {
        PanelRoute::Handled
    } else {
        PanelRoute::Unhandled
    }
}

/// 粘贴二级面板按键：上下移动、回车确认、Esc 取消；面板打开时其余命令吞掉。
///
/// 长文本粘贴面板优先于路径粘贴面板；取消时不留下多余撤销步，且不得被视为正向编辑。
fn route_paste_panel(state: &mut AppState, command: &EditorCommand) -> PanelRoute {
    if state.prompt.text_paste_panel().is_some() {
        return match command {
            EditorCommand::Up => {
                state.prompt.text_paste_move(-1);
                PanelRoute::Handled
            }
            EditorCommand::Down => {
                state.prompt.text_paste_move(1);
                PanelRoute::Handled
            }
            EditorCommand::Newline => {
                if let Some(action) = state
                    .prompt
                    .text_paste_panel()
                    .and_then(|panel| panel.active_action())
                {
                    if state.prompt.text_paste_confirm(action) {
                        clear_selection(state);
                        PanelRoute::PasteConfirmed
                    } else {
                        PanelRoute::Handled
                    }
                } else {
                    state.prompt.text_paste_cancel();
                    PanelRoute::PasteCanceled
                }
            }
            EditorCommand::Escape => {
                state.prompt.text_paste_cancel();
                PanelRoute::PasteCanceled
            }
            _ => PanelRoute::Handled,
        };
    }
    if state.prompt.paste_panel().is_none() {
        return PanelRoute::Unhandled;
    }
    match command {
        EditorCommand::Up => {
            state.prompt.paste_move(-1);
            PanelRoute::Handled
        }
        EditorCommand::Down => {
            state.prompt.paste_move(1);
            PanelRoute::Handled
        }
        EditorCommand::Newline => {
            if let Some(action) = state
                .prompt
                .paste_panel()
                .and_then(|panel| panel.active_action())
            {
                if state.prompt.paste_confirm(action) {
                    clear_selection(state);
                    PanelRoute::PasteConfirmed
                } else {
                    PanelRoute::Handled
                }
            } else {
                state.prompt.paste_cancel();
                PanelRoute::PasteCanceled
            }
        }
        EditorCommand::Escape => {
            state.prompt.paste_cancel();
            PanelRoute::PasteCanceled
        }
        _ => PanelRoute::Handled,
    }
}

/// 字母快捷面板按键：上下移动、回车/Tab 确认、Esc 关闭；返回是否消费。
fn route_refer_panel(state: &mut AppState, command: &EditorCommand) -> bool {
    match command {
        EditorCommand::Up => state.prompt.refer_move(-1),
        EditorCommand::Down => state.prompt.refer_move(1),
        EditorCommand::Newline | EditorCommand::Indent => state.prompt.refer_confirm(),
        EditorCommand::Outdent => state.prompt.refer_panel().is_some(),
        EditorCommand::Escape => state.prompt.refer_escape(),
        _ => false,
    }
}

/// 斜杠命令面板打开时的按键优先：上下选择、`/addTodo` 左右切 Tab、回车/Tab 插入、Esc 关闭；返回是否消费。
fn route_slash_panel(state: &mut AppState, command: &EditorCommand) -> bool {
    match command {
        EditorCommand::Up => state.prompt.slash_move(-1),
        EditorCommand::Down => state.prompt.slash_move(1),
        EditorCommand::Left if state.prompt.todo_chooser_open() => {
            if state
                .prompt
                .todo_chooser_set_tab(crate::app::markdown::TodoChooserTab::Workspace)
            {
                crate::app::update::flush_prompt_todo_action(state);
            }
            true
        }
        EditorCommand::Right if state.prompt.todo_chooser_open() => {
            if state
                .prompt
                .todo_chooser_set_tab(crate::app::markdown::TodoChooserTab::Global)
            {
                crate::app::update::flush_prompt_todo_action(state);
            }
            true
        }
        EditorCommand::Newline | EditorCommand::Indent => {
            let chooser_open =
                state.prompt.todo_chooser_open() || state.prompt.worktree_chooser_open();
            let confirmed = state.prompt.slash_confirm();
            if confirmed {
                crate::app::update::flush_prompt_title_action(state);
                crate::app::update::flush_prompt_todo_action(state);
            }
            confirmed || chooser_open
        }
        EditorCommand::Escape => state.prompt.slash_escape(),
        EditorCommand::Outdent => {
            state.prompt.slash_panel().is_some()
                || state.prompt.todo_chooser_open()
                || state.prompt.worktree_chooser_open()
        }
        _ => false,
    }
}

/// 文件提及面板打开时的按键优先：上下选择、左右切 Tab、回车/Tab 确认、Esc 关闭；返回是否消费。
///
/// `Shift+Enter` 在面板打开时由面板接管（高亮非目录或无子项目录 no-op）；面板未打开时
/// 回落为 `NewlineBelow`。目录回退不设专用键，走编辑器撤销（进入目录是一次可撤销编辑）。
fn route_mention_panel(state: &mut AppState, command: &EditorCommand) -> bool {
    state
        .prompt
        .sync_referenced_folders(&state.referenced.folders);
    state
        .prompt
        .set_mention_remote_hosts(crate::app::prompt::remote_mention_entries(
            &state.remote_config,
        ));
    if !state.prompt.mention_active() {
        return false;
    }
    match command {
        EditorCommand::Up => state.prompt.mention_move(-1),
        EditorCommand::Down => state.prompt.mention_move(1),
        EditorCommand::Left => state.prompt.mention_switch_tab(-1),
        EditorCommand::Right => state.prompt.mention_switch_tab(1),
        EditorCommand::Newline | EditorCommand::Indent => state.prompt.mention_confirm(),
        EditorCommand::Outdent => true,
        EditorCommand::Escape => state.prompt.mention_escape(),
        EditorCommand::EnterFolder => {
            state.prompt.mention_enter_folder();
            true
        }
        _ => false,
    }
}

/// 提示词树视图按键路由：上下移动选中、回车激活、Esc 返回编辑视图；
/// 其余可映射按键进入搜索框（与模态单行输入一致：字符/移动/删除/清空，
/// 清空过滤词走 Ctrl+C）；无法映射时吞掉。
fn route_prompt_tree(state: &mut AppState, command: &EditorCommand) {
    let visible = prompt_tree_visible_rows(state);
    match command {
        EditorCommand::Up => {
            move_prompt_selection(state, -1, visible);
        }
        EditorCommand::Down => {
            move_prompt_selection(state, 1, visible);
        }
        EditorCommand::Newline => {
            activate_prompt_row(state);
        }
        EditorCommand::Escape => {
            toggle_prompt_panel_mode(state);
        }
        _ => {
            apply_prompt_search(state, command);
        }
    }
}

/// 页列表视图按键路由：上下移动选中、回车打开、Esc 返回编辑视图；
/// `PagePrev`/`PageNext` 吞掉，其余可映射按键进入页搜索框。
fn route_prompt_pages(state: &mut AppState, command: &EditorCommand) {
    let visible = prompt_tree_visible_rows(state);
    match command {
        EditorCommand::Up => {
            move_page_selection(state, -1, visible);
        }
        EditorCommand::Down => {
            move_page_selection(state, 1, visible);
        }
        EditorCommand::Newline => {
            open_selected_page(state);
        }
        EditorCommand::Escape => {
            hide_prompt_pages(state);
        }
        EditorCommand::PagePrev | EditorCommand::PageNext => {}
        _ => {
            apply_page_search(state, command);
        }
    }
}

/// 显示中工作区是否处于已绑定条目的编辑视图（临时提示词不参与自动保存）。
pub(crate) fn prompt_item_editing(state: &AppState) -> bool {
    state
        .workspaces
        .get(state.prompt_workspace())
        .is_some_and(|workspace| {
            matches!(workspace.prompt_panel.editing, Some(PromptEditing::Item(_)))
        })
}

/// 把 prompt 的上下文根同步为提及扫描根与 worktree 仓库根。
///
/// 提及根在 `MentionState` 内按光标所在块优先取 `{wt:}` 绑定，这里只提供
/// 显式绑定路径（回退显示中工作区 cwd）与仓库根；worktree 根取工作区 git
/// 元数据（非 git 工作区不提供 `/gitWorkTree` 候选）。
pub fn sync_mention_root(state: &mut AppState) {
    if super::remote_mention::sync_remote_mention_context(state) {
        return;
    }
    state.prompt.set_remote_mention_context(None);
    let root = state
        .prompt_root
        .clone()
        .or_else(|| state.prompt_owner().cwd.clone());
    let repo = state
        .prompt_owner()
        .git
        .as_ref()
        .map(|git| git.repo_root.clone());
    state.prompt.set_mention_root(root);
    let _ = state.prompt.set_worktree_repo(repo);
}

/// 切换显示中的 prompt 草稿：`from` 为当前显示工作区，`to` 为目标工作区。
///
/// 目标草稿移入 `state.prompt` / `state.prompt_root`，旧草稿停回 `from` 槽位；
/// 槽位缺失（不变量被破坏）时兜底新建，避免 panic；
/// 切换前提交 `from` 编辑中的提示词内容并清除空白 temp 绑定
/// （空白 default temp 保留在列表，缓冲随之回到已保存态）；
/// 编辑绑定随工作区保留，切回时由 `restore_prompt_view` 恢复。
pub(crate) fn swap_display_prompt(state: &mut AppState, from: usize, to: usize) {
    if from == to {
        return;
    }
    // 工作区切换关闭瞬态面板并取消在途粘贴提案，避免 TodoChooser 等携带陈旧快照。
    state.prompt.clear_panel();
    commit_prompt_buffer(state, from);
    if let Some(workspace) = state.workspaces.get_mut(from) {
        workspace.prompt_panel.drop_blank_temp_binding();
        // 跨越工作区的切换丢弃编辑状态暂存：列表往返的历史不再适用于返回目标。
        workspace.prompt_panel.clear_editor_stash();
    }
    if let Some(workspace) = state.workspaces.get_mut(to) {
        workspace.prompt_panel.clear_editor_stash();
    }
    state.prompt.mark_saved();
    let mut next = state
        .workspaces
        .get_mut(to)
        .and_then(|workspace| workspace.prompt.take())
        .unwrap_or_default();
    std::mem::swap(&mut state.prompt, &mut next.editor);
    std::mem::swap(&mut state.prompt_root, &mut next.root);
    if let Some(workspace) = state.workspaces.get_mut(from) {
        workspace.prompt = Some(next);
    }
    restore_prompt_view(state, to);
    sync_mention_root(state);
}

/// 恢复目标工作区的 prompt 视图：已绑定条目/临时提示词（且仍在）保持编辑；
/// 否则绑定该工作区恒保留的空白 default temp（缺失时新建）；树视图下缓冲内容已过期，重载为空正文。
pub(crate) fn restore_prompt_view(state: &mut AppState, index: usize) {
    restore_prompt_view_inner(state, index);
    super::prompt::sync_prompt_todo_bound_flag(state);
}

fn restore_prompt_view_inner(state: &mut AppState, index: usize) {
    let Some(workspace) = state.workspaces.get(index) else {
        return;
    };
    let panel = &workspace.prompt_panel;
    if matches!(panel.mode, PromptMode::Editor | PromptMode::Pages) {
        let prev_mode = panel.mode;
        match panel.editing {
            Some(PromptEditing::Item(id)) if panel.tree.item(id).is_some() => {
                select_prompt_item(state, index, id);
                // 正式条目也要保留 Pages 视图：`select_prompt_item` 会无条件切回 Editor。
                if prev_mode == PromptMode::Pages {
                    let visible = prompt_tree_visible_rows(state);
                    if let Some(workspace) = state.workspaces.get_mut(index) {
                        let panel = &mut workspace.prompt_panel;
                        panel.mode = PromptMode::Pages;
                        let rows_len = panel
                            .editing_pages()
                            .map(|(pages, active)| {
                                page_rows(pages, active, panel.pages_view.search.text()).len()
                            })
                            .unwrap_or(0);
                        clamp_page_view(panel, rows_len, visible);
                    }
                }
                return;
            }
            Some(PromptEditing::Temp(id)) if panel.temp(id).is_some() => return,
            _ => {}
        }
    }
    if let Some(workspace) = state.workspaces.get_mut(index) {
        workspace.prompt_panel.mode = PromptMode::Editor;
        let id = workspace.prompt_panel.ensure_blank_temp();
        workspace.prompt_panel.editing = Some(PromptEditing::Temp(id));
    }
    state.prompt.set_text("");
}

/// 把激活工作区的挂起缓冲装入显示态（丢弃当前显示草稿）；槽位缺失时兜底新建。
///
/// 仅用于显示中工作区被关闭：其草稿随工作区销毁，显示切到新激活工作区；
/// 视图按目标工作区的编辑绑定恢复（条目或临时提示词）。
pub(crate) fn load_displayed_draft(state: &mut AppState) {
    let index = state.active_workspace;
    state.prompt.paste_cancel();
    let next = state
        .workspaces
        .get_mut(index)
        .and_then(|workspace| workspace.prompt.take())
        .unwrap_or_default();
    state.prompt = next.editor;
    state.prompt_root = next.root;
    restore_prompt_view(state, index);
    sync_mention_root(state);
}

/// 切换 prompt 钉住：未钉住时钉住当前显示的工作区，已钉住时释放。
pub fn toggle_prompt_pin(state: &mut AppState) {
    match state.prompt_pinned {
        None => {
            state.prompt_pinned = Some(state.active_workspace);
            state.prompt_drag = None; // 拖拽现场不跨面板/工作区存活
        }
        Some(_) => release_prompt_pin(state),
    }
}

/// 释放钉住：显示切回激活工作区草稿并清除选区；未钉住时 no-op。
pub fn release_prompt_pin(state: &mut AppState) {
    let Some(pinned) = state.prompt_pinned.take() else {
        return;
    };
    swap_display_prompt(state, pinned, state.active_workspace);
    clear_selection(state);
    state.prompt_drag = None; // 拖拽现场不跨面板/工作区存活
    state.prompt_todo_scroll_drag = None;
    super::todo::sync_todo_scope_with_workspace(state, false);
}

/// 写入文件提及扫描结果；按编辑器标识路由到显示中或挂起的草稿，工作区已关则丢弃。
pub fn apply_mention_entries(
    state: &mut AppState,
    prompt: PaneId,
    generation: u64,
    entries: Vec<MentionEntry>,
) {
    if state.prompt.id() == prompt {
        state.prompt.apply_mention_entries(generation, entries);
        return;
    }
    for workspace in &mut state.workspaces {
        if let Some(draft) = workspace.prompt.as_mut()
            && draft.editor.id() == prompt
        {
            draft.editor.apply_mention_entries(generation, entries);
            return;
        }
    }
}

/// 鼠标悬停提及条目：更新高亮；返回是否变化。
pub fn hover_mention(state: &mut AppState, index: usize) -> bool {
    state.prompt.mention_set_active(index)
}

/// 鼠标悬停字母快捷候选：更新高亮；返回是否变化。
pub fn hover_refer(state: &mut AppState, index: usize) -> bool {
    state.prompt.refer_set_active(index)
}

/// 鼠标点选字母快捷候选：确认插入完整原文。
pub fn select_refer(state: &mut AppState, index: usize) {
    let snap = capture_live_edit(state);
    state.prompt.refer_set_active(index);
    if state.prompt.refer_confirm() {
        let edited = state.prompt.revision() != snap.before_revision;
        finish_prompt_live_edit(state, snap, edited);
    }
}

/// 滚轮在字母快捷面板上滚动可见窗口：`base` 为当前窗口起点；高亮不动。
pub fn scroll_refer(state: &mut AppState, delta: isize, base: usize) -> bool {
    state.prompt.refer_scroll(delta, base)
}

/// 鼠标悬停粘贴面板操作项：仅接受可用项；返回是否变化。
pub fn hover_paste(state: &mut AppState, index: usize) -> bool {
    if state.prompt.text_paste_panel().is_some() {
        return state.prompt.text_paste_set_active(index);
    }
    state.prompt.paste_set_active(index)
}

/// 滚轮在文本粘贴面板上滚动可见窗口：`base` 为当前窗口起点、`visible` 为可视行数；高亮不动。
pub fn scroll_text_paste(state: &mut AppState, delta: isize, base: usize, visible: usize) -> bool {
    state.prompt.text_paste_scroll(delta, base, visible)
}

/// 鼠标点选粘贴面板操作项：按该项执行。
pub fn select_paste(state: &mut AppState, index: usize) {
    let snap = capture_live_edit(state);
    if let Some(action) = state
        .prompt
        .text_paste_panel()
        .and_then(|panel| panel.action_at(index).cloned())
    {
        if state.prompt.text_paste_confirm(action) {
            clear_selection(state);
            finish_prompt_live_edit(state, snap, true);
        }
        return;
    }
    if state.prompt.text_paste_panel().is_some() {
        return;
    }
    if let Some(action) = crate::app::prompt::PasteAction::ALL.get(index).copied()
        && state.prompt.paste_confirm(action)
    {
        clear_selection(state);
        finish_prompt_live_edit(state, snap, true);
    }
}

/// 鼠标点击提及面板顶部 Tab：切换当前 Tab。
pub fn switch_mention_tab(state: &mut AppState, tab: usize) {
    if let Some(tab) = crate::app::prompt::MentionTab::from_prompt_index(tab) {
        state.prompt.mention_set_tab(tab);
    }
}

/// 鼠标点选提及条目：确认插入。
pub fn select_mention(state: &mut AppState, index: usize) {
    let snap = capture_live_edit(state);
    if state.prompt.mention_confirm_at(index) {
        let edited = state.prompt.revision() != snap.before_revision;
        finish_prompt_live_edit(state, snap, edited);
    }
}

/// 滚轮在提及面板上滚动可见窗口：`base` 为当前窗口起点；高亮不动。
pub fn scroll_mention(state: &mut AppState, delta: isize, base: usize) -> bool {
    state.prompt.mention_scroll(delta, base)
}

/// 鼠标悬停块命令条目：只提高亮、不动窗口锚点；返回是否变化。
pub fn hover_panel(state: &mut AppState, index: usize) -> bool {
    state.prompt.panel_set_active(index)
}

/// 鼠标点选块命令条目：确认插入。
pub fn select_panel(state: &mut AppState, index: usize) {
    let snap = capture_live_edit(state);
    if state.prompt.panel_confirm_at(index) {
        let edited = state.prompt.revision() != snap.before_revision;
        finish_prompt_live_edit(state, snap, edited);
    }
}

/// 滚轮在块命令面板上滚动可见窗口：`base` 为当前窗口起点；高亮不动。
pub fn scroll_panel(state: &mut AppState, delta: isize, base: usize) -> bool {
    state.prompt.panel_scroll(delta, base)
}

/// 鼠标悬停斜杠命令条目：只提高亮、不动窗口锚点；返回是否变化。
pub fn hover_slash(state: &mut AppState, index: usize) -> bool {
    state.prompt.slash_set_active(index)
}

/// 鼠标点选斜杠命令条目：确认插入模板。
pub fn select_slash(state: &mut AppState, index: usize) {
    super::prompt::sync_prompt_todo_bound_flag(state);
    let snap = capture_live_edit(state);
    state.prompt.slash_confirm_at(index);
    crate::app::update::flush_prompt_title_action(state);
    let edited = state.prompt.revision() != snap.before_revision;
    finish_prompt_live_edit(state, snap, edited);
}

/// 鼠标点击 `/addTodo` 二级选择器顶部 Tab：切换当前 Tab 并保留过滤词重算候选。
pub fn switch_todo_chooser_tab(state: &mut AppState, index: usize) -> bool {
    let Some(tab) = crate::app::markdown::TodoChooserTab::from_index(index) else {
        return false;
    };
    if !state.prompt.todo_chooser_set_tab(tab) {
        return false;
    }
    crate::app::update::flush_prompt_todo_action(state)
}

/// 滚轮在斜杠命令面板上滚动可见窗口：`base` 为当前窗口起点；高亮不动。
pub fn scroll_slash(state: &mut AppState, delta: isize, base: usize) -> bool {
    state.prompt.slash_scroll(delta, base)
}

/// 复制模板块正文（对齐 lx-agent：剔除标题占位行/补充子块/记录块标记/注释与空项）；
/// 返回待写入剪贴板的文本。
pub fn copy_template_block(state: &mut AppState, start_line: usize) -> Option<String> {
    state
        .prompt
        .template_block_body(start_line)
        .map(|body| crate::app::markdown::copy_template_content(&body))
}

/// 复制补充块正文（同模板块复制语义）；返回待写入剪贴板的文本。
pub fn copy_supple_block(state: &mut AppState, start_line: usize) -> Option<String> {
    state
        .prompt
        .supple_block_body(start_line)
        .map(|body| crate::app::markdown::copy_template_content(&body))
}

/// 复制光标所在模板块或补充块正文（Cmd/Ctrl+Shift+C）；不在任何块内返回 None。
pub fn copy_template_block_at_cursor(state: &mut AppState) -> Option<String> {
    state.prompt.copy_text_at_cursor()
}

/// 编辑器实时正文变化后，调度绑定 Agent 的 300ms 标题防抖，并在空 ↔ 非空切换时
/// 同步 recent 抽屉选中/滚动与高度重算请求。
pub(super) fn sync_recent_after_live_edit(
    state: &mut AppState,
    before_blank: bool,
    recent_target: Option<(i64, crate::app::prompt::PromptPageId)>,
) {
    sync_after_live_edit(state, before_blank, recent_target, true);
}

/// 编辑器命令处理后统一收口：仅当实际改写缓冲时调度 300ms 标题同步，
/// 并在空 ↔ 非空切换且 recent 抽屉已展开时刷新抽屉选中与高度。
fn sync_after_live_edit(
    state: &mut AppState,
    before_blank: bool,
    recent_target: Option<(i64, crate::app::prompt::PromptPageId)>,
    edited: bool,
) {
    if !matches!(
        current_editing_page_key(state),
        Some((
            _,
            PromptEditing::Item(_),
            crate::app::prompt::PromptPageId::Saved(_)
        ))
    ) {
        return;
    }
    if edited {
        super::agent_title::schedule_agent_title_sync(state, std::time::Instant::now());
    }
    let after_blank = state.prompt.text().trim().is_empty();
    if before_blank == after_blank || !super::prompt::prompt_recent_open(state) {
        return;
    }
    super::prompt::sync_prompt_recent_selection(state, recent_target);
    state.prompt_resize_pending = true;
}

struct PromptEditSnapshot {
    target: Option<(usize, PromptEditing, crate::app::prompt::PromptPageId)>,
    before_blank: bool,
    recent_target: Option<(i64, crate::app::prompt::PromptPageId)>,
    prev_status: Option<crate::app::markdown::TemplateStatus>,
    before_revision: u64,
}

fn capture_live_edit(state: &AppState) -> PromptEditSnapshot {
    PromptEditSnapshot {
        target: current_editing_page_key(state),
        before_blank: state.prompt.text().trim().is_empty(),
        recent_target: super::prompt::current_recent_target(state),
        prev_status: state.prompt.first_template_status(),
        before_revision: state.prompt.revision(),
    }
}

/// 统一处理实时编辑收口（Todo 绑定动作刷写、状态同步、recent 与标题防抖）。
fn finish_prompt_live_edit(state: &mut AppState, snap: PromptEditSnapshot, edited: bool) {
    crate::app::update::flush_prompt_todo_action(state);
    if snap.target.is_some() && snap.target == current_editing_page_key(state) {
        super::prompt::sync_bound_todo_after_prompt_edit(state, snap.prev_status);
        sync_after_live_edit(state, snap.before_blank, snap.recent_target, edited);
    }
}

/// 剪切 prompt 选区正文：删除选区、清除高亮并触发 Todo/Recent 与 300ms 标题同步。
pub fn cut_prompt_selection(state: &mut AppState) -> Option<String> {
    let (start, end) = prompt_selection_bounds(state)?;
    let text = state.prompt.text().get(start..end)?.to_string();
    let snap = capture_live_edit(state);
    if !state.prompt.replace_range(start, end, "") {
        return None;
    }
    clear_selection(state);
    finish_prompt_live_edit(state, snap, true);
    Some(text)
}

/// 包装单步编辑区修改并在空 ↔ 非空切换时同步 recent 抽屉。
fn edit_prompt_with_recent_sync(
    state: &mut AppState,
    edit: impl FnOnce(&mut AppState) -> bool,
) -> bool {
    let before_blank = state.prompt.text().trim().is_empty();
    let recent_target = super::prompt::current_recent_target(state);
    let changed = edit(state);
    if changed {
        sync_recent_after_live_edit(state, before_blank, recent_target);
    }
    changed
}

/// 清理模板块内未填写的空项（单步撤销）；返回是否产生变更。
pub fn clean_template_block(state: &mut AppState, start_line: usize) -> bool {
    edit_prompt_with_recent_sync(state, |state| state.prompt.clean_template_block(start_line))
}

/// 删除整个模板块（单步撤销）；返回是否产生变更。
pub fn delete_template_block(state: &mut AppState, start_line: usize) -> bool {
    edit_prompt_with_recent_sync(state, |state| {
        state.prompt.delete_template_block(start_line)
    })
}

/// 切换模板块状态 todo → in_progress → done（单步撤销）；返回是否产生变更。
pub fn toggle_template_status(state: &mut AppState, start_line: usize) -> bool {
    let prev_status = state.prompt.first_template_status();
    let changed = state.prompt.toggle_template_status(start_line);
    if changed {
        super::prompt::sync_bound_todo_after_prompt_edit(state, prev_status);
    }
    changed
}

/// 循环本页 `&&&` 模板块状态（标题行状态标签点击）；无块时返回 false。
pub fn cycle_page_template_status(state: &mut AppState) -> bool {
    let prev_status = state.prompt.first_template_status();
    let changed = state.prompt.cycle_template_status();
    if changed {
        super::prompt::sync_bound_todo_after_prompt_edit(state, prev_status);
    }
    changed
}

/// 清理补充块内未填写的空项（单步撤销）；返回是否产生变更。
pub fn clean_supple_block(state: &mut AppState, start_line: usize) -> bool {
    edit_prompt_with_recent_sync(state, |state| state.prompt.clean_supple_block(start_line))
}

/// 删除整个补充块（单步撤销）；返回是否产生变更。
pub fn delete_supple_block(state: &mut AppState, start_line: usize) -> bool {
    edit_prompt_with_recent_sync(state, |state| state.prompt.delete_supple_block(start_line))
}

/// 工具栏 `[←]` 撤销按钮：撤销编辑器并在空 ↔ 非空切换时同步 recent 抽屉。
pub fn undo_prompt_editor(state: &mut AppState) -> bool {
    let changed = edit_prompt_with_recent_sync(state, |state| {
        let before = state.prompt.revision();
        state.prompt.undo();
        state.prompt.revision() != before
    });
    if changed {
        if super::prompt_selection_range(state).is_some() {
            clear_selection(state);
        }
        super::prompt::sync_bound_todo_for_undo(state);
    }
    changed
}

/// 工具栏 `[→]` 重做按钮：重做编辑器并在空 ↔ 非空切换时同步 recent 抽屉。
pub fn redo_prompt_editor(state: &mut AppState) -> bool {
    let changed = edit_prompt_with_recent_sync(state, |state| {
        let before = state.prompt.revision();
        state.prompt.redo();
        state.prompt.revision() != before
    });
    if changed {
        if super::prompt_selection_range(state).is_some() {
            clear_selection(state);
        }
        super::prompt::sync_bound_todo_for_undo(state);
    }
    changed
}

/// 按方向滚动 prompt 视口（负数向上、正数向下）；光标不动，编辑后自动吸回。
///
/// 返回视口是否实际移动：滚动条不可见时上限为 0，滚轮一律不产生位移。
pub fn scroll_prompt(state: &mut AppState, direction: isize) -> bool {
    scroll_prompt_selection(state, direction, WHEEL_LINES)
}

/// 鼠标点击 prompt：把视口单元格映射为光标位置。
///
/// 光标落到别的行会让二级 worktree 选择器失配关闭（面板重算时按命令行锚定同步，
/// 对齐 lx-agent）；落在原命令行上则保持打开且不改文本。
pub fn place_prompt_cursor(state: &mut AppState, row: u16, col: u16) {
    sync_mention_root(state);
    state.prompt.set_cursor_from_cell(row, col);
}

/// 点击 prompt：键盘焦点交给编辑器。
///
/// 同时把容器切回 Prompt 面板：聚焦隐含"Prompt 可见"，
/// 否则会出现 `prompt_focused = true` 而画面停在 Todo 的分裂状态。
pub fn focus_prompt(state: &mut AppState) {
    sync_mention_root(state);
    if state.right_tab != crate::app::state::RightTab::Prompt {
        super::todo::commit_todo_edit(state);
        state.todo_hover = None;
        state.todo_scroll_drag = None;
        state.todo_row_click = None;
        state.todo_input_drag = false;
        state.todo.scope_list.hover = None;
        state.todo.scope_list.scroll_drag = None;
        state.todo.scope_list.search.clear_selection();
        state.prompt_resize_pending = true;
    }
    state.todo_drag = None;
    state.set_focus(FocusedContainer::Prompt);
    state.right_tab = crate::app::state::RightTab::Prompt;
}
