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

/// Agents 分区条目：标签索引、标签内窗格序号、窗格标识、Agent 种类、运行状态、
/// 第二行标题与可选第 3 行 git worktree 绑定；渲染与命中一一对应。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentListItem<'a> {
    pub tab_index: usize,
    pub pane_index: usize,
    pub pane_id: PaneId,
    pub kind: AgentKind,
    /// 展示名：`lx` 带 OSC 模式时为 `lx-native` 等，其余同 `agent_label(kind)`。
    pub label: &'static str,
    pub state: AgentState,
    /// 终端 CLI Agent 是否已退出（第一行脱敏为 `exited` 并用 muted 灰字渲染）。
    pub exited: bool,
    /// 第二行优先标题：来自内存覆盖（Recent 页快照或自定义输入），无覆盖为 None。
    pub title: Option<&'a str>,
    /// 第二行回退标题：当前绑定会话的标题快照（muted 灰字），无绑定或无标题为 None。
    pub session_title: Option<&'a str>,
    /// 标题绑定页的模板状态（与 Prompt Recent 状态色一致）；自定义标题与会话标题均为 None。
    pub status: Option<TemplateStatus>,
    /// 与右侧 Prompt 页的配对同步状态；无有效绑定时为 None。
    pub pair_state: Option<AgentPromptPairState>,
    /// 可选第 3 行展示的 git worktree 名称（去 `worktree/` 前缀的短分支名或目录末段）。
    pub worktree: Option<String>,
}

/// 单条 Agent 占用的视觉行数：无 worktree 绑定占 2 行，有绑定占 3 行。
#[inline]
pub fn agent_item_height(has_worktree: bool) -> usize {
    if has_worktree { 3 } else { 2 }
}

/// 可见窗口内的一条 Agent 布局切片（相对 list 内容区顶部 y 的行偏移）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisibleAgentSlot {
    /// 在 `agent_items(state)` 中的条目下标。
    pub index: usize,
    /// 相对 `list.y` 的起始行偏移。
    pub y_offset: u16,
    /// 该条目占用的行数（2 或 3）。
    pub height: u16,
}

/// 计算从 `scroll_item` 开始，能在 `list_height` 内完整放下的所有条目。
///
/// 不变式：绝不渲染或命中底部半截残缺条目，剩余行数不足下一条高度时立即停止；
/// 若极矮视口（如 `list_height == 2`）遇到首条即超高的 3 行条目，则跳过前方超高项，
/// 寻找首个可完整放下的连续窗口，避免有可显示条目时出现空屏。
pub fn visible_agent_slots(
    heights: &[usize],
    scroll_item: usize,
    list_height: usize,
) -> Vec<VisibleAgentSlot> {
    let mut slots = Vec::new();
    if heights.is_empty() || list_height < 2 {
        return slots;
    }
    let start = scroll_item.min(heights.len().saturating_sub(1));
    let mut used = 0usize;
    for (index, &h) in heights.iter().enumerate().skip(start) {
        if used == 0 && h > list_height {
            continue;
        }
        if used + h > list_height {
            break;
        }
        slots.push(VisibleAgentSlot {
            index,
            y_offset: u16::try_from(used).unwrap_or(u16::MAX),
            height: u16::try_from(h).unwrap_or(u16::MAX),
        });
        used += h;
    }
    slots
}

/// 当前激活工作区的 Agents 条目（按标签与树序，同一窗格先 lx 后终端 Agent）。
pub fn agent_items<'a>(state: &'a AppState) -> Vec<AgentListItem<'a>> {
    state
        .agent_entries()
        .into_iter()
        .map(|entry| {
            let pane = state.pane_anywhere(entry.pane_id);
            let label = if entry.exited {
                text::AGENT_EXITED_LABEL
            } else {
                pane.and_then(|target| target.agent.as_ref())
                    .map_or_else(|| text::agent_label(entry.kind), text::agent_snapshot_label)
            };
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
            let worktree = pane.and_then(|target| target.agent_display_worktree(entry.kind));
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
                worktree,
            }
        })
        .collect()
}

