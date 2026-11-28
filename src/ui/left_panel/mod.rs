//! 侧栏渲染：Workspaces 列表与 Agents 分区；渲染、命中与滚动几何共用。

pub mod history;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, List, ListItem, ListState};
use unicode_width::UnicodeWidthStr;

use crate::app::markdown::TemplateStatus;
use crate::app::state::{
    AgentPromptPairState, AppState, UnopenedWorktreeTarget, Workspace, WorkspaceMode, WorkspaceRow,
    WorkspaceRowKind,
};
use crate::detect::{AgentKind, AgentState};
use crate::tiling::{COLLAPSED_STRIP, PaneId};

use super::{PANEL_BUTTON_MARGIN, PANEL_BUTTON_WIDTH, layout, style, text, widgets};

pub use history::{
    workspace_history_blank_at, workspace_history_drop_index, workspace_history_group_toggle_at,
    workspace_history_list_rect, workspace_history_row_at, workspace_history_scrollbar,
    workspace_history_search_char_at, workspace_history_visible_rows,
};

/// 工作区列表顶层项的统一缩进列数；子项连接符与父项/普通项名字在此列对齐。
pub(crate) const WORKSPACE_ITEM_INDENT: usize = 2;

/// 侧栏：上半工作区列表（或历史列表），竖直中线的分割线标题为 agents，下半为 agents 分区。
/// 当处于历史列表且侧栏持焦点时，返回搜索框硬件光标坐标。
pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState) -> Option<(u16, u16)> {
    if area.width == 0 || area.height == 0 {
        return None;
    }
    // 侧栏边框随焦点描边：它自己持焦点时用强调色，其余容器持焦点时保持 muted。
    let block = Block::bordered().border_style(style::border(state.sidebar_focused()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let mode_btn = mode_button_area(area);
    let add_btn = add_button_area(area);
    let title_start = widgets::border_text::left_padded_start(area.x);
    let default_title_limit = area
        .right()
        .saturating_sub(1 + widgets::border_text::EDGE_DASHES);
    let title_limit = add_btn.or(mode_btn).map_or(default_title_limit, |btn| {
        btn.x.saturating_sub(1).min(default_title_limit)
    });
    let max_title = usize::from(
        title_limit
            .saturating_sub(title_start)
            .saturating_sub(widgets::border_text::TEXT_PAD * 2),
    );
    if max_title > 0 {
        let clipped = text::truncate_to_width(text::SIDEBAR_TITLE, max_title);
        widgets::border_text::paint_left_spans(
            frame.buffer_mut(),
            title_start,
            area.y,
            title_limit,
            &[(clipped.as_str(), style::border_title())],
        );
    }
    if let Some(button) = mode_btn {
        render_workspace_mode_button(frame, button, state.workspace_history.mode);
    }
    if let Some(button) = add_btn {
        render_add_workspace_button(frame, button);
    }
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    let Some(sections) = layout::sidebar_sections(area, state.agents_collapsed) else {
        if state.workspace_history.mode == WorkspaceMode::History {
            return history::render(frame, inner, state);
        }
        let items = workspace_items(state, usize::from(inner.width));
        frame.render_widget(List::new(items), inner);
        return None;
    };
    let list = sections.workspaces;
    let cursor = if state.workspace_history.mode == WorkspaceMode::History {
        history::render(frame, list, state)
    } else {
        let scrollbar = workspace_scrollbar_for(list, state);
        let list_area = match &scrollbar {
            Some(_) => Rect {
                width: list.width.saturating_sub(1),
                ..list
            },
            None => list,
        };
        let items = workspace_items(state, usize::from(list_area.width));
        let mut list_state = ListState::default().with_offset(state.workspace_scroll);
        frame.render_stateful_widget(List::new(items), list_area, &mut list_state);
        if let Some(scrollbar) = &scrollbar {
            widgets::scrollbar::render(frame, scrollbar);
        }
        None
    };
    render_agents_header(
        frame,
        area,
        sections.divider,
        agents_button_area(area, sections.divider),
    );
    render_agents(frame, sections.agents, state);
    cursor
}

/// 工作区列表项：激活项行首 `❯` 标记（同 Agents 条目，不独立着色）；
/// 鼠标悬停项终端反显、拖动排序中的项反显；启动工作区在名字后追加不可移除的 `*` 标记。
/// 悬停与标记互不冲突，拖动反显优先。
///
/// 顶层项统一缩进 2 列：行首为标记列（`❯ ` 或空），组父项行随后显示折叠箭头
/// （未开启「Show git worktrees」用默认字体色，开启后用蓝色 `accent`，占 2 列），
/// 其名字与分组子项的连接符同列；子项连接符（`├─ `/`└─ ` 固定暗灰，无 `•`，末位按可见子项判定）
/// 之后是青色分支名；未打开 worktree 子项整行使用灰色。普通顶层项在箭头列显示 `•`。
/// 折叠组只渲染父项与当前激活子项。
/// 行由 `AppState::workspace_rows` 给出，渲染与命中一一对应。
/// 标记项为标记预留 2 列，名字超宽先截断，保证 `*` 不被裁剪。
fn workspace_items(state: &AppState, width: usize) -> Vec<ListItem<'_>> {
    let marker_width = text::INITIAL_WORKSPACE_MARKER.chars().count();
    let rows = state.workspace_rows();
    let drag_block = state
        .workspace_drag
        .map(|from| state.workspace_block(from))
        .unwrap_or_default();
    let mut items = Vec::with_capacity(rows.len());
    for (row_index, row) in rows.iter().enumerate() {
        match &row.kind {
            WorkspaceRowKind::Open {
                index,
                child,
                parent,
                collapsed,
                git_worktrees_shown,
                child_index,
                ..
            } => {
                let Some(workspace) = state.workspaces.get(*index) else {
                    items.push(ListItem::new(Line::default()));
                    continue;
                };
                // 拖动反显只在指针真正移动后生效；按下未移动直接显示标记态，避免文字先亮、空白后补的两段式高亮。
                let dragging = state.workspace_dragging && drag_block.contains(index);
                // 激活项行首标记；拖动块整行反显；hover 复用终端原生反显（同右键菜单）。
                let highlight = if dragging || state.workspace_hover == Some(*index) {
                    Some(style::selection())
                } else {
                    None
                }
                .unwrap_or_default();
                let active = *index == state.active_workspace;
                let marker = if active {
                    format!("{} ", text::AGENT_SELECTED_MARKER)
                } else {
                    "  ".to_string()
                };
                let item_style = style::text().patch(highlight);
                let worktree_style = highlight.patch(style::workspace_worktree());
                let content_style = if *child { worktree_style } else { item_style };
                // 组父项之外的普通顶层项用 `•`；分组父项小三角未开启列表时默认色、开启后蓝色；
                // 已打开树形子项的连接符 `├─`/`└─` 固定暗灰，仅分支名使用非加粗青色，去掉 `•`。
                let flat_item = !*parent && !*child;
                let prefix_style = if *parent {
                    if *git_worktrees_shown {
                        highlight.patch(style::accent())
                    } else {
                        item_style
                    }
                } else if *child || (flat_item && !active) {
                    highlight.patch(style::muted_on_border())
                } else {
                    item_style
                };
                let group_prefix = if *parent {
                    let arrow = if *collapsed {
                        text::WORKSPACE_GROUP_COLLAPSED
                    } else {
                        text::WORKSPACE_GROUP_EXPANDED
                    };
                    format!("{arrow} ")
                } else if *child {
                    let group = row.repo_root(state);
                    let last = !rows[row_index + 1..]
                        .iter()
                        .any(|later| later.is_child() && later.repo_root(state) == group);
                    let tree = if last {
                        text::WORKSPACE_TREE_LAST
                    } else {
                        text::WORKSPACE_TREE_MIDDLE
                    };
                    format!("{:width$}{tree} ", "", width = WORKSPACE_ITEM_INDENT)
                } else {
                    format!("{} ", text::WORKSPACE_ITEM_ICON)
                };
                // 特殊标记（`*` 表示最初路径、去重序号）用强调色标识，hover 只提供背景。
                let mark_style = highlight.patch(style::accent());
                let prefix = format!("{marker}{group_prefix}");
                let label = workspace_item_label(workspace, *child);
                let index_text = child_index
                    .map(|index| format!(" {index}"))
                    .unwrap_or_default();
                let name_width = width
                    .saturating_sub(prefix.chars().count())
                    .saturating_sub(index_text.chars().count())
                    .saturating_sub(if workspace.is_initial {
                        marker_width
                    } else {
                        0
                    });
                let mut spans = Vec::new();
                spans.push(Span::styled(marker, item_style));
                if !group_prefix.is_empty() {
                    spans.push(Span::styled(group_prefix, prefix_style));
                }
                spans.push(Span::styled(
                    text::ellipsize(&label, name_width),
                    content_style,
                ));
                if !index_text.is_empty() {
                    spans.push(Span::styled(index_text, mark_style));
                }
                if workspace.is_initial {
                    spans.push(Span::styled(text::INITIAL_WORKSPACE_MARKER, mark_style));
                }
                items.push(ListItem::new(Line::from(spans)).style(highlight));
            }
            WorkspaceRowKind::UnopenedWorktree {
                repo_root,
                path,
                label,
                child_index,
                ..
            } => {
                let hovered = state.workspace_unopened_hover.as_deref() == Some(path.as_path());
                let highlight = hovered.then(style::selection).unwrap_or_default();
                let unopened_style = highlight.patch(style::muted_on_border());
                let marker = "  ";
                let last = !rows[row_index + 1..].iter().any(|later| {
                    later.is_child() && later.repo_root(state) == Some(repo_root.as_path())
                });
                let tree = if last {
                    text::WORKSPACE_TREE_LAST
                } else {
                    text::WORKSPACE_TREE_MIDDLE
                };
                let group_prefix = format!("{:width$}{tree} ", "", width = WORKSPACE_ITEM_INDENT);
                let index_text = child_index
                    .map(|index| format!(" {index}"))
                    .unwrap_or_default();
                let prefix_cols = marker.chars().count() + group_prefix.chars().count();
                let name_width = width
                    .saturating_sub(prefix_cols)
                    .saturating_sub(index_text.chars().count());
                let mut spans = vec![
                    Span::styled(marker, unopened_style),
                    Span::styled(group_prefix, unopened_style),
                    Span::styled(text::ellipsize(label, name_width), unopened_style),
                ];
                if !index_text.is_empty() {
                    spans.push(Span::styled(index_text, unopened_style));
                }
                items.push(ListItem::new(Line::from(spans)).style(highlight));
            }
        }
    }
    items
}

/// 列表项标签：分组子项自动命名时显示分支短名（去 `worktree/` 前缀），其余显示工作区名。
fn workspace_item_label(workspace: &Workspace, grouped_child: bool) -> String {
    if grouped_child
        && !workspace.name_is_manual
        && let Some(branch) = workspace.git.as_ref().and_then(|git| git.short_branch())
    {
        return branch.to_string();
    }
    workspace.name.clone()
}

/// 工作区列表滚动条几何；不需要滚动或分区缺失时 None。
pub fn workspace_scrollbar(
    view: &layout::ViewLayout,
    state: &AppState,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    if state.sidebar_collapsed || state.workspace_history.mode != WorkspaceMode::Active {
        return None;
    }
    let sections = layout::sidebar_sections(view.left_panel, state.agents_collapsed)?;
    workspace_scrollbar_for(sections.workspaces, state)
}

fn workspace_scrollbar_for(
    list: Rect,
    state: &AppState,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    widgets::scrollbar::layout(
        list,
        state.workspace_rows().len(),
        usize::from(list.height),
        state.workspace_scroll,
    )
}

/// 工作区列表可见行数；无分区时 None。
pub fn workspace_list_rows(view: &layout::ViewLayout, state: &AppState) -> Option<usize> {
    if state.sidebar_collapsed {
        return None;
    }
    let sections = layout::sidebar_sections(view.left_panel, state.agents_collapsed)?;
    Some(usize::from(sections.workspaces.height))
}

/// 坐标是否落在侧栏 workspaces 区（含 footer）。
pub fn workspace_section_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> bool {
    if state.sidebar_collapsed {
        return false;
    }
    layout::sidebar_sections(view.left_panel, state.agents_collapsed)
        .is_some_and(|sections| sections.workspaces.contains((column, row).into()))
}

/// 侧栏分割线命中：展开态相邻两列边框（侧栏右边框与主区左列），限主区行范围。
pub fn left_panel_boundary_at(view: &layout::ViewLayout, column: u16, row: u16) -> bool {
    if view.left_panel.width <= COLLAPSED_STRIP || view.main_content.width == 0 {
        return false;
    }
    if row < view.main_content.y || row >= view.main_content.bottom() {
        return false;
    }
    column == view.left_panel.right().saturating_sub(1) || column == view.left_panel.right()
}

/// 工作区历史列表切换按钮矩形：侧栏顶边框右端（`[+] [≡]` 右侧按钮）；折叠或空间不足时不显示。
pub fn workspace_mode_button(view: &layout::ViewLayout) -> Option<Rect> {
    mode_button_area(view.left_panel)
}

fn mode_button_area(sidebar: Rect) -> Option<Rect> {
    if sidebar.width <= COLLAPSED_STRIP || sidebar.height == 0 {
        return None;
    }
    let width = text::PROMPT_MODE_LIST_LABEL.chars().count() as u16;
    let x = sidebar
        .right()
        .saturating_sub(width.saturating_add(PANEL_BUTTON_MARGIN));
    (sidebar.width >= width.saturating_add(PANEL_BUTTON_MARGIN).saturating_add(1))
        .then_some(Rect::new(x, sidebar.y, width, 1))
}

/// 工作区历史列表切换按钮：默认显示 `[≡]`，历史模式下显示 `[/]`。
fn render_workspace_mode_button(frame: &mut Frame<'_>, area: Rect, mode: WorkspaceMode) {
    let label = match mode {
        WorkspaceMode::Active => text::PROMPT_MODE_LIST_LABEL,
        WorkspaceMode::History => text::PROMPT_MODE_EDIT_LABEL,
    };
    for (offset, symbol) in label.chars().enumerate() {
        if let Some(cell) = frame
            .buffer_mut()
            .cell_mut((area.x + offset as u16, area.y))
        {
            cell.reset();
            cell.set_char(symbol);
            cell.set_style(style::accent());
        }
    }
}

/// 新建工作区按钮矩形：位于列表按钮 `[≡]` 左侧 1 列（`[+] [≡]`）；折叠或空间不足时不显示。
pub fn add_workspace_button(view: &layout::ViewLayout) -> Option<Rect> {
    add_button_area(view.left_panel)
}

fn add_button_area(sidebar: Rect) -> Option<Rect> {
    let mode = mode_button_area(sidebar)?;
    let width = text::ADD_WORKSPACE_LABEL.chars().count() as u16;
    let x = mode.x.checked_sub(width.saturating_add(1))?;
    let min_x = widgets::border_text::left_padded_start(sidebar.x)
        .saturating_add(text::SIDEBAR_TITLE.chars().count() as u16)
        .saturating_add(widgets::border_text::TEXT_PAD * 2)
        .saturating_add(1);
    (x >= min_x).then_some(Rect::new(x, sidebar.y, width, 1))
}

/// 新建工作区按钮：强调色标签，点击立即创建并激活。
fn render_add_workspace_button(frame: &mut Frame<'_>, area: Rect) {
    for (offset, symbol) in text::ADD_WORKSPACE_LABEL.chars().enumerate() {
        if let Some(cell) = frame
            .buffer_mut()
            .cell_mut((area.x + offset as u16, area.y))
        {
            cell.reset();
            cell.set_char(symbol);
            cell.set_style(style::accent());
        }
    }
}

/// 工作区列表内容区（不含滚动条列）；分区缺失时退回侧栏内容区。
pub fn workspace_list_rect(view: &layout::ViewLayout, state: &AppState) -> Option<Rect> {
    if (!view.compact && state.sidebar_collapsed)
        || view.left_panel.width <= crate::tiling::COLLAPSED_STRIP
    {
        return None;
    }
    let list = match layout::sidebar_sections(view.left_panel, state.agents_collapsed) {
        Some(sections) => sections.workspaces,
        None => {
            let sidebar = view.left_panel;
            Rect::new(
                sidebar.x.saturating_add(1),
                sidebar.y.saturating_add(1),
                sidebar.width.saturating_sub(2),
                sidebar.height.saturating_sub(2),
            )
        }
    };
    (list.width > 0 && list.height > 0).then_some(list)
}

/// 工作区列表内容区（排除滚动条列）；命中几何共用。
fn workspace_list_content(view: &layout::ViewLayout, state: &AppState) -> Option<Rect> {
    let list = workspace_list_rect(view, state)?;
    let content_width = match workspace_scrollbar_for(list, state) {
        Some(_) => list.width.saturating_sub(1),
        None => list.width,
    };
    (content_width > 0).then_some(Rect {
        width: content_width,
        ..list
    })
}

/// 内容区行槽：坐标落在内容区（排除滚动条列）时返回可见行下标；下标可能越出已渲染行。
fn workspace_slot_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<usize> {
    if state.workspace_history.mode != WorkspaceMode::Active {
        return None;
    }
    let content = workspace_list_content(view, state)?;
    if !content.contains((column, row).into()) {
        return None;
    }
    Some(
        state
            .workspace_scroll
            .saturating_add(usize::from(row - content.y)),
    )
}

/// 工作区项行命中：返回被点工作区索引；滚动条列、空行与被折叠隐藏的行不命中。
///
/// 可见行由 `AppState::workspace_rows` 给出；分区缺失时退回整块内容区。
pub fn workspace_item_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<usize> {
    let slot = workspace_slot_at(view, state, column, row)?;
    state
        .workspace_rows()
        .get(slot)
        .and_then(WorkspaceRow::open_index)
}

/// 侧栏未打开（灰色）git worktree 行命中：返回点击打开载荷。
pub fn workspace_unopened_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<UnopenedWorktreeTarget> {
    let slot = workspace_slot_at(view, state, column, row)?;
    state
        .workspace_rows()
        .get(slot)
        .and_then(WorkspaceRow::unopened_target)
}

/// 工作区列表空白区域命中：内容区内（排除滚动条列）且行槽越出已渲染行。
pub fn workspace_list_blank_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> bool {
    workspace_slot_at(view, state, column, row)
        .is_some_and(|slot| slot >= state.workspace_rows().len())
}

/// 分组折叠箭头命中：仅父项行的箭头格且允许切换折叠时命中；返回父项工作区索引。
pub fn workspace_group_toggle_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<usize> {
    if state.workspace_history.mode != WorkspaceMode::Active {
        return None;
    }
    let list = workspace_list_rect(view, state)?;
    if column != list.x.saturating_add(WORKSPACE_ITEM_INDENT as u16)
        || !list.contains((column, row).into())
    {
        return None;
    }
    let slot = state
        .workspace_scroll
        .saturating_add(usize::from(row - list.y));
    state
        .workspace_rows()
        .get(slot)
        .filter(|entry| entry.can_toggle_collapse())
        .and_then(WorkspaceRow::open_index)
}

/// 拖动排序目标索引：指针行映射到可见行的工作区索引（纵向越界钳到首/末行，横向不限）。
pub fn workspace_drop_index(
    view: &layout::ViewLayout,
    state: &AppState,
    row: u16,
) -> Option<usize> {
    if state.workspace_history.mode != WorkspaceMode::Active {
        return None;
    }
    let list = workspace_list_rect(view, state)?;
    let rows = state.workspace_rows();
    if rows.is_empty() {
        return None;
    }
    let clamped = row.clamp(list.y, list.bottom().saturating_sub(1));
    let slot = state
        .workspace_scroll
        .saturating_add(usize::from(clamped - list.y));
    rows.get(slot.min(rows.len().saturating_sub(1)))
        .and_then(|entry| match &entry.kind {
            WorkspaceRowKind::Open { index, .. } => Some(*index),
            WorkspaceRowKind::UnopenedWorktree { repo_root, .. } => state
                .group_parent_index(repo_root)
                .and_then(|parent| state.workspace_block(parent).last().copied())
                .or_else(|| {
                    state.workspaces.iter().rposition(|ws| {
                        ws.git
                            .as_ref()
                            .is_some_and(|git| git.repo_root == *repo_root)
                    })
                }),
        })
}

/// agents 表头：两端以 `├`/`┤` 衔接侧栏外框（对齐右侧 `recent`/`todo` 分割线），
/// 中间贯穿横线与左对齐的 `Agents` 标题；与折叠按钮重叠时省略标题。
fn render_agents_header(frame: &mut Frame<'_>, sidebar: Rect, row: Rect, button: Rect) {
    if row.width == 0 {
        return;
    }
    let buf = frame.buffer_mut();
    for x in row.x..row.right() {
        if let Some(cell) = buf.cell_mut((x, row.y)) {
            cell.reset();
            cell.set_symbol(text::DIVIDER_MID);
            cell.set_style(style::border(false));
        }
    }
    for (x, symbol) in [
        (sidebar.x, text::DIVIDER_LEFT_JOIN),
        (sidebar.right().saturating_sub(1), text::DIVIDER_RIGHT_JOIN),
    ] {
        if let Some(cell) = buf.cell_mut((x, row.y)) {
            cell.reset();
            cell.set_symbol(symbol);
            cell.set_style(style::border(false));
        }
    }
    let start_x = row.x.saturating_add(widgets::border_text::EDGE_DASHES);
    let right_limit = row
        .right()
        .saturating_sub(widgets::border_text::EDGE_DASHES);
    let limit_x = if button.width > 0 {
        button.x.saturating_sub(1).min(right_limit)
    } else {
        right_limit
    };
    // 与顶部 Workspaces 标题同列左对齐（紧凑格式：紧贴左边框、无外侧空格）。
    widgets::border_text::paint_left_spans(
        buf,
        start_x,
        row.y,
        limit_x,
        &[(text::SIDEBAR_AGENTS_TITLE, style::border_title())],
    );
}

/// agents 折叠按钮矩形：右端与面板顶部折叠按钮对齐，纵向落在表头行。
pub(super) fn agents_button_area(sidebar: Rect, divider: Rect) -> Rect {
    Rect::new(
        sidebar
            .right()
            .saturating_sub(PANEL_BUTTON_WIDTH + PANEL_BUTTON_MARGIN),
        divider.y,
        PANEL_BUTTON_WIDTH,
        1,
    )
}

/// Agents 分区条目：标签索引、标签内窗格序号、窗格标识、Agent 种类、运行状态与
/// 第二行标题；渲染与命中一一对应。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentListItem<'a> {
    pub tab_index: usize,
    pub pane_index: usize,
    pub pane_id: PaneId,
    pub kind: AgentKind,
    /// 展示名：`lx` 带 OSC 模式时为 `lx-native` 等，其余同 `agent_label(kind)`。
    pub label: &'static str,
    pub state: AgentState,
    /// 终端 CLI Agent 是否已退出（第一行改为展示兜底名称，不再显示原 Agent 名）。
    pub exited: bool,
    /// 第二行标题：只来自内存覆盖（Recent 页快照或自定义输入），无覆盖为 None。
    pub title: Option<&'a str>,
    /// 标题绑定页的模板状态（与 Prompt Recent 状态色一致）；自定义标题为 None。
    pub status: Option<TemplateStatus>,
    /// 与右侧 Prompt 页的配对同步状态；无有效绑定时为 None。
    pub pair_state: Option<AgentPromptPairState>,
}

