//! 模态输入与确认对话框几何、命中与渲染。

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::overlay::{
    ConfirmClose, NewNode, NewNodeKind, OverlayTarget, Rename, RenameTarget,
};
use crate::app::state::AppState;
use crate::app::trust::TrustWorkspace;
use crate::ui::widgets;
use crate::ui::{style, text};

use super::menu::prompt_page_name;

/// 重命名浮层尺寸（列，行）：顶栏 3 行 + 输入行 + 底栏 3 行（内容与分割线之间不留空行）。
const RENAME_WIDTH: u16 = 40;
const RENAME_HEIGHT: u16 = 7;
/// 新建节点浮层尺寸（列，行）：顶栏 3 行 + 输入行 + 底栏 3 行（容纳三个按钮）。
const NEW_NODE_WIDTH: u16 = 42;
const NEW_NODE_HEIGHT: u16 = 7;
/// 关闭确认浮层最小宽度（列）；高度 = 问题换行行数 + 顶栏 3 行 + 底栏 3 行。
pub(crate) const CONFIRM_WIDTH: u16 = 56;
/// 信任浮层尺寸（列，行）：顶栏 3 行 + 问题行 + 路径行 + 底栏 3 行。
const TRUST_WIDTH: u16 = 52;
const TRUST_HEIGHT: u16 = 8;
/// 按钮间距与所在内容行。
pub(crate) const BUTTON_GAP: u16 = 2;
pub(crate) const RENAME_BUTTON_ROW: u16 = 3;

const RENAME_BUTTONS: [&str; 3] = [text::BUTTON_SAVE, text::BUTTON_CLEAR, text::BUTTON_CANCEL];
/// `/resume` 会话编辑模态尺寸与按钮组（编辑态 3 个、确认删除态 2 个）。
const RESUME_EDIT_WIDTH: u16 = 48;
const RESUME_EDIT_HEIGHT: u16 = 8;
const RESUME_EDIT_BUTTONS: [&str; 3] =
    [text::BUTTON_SAVE, text::BUTTON_DELETE, text::BUTTON_CANCEL];
const RESUME_EDIT_CONFIRM_BUTTONS: [&str; 2] = [text::BUTTON_CONFIRM_DELETE, text::BUTTON_CANCEL];
pub(crate) const NEW_NODE_BUTTONS: [&str; 3] =
    [text::BUTTON_CREATE, text::BUTTON_CLEAR, text::BUTTON_CANCEL];
const CONFIRM_BUTTONS: [&str; 2] = [text::BUTTON_DELETE_ENTER, text::BUTTON_CANCEL];
pub(crate) const TRUST_BUTTONS: [&str; 2] = [text::BUTTON_TRUST, text::BUTTON_DONT_TRUST];
/// 信任浮层按钮行号（相对内容区）。
pub(crate) const TRUST_BUTTON_ROW: u16 = 3;

/// 重命名浮层按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameButton {
    Save,
    Clear,
    Cancel,
}

/// 新建节点浮层按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewNodeButton {
    Create,
    Clear,
    Cancel,
}

/// 关闭确认浮层按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmButton {
    Confirm,
    Cancel,
}

/// 信任浮层按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustButton {
    Trust,
    Refuse,
}

/// 重命名浮层几何。
pub fn rename_shell(screen: Rect) -> Option<widgets::modal::ModalShell> {
    widgets::modal::layout(screen, RENAME_WIDTH, RENAME_HEIGHT)
}

/// 确认类浮层几何：宽度夹取到屏幕，高度随问题换行行数增长（按钮行 + 上下边框）。
fn confirm_shell_for(
    screen: Rect,
    question: &str,
    width: u16,
) -> Option<widgets::modal::ModalShell> {
    let width = width.min(screen.width);
    let inner_width = usize::from(width.saturating_sub(2)).max(1);
    let lines = text::wrap(question, inner_width).len().max(1);
    let height = u16::try_from(lines)
        .unwrap_or(u16::MAX)
        .saturating_add(6)
        .min(screen.height);
    widgets::modal::layout(screen, width, height)
}

