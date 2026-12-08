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
mod tests {
    use super::*;
    use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};
    use ratatui::Terminal as RatatuiTerminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::style::{Color, Modifier};
    use std::path::PathBuf;

    fn render_pane_buffer(state: &AppState, width: u16) -> Buffer {
        let mut terminal =
            RatatuiTerminal::new(TestBackend::new(width, 10)).expect("test backend is infallible");
        let id = state.active_tab().layout.focus();
        let rect = Rect::new(0, 0, width, 10);
        terminal
            .draw(|frame| {
                render_panes(frame, &[(id, rect)], state);
            })
            .expect("draw succeeds");
        terminal.backend().buffer().clone()
    }

    fn render_top_row(state: &AppState, width: u16) -> String {
        let buf = render_pane_buffer(state, width);
        (0..width).map(|x| buf[(x, 0)].symbol()).collect()
    }

    fn render_top_row_logical(state: &AppState, width: u16) -> String {
        let buf = render_pane_buffer(state, width);
        let mut out = String::new();
        let mut x = 0u16;
        while x < width {
            let cell = &buf[(x, 0)];
            if cell.diff_option == ratatui::buffer::CellDiffOption::Skip {
                x += 1;
                continue;
            }
            let sym = cell.symbol();
            out.push_str(sym);
            let step = u16::try_from(sym.width().max(1)).unwrap_or(1);
            x = x.saturating_add(step);
        }
        out
    }

    fn extract_left_title(top: &str) -> &str {
        let after_corner = top.strip_prefix('┌').unwrap_or(top);
        let inner = after_corner.strip_suffix('┐').unwrap_or(after_corner);
        inner.split('─').next().unwrap_or(inner)
    }

    #[test]
    fn narrow_titles_stay_inside_borders() {
        for width in [8u16, 12, 24, 28] {
            let mut state = AppState::demo();
            let id = state.active_tab().layout.focus();
            if let Some(pane) = state.pane_mut_anywhere(id) {
                let _ = pane
                    .terminal
                    .feed(b"\x1b]0;Very Long Terminal Window Title\x07");
            }
            let top = render_top_row(&state, width);
            let chars: Vec<char> = top.chars().collect();
            assert_eq!(chars[0], '┌', "width={width}: {top:?}");
            assert_eq!(chars[usize::from(width - 1)], '┐', "width={width}: {top:?}");
            assert!(
                !top.contains("[lx]") && !top.contains("[>_]"),
                "主区不得再绘制视图切换按钮 (width={width}): {top:?}"
            );
        }
    }

    #[test]
    fn exited_suffix_is_kept_in_title() {
        let mut state = AppState::demo();
        let id = state.active_tab().layout.focus();
        if let Some(pane) = state.pane_mut_anywhere(id) {
            pane.exited = true;
            let _ = pane.terminal.feed(b"\x1b]0;Build\x07");
        }
        let top = render_top_row(&state, 40);
        assert!(top.contains("Build (exited)"), "{top:?}");
    }

    #[test]
    fn non_lx_agents_show_pane_cwd_at_right_border_instead_of_agent_prefix() {
        for kind in [
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::OpenCode,
            AgentKind::Antigravity,
        ] {
            let mut state = AppState::demo();
            state.workspaces[0].cwd = Some(PathBuf::from("/repo/work"));
            let id = state.active_tab().layout.focus();
            if let Some(pane) = state.pane_mut_anywhere(id) {
                pane.cwd = Some(PathBuf::from("/repo/work"));
                pane.agent = Some(PaneAgentSnapshot {
                    kind,
                    state: AgentState::Working,
                    title: None,
                });
            }
            let width = 48;
            let top = render_top_row(&state, width);
            assert!(!top.contains("agent:"), "kind={kind:?}: {top:?}");
            assert!(
                top.ends_with("─/repo/work┐"),
                "路径紧贴右角且无外侧空格 (kind={kind:?}): {top:?}"
            );
        }
    }

    #[test]
    fn lx_pane_displays_lx_cwd_and_highlights_when_switched() {
        let mut state = AppState::demo();
        state.workspaces[0].cwd = Some(PathBuf::from("/repo/main"));
        let id = state.active_tab().layout.focus();

        // 1. 与工作区一致时使用压暗灰 `border_label_value()`。
        if let Some(pane) = state.pane_mut_anywhere(id) {
            pane.cwd = Some(PathBuf::from("/repo/main"));
            pane.agent = Some(PaneAgentSnapshot {
                kind: AgentKind::Lx,
                state: AgentState::Idle,
                title: Some("lx-native".to_string()),
            });
            let _ = pane
                .terminal
                .feed(b"\x1b[?1049h\x1b]777;lx-cwd;/repo/main\x07");
        }
        let buf_same = render_pane_buffer(&state, 60);
        let row_same: String = (0..60).map(|x| buf_same[(x, 0)].symbol()).collect();
        assert!(!row_same.contains("agent:"), "{row_same:?}");
        assert!(row_same.ends_with("─/repo/main┐"), "{row_same:?}");
        let same_start = 60 - 1 - "/repo/main".len() as u16;
        let same_cell = &buf_same[(same_start, 0)];
        assert_eq!(same_cell.fg, Color::Reset);
        assert!(same_cell.modifier.contains(Modifier::DIM));
        assert!(!same_cell.modifier.contains(Modifier::BOLD));

        // 2. 切离工作区后使用 `lx_cwd_switched()` 青色高亮，覆盖旧 `pane.cwd`。
        if let Some(pane) = state.pane_mut_anywhere(id) {
            let _ = pane
                .terminal
                .feed(b"\x1b]777;lx-cwd;/repo/.worktrees/feat\x07");
        }
        let buf_switched = render_pane_buffer(&state, 60);
        let row_switched: String = (0..60).map(|x| buf_switched[(x, 0)].symbol()).collect();
        assert!(
            row_switched.ends_with("─/repo/.worktrees/feat┐"),
            "{row_switched:?}"
        );
        let switched_start = 60 - 1 - "/repo/.worktrees/feat".len() as u16;
        let expected_style = style::lx_cwd_switched();
        for x in switched_start..59 {
            let cell = &buf_switched[(x, 0)];
            assert_eq!(cell.fg, expected_style.fg.unwrap_or(Color::Reset));
            assert!(cell.modifier.contains(Modifier::BOLD));
            assert!(!cell.modifier.contains(Modifier::DIM));
        }

        // 3. `OSC 777;lx-cwd;none` 清空后平滑回退到 `pane.cwd`。
        if let Some(pane) = state.pane_mut_anywhere(id) {
            let _ = pane.terminal.feed(b"\x1b]777;lx-cwd;none\x07");
        }
        let row_fallback = render_top_row(&state, 60);
        assert!(row_fallback.ends_with("─/repo/main┐"), "{row_fallback:?}");
    }

    #[test]
    fn plain_shell_pane_keeps_top_right_blank() {
        let mut state = AppState::demo();
        state.workspaces[0].cwd = Some(PathBuf::from("/repo/work"));
        let id = state.active_tab().layout.focus();
        if let Some(pane) = state.pane_mut_anywhere(id) {
            pane.cwd = Some(PathBuf::from("/repo/work"));
            pane.cwd_label = Some("work".to_string());
            pane.agent = None;
        }
        let top = render_top_row(&state, 50);
        assert!(top.starts_with("┌work─"), "{top:?}");
        assert!(!top.contains("/repo/work"), "{top:?}");
        assert!(!top.contains("agent:"), "{top:?}");
        assert!(top.ends_with("────────┐"), "{top:?}");
    }

    #[test]
    fn narrow_pane_hides_path_when_min_budget_cannot_fit_title_and_path() {
        let mut state = AppState::demo();
        state.workspaces[0].cwd = Some(PathBuf::from("/repo/work"));
        let id = state.active_tab().layout.focus();
        if let Some(pane) = state.pane_mut_anywhere(id) {
            pane.cwd = Some(PathBuf::from("/repo/work"));
            pane.agent = Some(PaneAgentSnapshot {
                kind: AgentKind::Claude,
                state: AgentState::Working,
                title: None,
            });
            let _ = pane.terminal.feed(b"\x1b]0;A very long pane title\x07");
        }
        // width = 16 -> available = 14 < 12 + 1 + 6 = 19：隐藏右侧路径，标题占满 14 列。
        let top = render_top_row(&state, 16);
        assert!(!top.contains("/repo"), "极窄窗格应隐藏路径: {top:?}");
        assert!(!top.contains("…/"), "{top:?}");
        assert_eq!(extract_left_title(&top).width(), 14, "{top:?}");
        assert!(top.starts_with('┌') && top.ends_with('┐'), "{top:?}");
    }

    #[test]
    fn wide_pane_caps_title_to_36_columns_and_renders_full_path_when_roomy() {
        let lx_title = "lx-automation:lucy · 我是 Gemini，由 Google 训练的大型语言模型，专门用于提供各种信息和帮助。";
        let mut lx_state = AppState::demo();
        lx_state.workspaces[0].cwd = Some(PathBuf::from("/repo/workspace/project-alpha"));
        let lx_id = lx_state.active_tab().layout.focus();
        if let Some(pane) = lx_state.pane_mut_anywhere(lx_id) {
            pane.agent = Some(PaneAgentSnapshot {
                kind: AgentKind::Lx,
                state: AgentState::Working,
                title: Some(lx_title.to_string()),
            });
            let _ = pane
                .terminal
                .feed(b"\x1b[?1049h\x1b]777;lx-cwd;/repo/workspace/project-alpha\x07");
            let _ = pane
                .terminal
                .feed(format!("\x1b]0;{lx_title}\x07").as_bytes());
        }
        let lx_top = render_top_row_logical(&lx_state, 100);
        let lx_rendered = extract_left_title(&lx_top);
        assert!(
            lx_rendered.width() <= MAX_PANE_TITLE_WIDTH,
            "lx title width {} exceeded {MAX_PANE_TITLE_WIDTH}: {lx_top:?}",
            lx_rendered.width()
        );
        assert!(lx_rendered.contains('…'), "expected ellipsis: {lx_top:?}");
        assert!(
            lx_top.ends_with("─/repo/workspace/project-alpha┐"),
            "expected full right path on wide pane: {lx_top:?}"
        );
        assert!(
            lx_top.contains("──────────"),
            "title must not span across the whole top border: {lx_top:?}"
        );

        let claude_title = "claude · Investigating a very long multi-word session title that exceeds thirty six display columns";
        let mut claude_state = AppState::demo();
        claude_state.workspaces[0].cwd = Some(PathBuf::from("/repo/workspace/project-beta"));
        let claude_id = claude_state.active_tab().layout.focus();
        if let Some(pane) = claude_state.pane_mut_anywhere(claude_id) {
            pane.cwd = Some(PathBuf::from("/repo/workspace/project-beta"));
            pane.agent = Some(PaneAgentSnapshot {
                kind: AgentKind::Claude,
                state: AgentState::Working,
                title: None,
            });
            let _ = pane
                .terminal
                .feed(format!("\x1b]0;{claude_title}\x07").as_bytes());
        }
        let claude_top = render_top_row_logical(&claude_state, 100);
        let claude_rendered = extract_left_title(&claude_top);
        assert!(
            claude_rendered.width() <= MAX_PANE_TITLE_WIDTH,
            "claude title width {} exceeded {MAX_PANE_TITLE_WIDTH}: {claude_top:?}",
            claude_rendered.width()
        );
        assert!(
            claude_rendered.contains('…'),
            "expected ellipsis: {claude_top:?}"
        );
        assert!(
            claude_top.ends_with("─/repo/workspace/project-beta┐"),
            "expected right path: {claude_top:?}"
        );
        assert!(
            claude_top.contains("──────────"),
            "title must not span across the whole top border: {claude_top:?}"
        );
    }

    #[test]
    fn medium_pane_balances_title_and_ellipsizes_long_path_in_middle() {
        let long_path = "/Users/alice/projects/very-long-workspace-directory-name/subproject";

        let lx_title = "lx-automation:lucy · 我是 Gemini，由 Google 训练的大型语言模型，专门用于提供各种信息和帮助。";
        let mut lx_state = AppState::demo();
        lx_state.workspaces[0].cwd = Some(PathBuf::from(long_path));
        let lx_id = lx_state.active_tab().layout.focus();
        if let Some(pane) = lx_state.pane_mut_anywhere(lx_id) {
            pane.agent = Some(PaneAgentSnapshot {
                kind: AgentKind::Lx,
                state: AgentState::Working,
                title: Some(lx_title.to_string()),
            });
            let _ = pane
                .terminal
                .feed(format!("\x1b[?1049h\x1b]777;lx-cwd;{long_path}\x07").as_bytes());
            let _ = pane
                .terminal
                .feed(format!("\x1b]0;{lx_title}\x07").as_bytes());
        }
        let lx_top = render_top_row_logical(&lx_state, 48);
        let lx_rendered = extract_left_title(&lx_top);
        assert!(
            lx_rendered.width() >= MIN_TITLE_WIDTH_WITH_PATH,
            "lx title width {} below {MIN_TITLE_WIDTH_WITH_PATH}: {lx_top:?}",
            lx_rendered.width()
        );
        assert!(
            lx_rendered.contains('…'),
            "expected title ellipsis: {lx_top:?}"
        );
        let lx_right = lx_top
            .trim_end_matches('┐')
            .rsplit('─')
            .next()
            .expect("right path segment");
        assert!(
            lx_right.contains('…'),
            "expected middle ellipsis: {lx_top:?}"
        );
        assert!(
            lx_right.starts_with("/…/") && lx_right.ends_with("subproject"),
            "compact_path_middle must collapse middle segments first: {lx_right:?}"
        );
        assert!(
            lx_right.width() <= PREFERRED_PATH_WIDTH,
            "right path width {} exceeded {PREFERRED_PATH_WIDTH}: {lx_right:?}",
            lx_right.width()
        );

        let claude_title = "claude · Implementing feature across multiple modules in workspace";
        let mut claude_state = AppState::demo();
        claude_state.workspaces[0].cwd = Some(PathBuf::from(long_path));
        let claude_id = claude_state.active_tab().layout.focus();
        if let Some(pane) = claude_state.pane_mut_anywhere(claude_id) {
            pane.cwd = Some(PathBuf::from(long_path));
            pane.agent = Some(PaneAgentSnapshot {
                kind: AgentKind::Claude,
                state: AgentState::Working,
                title: None,
            });
            let _ = pane
                .terminal
                .feed(format!("\x1b]0;{claude_title}\x07").as_bytes());
        }
        let claude_top = render_top_row_logical(&claude_state, 48);
        let claude_rendered = extract_left_title(&claude_top);
        assert!(
            claude_rendered.width() >= MIN_TITLE_WIDTH_WITH_PATH,
            "claude title width {} below {MIN_TITLE_WIDTH_WITH_PATH}: {claude_top:?}",
            claude_rendered.width()
        );
        assert!(
            claude_rendered.contains('…'),
            "expected ellipsis: {claude_top:?}"
        );
        let claude_right = claude_top
            .trim_end_matches('┐')
            .rsplit('─')
            .next()
            .expect("right path segment");
        assert!(
            claude_right.starts_with("/…/")
                && claude_right.contains('…')
                && claude_right.ends_with("subproject"),
            "claude path must collapse middle segments: {claude_right:?}"
        );
    }

    #[test]
    fn top_border_budgets_cover_wide_medium_and_narrow_boundaries() {
        // 宽窗格：右侧路径封顶 MAX_PATH_WIDTH (36)，确保留出足够顶边框呼吸线。
        assert_eq!(top_border_budgets(98, 20, 60), (20, 36));
        // 左右超宽：标题封顶 36，路径封顶 36。
        assert_eq!(top_border_budgets(98, 60, 70), (36, 36));
        // 中等窗格（48 列 → available 46）：路径争取 28，标题占余量 17 >= 12。
        assert_eq!(top_border_budgets(46, 50, 45), (17, 28));
        // 紧边界：标题保底 12，路径拿 6（12 + 1 + 6 = 19）。
        assert_eq!(top_border_budgets(19, 30, 20), (12, 6));
        // 极端窄宽（available = 18 < 12 + 1 + 6）：隐藏路径，标题拿满。
        assert_eq!(top_border_budgets(18, 30, 20), (18, 0));
    }

    #[test]
    fn wide_pane_caps_long_worktree_path_and_keeps_breathing_dashes() {
        let Some(home) = crate::platform::home_dir() else {
            return;
        };
        let worktree =
            home.join("projects/agent/lx-tui/.worktrees/lx-hook-tools-write-cwd-and-panel-path");
        let mut state = AppState::demo();
        state.workspaces[0].cwd = Some(worktree.clone());
        let id = state.active_tab().layout.focus();
        if let Some(pane) = state.pane_mut_anywhere(id) {
            pane.cwd = Some(worktree.clone());
            pane.agent = Some(PaneAgentSnapshot {
                kind: AgentKind::Lx,
                state: AgentState::Working,
                title: Some("lx-native · 询问物品身份".into()),
            });
            let _ = pane
                .terminal
                .feed("\x1b]0;lx-native · 询问物品身份\x07".as_bytes());
            let _ = pane
                .terminal
                .feed(format!("\x1b[?1049h\x1b]777;lx-cwd;{}\x07", worktree.display()).as_bytes());
        }
        let top = render_top_row_logical(&state, 96);
        let right = top
            .trim_end_matches('┐')
            .rsplit('─')
            .next()
            .expect("right path");
        assert!(
            right.width() <= MAX_PATH_WIDTH,
            "path must cap at {MAX_PATH_WIDTH}: {top:?}"
        );
        assert!(
            right.starts_with("~/…/lx-hook-tools") && right.ends_with("panel-path"),
            "must collapse prefix and keep leaf directory: {right:?}"
        );
        assert!(
            top.contains("────────────────────"),
            "wide pane must keep generous border line between title and path: {top:?}"
        );
    }

    #[test]
    fn home_prefix_in_pane_path_is_abbreviated_to_tilde() {
        let Some(home) = crate::platform::home_dir() else {
            return;
        };
        let target = home.join("projects/lx-tui");
        let mut state = AppState::demo();
        state.workspaces[0].cwd = Some(target.clone());
        let id = state.active_tab().layout.focus();
        if let Some(pane) = state.pane_mut_anywhere(id) {
            pane.cwd = Some(target);
            pane.agent = Some(PaneAgentSnapshot {
                kind: AgentKind::Codex,
                state: AgentState::Working,
                title: None,
            });
        }
        let top = render_top_row(&state, 60);
        assert!(top.ends_with("─~/projects/lx-tui┐"), "{top:?}");
    }

    #[test]
    fn remote_connected_pane_renders_ssh_title_and_hides_local_agent_path() {
        let mut state = AppState::demo();
        state.workspaces[0].cwd = Some(PathBuf::from("/tmp/local-ws"));
        let id = state.active_tab().layout.focus();
        if let Some(pane) = state.pane_mut_anywhere(id) {
            pane.cwd = Some(PathBuf::from("/tmp/local-ws"));
            pane.agent = Some(PaneAgentSnapshot {
                kind: AgentKind::Codex,
                state: AgentState::Working,
                title: None,
            });
            pane.remote = Some(crate::app::state::PaneRemoteState {
                host_id: "remote-1".into(),
                display_target: "ubuntu@192.168.1.20".into(),
                status: crate::app::state::PaneRemoteStatus::Connected,
                remote_cwd: None,
            });
        }
        let top = render_top_row(&state, 60);
        assert!(top.contains("SSH ubuntu@192.168.1.20"), "{top:?}");
        assert!(
            !top.contains("/tmp/local-ws"),
            "remote pane must hide local workspace path: {top:?}"
        );
    }

    #[test]
    fn remote_pane_top_border_colors_connected_connecting_and_disconnected() {
        let mut state = AppState::demo();
        let id = state.active_tab().layout.focus();

        // Connecting: 黄色 SSH + (connecting…)
        state.pane_mut_anywhere(id).expect("pane").remote =
            Some(crate::app::state::PaneRemoteState {
                host_id: "h1".into(),
                display_target: "root@10.0.0.1".into(),
                status: PaneRemoteStatus::Connecting { connect_id: 1 },
                remote_cwd: None,
            });
        let top = render_top_row(&state, 60);
        assert!(top.contains("SSH root@10.0.0.1 (connecting…)"), "{top:?}");
        let buf = render_pane_buffer(&state, 60);
        assert_eq!(buf[(2, 0)].fg, Color::Rgb(0xde, 0xb0, 0x52));

        // Disconnected: 红色 SSH + (disconnected)
        state.pane_mut_anywhere(id).expect("pane").remote =
            Some(crate::app::state::PaneRemoteState {
                host_id: "h1".into(),
                display_target: "root@10.0.0.1".into(),
                status: PaneRemoteStatus::Disconnected { reason: None },
                remote_cwd: None,
            });
        let top = render_top_row(&state, 60);
        assert!(top.contains("SSH root@10.0.0.1 (disconnected)"), "{top:?}");
        let buf = render_pane_buffer(&state, 60);
        assert_eq!(buf[(2, 0)].fg, Color::Rgb(0xd9, 0x6b, 0x6b));
    }

    #[test]
    fn remote_connected_pane_renders_live_remote_cwd_replacing_conhost_title() {
        let mut state = AppState::demo();
        let id = state.active_tab().layout.focus();
        {
            let pane = state.pane_mut_anywhere(id).expect("pane");
            pane.terminal
                .feed("\x1b]0;管理员: C:\\WINDOWS\\system32\\conhost.exe\x07".as_bytes());
            pane.remote = Some(crate::app::state::PaneRemoteState {
                host_id: "win-1".into(),
                display_target: "win-box".into(),
                status: PaneRemoteStatus::Connected,
                remote_cwd: Some("D:/project/my-app".into()),
            });
        }
        let top = render_top_row(&state, 64);
        assert!(top.contains("SSH win-box"), "{top:?}");
        assert!(top.contains("D:/project/my-app"), "{top:?}");
        assert!(
            !top.contains("conhost.exe"),
            "live remote_cwd must replace Windows conhost.exe title: {top:?}"
        );

        // 窄屏时中间省略路径并保持左侧 SSH win-box 完整。
        state.pane_mut_anywhere(id).expect("pane").remote =
            Some(crate::app::state::PaneRemoteState {
                host_id: "win-1".into(),
                display_target: "win-box".into(),
                status: PaneRemoteStatus::Connected,
                remote_cwd: Some("D:/very/deep/nested/workspace/my-app".into()),
            });
        let narrow_top = render_top_row(&state, 36);
        assert!(narrow_top.contains("SSH win-box"), "{narrow_top:?}");
        assert!(narrow_top.contains('…'), "{narrow_top:?}");
        assert!(narrow_top.contains("my-app"), "{narrow_top:?}");

        // remote_cwd 为 None 时回退原 OSC 0 标题。
        state.pane_mut_anywhere(id).expect("pane").remote =
            Some(crate::app::state::PaneRemoteState {
                host_id: "lin-1".into(),
                display_target: "ubuntu@10.0.0.1".into(),
                status: PaneRemoteStatus::Connected,
                remote_cwd: None,
            });
        state
            .pane_mut_anywhere(id)
            .expect("pane")
            .terminal
            .feed(b"\x1b]0;bash\x07");
        let fallback_top = render_top_row(&state, 60);
        assert!(
            fallback_top.contains("SSH ubuntu@10.0.0.1 · bash"),
            "{fallback_top:?}"
        );
    }
}
