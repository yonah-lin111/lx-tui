//! 侧栏渲染：Workspaces 列表与 Agents 分区；渲染、命中与滚动几何共用。

mod agents;
pub mod history;

#[cfg(test)]
pub use agents::agent_item_at;
pub(super) use agents::agents_button_area;
use agents::render_agents_header;
pub use agents::{
    AgentListItem, VisibleAgentSlot, agent_item_height, agent_item_index_at, agent_items,
    agent_list_rows, agent_scrollbar, agent_target_at, agents_blank_at, agents_list_height,
    agents_section_at, render_agents, visible_agent_slots,
};
#[cfg(test)]
use agents::{agent_content_rect, agent_scrollbar_for};

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, List, ListItem, ListState};
use unicode_width::UnicodeWidthStr;

use crate::app::state::{
    AppState, UnopenedWorktreeTarget, Workspace, WorkspaceAgentBadge, WorkspaceMode, WorkspaceRow,
    WorkspaceRowKind,
};
use crate::tiling::COLLAPSED_STRIP;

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
/// 合并工作区状态徽标，保持 `Blocked > Working` 优先级。
fn merge_badge(
    current: Option<WorkspaceAgentBadge>,
    incoming: Option<WorkspaceAgentBadge>,
) -> Option<WorkspaceAgentBadge> {
    match (current, incoming) {
        (Some(WorkspaceAgentBadge::Blocked), _) | (_, Some(WorkspaceAgentBadge::Blocked)) => {
            Some(WorkspaceAgentBadge::Blocked)
        }
        (Some(WorkspaceAgentBadge::Working), _) | (_, Some(WorkspaceAgentBadge::Working)) => {
            Some(WorkspaceAgentBadge::Working)
        }
        (None, None) => None,
    }
}

/// 渲染工作区条目：激活项使用行首箭头与名称高亮，待处理求助 `?` 与运行中 loading 右对齐在行尾（折叠父组代显隐藏子项）。
fn workspace_items(state: &AppState, width: usize) -> Vec<ListItem<'_>> {
    let rows = state.workspace_rows();
    let ws_len = state.workspaces.len();
    let badges: Vec<Option<WorkspaceAgentBadge>> = (0..ws_len)
        .map(|idx| state.workspace_agent_badge(idx))
        .collect();
    let mut visible_open = vec![false; ws_len];
    for row in &rows {
        if let WorkspaceRowKind::Open { index, .. } = &row.kind
            && *index < ws_len
        {
            visible_open[*index] = true;
        }
    }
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
                let is_remote = workspace.is_remote();
                let remote_icon_style = if workspace.is_remote_available() {
                    highlight.patch(style::workspace_remote())
                } else {
                    highlight.patch(style::error())
                };
                let content_style = if is_remote {
                    if !workspace.is_remote_available() {
                        highlight.patch(style::error())
                    } else if active {
                        highlight.patch(style::workspace_remote_active())
                    } else {
                        highlight.patch(style::workspace_remote())
                    }
                } else if workspace.is_initial {
                    if active {
                        highlight.patch(style::workspace_initial_active())
                    } else {
                        highlight.patch(style::workspace_initial())
                    }
                } else if *child {
                    if active {
                        highlight.patch(style::workspace_worktree_active())
                    } else {
                        highlight.patch(style::workspace_worktree())
                    }
                } else if active {
                    highlight.patch(style::workspace_active())
                } else {
                    item_style
                };
                // 组父项之外的普通顶层项用 `•`；分组父项小三角未开启列表时默认色、开启后蓝色；
                // 已打开树形子项的连接符 `├─`/`└─` 固定暗灰，仅分支名使用青色（激活时亮青加粗），去掉 `•`；
                // 远程工作区统一使用 `◈` + 洋红（配置缺失时标红优先）。
                let flat_item = !*parent && !*child;
                let prefix_style = if is_remote {
                    remote_icon_style
                } else if *parent {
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
                let group_prefix = if is_remote {
                    format!("{} ", text::WORKSPACE_REMOTE_ICON)
                } else if *parent {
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
                // 去重序号用强调色标识；最右侧状态符支持 Blocked(`?`) > Working(`⠋`)，hover 只叠加背景。
                let mark_style = highlight.patch(style::accent());
                let mut row_badge = badges.get(*index).copied().flatten();
                if *parent && *collapsed {
                    for member in state.workspace_block(*index) {
                        if member != *index && !visible_open.get(member).copied().unwrap_or(false) {
                            row_badge =
                                merge_badge(row_badge, badges.get(member).copied().flatten());
                        }
                    }
                }
                let badge = match row_badge {
                    Some(WorkspaceAgentBadge::Blocked) => Some((
                        text::TAB_ASK_MARKER,
                        highlight.patch(style::tab_ask_marker()),
                    )),
                    Some(WorkspaceAgentBadge::Working) => {
                        let frames = text::chat::SESSION_RUNNING_FRAMES;
                        let glyph = frames[state.sidebar_loading_frame % frames.len()];
                        Some((glyph, highlight.patch(style::workspace_working_spinner())))
                    }
                    None => None,
                };
                let prefix = format!("{marker}{group_prefix}");
                let prefix_width = UnicodeWidthStr::width(prefix.as_str());
                let label = workspace_item_label(workspace, *child);
                let index_text = child_index
                    .map(|index| format!(" {index}"))
                    .unwrap_or_default();
                let index_width = UnicodeWidthStr::width(index_text.as_str());
                let remaining_after_prefix = width.saturating_sub(prefix_width);
                let (badge_glyph, badge_style, badge_width, badge_min_gap) = match badge {
                    Some((glyph, style)) => {
                        let gw = UnicodeWidthStr::width(glyph);
                        if remaining_after_prefix > gw {
                            (Some(glyph), style, gw, 1)
                        } else if remaining_after_prefix >= gw {
                            (Some(glyph), style, gw, 0)
                        } else {
                            (None, style, 0, 0)
                        }
                    }
                    None => (None, item_style, 0, 0),
                };
                let reserved_right = badge_width + badge_min_gap;
                let content_budget = remaining_after_prefix.saturating_sub(reserved_right);
                let show_index = !index_text.is_empty() && content_budget >= index_width;
                let name_width = if show_index {
                    content_budget.saturating_sub(index_width)
                } else {
                    content_budget
                };
                let rendered_name = if name_width > 0 {
                    text::ellipsize_width(&label, name_width)
                } else {
                    String::new()
                };
                let rendered_name_width = UnicodeWidthStr::width(rendered_name.as_str());
                let left_used =
                    prefix_width + rendered_name_width + if show_index { index_width } else { 0 };
                let mut spans = Vec::new();
                spans.push(Span::styled(marker, item_style));
                if !group_prefix.is_empty() {
                    spans.push(Span::styled(group_prefix, prefix_style));
                }
                if !rendered_name.is_empty() {
                    spans.push(Span::styled(rendered_name, content_style));
                }
                if show_index {
                    spans.push(Span::styled(index_text, mark_style));
                }
                if let Some(glyph) = badge_glyph
                    && badge_width > 0
                {
                    let pad = width.saturating_sub(left_used + badge_width);
                    if pad > 0 {
                        spans.push(Span::styled(" ".repeat(pad), item_style));
                    }
                    spans.push(Span::styled(glyph, badge_style));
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

#[cfg(test)]
mod tests;