/// 关闭/删除确认浮层几何：固定宽度，问题按内容自动换行。
pub fn confirm_shell(screen: Rect, question: &str) -> Option<widgets::modal::ModalShell> {
    confirm_shell_for(screen, question, CONFIRM_WIDTH)
}

/// `ConfirmClose` 浮层完整几何：外框、待删工作区列表区（含可选滚动条）与数据统计区起始行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfirmCloseLayout {
    pub shell: widgets::modal::ModalShell,
    pub workspaces_header_y: Option<u16>,
    pub list: Option<Rect>,
    pub scrollbar: Option<widgets::scrollbar::ScrollbarLayout>,
    pub summary_y: Option<u16>,
    pub visible_rows: usize,
    pub scroll: usize,
}

/// 删除工作区弹窗中数据统计区占用的行数（1 行标题 + Sessions/Prompts/Todos 3 行）。
const CONFIRM_SUMMARY_ROWS: usize = 4;

/// 计算 `ConfirmClose` 浮层完整几何（问题换行 + 可滚动 `Workspaces (N)` 列表 + `Data to be deleted` 统计表 + 底部按钮）。
pub fn confirm_close_layout(
    state: &AppState,
    screen: Rect,
    confirm: &ConfirmClose,
) -> Option<ConfirmCloseLayout> {
    let question = confirm_question(state, &confirm.target);
    let items = state
        .workspace_history
        .target_delete_entries(&confirm.target);
    let list_rows = items
        .len()
        .min(crate::app::overlay::CONFIRM_DELETE_LIST_MAX_ROWS);
    let has_summary = matches!(confirm.target, OverlayTarget::WorkspaceHistory(_));
    let ws_block_rows = if list_rows > 0 { list_rows + 2 } else { 0 };
    let summary_block_rows = if has_summary {
        CONFIRM_SUMMARY_ROWS + 1
    } else {
        0
    };
    let width = CONFIRM_WIDTH.min(screen.width);
    let inner_width = usize::from(width.saturating_sub(2)).max(1);
    let q_lines = text::wrap(&question, inner_width).len().max(1);
    let desired_inner = q_lines
        .saturating_add(ws_block_rows)
        .saturating_add(summary_block_rows)
        .saturating_add(2);
    let height = u16::try_from(desired_inner)
        .unwrap_or(u16::MAX)
        .saturating_add(4)
        .min(screen.height);
    let shell = widgets::modal::layout(screen, width, height)?;
    let button_reserve: u16 = 2; // 空行 + 按钮行
    let summary_reserve: u16 = if has_summary {
        (CONFIRM_SUMMARY_ROWS + 1) as u16
    } else {
        0
    };
    let max_q_rows = usize::from(
        shell
            .inner
            .height
            .saturating_sub(button_reserve.saturating_add(if list_rows > 0 { 3 } else { 0 })),
    )
    .max(1);
    let shown_q_rows = q_lines.min(max_q_rows) as u16;
    let mut cursor_y = shell.inner.y.saturating_add(shown_q_rows);
    let bottom_limit = shell.inner.bottom().saturating_sub(button_reserve);

    let (workspaces_header_y, list, scrollbar, visible_rows, scroll) = if list_rows > 0 {
        let header_y = cursor_y.saturating_add(1);
        let list_y = header_y.saturating_add(1);
        let avail_with_summary = bottom_limit
            .saturating_sub(summary_reserve)
            .saturating_sub(list_y);
        let avail_without_summary = bottom_limit.saturating_sub(list_y);
        let avail_list_h = if avail_with_summary > 0 {
            avail_with_summary
        } else {
            avail_without_summary
        };
        let actual_list_rows = (list_rows as u16).min(avail_list_h);
        let visible_rows = usize::from(actual_list_rows);
        let max_scroll = items.len().saturating_sub(visible_rows);
        let scroll = confirm.scroll.min(max_scroll);
        let list_rect = (actual_list_rows > 0)
            .then(|| Rect::new(shell.inner.x, list_y, shell.inner.width, actual_list_rows));
        let scrollbar = list_rect
            .and_then(|rect| widgets::scrollbar::layout(rect, items.len(), visible_rows, scroll));
        if let Some(rect) = list_rect {
            cursor_y = rect.bottom();
            (Some(header_y), list_rect, scrollbar, visible_rows, scroll)
        } else {
            (None, None, None, 0, 0)
        }
    } else {
        (None, None, None, 0, 0)
    };

    let summary_y = if has_summary {
        let candidate = cursor_y.saturating_add(1);
        if candidate.saturating_add(CONFIRM_SUMMARY_ROWS as u16) <= bottom_limit {
            Some(candidate)
        } else {
            None
        }
    } else {
        None
    };

    Some(ConfirmCloseLayout {
        shell,
        workspaces_header_y,
        list,
        scrollbar,
        summary_y,
        visible_rows,
        scroll,
    })
}