/// 当前激活工作区的 Agents 条目（按标签与树序，同一窗格先 lx 后终端 Agent）。
pub fn agent_items<'a>(state: &'a AppState) -> Vec<AgentListItem<'a>> {
    state
        .agent_entries()
        .into_iter()
        .map(|entry| {
            let pane = state.pane_anywhere(entry.pane_id);
            let label = pane
                .and_then(|target| target.agent.as_ref())
                .map_or_else(|| text::agent_label(entry.kind), text::agent_snapshot_label);
            let title = pane.and_then(|target| target.agent_display_title(entry.kind));
            let status =
                state.agent_title_status(state.active_workspace, entry.pane_id, entry.kind);
            let pair_state = state.agent_prompt_pair_state(
                state.active_workspace,
                entry.tab_index,
                entry.pane_id,
                entry.kind,
            );
            AgentListItem {
                tab_index: entry.tab_index,
                pane_index: entry.pane_index,
                pane_id: entry.pane_id,
                kind: entry.kind,
                label,
                state: entry.state,
                exited: entry.exited,
                title,
                status,
                pair_state,
            }
        })
        .collect()
}

/// Agents 分区内容区；分区缺失或折叠收为 0 行时 None。
fn agents_list_rect(view: &layout::ViewLayout, state: &AppState) -> Option<Rect> {
    if state.sidebar_collapsed {
        return None;
    }
    let sections = layout::sidebar_sections(view.left_panel, state.agents_collapsed)?;
    (sections.agents.width > 0 && sections.agents.height > 0).then_some(sections.agents)
}

