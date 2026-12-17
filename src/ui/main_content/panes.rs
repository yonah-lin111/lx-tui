//! 主区窗格平铺渲染：边框、标题与 Agent 实时工作目录。
//!
//! 工作区窗格恒为终端；`lx` 对话只在独立单窗口模式由 `ui::standalone` 全屏渲染。

use std::path::Path;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::Block;
use unicode_width::UnicodeWidthStr;

use crate::app::state::{AppState, Pane, PaneKind, PaneRemoteStatus};
use crate::detect::AgentKind;
use crate::tiling::PaneId;
use crate::ui::{main_content, style, text, widgets};

/// 窗格左上角边框标题的最大显示列数。
const MAX_PANE_TITLE_WIDTH: usize = 36;
/// 窗格右上角路径的最大显示列数（防止超长路径吞掉顶边框留白横线）。
const MAX_PATH_WIDTH: usize = 36;
/// 右侧路径显示前为左侧标题预留的最小显示列数。
const MIN_TITLE_WIDTH_WITH_PATH: usize = 12;
/// 右侧路径在窄窗格下的最小可读列数（如 `~/…/a` 占 5 列；`MIN_PATH_WIDTH = 6` 可完整容纳 `~/…/p…`）；低于此值隐藏路径优先保标题。
const MIN_PATH_WIDTH: usize = 6;
/// 左右同时超宽时，右侧路径优先争取的目标宽度（超出时经 `compact_path_middle` 折叠省略）。
const PREFERRED_PATH_WIDTH: usize = 28;

/// 主区域：BSP 平铺窗格；矩形由调用方按当前几何计算，与命中测试共用。
///
/// 返回聚焦终端窗格的光标绝对坐标：终端把 IME 预输入绘制在硬件光标处，需与仿真光标同步。
pub(crate) fn render_panes(
    frame: &mut Frame<'_>,
    pane_rects: &[(PaneId, Rect)],
    state: &AppState,
) -> Option<(u16, u16)> {
    let tab = state.active_tab();
    let focus = tab.layout.focus();
    let workspace_cwd = state.active_workspace().cwd.as_deref();
    let mut cursor = None;
    for (id, rect) in pane_rects {
        if rect.width == 0 || rect.height == 0 {
            continue;
        }
        let Some(pane) = tab.pane(*id) else {
            continue;
        };
        // prompt 持有键盘焦点时窗格让出焦点表现，避免双焦点指示。
        let focused = *id == focus && state.panes_focused();
        let mut title = pane_display_title(*id, pane);
        if pane.exited {
            title.push_str(" (exited)");
        }
        let block = Block::bordered().border_style(style::border(focused));
        let inner = block.inner(*rect);
        frame.render_widget(block, *rect);
        let hide_local_path =
            pane.has_remote_state() || state.pane_belongs_to_remote_workspace(*id);
        let remote_cwd = (pane.kind == PaneKind::Terminal)
            .then(|| pane.remote_cwd())
            .flatten();
        let display_cwd = (pane.kind == PaneKind::Terminal && !hide_local_path)
            .then(|| pane_agent_path(pane, workspace_cwd))
            .flatten();
        let abbreviated_path = if let Some(remote_path) = remote_cwd {
            Some(remote_path.to_string())
        } else {
            display_cwd.map(crate::chat::tools::cwd::abbreviate_home)
        };
        let raw_path_w = abbreviated_path
            .as_deref()
            .map_or(0, UnicodeWidthStr::width);
        let available = max_title_width(*rect);
        let (title_budget, path_budget) = top_border_budgets(available, title.width(), raw_path_w);
        let displayed_title_total = if title_budget == 0 {
            0
        } else {
            let clipped = text::truncate_to_width(&title, title_budget);
            let limit_x = rect
                .right()
                .saturating_sub(1 + widgets::border_text::EDGE_DASHES);
            if pane.has_remote_state()
                && let Some(rest) = clipped.strip_prefix(text::PANE_REMOTE_PREFIX)
            {
                let (prefix_style, rest_style) = match pane.remote.as_ref().map(|r| &r.status) {
                    Some(PaneRemoteStatus::Connected) => (style::accent(), style::border_title()),
                    Some(PaneRemoteStatus::Connecting { .. }) => {
                        (style::agent_warn(), style::muted_on_border())
                    }
                    Some(PaneRemoteStatus::Disconnected { .. }) | None => {
                        (style::agent_fail(), style::muted_on_border())
                    }
                };
                widgets::border_text::paint_left_spans(
                    frame.buffer_mut(),
                    widgets::border_text::left_padded_start(rect.x),
                    rect.y,
                    limit_x,
                    &[(text::PANE_REMOTE_PREFIX, prefix_style), (rest, rest_style)],
                )
            } else {
                widgets::border_text::paint_left_spans(
                    frame.buffer_mut(),
                    widgets::border_text::left_padded_start(rect.x),
                    rect.y,
                    limit_x,
                    &[(clipped.as_str(), style::border_title())],
                )
            }
        };
        if let Some(abbr) = abbreviated_path.as_deref()
            && path_budget > 0
        {
            let clipped_path = text::compact_path_middle(abbr, path_budget);
            let path_style = if let Some(cwd) = display_cwd
                && is_path_switched(cwd, workspace_cwd)
            {
                style::lx_cwd_switched()
            } else {
                style::border_label_value()
            };
            render_border_right_label(
                frame,
                *rect,
                displayed_title_total,
                &[(clipped_path.as_str(), path_style)],
            );
        }
        if inner.width == 0 || inner.height == 0 {
            continue;
        }
        match pane.kind {
            PaneKind::Terminal => {
                if let Some((row, col)) =
                    main_content::render(inner, frame.buffer_mut(), pane, focused)
                {
                    cursor = Some((inner.x + col, inner.y + row));
                }
                if let Some(scrollbar) = main_content::scrollbar(inner, pane) {
                    widgets::scrollbar::render(frame, &scrollbar);
                }
            }
            PaneKind::Placeholder => {}
        }
    }
    cursor
}