/// 命中重命名按钮。
pub fn rename_button_at(
    shell: &widgets::modal::ModalShell,
    column: u16,
    row: u16,
) -> Option<RenameButton> {
    let rects =
        widgets::modal::button_row(shell.inner, &RENAME_BUTTONS, BUTTON_GAP, RENAME_BUTTON_ROW);
    match widgets::modal::button_at(&rects, column, row) {
        Some(0) => Some(RenameButton::Save),
        Some(1) => Some(RenameButton::Clear),
        Some(2) => Some(RenameButton::Cancel),
        _ => None,
    }
}

/// 新建节点浮层几何。
pub fn new_node_shell(screen: Rect) -> Option<widgets::modal::ModalShell> {
    widgets::modal::layout(screen, NEW_NODE_WIDTH, NEW_NODE_HEIGHT)
}

/// 命中新建节点按钮。
pub fn new_node_button_at(
    shell: &widgets::modal::ModalShell,
    column: u16,
    row: u16,
) -> Option<NewNodeButton> {
    let rects = widgets::modal::button_row(
        shell.inner,
        &NEW_NODE_BUTTONS,
        BUTTON_GAP,
        RENAME_BUTTON_ROW,
    );
    match widgets::modal::button_at(&rects, column, row) {
        Some(0) => Some(NewNodeButton::Create),
        Some(1) => Some(NewNodeButton::Clear),
        Some(2) => Some(NewNodeButton::Cancel),
        _ => None,
    }
}

/// 命中关闭确认按钮。
pub fn confirm_button_at(
    shell: &widgets::modal::ModalShell,
    column: u16,
    row: u16,
) -> Option<ConfirmButton> {
    let rects = widgets::modal::button_row(
        shell.inner,
        &CONFIRM_BUTTONS,
        BUTTON_GAP,
        shell.inner.height.saturating_sub(1),
    );
    match widgets::modal::button_at(&rects, column, row) {
        Some(0) => Some(ConfirmButton::Confirm),
        Some(1) => Some(ConfirmButton::Cancel),
        _ => None,
    }
}

/// 信任浮层几何。
pub fn trust_shell(screen: Rect) -> Option<widgets::modal::ModalShell> {
    widgets::modal::layout(screen, TRUST_WIDTH, TRUST_HEIGHT)
}

/// 命中信任浮层按钮。
pub fn trust_button_at(
    shell: &widgets::modal::ModalShell,
    column: u16,
    row: u16,
) -> Option<TrustButton> {
    let rects =
        widgets::modal::button_row(shell.inner, &TRUST_BUTTONS, BUTTON_GAP, TRUST_BUTTON_ROW);
    match widgets::modal::button_at(&rects, column, row) {
        Some(0) => Some(TrustButton::Trust),
        Some(1) => Some(TrustButton::Refuse),
        _ => None,
    }
}

/// 重命名浮层标题：按目标种类分派。
fn rename_title(target: RenameTarget) -> &'static str {
    match target {
        RenameTarget::Workspace(_) | RenameTarget::WorkspaceHistory(_) => {
            text::RENAME_WORKSPACE_TITLE
        }
        RenameTarget::Tab { .. } => text::RENAME_TAB_TITLE,
        RenameTarget::PromptFolder { .. } | RenameTarget::DocsFolder { .. } => {
            text::RENAME_FOLDER_TITLE
        }
        RenameTarget::PromptItem { .. } => text::RENAME_PROMPT_TITLE,
        RenameTarget::DocsItem { .. } => text::RENAME_DOC_TITLE,
    }
}