fn agent_heights(state: &AppState) -> Vec<usize> {
    state
        .agent_entries()
        .into_iter()
        .map(|entry| agent_item_height(entry.has_worktree))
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

/// Agents 列表区域可用视觉行数；分区缺失或折叠时为 None（用于滚动边界计算）。
pub fn agents_list_height(view: &layout::ViewLayout, state: &AppState) -> Option<usize> {
    agents_list_rect(view, state).map(|list| usize::from(list.height))
}

/// Agents 列表滚动条几何；不需要滚动或分区缺失时 None。
pub fn agent_scrollbar(
    view: &layout::ViewLayout,
    state: &AppState,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    let list = agents_list_rect(view, state)?;
    let heights = agent_heights(state);
    agent_scrollbar_for(list, state, &heights)
}

pub(super) fn agent_scrollbar_for(
    list: Rect,
    state: &AppState,
    heights: &[usize],
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    if list.height < 2 || list.width == 0 || heights.is_empty() {
        return None;
    }
    let list_height = usize::from(list.height);
    let max_start = crate::app::update::max_agent_scroll(heights, list_height);
    if max_start == 0 {
        return None;
    }
    let total_rows: usize = heights.iter().sum();
    let max_offset_rows: usize = heights[..max_start].iter().sum();
    let visible_rows = total_rows.saturating_sub(max_offset_rows).max(1);
    let start = state.agent_scroll.min(max_start);
    let offset_rows: usize = heights[..start].iter().sum();
    widgets::scrollbar::layout(list, total_rows, visible_rows, offset_rows)
}

/// Agents 分区按当前列表估算可见条目数；每个未绑定条目占 2 行。
fn agent_visible_items(list: Rect) -> usize {
    (usize::from(list.height) / 2).max(1)
}

/// Agents 实际渲染区（向后兼容 2 行固定高度假设的测试用辅助）。
#[cfg_attr(not(test), allow(dead_code))]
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

/// Agents 列表当前可见完整条目数；分区缺失或折叠时为 None。
pub fn agent_list_rows(view: &layout::ViewLayout, state: &AppState) -> Option<usize> {
    let list = agents_list_rect(view, state)?;
    let heights = agent_heights(state);
    if heights.is_empty() {
        return Some(agent_visible_items(list));
    }
    let slots = visible_agent_slots(&heights, state.agent_scroll, usize::from(list.height));
    Some(slots.len())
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
/// 折叠按钮在分区表头行，不在列表矩形内；空列表与末条下方的不足整条空行都算空白。
pub fn agents_blank_at(view: &layout::ViewLayout, state: &AppState, column: u16, row: u16) -> bool {
    if !agents_section_at(view, state, column, row) {
        return false;
    }
    if agent_scrollbar(view, state).is_some_and(|bar| bar.track.contains((column, row).into())) {
        return false;
    }
    agent_item_index_at(view, state, column, row).is_none()
}

/// Agents 条目槽位命中（含滚动偏移与 2/3 行混排）；滚动条列与底部不足整条的留空行不命中。
pub fn agent_item_index_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<usize> {
    let list = agents_list_rect(view, state)?;
    if !list.contains((column, row).into()) || list.height < 2 {
        return None;
    }
    let heights = agent_heights(state);
    let content_width = match agent_scrollbar_for(list, state, &heights) {
        Some(_) => list.width.saturating_sub(1),
        None => list.width,
    };
    if column >= list.x.saturating_add(content_width) {
        return None;
    }
    let rel_row = row.saturating_sub(list.y);
    let slots = visible_agent_slots(&heights, state.agent_scroll, usize::from(list.height));
    slots.into_iter().find_map(|slot| {
        (rel_row >= slot.y_offset && rel_row < slot.y_offset.saturating_add(slot.height))
            .then_some(slot.index)
    })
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
    if list.width == 0 || list.height < 2 {
        return Vec::new();
    }
    let entries = state.agent_entries();
    let heights: Vec<usize> = entries
        .iter()
        .map(|entry| agent_item_height(entry.has_worktree))
        .collect();
    let content_width = match agent_scrollbar_for(list, state, &heights) {
        Some(_) => list.width.saturating_sub(1),
        None => list.width,
    };
    let icon_w = u16::try_from(text::AGENT_PROMPT_SYNC_ICON.width()).unwrap_or(1);
    if content_width < icon_w {
        return Vec::new();
    }
    let icon_x = list.x.saturating_add(content_width.saturating_sub(icon_w));
    let slots = visible_agent_slots(&heights, state.agent_scroll, usize::from(list.height));
    let mut out = Vec::new();
    for slot in slots {
        let Some(entry) = entries.get(slot.index) else {
            continue;
        };
        let line2_y = list.y.saturating_add(slot.y_offset).saturating_add(1);
        if line2_y >= list.bottom() {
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
            out.push((slot.index, Rect::new(icon_x, line2_y, icon_w, 1)));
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

/// Agents 分区：条目列表（状态圆点 + Agent 名称 + 弱化归属 + 可选 worktree 第 3 行）、空状态与滚动条。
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
    let heights: Vec<usize> = items
        .iter()
        .map(|item| agent_item_height(item.worktree.is_some()))
        .collect();
    let slots = visible_agent_slots(&heights, state.agent_scroll, usize::from(area.height));
    if slots.is_empty() {
        return;
    }
    let scrollbar = agent_scrollbar_for(area, state, &heights);
    let content_height = slots
        .iter()
        .map(|slot| slot.height)
        .fold(0u16, u16::saturating_add)
        .min(area.height);
    let list_area = Rect {
        width: if scrollbar.is_some() {
            area.width.saturating_sub(1)
        } else {
            area.width
        },
        height: content_height,
        ..area
    };
    let start = slots[0].index;
    let end = start + slots.len();
    let list_items = agent_list_items(
        state,
        start,
        &items[start..end],
        usize::from(list_area.width),
    );
    let mut list_state = ListState::default();
    frame.render_stateful_widget(List::new(list_items), list_area, &mut list_state);
    if let Some(scrollbar) = &scrollbar {
        widgets::scrollbar::render(frame, scrollbar);
    }
}

/// Agents 条目：未绑定 worktree 占 2 行（`└─ title`），已绑定占 3 行（`├─ title` + `└─ worktree`）；
/// 悬停整块 2/3 行高亮底色；状态圆点与 worktree 青色保留前景色，不被 hover 覆盖。
fn agent_list_items<'a>(
    state: &'a AppState,
    start_slot: usize,
    items: &[AgentListItem<'a>],
    width: usize,
) -> Vec<ListItem<'a>> {
    let active_tab = state.active_workspace().active_tab;
    let focused = state.active_tab().layout.focus();
    let mut rows = Vec::with_capacity(items.len());
    for (rel, item) in items.iter().enumerate() {
        let slot = start_slot + rel;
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
        let has_worktree = item.worktree.is_some();
        let prefix = if has_worktree {
            text::agent::TREE_BRANCH
        } else {
            text::agent::TREE_LEAF
        };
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

        if let Some(worktree) = item.worktree.as_deref() {
            let wt_prefix = text::agent::TREE_LEAF;
            let wt_label = text::AGENT_WORKTREE_PREFIX;
            let fixed_w = wt_prefix.width() + wt_label.width();
            if width >= fixed_w {
                let wt_text = text::ellipsize_width(worktree, width.saturating_sub(fixed_w));
                let wt_padding = width.saturating_sub(fixed_w + wt_text.width());
                lines.push(Line::from(vec![
                    Span::styled(wt_prefix, style::muted().patch(highlight)),
                    Span::styled(wt_label, style::muted().patch(highlight)),
                    Span::styled(wt_text, highlight.patch(style::workspace_worktree())),
                    Span::styled(" ".repeat(wt_padding), Style::default().patch(highlight)),
                ]));
            } else {
                let fallback = format!("{wt_label}{worktree}");
                let wt_text =
                    text::ellipsize_width(&fallback, width.saturating_sub(wt_prefix.width()));
                let wt_padding = width.saturating_sub(wt_prefix.width() + wt_text.width());
                lines.push(Line::from(vec![
                    Span::styled(wt_prefix, style::muted().patch(highlight)),
                    Span::styled(wt_text, highlight.patch(style::workspace_worktree())),
                    Span::styled(" ".repeat(wt_padding), Style::default().patch(highlight)),
                ]));
            }
        }

        rows.push(ListItem::new(lines).style(highlight));
    }
    rows
}
