//! 右侧统一容器：外框 + 顶边框标签页 + 底边框身份标签，按 `right_tab` 分发面板体。

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::Block;
use unicode_width::UnicodeWidthStr;

use crate::app::state::{AppState, RightTab, Workspace, WorkspaceIdentity};

use self::prompt::frame;
use super::controls::{PANEL_BUTTON_MARGIN, PANEL_BUTTON_WIDTH, render_collapsed_strip};
use super::{layout, style, text, widgets};

pub mod docs;
pub mod files;
pub mod geometry;
pub mod prompt;
pub(crate) mod todo;
mod web;

/// tab 文案左右内边距（列）。
const TAB_PAD: u16 = 1;

/// tab 文案（用户可见文案统一收敛在 `ui::text`）。
fn tab_label(tab: RightTab) -> &'static str {
    match tab {
        RightTab::Prompt => text::RIGHT_TAB_PROMPT_LABEL,
        RightTab::Docs => text::RIGHT_TAB_DOCS_LABEL,
        RightTab::Todo => text::RIGHT_TAB_TODO_LABEL,
        RightTab::Web => text::RIGHT_TAB_WEB_LABEL,
        RightTab::Files => text::files::RIGHT_TAB_FILES_LABEL,
    }
}

/// 右栏全部 5 个 Tab 的固定顺序（与顶边框渲染、水平滚动、命中与 Tooltip 共用单一真源）。
pub const ALL_RIGHT_TABS: [RightTab; 5] = [
    RightTab::Prompt,
    RightTab::Docs,
    RightTab::Todo,
    RightTab::Web,
    RightTab::Files,
];

/// 窄宽溢出时的左右滚动按钮文案（各占 3 列）。
pub const SCROLL_LEFT_LABEL: &str = "[<]";
pub const SCROLL_RIGHT_LABEL: &str = "[>]";
const SCROLL_BTN_WIDTH: u16 = 3;

/// 右栏顶边框 Tab 布局结果（渲染、鼠标命中、悬停与 Tooltip 共用单一真源）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RightTabBarLayout {
    pub tabs: Vec<(RightTab, Rect)>,
    pub scroll_left: Option<Rect>,
    pub scroll_right: Option<Rect>,
    pub effective_scroll: usize,
    pub max_scroll: usize,
}

/// 顶边框 Tab 栏点击命中结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightTabHit {
    Tab(RightTab),
    ScrollLeft,
    ScrollRight,
}

fn tab_width(tab: RightTab) -> u16 {
    u16::try_from(UnicodeWidthStr::width(tab_label(tab)))
        .unwrap_or(u16::MAX)
        .saturating_add(TAB_PAD.saturating_mul(2))
}

/// 从 `start` 起在 `budget` 列宽内最多能放下的连续 Tab 结束下标（半开区间）。
fn fit_tabs_end(start: usize, budget: u16) -> usize {
    let mut used = 0u16;
    let mut end = start;
    for tab in ALL_RIGHT_TABS.iter().skip(start) {
        let w = tab_width(*tab);
        let sep = if end > start { 1 } else { 0 };
        let next = used.saturating_add(sep).saturating_add(w);
        if next > budget {
            break;
        }
        used = next;
        end += 1;
    }
    end
}