/// 确认浮层标题与目标名（供页码菜单删除非空页与工作区级联删除使用）。
fn confirm_text(state: &AppState, target: &OverlayTarget) -> (&'static str, String) {
    match target {
        OverlayTarget::PromptPage {
            workspace,
            owner,
            page,
        } => (
            text::CONFIRM_DELETE_PAGE_TITLE,
            prompt_page_name(state, *workspace, *owner, *page).unwrap_or_default(),
        ),
        OverlayTarget::WorkspaceHistory(entry_index) => (
            text::CONFIRM_DELETE_WORKSPACE_TITLE,
            state
                .workspace_history
                .entries
                .get(*entry_index)
                .map(|entry| entry.name.clone())
                .unwrap_or_default(),
        ),
        OverlayTarget::Workspace(index) => (
            text::CONFIRM_DELETE_WORKSPACE_TITLE,
            state
                .workspaces
                .get(*index)
                .map(|ws| ws.name.clone())
                .unwrap_or_default(),
        ),
        _ => (text::CONFIRM_DELETE_PAGE_TITLE, String::new()),
    }
}

/// 确认浮层的问题文案。
pub fn confirm_question(state: &AppState, target: &OverlayTarget) -> String {
    let (_, name) = confirm_text(state, target);
    match target {
        OverlayTarget::WorkspaceHistory(index) => {
            let worktrees = state.workspace_history.delete_worktree_count(*index);
            if worktrees > 0 {
                text::confirm_delete_workspace_group_question(&name, worktrees)
            } else {
                text::confirm_delete_workspace_question(&name)
            }
        }
        OverlayTarget::Workspace(_) => text::confirm_delete_workspace_question(&name),
        _ => text::confirm_delete_page_question(&name),
    }
}

/// 重命名浮层：单行输入 + 底部按钮；输入视口与光标由公共单行输入组件承担。
pub(crate) fn render_rename(
    frame: &mut Frame<'_>,
    screen: Rect,
    rename: &Rename,
) -> Option<(u16, u16)> {
    let shell = rename_shell(screen)?;
    widgets::modal::render(frame, &shell, rename_title(rename.target));
    if shell.inner.width == 0 || shell.inner.height == 0 {
        return None;
    }
    render_buttons(
        frame,
        &widgets::modal::button_row(shell.inner, &RENAME_BUTTONS, BUTTON_GAP, RENAME_BUTTON_ROW),
        &[
            (text::BUTTON_SAVE, style::button_primary()),
            (text::BUTTON_CLEAR, style::button_secondary()),
            (text::BUTTON_CANCEL, style::button_secondary()),
        ],
    );
    render_input(
        frame,
        Rect::new(shell.inner.x, shell.inner.y, shell.inner.width, 1),
        rename.input.text(),
        rename.input.cursor(),
        rename.input.selection(),
        Some(text::RENAME_PLACEHOLDER),
    )
}

/// 新建节点浮层：单行名称输入 + 底部按钮；标题与占位按节点种类分派。
pub(crate) fn render_new_node(
    frame: &mut Frame<'_>,
    screen: Rect,
    node: &NewNode,
) -> Option<(u16, u16)> {
    let shell = new_node_shell(screen)?;
    let (title, placeholder) = match node.kind {
        NewNodeKind::Folder { .. } | NewNodeKind::DocsFolder { .. } => {
            (text::NEW_FOLDER_TITLE, text::PROMPT_FOLDER_DEFAULT_NAME)
        }
        NewNodeKind::Prompt { .. } => (text::NEW_PROMPT_TITLE, text::PROMPT_DEFAULT_NAME),
        NewNodeKind::DocsItem { .. } => (text::NEW_DOC_TITLE, text::DOCS_DEFAULT_NAME),
    };
    widgets::modal::render(frame, &shell, title);
    if shell.inner.width == 0 || shell.inner.height == 0 {
        return None;
    }
    render_buttons(
        frame,
        &widgets::modal::button_row(
            shell.inner,
            &NEW_NODE_BUTTONS,
            BUTTON_GAP,
            RENAME_BUTTON_ROW,
        ),
        &[
            (text::BUTTON_CREATE, style::button_primary()),
            (text::BUTTON_CLEAR, style::button_secondary()),
            (text::BUTTON_CANCEL, style::button_secondary()),
        ],
    );
    render_input(
        frame,
        Rect::new(shell.inner.x, shell.inner.y, shell.inner.width, 1),
        node.name.text(),
        node.name.cursor(),
        node.name.selection(),
        Some(placeholder),
    )
}