/// Agents 列表滚动条几何；不需要滚动或分区缺失时 None。
pub fn agent_scrollbar(
    view: &layout::ViewLayout,
    state: &AppState,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    let list = agents_list_rect(view, state)?;
    agent_scrollbar_for(list, state, state.agent_entry_count())
}

fn agent_scrollbar_for(
    list: Rect,
    state: &AppState,
    total: usize,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    let content = agent_content_rect(list);
    widgets::scrollbar::layout(
        content,
        total,
        agent_visible_items(list),
        state.agent_scroll,
    )
}

/// Agents 分区可见的完整条目数；每个条目固定 2 行。
fn agent_visible_items(list: Rect) -> usize {
    (usize::from(list.height) / 2).max(1)
}

/// Agents 实际渲染区：高度向下取偶，避免底部出现半个条目。
///
/// 高度不足 2 行时连一个完整条目都放不下，按 0 行处理；否则会出现
/// “ratatui 不渲染、命中层却仍可点”的幽灵条目。
fn agent_content_rect(list: Rect) -> Rect {
    let height = if list.height < 2 {
        0
    } else {
        u16::try_from(agent_visible_items(list).saturating_mul(2))
            .unwrap_or(u16::MAX)
            .min(list.height)
    };
    Rect { height, ..list }
}