/// 计算窗格顶边框的 `(title_budget, right_path_budget)`：
/// - 空间充足：左右均在各自上限内显示（标题上限 36，路径上限 36，保留中间呼吸线 `─`）；
/// - 左右同时超宽：标题保底 12 列，路径优先争取最多 28 列，余量归标题，路径超预算走 `compact_path_middle`；
/// - 极端窄宽（`available < min_title + 1 + MIN_PATH_WIDTH`）：隐藏右侧路径，全部预算归标题。
fn top_border_budgets(available: usize, raw_title_w: usize, raw_path_w: usize) -> (usize, usize) {
    let title_cap = raw_title_w.min(MAX_PANE_TITLE_WIDTH);
    let path_cap = raw_path_w.min(MAX_PATH_WIDTH);
    if path_cap == 0 {
        return (title_cap.min(available), 0);
    }
    // 1 列为左右文字之间强制保留的 `─` 间隔。
    if title_cap + 1 + path_cap <= available {
        return (title_cap, path_cap);
    }
    let min_title = title_cap.min(MIN_TITLE_WIDTH_WITH_PATH);
    if available < min_title + 1 + MIN_PATH_WIDTH {
        return (title_cap.min(available), 0);
    }
    let desired_path = path_cap.min(PREFERRED_PATH_WIDTH);
    let max_title_with_desired = available.saturating_sub(1 + desired_path);
    let title_budget = title_cap.min(max_title_with_desired.max(min_title));
    let path_budget = available.saturating_sub(title_budget + 1).min(path_cap);
    if path_budget < MIN_PATH_WIDTH {
        (title_cap.min(available), 0)
    } else {
        (title_budget, path_budget)
    }
}

/// 抽取 Agent 窗格应显示在顶边框右上角的工作目录路径（普通 shell 窗格返回 None）。
fn pane_agent_path<'a>(pane: &'a Pane, workspace_cwd: Option<&'a Path>) -> Option<&'a Path> {
    let agent = pane.agent.as_ref()?;
    if agent.kind == AgentKind::Lx {
        pane.terminal
            .lx_cwd()
            .or(pane.cwd.as_deref())
            .or(workspace_cwd)
    } else {
        pane.cwd.as_deref().or(workspace_cwd)
    }
}

/// 纯内存比较当前路径是否已切离工作区启动目录（渲染层禁止磁盘 IO）。
fn is_path_switched(display_cwd: &Path, workspace_cwd: Option<&Path>) -> bool {
    workspace_cwd.is_some_and(|ws| !crate::platform::sandbox::roots::paths_equal(display_cwd, ws))
}

/// 窗格顶边框标题内文的最大显示列数（紧凑格式：仅扣除左右角）。
fn max_title_width(rect: Rect) -> usize {
    widgets::border_text::max_left_content_width(rect.width)
}

/// 在窗格顶边框右侧绘制一段带样式文本（`─<spans>┐`）；空间不足或会覆盖左侧标题时省略。
fn render_border_right_label(
    frame: &mut Frame<'_>,
    rect: Rect,
    displayed_title_total: u16,
    spans: &[(&str, Style)],
) {
    let Some(end_x) = rect
        .right()
        .checked_sub(1 + widgets::border_text::EDGE_DASHES)
    else {
        return;
    };
    // 左侧标题 `┌{title}` 与右侧标记之间至少留 1 列 `─`，避免紧贴或覆盖左侧标题。
    let left_start = widgets::border_text::left_padded_start(rect.x);
    let min_x = if displayed_title_total == 0 {
        left_start
    } else {
        left_start
            .saturating_add(displayed_title_total)
            .saturating_add(1)
    };
    widgets::border_text::paint_right_spans(frame.buffer_mut(), min_x, end_x, rect.y, spans);
}

/// 窗格标题：远程连接态优先 `SSH <user@ip>`（附加状态后缀或非空远端 OSC 标题），否则 OSC 标题 → cwd → `pane N`。
fn pane_display_title(id: PaneId, pane: &Pane) -> String {
    if let Some(remote) = pane.remote.as_ref() {
        return match &remote.status {
            PaneRemoteStatus::Connected => {
                if remote.remote_cwd.is_some() {
                    return format!("{}{}", text::PANE_REMOTE_PREFIX, remote.display_target);
                }
                let osc = pane
                    .terminal
                    .title()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                match osc {
                    Some(osc) => {
                        format!(
                            "{}{} · {osc}",
                            text::PANE_REMOTE_PREFIX,
                            remote.display_target
                        )
                    }
                    None => format!("{}{}", text::PANE_REMOTE_PREFIX, remote.display_target),
                }
            }
            PaneRemoteStatus::Connecting { .. } => format!(
                "{}{}{}",
                text::PANE_REMOTE_PREFIX,
                remote.display_target,
                text::PANE_REMOTE_CONNECTING_SUFFIX
            ),
            PaneRemoteStatus::Disconnected { .. } => format!(
                "{}{}{}",
                text::PANE_REMOTE_PREFIX,
                remote.display_target,
                text::PANE_REMOTE_DISCONNECTED_SUFFIX
            ),
        };
    }
    text::pane_title(id, pane.terminal.title(), pane.cwd_label.as_deref())
}

#[cfg(test)]
mod tests;