/// 关闭/删除确认浮层：问题描述、`Workspaces (N)` 树形列表、`Data to be deleted` 对齐统计表与底部按钮。
pub(crate) fn render_confirm(
    frame: &mut Frame<'_>,
    screen: Rect,
    state: &AppState,
    confirm: &ConfirmClose,
) -> Option<(u16, u16)> {
    let question = confirm_question(state, &confirm.target);
    let layout = confirm_close_layout(state, screen, confirm)?;
    let shell = layout.shell;
    let (title, _) = confirm_text(state, &confirm.target);
    widgets::modal::render_danger(frame, &shell, title);
    if shell.inner.width == 0 || shell.inner.height == 0 {
        return None;
    }
    let width = usize::from(shell.inner.width);
    let lines = text::wrap(&question, width);
    let question_stop_y = layout
        .workspaces_header_y
        .or(layout.summary_y)
        .unwrap_or_else(|| shell.inner.bottom().saturating_sub(2));
    let max_rows = usize::from(question_stop_y.saturating_sub(shell.inner.y)).max(1);
    for (index, line) in lines.iter().take(max_rows).enumerate() {
        let clipped = lines.len() > max_rows && index + 1 == max_rows;
        let visible = if clipped {
            text::ellipsize_width(&format!("{line}…"), width)
        } else {
            line.clone()
        };
        frame.render_widget(
            Paragraph::new(Span::styled(visible, style::text())),
            Rect::new(
                shell.inner.x,
                shell.inner.y.saturating_add(index as u16),
                shell.inner.width,
                1,
            ),
        );
    }

    if let Some(list_rect) = layout.list {
        let items = state
            .workspace_history
            .target_delete_entries(&confirm.target);
        if let Some(header_y) = layout.workspaces_header_y {
            let header = text::confirm_delete_workspaces_section(items.len());
            frame.render_widget(
                Paragraph::new(Span::styled(
                    text::ellipsize_width(&header, width),
                    style::muted(),
                )),
                Rect::new(shell.inner.x, header_y, shell.inner.width, 1),
            );
        }
        let row_width = usize::from(
            list_rect
                .width
                .saturating_sub(u16::from(layout.scrollbar.is_some())),
        );
        let total_items = items.len();
        for (row_idx, (name, path)) in items
            .iter()
            .skip(layout.scroll)
            .take(layout.visible_rows)
            .enumerate()
        {
            let abs_idx = layout.scroll + row_idx;
            let (connector, conn_style) = if abs_idx == 0 {
                ("  • ", style::text())
            } else if abs_idx + 1 == total_items {
                ("  └─ ", style::muted_on_border())
            } else {
                ("  ├─ ", style::muted_on_border())
            };
            let path_text = format!(" ({})", path.display());
            let conn_w = unicode_width::UnicodeWidthStr::width(connector);
            let name_w = unicode_width::UnicodeWidthStr::width(name.as_str());
            let path_w = unicode_width::UnicodeWidthStr::width(path_text.as_str());
            let spans = if conn_w + name_w + path_w > row_width {
                if conn_w + name_w >= row_width {
                    let rem = row_width.saturating_sub(conn_w);
                    vec![
                        Span::styled(connector, conn_style),
                        Span::styled(text::ellipsize_width(name, rem), style::text()),
                    ]
                } else {
                    let rem = row_width.saturating_sub(conn_w + name_w);
                    vec![
                        Span::styled(connector, conn_style),
                        Span::styled(name.as_str(), style::text()),
                        Span::styled(text::ellipsize_width(&path_text, rem), style::muted()),
                    ]
                }
            } else {
                vec![
                    Span::styled(connector, conn_style),
                    Span::styled(name.as_str(), style::text()),
                    Span::styled(path_text, style::muted()),
                ]
            };
            frame.render_widget(
                Paragraph::new(Line::from(spans)),
                Rect::new(
                    list_rect.x,
                    list_rect.y.saturating_add(row_idx as u16),
                    list_rect.width,
                    1,
                ),
            );
        }
        if let Some(bar) = &layout.scrollbar {
            widgets::scrollbar::render(frame, bar);
        }
    }

    if let Some(summary_y) = layout.summary_y {
        let preview = confirm.preview.unwrap_or_default();
        frame.render_widget(
            Paragraph::new(Span::styled(
                text::ellipsize_width(text::CONFIRM_DELETE_DATA_SECTION, width),
                style::muted(),
            )),
            Rect::new(shell.inner.x, summary_y, shell.inner.width, 1),
        );
        let rows = [
            (
                text::CONFIRM_DELETE_LABEL_SESSIONS,
                preview.sessions.to_string(),
            ),
            (
                text::CONFIRM_DELETE_LABEL_PROMPTS,
                text::confirm_delete_prompts_value(preview.prompt_items, preview.prompt_folders),
            ),
            (text::CONFIRM_DELETE_LABEL_TODOS, preview.todos.to_string()),
        ];
        const LABEL_COL_WIDTH: usize = 12;
        for (idx, (label, value)) in rows.into_iter().enumerate() {
            let prefix = format!("  {label:<LABEL_COL_WIDTH$}");
            let prefix_w = unicode_width::UnicodeWidthStr::width(prefix.as_str());
            let value_rem = width.saturating_sub(prefix_w);
            let value_visible = text::ellipsize_width(&value, value_rem);
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(prefix, style::muted()),
                    Span::styled(value_visible, style::text()),
                ])),
                Rect::new(
                    shell.inner.x,
                    summary_y.saturating_add((idx + 1) as u16),
                    shell.inner.width,
                    1,
                ),
            );
        }
    }

    render_buttons(
        frame,
        &widgets::modal::button_row(
            shell.inner,
            &CONFIRM_BUTTONS,
            BUTTON_GAP,
            shell.inner.height.saturating_sub(1),
        ),
        &[
            (text::BUTTON_DELETE_ENTER, style::button_danger()),
            (text::BUTTON_CANCEL, style::button_secondary()),
        ],
    );
    None
}