/// Agents 列表可见条目数；分区缺失或折叠时为 None。
pub fn agent_list_rows(view: &layout::ViewLayout, state: &AppState) -> Option<usize> {
    agents_list_rect(view, state).map(agent_visible_items)
}

/// 坐标是否落在 Agents 分区（含空白与滚动条列）。
pub fn agents_section_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> bool {
    agents_list_rect(view, state).is_some_and(|list| list.contains((column, row).into()))
}

/// Agents 列表空白区域命中：内容区内、非条目、非滚动条列。
///
/// 折叠按钮在分区表头行，不在列表矩形内；空列表与末条下方的半行/空行都算空白。
pub fn agents_blank_at(view: &layout::ViewLayout, state: &AppState, column: u16, row: u16) -> bool {
    if !agents_section_at(view, state, column, row) {
        return false;
    }
    if agent_scrollbar(view, state).is_some_and(|bar| bar.track.contains((column, row).into())) {
        return false;
    }
    agent_item_index_at(view, state, column, row).is_none()
}

/// Agents 条目槽位命中（含滚动偏移）；两行命中同一条目，滚动条列与底部留空行不命中。
pub fn agent_item_index_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<usize> {
    let list = agents_list_rect(view, state)?;
    let content = agent_content_rect(list);
    if !content.contains((column, row).into()) {
        return None;
    }
    let total = state.agent_entry_count();
    let content_width = match agent_scrollbar_for(list, state, total) {
        Some(_) => content.width.saturating_sub(1),
        None => content.width,
    };
    if column >= content.x.saturating_add(content_width) {
        return None;
    }
    let slot = state
        .agent_scroll
        .saturating_add(usize::from(row - content.y) / 2);
    (slot < total).then_some(slot)
}