/// 计算右栏顶边框 Tab 栏完整几何：
/// - 宽裕时完整排列全部 5 个 Tab，无滚动按钮（与旧布局逐格一致）；
/// - 溢出时启用 `[<]` / `[>]` 滚动按钮并按 `scroll` 滑动窗口，确保尾部 `Files` 永远可达；
/// - 极窄连 `[<]` + 激活 Tab + `[>]` 都放不下时降级仅显示当前 `active` Tab，零重叠、零 panic。
pub fn tab_bar_layout(panel: Rect, active: RightTab, scroll: usize) -> RightTabBarLayout {
    let Some(row) = self::geometry::border_rect(panel) else {
        return RightTabBarLayout::default();
    };
    if panel.height <= 2 {
        return RightTabBarLayout::default();
    }
    let inner_start = row.x.saturating_add(1);
    // 右角前留 1 列 `─` + 右角 `┐`（共 2 列），与既有顶边框留白口径一致。
    let inner_end = row.right().saturating_sub(2);
    let inner_budget = inner_end.saturating_sub(inner_start);
    if inner_budget == 0 {
        return RightTabBarLayout::default();
    }

    let total_width: u16 = ALL_RIGHT_TABS
        .iter()
        .enumerate()
        .fold(0u16, |acc, (idx, tab)| {
            acc.saturating_add(if idx > 0 { 1 } else { 0 })
                .saturating_add(tab_width(*tab))
        });

    // 分支 A：5 个 Tab 全部放得下，无滚动按钮。
    if total_width <= inner_budget {
        let mut tabs = Vec::with_capacity(ALL_RIGHT_TABS.len());
        let mut x = inner_start;
        for tab in ALL_RIGHT_TABS {
            let w = tab_width(tab);
            tabs.push((tab, Rect::new(x, row.y, w, 1)));
            x = x.saturating_add(w).saturating_add(1);
        }
        return RightTabBarLayout {
            tabs,
            scroll_left: None,
            scroll_right: None,
            effective_scroll: 0,
            max_scroll: 0,
        };
    }

    // 分支 B：溢出 -> 尝试放 `[<]` + 窗口 Tab + `[>]`（Tab 自带左右 1 列留白，紧邻按钮即有 1 列视觉间距；
    // 右角前恒保留 1 列 `─` + `┐`）。
    let left_rect = Rect::new(inner_start, row.y, SCROLL_BTN_WIDTH, 1);
    let right_x = row.right().saturating_sub(2 + SCROLL_BTN_WIDTH);
    let right_rect = Rect::new(right_x, row.y, SCROLL_BTN_WIDTH, 1);
    let tabs_start = left_rect.right();
    let tabs_end = right_rect.x;
    let tabs_budget = tabs_end.saturating_sub(tabs_start);
    let min_single = ALL_RIGHT_TABS
        .iter()
        .map(|t| tab_width(*t))
        .max()
        .unwrap_or(0);

    if right_rect.x <= left_rect.right() || tabs_budget < min_single {
        // 极窄降级：能完整放下当前激活 Tab 时仅显示它；连单个完整 Tab 都放不下则不画任何 Tab。
        let active_w = tab_width(active);
        if active_w > inner_budget {
            return RightTabBarLayout::default();
        }
        return RightTabBarLayout {
            tabs: vec![(active, Rect::new(inner_start, row.y, active_w, 1))],
            scroll_left: None,
            scroll_right: None,
            effective_scroll: 0,
            max_scroll: 0,
        };
    }

    let mut max_scroll = ALL_RIGHT_TABS.len().saturating_sub(1);
    for candidate in 0..ALL_RIGHT_TABS.len() {
        if fit_tabs_end(candidate, tabs_budget) >= ALL_RIGHT_TABS.len() {
            max_scroll = candidate;
            break;
        }
    }
    let effective_scroll = scroll.min(max_scroll);
    let end = fit_tabs_end(effective_scroll, tabs_budget)
        .max(effective_scroll + 1)
        .min(ALL_RIGHT_TABS.len());

    let mut tabs = Vec::with_capacity(end.saturating_sub(effective_scroll));
    let mut x = tabs_start;
    for &tab in &ALL_RIGHT_TABS[effective_scroll..end] {
        let w = tab_width(tab).min(tabs_end.saturating_sub(x));
        if w == 0 {
            break;
        }
        tabs.push((tab, Rect::new(x, row.y, w, 1)));
        x = x.saturating_add(w).saturating_add(1);
    }

    RightTabBarLayout {
        tabs,
        scroll_left: Some(left_rect),
        scroll_right: Some(right_rect),
        effective_scroll,
        max_scroll,
    }
}