/// 引用文件夹删除确认浮层：展示待删目录名与底部按钮。
pub(crate) fn render_referenced_delete(
    frame: &mut Frame<'_>,
    screen: Rect,
    delete: &crate::app::overlay::ReferencedFolderDelete,
) {
    let name = delete
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| delete.path.display().to_string());
    let question = text::referenced_delete_question(&name);
    let Some(shell) = confirm_shell(screen, &question) else {
        return;
    };
    render_confirm_dialog(frame, &shell, text::REFERENCED_DELETE_TITLE, &question);
}

/// 渲染信任浮层：问题、路径高亮与底部按钮。
pub(crate) fn render_trust(frame: &mut Frame<'_>, screen: Rect, trust: &TrustWorkspace) {
    let Some(shell) = trust_shell(screen) else {
        return;
    };
    widgets::modal::render(frame, &shell, text::TRUST_WORKSPACE_TITLE);
    if shell.inner.width == 0 || shell.inner.height == 0 {
        return;
    }
    let width = usize::from(shell.inner.width);
    frame.render_widget(
        Paragraph::new(Span::styled(
            text::ellipsize(text::TRUST_WORKSPACE_QUESTION, width),
            style::text(),
        )),
        Rect::new(shell.inner.x, shell.inner.y, shell.inner.width, 1),
    );
    let path = text::ellipsize_middle(&trust.path.display().to_string(), width);
    frame.render_widget(
        Paragraph::new(Span::styled(path, style::accent())),
        Rect::new(
            shell.inner.x,
            shell.inner.y.saturating_add(1),
            shell.inner.width,
            1,
        ),
    );
    render_buttons(
        frame,
        &widgets::modal::button_row(shell.inner, &TRUST_BUTTONS, BUTTON_GAP, TRUST_BUTTON_ROW),
        &[
            (text::BUTTON_TRUST, style::button_primary()),
            (text::BUTTON_DONT_TRUST, style::button_secondary()),
        ],
    );
}

