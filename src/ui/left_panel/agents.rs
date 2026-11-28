//! 侧栏 Agents 分区：表头、列表渲染、命中检测与 `[⇄]` 配对同步按钮几何。

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState};
use unicode_width::UnicodeWidthStr;

use crate::app::markdown::TemplateStatus;
use crate::app::state::{AgentPromptPairState, AppState};
use crate::detect::{AgentKind, AgentState};
use crate::tiling::PaneId;

use super::{PANEL_BUTTON_MARGIN, PANEL_BUTTON_WIDTH, layout, style, text, widgets};

/// agents 表头：两端以 `├`/`┤` 衔接侧栏外框（对齐右侧 `recent`/`todo` 分割线），
/// 中间贯穿横线与左对齐的 `Agents` 标题；与折叠按钮重叠时省略标题。
pub(super) fn render_agents_header(frame: &mut Frame<'_>, sidebar: Rect, row: Rect, button: Rect) {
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
pub(in crate::ui) fn agents_button_area(sidebar: Rect, divider: Rect) -> Rect {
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
    /// 终端 CLI Agent 是否已退出（保留原 Agent 名并用 muted 灰字渲染）。
    pub exited: bool,
    /// 第二行优先标题：来自内存覆盖（Recent 页快照或自定义输入），无覆盖为 None。
    pub title: Option<&'a str>,
    /// 第二行回退标题：当前绑定会话的标题快照（muted 灰字），无绑定或无标题为 None。
    pub session_title: Option<&'a str>,
    /// 标题绑定页的模板状态（与 Prompt Recent 状态色一致）；自定义标题与会话标题均为 None。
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
            let session_title = pane.and_then(|target| target.bound_session_title(entry.kind));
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
                session_title,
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

pub(super) fn agent_scrollbar_for(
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
pub(super) fn agent_content_rect(list: Rect) -> Rect {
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

/// 可见 Agents 条目第 2 行最右侧 `[⇄]` 配对同步按钮的屏幕矩形列表（渲染、点击与 tooltip 共用）。
pub fn agent_sync_rects(view: &layout::ViewLayout, state: &AppState) -> Vec<(usize, Rect)> {
    let Some(list) = agents_list_rect(view, state) else {
        return Vec::new();
    };
    let content = agent_content_rect(list);
    if content.width == 0 || content.height < 2 {
        return Vec::new();
    }
    let entries = state.agent_entries();
    let content_width = match agent_scrollbar_for(list, state, entries.len()) {
        Some(_) => content.width.saturating_sub(1),
        None => content.width,
    };
    let icon_w = u16::try_from(text::AGENT_PROMPT_SYNC_ICON.width()).unwrap_or(1);
    if content_width < icon_w {
        return Vec::new();
    }
    let icon_x = content
        .x
        .saturating_add(content_width.saturating_sub(icon_w));
    let visible = agent_visible_items(list);
    let start = state.agent_scroll.min(entries.len());
    let end = start.saturating_add(visible).min(entries.len());
    let mut out = Vec::new();
    for (rel, entry) in entries[start..end].iter().enumerate() {
        let slot = start + rel;
        let Some(row_offset) = u16::try_from(rel.saturating_mul(2).saturating_add(1)).ok() else {
            break;
        };
        let line2_y = content.y.saturating_add(row_offset);
        if line2_y >= content.bottom() {
            break;
        }
        if state
            .agent_prompt_pair_state(
                state.active_workspace,
                entry.tab_index,
                entry.pane_id,
                entry.kind,
            )
            .is_some()
        {
            out.push((slot, Rect::new(icon_x, line2_y, icon_w, 1)));
        }
    }
    out
}

/// Agents 条目第 2 行最右侧 `[⇄]` 同步图标命中：命中返回条目索引（与 `agent_entries()` 一一对应）。
pub fn agent_sync_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<usize> {
    agent_sync_rects(view, state)
        .into_iter()
        .find_map(|(slot, rect)| rect.contains((column, row).into()).then_some(slot))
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
        let name = text::ellipsize(item.label, width.saturating_sub(fixed + 1));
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

        // 第二行标题优先级：自定义标题/Prompt 绑定（保留状态色）> 绑定会话标题（muted）> `(no title)`。
        let custom_title = item.title.filter(|title| !title.is_empty());
        let session_title = item.session_title.filter(|title| !title.is_empty());
        let (title, title_style) = if let Some(custom) = custom_title {
            (custom, style::template_page_title(item.status))
        } else if let Some(ses_title) = session_title {
            (ses_title, style::muted())
        } else {
            (text::AGENT_NO_TITLE, style::muted())
        };
        let prefix = text::agent::TREE_LEAF;
        let prefix_w = prefix.width();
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
                let title_padding = width.saturating_sub(prefix_w + clipped_title.width() + icon_w);
                lines.push(Line::from(vec![
                    Span::styled(prefix, style::muted().patch(highlight)),
                    Span::styled(clipped_title, highlight.patch(title_style)),
                    Span::styled(" ".repeat(title_padding), Style::default().patch(highlight)),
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
                Span::styled(" ".repeat(title_padding), Style::default().patch(highlight)),
            ]));
        }

        rows.push(ListItem::new(lines).style(highlight));
    }
    rows
}