/// Agents 条目命中：返回被点窗格标识；未命中返回 None。
pub fn agent_target_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<PaneId> {
    let index = agent_item_index_at(view, state, column, row)?;
    state.agent_entries().get(index).map(|entry| entry.pane_id)
}

/// Agents 条目第 2 行最右侧 `⇄` 同步图标命中：命中返回条目索引（与 `agent_entries()` 一一对应）。
pub fn agent_sync_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<usize> {
    let list = agents_list_rect(view, state)?;
    let content = agent_content_rect(list);
    if !content.contains((column, row).into()) {
        return None;
    }
    let total = state.agent_entry_count();
    let content_width = match agent_scrollbar_for(list, state, total) {
        Some(_) => content.width.saturating_sub(1),
        None => content.width,
    };
    let icon_w = u16::try_from(text::AGENT_PROMPT_SYNC_ICON.width()).unwrap_or(1);
    if content_width < icon_w {
        return None;
    }
    let rel_y = usize::from(row - content.y);
    // `⇄` 固定在每个条目的第 2 行（奇数行偏移）。
    if rel_y.is_multiple_of(2) {
        return None;
    }
    let icon_x = content.x.saturating_add(content_width.saturating_sub(icon_w));
    if column < icon_x || column >= content.x.saturating_add(content_width) {
        return None;
    }
    let slot = state.agent_scroll.saturating_add(rel_y / 2);
    let entry = state.agent_entries().get(slot).copied()?;
    state
        .agent_prompt_pair_state(
            state.active_workspace,
            entry.tab_index,
            entry.pane_id,
            entry.kind,
        )
        .map(|_| slot)
}