/// 确认类浮层通用渲染：标题、自动换行的问题与底部按钮；问题行数超出可用高度时
/// 末行以 `…` 截断提示。
fn render_confirm_dialog(
    frame: &mut Frame<'_>,
    shell: &widgets::modal::ModalShell,
    title: &str,
    question: &str,
) {
    widgets::modal::render_danger(frame, shell, title);
    if shell.inner.width == 0 || shell.inner.height == 0 {
        return;
    }
    let width = usize::from(shell.inner.width);
    let lines = text::wrap(question, width);
    let max_rows = usize::from(shell.inner.height.saturating_sub(2)).max(1);
    for (index, line) in lines.iter().take(max_rows).enumerate() {
        let clipped = lines.len() > max_rows && index + 1 == max_rows;
        let visible = if clipped {
            text::ellipsize(&format!("{line}…"), width)
        } else {
            line.clone()
        };
        frame.render_widget(
            Paragraph::new(Span::styled(visible, style::text())),
            Rect::new(
                shell.inner.x,
                shell.inner.y.saturating_add(index as u16),
                shell.inner.width,
                1,
            ),
        );
    }
    render_buttons(
        frame,
        &widgets::modal::button_row(
            shell.inner,
            &CONFIRM_BUTTONS,
            BUTTON_GAP,
            shell.inner.height.saturating_sub(1),
        ),
        &[
            (text::BUTTON_CONFIRM, style::button_danger()),
            (text::BUTTON_CANCEL, style::button_secondary()),
        ],
    );
}

/// 渲染按钮行；矩形与文案一一对应。
pub(crate) fn render_buttons(
    frame: &mut Frame<'_>,
    rects: &[Rect],
    buttons: &[(&str, ratatui::style::Style)],
) {
    for (rect, (label, button_style)) in rects.iter().zip(buttons) {
        frame.render_widget(Paragraph::new(Span::styled(*label, *button_style)), *rect);
    }
}

/// `/resume` 会话编辑模态几何：标题输入行、提示行（仅确认态/错误时占位）与按钮行。
pub fn resume_edit_shell(screen: Rect) -> Option<widgets::modal::ModalShell> {
    widgets::modal::layout(screen, RESUME_EDIT_WIDTH, RESUME_EDIT_HEIGHT)
}

/// `/resume` 会话编辑模态的按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeEditButton {
    /// 主按钮：编辑态保存、确认删除态确认删除。
    Primary,
    /// 编辑态的 `[delete ^d]`。
    Delete,
    /// 编辑态 `[cancel esc]` 关闭、确认态退回编辑态。
    Cancel,
}

/// 命中 `/resume` 会话编辑模态的按钮行。
pub fn resume_edit_button_at(
    shell: &widgets::modal::ModalShell,
    confirming: bool,
    column: u16,
    row: u16,
) -> Option<ResumeEditButton> {
    let labels: &[&str] = if confirming {
        &RESUME_EDIT_CONFIRM_BUTTONS
    } else {
        &RESUME_EDIT_BUTTONS
    };
    let rects = widgets::modal::button_row(shell.inner, labels, BUTTON_GAP, RENAME_BUTTON_ROW);
    match widgets::modal::button_at(&rects, column, row) {
        Some(0) => Some(ResumeEditButton::Primary),
        Some(1) if !confirming => Some(ResumeEditButton::Delete),
        Some(_) => Some(ResumeEditButton::Cancel),
        None => None,
    }
}