/// 计算将 `active` 揭示到可见窗口内所需的滚动偏移（若已可见则保持当前偏移）。
pub fn reveal_scroll_for(panel: Rect, active: RightTab, current_scroll: usize) -> usize {
    let layout = tab_bar_layout(panel, active, current_scroll);
    if layout.max_scroll == 0 || layout.tabs.iter().any(|(tab, _)| *tab == active) {
        return layout.effective_scroll;
    }
    let Some(active_idx) = ALL_RIGHT_TABS.iter().position(|t| *t == active) else {
        return layout.effective_scroll;
    };
    if active_idx < layout.effective_scroll {
        return active_idx.min(layout.max_scroll);
    }
    for candidate in 0..=layout.max_scroll {
        let probe = tab_bar_layout(panel, active, candidate);
        if probe.tabs.iter().any(|(tab, _)| *tab == active) {
            return candidate;
        }
    }
    active_idx.min(layout.max_scroll)
}

/// 携带激活页与滚动偏移的 Tab 矩形列表。
pub fn tab_rects_for(panel: Rect, active: RightTab, scroll: usize) -> Vec<(RightTab, Rect)> {
    tab_bar_layout(panel, active, scroll).tabs
}

/// 兼容默认包装：按 `Prompt` + `scroll = 0` 返回当前可见 Tab 矩形。
pub fn tab_rects(panel: Rect) -> Vec<(RightTab, Rect)> {
    tab_rects_for(panel, RightTab::Prompt, 0)
}

/// 顶边框命中测试（支持 Tab 与 `[<]`/`[>]` 滚动按钮）。
pub fn tab_hit(
    panel: Rect,
    active: RightTab,
    scroll: usize,
    column: u16,
    row: u16,
) -> Option<RightTabHit> {
    let layout = tab_bar_layout(panel, active, scroll);
    if layout
        .scroll_left
        .is_some_and(|rect| rect.contains((column, row).into()))
    {
        return Some(RightTabHit::ScrollLeft);
    }
    if layout
        .scroll_right
        .is_some_and(|rect| rect.contains((column, row).into()))
    {
        return Some(RightTabHit::ScrollRight);
    }
    layout.tabs.into_iter().find_map(|(tab, rect)| {
        rect.contains((column, row).into())
            .then_some(RightTabHit::Tab(tab))
    })
}

/// 携带状态命中 tab；未命中或落在滚动按钮上返回 None。
pub fn tab_at_scrolled(
    panel: Rect,
    active: RightTab,
    scroll: usize,
    column: u16,
    row: u16,
) -> Option<RightTab> {
    match tab_hit(panel, active, scroll, column, row) {
        Some(RightTabHit::Tab(tab)) => Some(tab),
        _ => None,
    }
}

/// 命中 tab（默认 `scroll = 0` 兼容包装）；未命中返回 None。
pub fn tab_at(panel: Rect, column: u16, row: u16) -> Option<RightTab> {
    tab_at_scrolled(panel, RightTab::Prompt, 0, column, row)
}

/// 坐标是否落在容器顶边框行（tab 之外的空白同样属于容器控件区，点击须吞掉）。
pub fn tab_row_at(panel: Rect, column: u16, row: u16) -> bool {
    self::geometry::border_rect(panel)
        .is_some_and(|row_rect| row_rect.contains((column, row).into()))
}