/// Agents 条目命中（仅测试兼容）：返回被点窗格标识；未命中返回 None。
#[cfg(test)]
pub fn agent_item_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<PaneId> {
    agent_target_at(view, state, column, row)
}

/// Agents 分区：条目列表（状态圆点 + Agent 名称 + 弱化归属）、空状态与滚动条。
pub fn render_agents(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let items = agent_items(state);
    if items.is_empty() {
        let clipped = text::truncate_to_width(text::AGENTS_EMPTY, usize::from(area.width));
        let text_w = u16::try_from(clipped.width()).unwrap_or(0);
        let x = area.x.saturating_add(area.width.saturating_sub(text_w) / 2);
        frame.buffer_mut().set_stringn(
            x,
            area.y,
            &clipped,
            usize::from(area.width),
            style::muted(),
        );
        return;
    }
    let content = agent_content_rect(area);
    let scrollbar = agent_scrollbar_for(area, state, items.len());
    let list_area = match &scrollbar {
        Some(_) => Rect {
            width: content.width.saturating_sub(1),
            ..content
        },
        None => content,
    };
    let items = agent_list_items(state, &items, usize::from(list_area.width));
    let mut list_state = ListState::default().with_offset(state.agent_scroll);
    frame.render_stateful_widget(List::new(items), list_area, &mut list_state);
    if let Some(scrollbar) = &scrollbar {
        widgets::scrollbar::render(frame, scrollbar);
    }
}