/// `/resume` 会话编辑模态：标题输入 + 提示行 + 按钮行；返回硬件光标位置。
///
/// 编辑态按钮是 `[save ↵] [delete ^d] [cancel esc]`，确认删除态换成
/// `[confirm del enter] [cancel esc]` 并在标题行右侧提示再按一次确认。
pub(crate) fn render_resume_session_edit(
    frame: &mut Frame<'_>,
    screen: Rect,
    edit: &crate::app::overlay::ResumeSessionEdit,
) -> Option<(u16, u16)> {
    let shell = resume_edit_shell(screen)?;
    if edit.confirming_delete {
        widgets::modal::render_danger(frame, &shell, text::RESUME_EDIT_MODAL_TITLE);
    } else {
        widgets::modal::render(frame, &shell, text::RESUME_EDIT_MODAL_TITLE);
    }
    if shell.inner.width == 0 || shell.inner.height == 0 {
        return None;
    }
    let (labels, buttons): (&[&str], &[(&str, ratatui::style::Style)]) = if edit.confirming_delete {
        (
            &RESUME_EDIT_CONFIRM_BUTTONS,
            &[
                (text::BUTTON_CONFIRM_DELETE, style::button_danger()),
                (text::BUTTON_CANCEL, style::button_secondary()),
            ],
        )
    } else {
        (
            &RESUME_EDIT_BUTTONS,
            &[
                (text::BUTTON_SAVE, style::button_primary()),
                (text::BUTTON_DELETE, style::button_danger()),
                (text::BUTTON_CANCEL, style::button_secondary()),
            ],
        )
    };
    render_buttons(
        frame,
        &widgets::modal::button_row(shell.inner, labels, BUTTON_GAP, RENAME_BUTTON_ROW),
        buttons,
    );
    // 提示行：确认态显示"再按一次"，或显示校验/占用错误（红字）。
    let hint = edit
        .hint
        .as_deref()
        .map(|hint| (hint, style::error()))
        .or_else(|| {
            edit.confirming_delete
                .then_some((text::RESUME_EDIT_CONFIRM_HINT, style::error()))
        });
    if let Some((hint, hint_style)) = hint
        && shell.inner.height > 1
    {
        frame.render_widget(
            Paragraph::new(Span::styled(
                text::ellipsize(hint, usize::from(shell.inner.width)),
                hint_style,
            )),
            Rect::new(
                shell.inner.x,
                shell.inner.y.saturating_add(1),
                shell.inner.width,
                1,
            ),
        );
    }
    render_input(
        frame,
        Rect::new(shell.inner.x, shell.inner.y, shell.inner.width, 1),
        edit.input.text(),
        edit.input.cursor(),
        edit.input.selection(),
        Some(text::RESUME_EDIT_PLACEHOLDER),
    )
}

/// 模态输入行：整行铺设暗色 surface 底条（对齐 herdr `render_name_input_field`），
/// 左侧 `> ` 前缀 + 单行输入（支持选区反色）；返回硬件光标位置。
pub(crate) fn render_input(
    frame: &mut Frame<'_>,
    area: Rect,
    text: &str,
    cursor: usize,
    selection: Option<(usize, usize)>,
    placeholder: Option<&str>,
) -> Option<(u16, u16)> {
    frame.buffer_mut().set_style(area, style::modal_input());
    let prefix = format!("{} ", text::INPUT_PREFIX_ICON);
    let prefix_width = prefix.chars().count() as u16;
    frame.render_widget(
        Paragraph::new(Span::styled(
            prefix,
            style::modal_input().patch(style::accent()),
        )),
        Rect {
            width: area.width.min(prefix_width),
            height: 1,
            ..area
        },
    );
    widgets::input::render_with_selection(
        frame,
        Rect {
            x: area.x.saturating_add(prefix_width),
            width: area.width.saturating_sub(prefix_width),
            height: 1,
            ..area
        },
        text,
        cursor,
        selection,
        placeholder,
    )
}

#[cfg(test)]
mod tests;