/// 右侧统一容器渲染入口。返回聚焦面板的硬件光标位置。
pub(crate) fn render(
    frame: &mut Frame<'_>,
    view: &layout::ViewLayout,
    state: &AppState,
    cache: &mut super::RenderCache,
) -> Option<(u16, u16)> {
    let area = view.right_panel;
    if area.width == 0 || area.height == 0 {
        return None;
    }
    if state.prompt_collapsed && !view.compact {
        render_collapsed_strip(frame, area, false);
        return None;
    }
    // 容器聚不聚焦只看单一焦点源：主区持焦点时右栏一律 muted，反之亦然。
    let focused = match state.right_tab {
        RightTab::Prompt => state.prompt_focused(),
        RightTab::Docs => state.docs_focused(),
        RightTab::Todo => state.todo_focused(),
        RightTab::Web => state.web_focused(),
        RightTab::Files => state.files_focused(),
    };
    let border = Block::bordered().border_style(style::border(focused));
    let inner = border.inner(area);
    frame.render_widget(border, area);
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    paint_tabs_scrolled(
        frame.buffer_mut(),
        area,
        state.right_tab,
        state.right_tab_hover,
        state.right_tab_scroll,
    );
    render_bottom(frame, area, view.compact, state);
    match state.right_tab {
        // Prompt 体：功能按钮行 + 标题行 + 正文/树 + 滚动条 + 硬件光标
        RightTab::Prompt => frame::render_body(frame, area, state),
        // Docs：工具栏 + 标题行 + 树视图或实时 Markdown 编辑视图 + 滚动条 + 硬件光标
        RightTab::Docs => docs::render_body(frame, area, state),
        // Todo：工具栏按钮 + 三态列表 + 行内编辑 + 滚动条
        RightTab::Todo => todo::render(frame, area, state),
        // Web：复用 lx 纯 Web 对话页面 + 硬件光标
        RightTab::Web => web::render(frame, area, state, cache),
        // Files：本地与远端磁盘浏览器 + 64 KiB 只读预览
        RightTab::Files => files::render(frame, area, state),
    }
}

/// 相邻 tab 之间的竖线分隔符。
const TAB_SEPARATOR: &str = "│";

/// 绘制顶边框 tab：激活 [`style::right_tab_active`]（深青蓝实心块）、
/// 悬停未激活 [`style::right_tab_hover`]、其余 `muted`。
///
/// 不复用顶部标签栏的 `selected_item`（青底黑字）：同一屏两处同款高亮会分不清
/// 哪个是当前工作区标签、哪个是当前右侧面板。
///
/// 相邻可见 tab 之间绘制 1 列 `│`（边框暗灰色），不再保留横线 `─`；仅剩单个 tab 时不画尾部 `│`。
///
/// 每格先 `Style::reset()` 再套 token：`muted()` 不带前景，直接叠加会继承聚焦边框的
/// `accent()`（Cyan 加粗），非激活 tab 看起来也在发亮。
pub fn paint_tabs(buf: &mut Buffer, panel: Rect, active: RightTab, hover: Option<RightTab>) {
    paint_tabs_scrolled(buf, panel, active, hover, 0);
}

/// 绘制顶边框 tab（含窄宽水平滚动 `[<]` / `[>]` 按钮）。
pub fn paint_tabs_scrolled(
    buf: &mut Buffer,
    panel: Rect,
    active: RightTab,
    hover: Option<RightTab>,
    scroll: usize,
) {
    let layout = tab_bar_layout(panel, active, scroll);
    if let Some(left) = layout.scroll_left {
        let left_style = if layout.effective_scroll > 0 {
            style::accent()
        } else {
            style::muted()
        };
        buf.set_style(left, Style::reset());
        buf.set_stringn(
            left.x,
            left.y,
            SCROLL_LEFT_LABEL,
            usize::from(left.width),
            left_style,
        );
    }
    for (tab, rect) in &layout.tabs {
        let tab_style = if *tab == active {
            style::right_tab_active()
        } else if hover == Some(*tab) {
            style::right_tab_hover()
        } else {
            style::muted()
        };
        let label = tab_label(*tab);
        let text = format!(" {label} ");
        buf.set_style(*rect, Style::reset());
        buf.set_stringn(rect.x, rect.y, &text, usize::from(rect.width), tab_style);
    }
    for pair in layout.tabs.windows(2) {
        let sep_x = pair[0].1.right();
        let y = pair[0].1.y;
        if let Some(cell) = buf.cell_mut((sep_x, y)) {
            cell.reset();
            cell.set_symbol(TAB_SEPARATOR);
            cell.set_style(style::border(false));
        }
    }
    if let Some(right) = layout.scroll_right {
        let right_style = if layout.effective_scroll < layout.max_scroll {
            style::accent()
        } else {
            style::muted()
        };
        buf.set_style(right, Style::reset());
        buf.set_stringn(
            right.x,
            right.y,
            SCROLL_RIGHT_LABEL,
            usize::from(right.width),
            right_style,
        );
    }
}