/// Agents 条目：每条固定两行（状态/名称/归属 + 标题）；悬停使用高亮底色；
/// 聚焦窗格且与条目目标视图匹配时用行首符号标记（不独立着色）；
/// 工作/阻塞实心圆点着色、空闲空心圆点弱化；归属标签固定右对齐，宽度不足先截断名称。
fn agent_list_items<'a>(
    state: &'a AppState,
    items: &[AgentListItem<'a>],
    width: usize,
) -> Vec<ListItem<'a>> {
    let active_tab = state.active_workspace().active_tab;
    let focused = state.active_tab().layout.focus();
    let mut rows = Vec::with_capacity(items.len());
    for (slot, item) in items.iter().enumerate() {
        let highlight = if state.agent_hover == Some(slot) {
            style::selection()
        } else {
            Style::default()
        };
        let is_active_item = item.tab_index == active_tab && item.pane_id == focused;
        let marker = if is_active_item {
            format!("{} ", text::AGENT_SELECTED_MARKER)
        } else {
            "  ".to_string()
        };
        let dot = format!("{} ", text::agent_status_dot(item.state));
        // 条目模型与 `agent_location` 的窗格序号均为 0 基，显示时统一 +1。
        let location = text::agent_location(item.tab_index, item.pane_index);
        let fixed = marker.chars().count() + dot.chars().count() + location.chars().count();
        let label = if item.exited {
            text::AGENT_EXITED_LABEL
        } else {
            item.label
        };
        let name = text::ellipsize(label, width.saturating_sub(fixed + 1));
        let padding = width.saturating_sub(fixed + name.chars().count());
        let marker_style = style::strong().patch(highlight);
        // 状态圆点特殊色叠在行底之上：hover 只提供背景，不覆盖运行/阻塞状态色。
        let dot_style = highlight.patch(style::agent_status(item.state));
        let name_style = if item.exited {
            style::muted().patch(highlight)
        } else {
            style::strong().patch(highlight)
        };
        let mut lines = vec![Line::from(vec![
            Span::styled(marker, marker_style),
            Span::styled(dot, dot_style),
            Span::styled(name, name_style),
            Span::styled(" ".repeat(padding), Style::default().patch(highlight)),
            Span::styled(location, style::muted().patch(highlight)),
        ])];

        let title = item
            .title
            .filter(|title| !title.is_empty())
            .unwrap_or(text::AGENT_NO_TITLE);
        let prefix = text::agent::TREE_LEAF;
        let prefix_w = prefix.width();
        // 标题状态色与 Prompt 抽屉的 Recent 一致；悬停只叠加底色，不覆盖状态前景色。
        let title_style = style::template_page_title(item.status);
        if let Some(pair_state) = item.pair_state {
            let icon = text::AGENT_PROMPT_SYNC_ICON;
            let icon_w = icon.width();
            let icon_style = match pair_state {
                AgentPromptPairState::Synced => highlight.patch(style::agent_prompt_synced()),
                AgentPromptPairState::Bound => highlight.patch(style::agent_prompt_bound()),
            };
            if width >= prefix_w + icon_w {
                let gap_w = usize::from(width > prefix_w + icon_w);
                let clipped_title =
                    text::ellipsize_width(title, width.saturating_sub(prefix_w + icon_w + gap_w));
                let title_padding =
                    width.saturating_sub(prefix_w + clipped_title.width() + icon_w);
                lines.push(Line::from(vec![
                    Span::styled(prefix, style::muted().patch(highlight)),
                    Span::styled(clipped_title, highlight.patch(title_style)),
                    Span::styled(
                        " ".repeat(title_padding),
                        Style::default().patch(highlight),
                    ),
                    Span::styled(icon, icon_style),
                ]));
            } else if width >= icon_w {
                let pad_w = width.saturating_sub(icon_w);
                lines.push(Line::from(vec![
                    Span::styled(" ".repeat(pad_w), Style::default().patch(highlight)),
                    Span::styled(icon, icon_style),
                ]));
            } else {
                lines.push(Line::default());
            }
        } else {
            let title = text::ellipsize_width(title, width.saturating_sub(prefix_w));
            let title_padding = width.saturating_sub(prefix_w + title.width());
            lines.push(Line::from(vec![
                Span::styled(prefix, style::muted().patch(highlight)),
                Span::styled(title, highlight.patch(title_style)),
                Span::styled(
                    " ".repeat(title_padding),
                    Style::default().patch(highlight),
                ),
            ]));
        }

        rows.push(ListItem::new(lines).style(highlight));
    }
    rows
}

#[cfg(test)]
mod tests;
