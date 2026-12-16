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
pub mod preview;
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
        RightTab::Preview => text::RIGHT_TAB_PREVIEW_LABEL,
        RightTab::Web => text::RIGHT_TAB_WEB_LABEL,
        RightTab::Files => text::files::RIGHT_TAB_FILES_LABEL,
    }
}

/// 检查当前激活 `lx` 窗格是否有待作答的 Preview 轮次（用于顶栏琥珀 `?` 徽标）。
pub fn preview_has_pending(state: &AppState) -> bool {
    state
        .active_pane()
        .is_some_and(|p| p.is_lx_host() && p.lx.preview.has_pending())
}

/// 容器顶边框上的 tab 矩形：紧贴左角 `┌` 起排（`row.x + 1`），tab 间留 1 列 `│` 分隔，放不下的尾部 tab 丢弃。
///
/// 宽度按**显示列**（`UnicodeWidthStr::width`）算，不按字符数：换成中文文案
/// （`待办`）时两者不等，按字符数算会让矩形比文字窄、`set_stringn` 把宽字符整个丢掉。
///
/// 内框为空（高 ≤ 2）时返回空：`render` 此时在 `paint_tabs` 之前就返回了，
/// 一个 tab 也没画；这里若仍给出矩形，就会出现"看不见却能点"的 tab。
pub fn tab_rects(panel: Rect) -> Vec<(RightTab, Rect)> {
    let Some(row) = self::geometry::border_rect(panel) else {
        return Vec::new();
    };
    if panel.height <= 2 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut x = row.x.saturating_add(1);
    for tab in [
        RightTab::Prompt,
        RightTab::Docs,
        RightTab::Todo,
        RightTab::Preview,
        RightTab::Web,
        RightTab::Files,
    ] {
        let width = u16::try_from(UnicodeWidthStr::width(tab_label(tab)))
            .unwrap_or(u16::MAX)
            .saturating_add(TAB_PAD.saturating_mul(2));
        // 右角前必须留 1 列 `─`：只判"不压住 `╮`"会让 tab 紧贴圆角。
        if x.saturating_add(width) >= row.right().saturating_sub(1) {
            break; // 尾部丢弃：宁可少一个 tab，也不画半个宽字符/贴住圆角
        }
        out.push((tab, Rect::new(x, row.y, width, 1)));
        x = x.saturating_add(width).saturating_add(1); // 1 列为 tab 间的 `│`
    }
    out
}

/// 命中 tab；未命中返回 None。
pub fn tab_at(panel: Rect, column: u16, row: u16) -> Option<RightTab> {
    tab_rects(panel)
        .into_iter()
        .find_map(|(tab, rect)| rect.contains((column, row).into()).then_some(tab))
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
        RightTab::Preview => state.preview_focused(),
        RightTab::Web => state.web_focused(),
        RightTab::Files => state.files_focused(),
    };
    let border = Block::bordered().border_style(style::border(focused));
    let inner = border.inner(area);
    frame.render_widget(border, area);
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    paint_tabs_with_badge(
        frame.buffer_mut(),
        area,
        state.right_tab,
        state.right_tab_hover,
        preview_has_pending(state),
    );
    render_bottom(frame, area, view.compact, state);
    match state.right_tab {
        // Prompt 体：功能按钮行 + 标题行 + 正文/树 + 滚动条 + 硬件光标
        RightTab::Prompt => frame::render_body(frame, area, state),
        // Docs：工具栏 + 标题行 + 树视图或实时 Markdown 编辑视图 + 滚动条 + 硬件光标
        RightTab::Docs => docs::render_body(frame, area, state),
        // Todo：工具栏按钮 + 三态列表 + 行内编辑 + 滚动条
        RightTab::Todo => todo::render(frame, area, state),
        // Preview：绑定当前 lx 会话的格式化交互预览（首期 grill-me）
        RightTab::Preview => preview::render(frame, area, state),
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
    paint_tabs_with_badge(buf, panel, active, hover, false);
}

/// 绘制顶边框 tab，并在 `preview_pending` 时为 `Preview` 标签右侧内嵌深琥珀 `?` 徽标。
pub fn paint_tabs_with_badge(
    buf: &mut Buffer,
    panel: Rect,
    active: RightTab,
    hover: Option<RightTab>,
    preview_pending: bool,
) {
    let rects = tab_rects(panel);
    for (tab, rect) in &rects {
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
        if *tab == RightTab::Preview && preview_pending && rect.width >= 2 {
            let qx = rect.right().saturating_sub(1);
            if let Some(cell) = buf.cell_mut((qx, rect.y)) {
                cell.set_symbol("?");
                cell.set_style(
                    tab_style
                        .fg(ratatui::style::Color::Indexed(166))
                        .add_modifier(ratatui::style::Modifier::BOLD),
                );
            }
        }
    }
    for pair in rects.windows(2) {
        let sep_x = pair[0].1.right();
        let y = pair[0].1.y;
        if let Some(cell) = buf.cell_mut((sep_x, y)) {
            cell.reset();
            cell.set_symbol(TAB_SEPARATOR);
            cell.set_style(style::border(false));
        }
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
        area.right()
            .saturating_sub(1 + widgets::border_text::EDGE_DASHES)
    } else if matches!(
        state.right_tab,
        RightTab::Docs | RightTab::Preview | RightTab::Web | RightTab::Files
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
    let identity = if matches!(state.right_tab, RightTab::Preview | RightTab::Web) {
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