/// 显示中 prompt 所属工作区的身份标签：与 lx 窗格顶边框同一份数据与格式，
/// 只读，忽略 `prompt_root`（子目录绑定不改变身份）。
fn prompt_identity(state: &AppState) -> Option<WorkspaceIdentity> {
    state
        .workspaces
        .get(state.prompt_workspace())
        .map(Workspace::identity)
}

/// 容器底边框：Prompt 下显示当前 Prompt 所属工作区身份标签，Todo 下显示当前 Todo 作用域
/// （`Global`、打开工作区完整身份标签或历史工作区 `name (closed)`），桌面态右侧保留钉住与折叠按钮。
fn render_bottom(frame: &mut Frame<'_>, area: Rect, compact: bool, state: &AppState) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let row = area.bottom().saturating_sub(1);
    let start = widgets::border_text::left_padded_start(area.x);
    let end = if compact {
        if matches!(state.right_tab, RightTab::Prompt | RightTab::Todo) {
            super::controls::prompt_pin_button_in(area, state.prompt_pinned.is_some(), true).map_or(
                area.right()
                    .saturating_sub(1 + widgets::border_text::EDGE_DASHES),
                |pin| pin.x.saturating_sub(1),
            )
        } else {
            area.right()
                .saturating_sub(1 + widgets::border_text::EDGE_DASHES)
        }
    } else if matches!(
        state.right_tab,
        RightTab::Docs | RightTab::Web | RightTab::Files
    ) {
        area.right()
            .saturating_sub(PANEL_BUTTON_WIDTH + PANEL_BUTTON_MARGIN + 1)
    } else {
        super::controls::prompt_pin_button(area, state.prompt_pinned.is_some()).map_or(
            area.right()
                .saturating_sub(PANEL_BUTTON_WIDTH + PANEL_BUTTON_MARGIN + 1),
            |pin| pin.x.saturating_sub(1),
        )
    };
    let avail = usize::from(
        end.saturating_sub(start)
            .saturating_sub(widgets::border_text::TEXT_PAD * 2),
    );
    if avail == 0 {
        return;
    }
    if state.right_tab == RightTab::Docs {
        if avail >= 2 {
            let label = text::ellipsize_middle(text::TODO_SCOPE_GLOBAL, avail);
            widgets::border_text::paint_left_spans(
                frame.buffer_mut(),
                start,
                row,
                end,
                &[(label.as_str(), style::border_label_value())],
            );
        }
        return;
    }
    if state.right_tab == RightTab::Todo {
        render_todo_bottom(frame.buffer_mut(), start, row, end, avail, state);
        return;
    }
    if state.right_tab == RightTab::Files {
        if avail >= 2 {
            let (label, st) = match &state.files_panel.scope {
                crate::app::files::FilesScope::Local => (
                    text::ellipsize_middle(text::files::FILES_SCOPE_LOCAL, avail),
                    style::border_label_value(),
                ),
                crate::app::files::FilesScope::Remote { display_target, .. } => (
                    text::ellipsize_middle(
                        &format!("{} {display_target}", text::WORKSPACE_REMOTE_ICON),
                        avail,
                    ),
                    style::workspace_remote(),
                ),
            };
            widgets::border_text::paint_left_spans(
                frame.buffer_mut(),
                start,
                row,
                end,
                &[(label.as_str(), st)],
            );
        }
        return;
    }
    let identity = if state.right_tab == RightTab::Web {
        state
            .workspaces
            .get(state.active_workspace)
            .map(Workspace::identity)
    } else {
        prompt_identity(state)
    };
    let Some(identity) = identity else {
        return;
    };
    paint_identity_spans(frame.buffer_mut(), start, row, end, avail, &identity);
}

fn paint_identity_spans(
    buf: &mut Buffer,
    start: u16,
    row: u16,
    end: u16,
    avail: usize,
    identity: &WorkspaceIdentity,
) {
    let Some(spans) = text::workspace_identity_spans(identity, avail) else {
        return;
    };
    let styled: Vec<(&str, Style)> = spans
        .iter()
        .map(|span| {
            let span_style = if span.emphasis {
                style::border_label_prefix()
            } else {
                style::border_label_value()
            };
            (span.text.as_str(), span_style)
        })
        .collect();
    widgets::border_text::paint_left_spans(buf, start, row, end, &styled);
}

fn render_todo_bottom(
    buf: &mut Buffer,
    start: u16,
    row: u16,
    end: u16,
    avail: usize,
    state: &AppState,
) {
    use crate::app::state::todo::TodoScope;

    match state.todo.active_scope() {
        TodoScope::Global => {
            if avail < 2 {
                return;
            }
            let label = text::ellipsize_middle(text::TODO_SCOPE_GLOBAL, avail);
            widgets::border_text::paint_left_spans(
                buf,
                start,
                row,
                end,
                &[(label.as_str(), style::border_label_value())],
            );
        }
        TodoScope::Workspace(path) => {
            if let Some(identity) = todo_open_workspace_identity(state, path) {
                paint_identity_spans(buf, start, row, end, avail, &identity);
                return;
            }
            if avail < 2 {
                return;
            }
            let label =
                crate::app::update::todo_scope_label(state, &TodoScope::Workspace(path.clone()));
            let closed_tag = text::TODO_SCOPE_CLOSED_TAG;
            let closed_w = UnicodeWidthStr::width(closed_tag);
            if UnicodeWidthStr::width(label.as_str()).saturating_add(closed_w) <= avail {
                widgets::border_text::paint_left_spans(
                    buf,
                    start,
                    row,
                    end,
                    &[
                        (label.as_str(), style::border_label_prefix()),
                        (closed_tag, style::border_label_value()),
                    ],
                );
            } else if avail > closed_w.saturating_add(2) {
                let clipped = text::ellipsize_middle(&label, avail - closed_w);
                widgets::border_text::paint_left_spans(
                    buf,
                    start,
                    row,
                    end,
                    &[
                        (clipped.as_str(), style::border_label_prefix()),
                        (closed_tag, style::border_label_value()),
                    ],
                );
            } else {
                let clipped = text::ellipsize_middle(&label, avail);
                widgets::border_text::paint_left_spans(
                    buf,
                    start,
                    row,
                    end,
                    &[(clipped.as_str(), style::border_label_prefix())],
                );
            }
        }
    }
}

fn todo_open_workspace_identity(
    state: &AppState,
    path: &std::path::Path,
) -> Option<WorkspaceIdentity> {
    let primary = state.workspaces.iter().find(|ws| {
        ws.repo_key() == Some(path) && !ws.git.as_ref().is_some_and(|git| git.is_linked)
    });
    let matched = state
        .workspaces
        .get(state.prompt_workspace())
        .filter(|ws| ws.repo_key() == Some(path))
        .or(primary)
        .or_else(|| {
            state
                .workspaces
                .iter()
                .find(|ws| ws.repo_key() == Some(path))
        })?;
    let mut identity = matched.identity();
    let name_source = if !matched.git.as_ref().is_some_and(|git| git.is_linked) {
        matched
    } else {
        primary.unwrap_or(matched)
    };
    if !name_source.git.as_ref().is_some_and(|git| git.is_linked)
        && name_source.name_is_manual
        && !name_source.name.trim().is_empty()
    {
        identity.project = name_source.name.clone();
    }
    Some(identity)
}

#[cfg(test)]
mod tests;
