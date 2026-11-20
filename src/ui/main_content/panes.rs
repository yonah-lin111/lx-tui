//! 主区窗格平铺渲染：边框、标题与 Agent 标记。
//!
//! 工作区窗格恒为终端；`lx` 对话只在独立单窗口模式由 `ui::standalone` 全屏渲染。

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::Block;
use unicode_width::UnicodeWidthStr;

use crate::app::state::{AppState, Pane, PaneKind};
use crate::tiling::PaneId;
use crate::ui::{main_content, style, text, widgets};

/// 窗格左上角边框标题的最大显示列数。
const MAX_PANE_TITLE_WIDTH: usize = 36;
/// 右侧 `agent:xxx` 标记显示前为左侧标题预留的最小显示列数。
const MIN_TITLE_WIDTH_WITH_AGENT: usize = 12;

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
        let agent_width = if pane.kind == PaneKind::Terminal {
            pane.agent.as_ref().map_or(0, |agent| {
                text::PANE_AGENT_PREFIX.width() + text::agent_snapshot_label(agent).width()
            })
        } else {
            0
        };
        let available = max_title_width(*rect);
        let title_budget =
            if agent_width > 0 && available >= agent_width + 1 + MIN_TITLE_WIDTH_WITH_AGENT {
                available
                    .saturating_sub(agent_width + 1)
                    .min(MAX_PANE_TITLE_WIDTH)
            } else {
                available.min(MAX_PANE_TITLE_WIDTH)
            };
        let displayed_title_total = if title_budget == 0 {
            0
        } else {
            let clipped = text::truncate_to_width(&title, title_budget);
            let limit_x = rect
                .right()
                .saturating_sub(1 + widgets::border_text::EDGE_DASHES);
            widgets::border_text::paint_left_spans(
                frame.buffer_mut(),
                widgets::border_text::left_padded_start(rect.x),
                rect.y,
                limit_x,
                &[(clipped.as_str(), style::border_title())],
            )
        };
        if pane.kind == PaneKind::Terminal && pane.agent.is_some() {
            render_pane_agent_label(frame, *rect, displayed_title_total, pane);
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

/// 窗格顶边框标题内文的最大显示列数（紧凑格式：仅扣除左右角）。
fn max_title_width(rect: Rect) -> usize {
    widgets::border_text::max_left_content_width(rect.width)
}

/// 窗格顶边框右侧 Agent 标记 `─agent:xxx┐`：前缀强调色、值恒为默认灰
/// （不随窗格焦点变色）；空间不足或会覆盖左侧标题时不绘制。
fn render_pane_agent_label(
    frame: &mut Frame<'_>,
    rect: Rect,
    displayed_title_total: u16,
    pane: &Pane,
) {
    let Some(agent) = pane.agent.as_ref() else {
        return;
    };
    let spans = [
        (text::PANE_AGENT_PREFIX, style::border_label_prefix()),
        (
            text::agent_snapshot_label(agent),
            style::border_label_value(),
        ),
    ];
    render_border_right_label(frame, rect, displayed_title_total, &spans);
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

/// 窗格标题：OSC 标题 → cwd → `pane N`。
fn pane_display_title(id: PaneId, pane: &Pane) -> String {
    text::pane_title(id, pane.terminal.title(), pane.cwd_label.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};
    use ratatui::Terminal as RatatuiTerminal;
    use ratatui::backend::TestBackend;

    fn render_top_row(state: &AppState, width: u16) -> String {
        let mut terminal =
            RatatuiTerminal::new(TestBackend::new(width, 10)).expect("test backend is infallible");
        let id = state.active_tab().layout.focus();
        let rect = Rect::new(0, 0, width, 10);
        terminal
            .draw(|frame| {
                render_panes(frame, &[(id, rect)], state);
            })
            .expect("draw succeeds");
        let buf = terminal.backend().buffer();
        (0..width).map(|x| buf[(x, 0)].symbol()).collect()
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
    fn agent_label_sits_before_right_border() {
        let mut state = AppState::demo();
        let id = state.active_tab().layout.focus();
        if let Some(pane) = state.pane_mut_anywhere(id) {
            pane.agent = Some(PaneAgentSnapshot {
                kind: AgentKind::Claude,
                state: AgentState::Working,
                title: None,
            });
        }
        let width = 48;
        let top = render_top_row(&state, width);
        assert!(top.contains("agent:claude"), "{top:?}");
        let chars: Vec<char> = top.chars().collect();
        assert_eq!(chars[usize::from(width - 1)], '┐', "{top:?}");
        assert!(
            top.ends_with("─agent:claude┐"),
            "标签紧贴右角且无外侧空格: {top:?}"
        );
    }

    #[test]
    fn lx_agent_label_shows_selected_mode_from_osc_title() {
        let mut state = AppState::demo();
        let id = state.active_tab().layout.focus();
        for (osc_title, expected) in [
            (Some("lx-native"), "agent:lx-native"),
            (Some("lx-hybrid · Refactor"), "agent:lx-hybrid"),
            (Some("lx-automation"), "agent:lx-automation"),
            (Some("lx-web-deepseek"), "agent:lx-web-deepseek"),
            (None, "agent:lx"),
        ] {
            if let Some(pane) = state.pane_mut_anywhere(id) {
                pane.agent = Some(PaneAgentSnapshot {
                    kind: AgentKind::Lx,
                    state: AgentState::Idle,
                    title: osc_title.map(str::to_string),
                });
            }
            let top = render_top_row(&state, 60);
            assert!(
                top.contains(expected),
                "osc={osc_title:?} 应渲染 {expected:?}: {top:?}"
            );
        }
    }

    #[test]
    fn agent_label_is_skipped_when_it_would_cover_title() {
        let mut state = AppState::demo();
        let id = state.active_tab().layout.focus();
        if let Some(pane) = state.pane_mut_anywhere(id) {
            pane.agent = Some(PaneAgentSnapshot {
                kind: AgentKind::Claude,
                state: AgentState::Working,
                title: None,
            });
            let _ = pane.terminal.feed(b"\x1b]0;A very long pane title\x07");
        }
        let top = render_top_row(&state, 24);
        assert!(!top.contains("agent:"), "标题优先，标记让位: {top:?}");
    }

    fn render_top_row_logical(state: &AppState, width: u16) -> String {
        let mut terminal =
            RatatuiTerminal::new(TestBackend::new(width, 10)).expect("test backend is infallible");
        let id = state.active_tab().layout.focus();
        let rect = Rect::new(0, 0, width, 10);
        terminal
            .draw(|frame| {
                render_panes(frame, &[(id, rect)], state);
            })
            .expect("draw succeeds");
        let buf = terminal.backend().buffer();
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
        after_corner.split('─').next().unwrap_or(after_corner)
    }

    #[test]
    fn wide_pane_caps_title_to_36_columns_for_lx_and_agents() {
        let lx_title = "lx-automation:lucy · 我是 Gemini，由 Google 训练的大型语言模型，专门用于提供各种信息和帮助。";
        let mut lx_state = AppState::demo();
        let lx_id = lx_state.active_tab().layout.focus();
        if let Some(pane) = lx_state.pane_mut_anywhere(lx_id) {
            pane.agent = Some(PaneAgentSnapshot {
                kind: AgentKind::Lx,
                state: AgentState::Working,
                title: Some(lx_title.to_string()),
            });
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
            lx_top.ends_with("─agent:lx-automation┐"),
            "expected right agent badge: {lx_top:?}"
        );
        assert!(
            lx_top.contains("──────────"),
            "title must not span across the whole top border: {lx_top:?}"
        );

        let claude_title = "claude · Investigating a very long multi-word session title that exceeds thirty six display columns";
        let mut claude_state = AppState::demo();
        let claude_id = claude_state.active_tab().layout.focus();
        if let Some(pane) = claude_state.pane_mut_anywhere(claude_id) {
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
            claude_top.ends_with("─agent:claude┐"),
            "expected right agent badge: {claude_top:?}"
        );
        assert!(
            claude_top.contains("──────────"),
            "title must not span across the whole top border: {claude_top:?}"
        );
    }

    #[test]
    fn medium_pane_reserves_space_for_agent_badge_before_truncating_title() {
        let lx_title = "lx-automation:lucy · 我是 Gemini，由 Google 训练的大型语言模型，专门用于提供各种信息和帮助。";
        let mut lx_state = AppState::demo();
        let lx_id = lx_state.active_tab().layout.focus();
        if let Some(pane) = lx_state.pane_mut_anywhere(lx_id) {
            pane.agent = Some(PaneAgentSnapshot {
                kind: AgentKind::Lx,
                state: AgentState::Working,
                title: Some(lx_title.to_string()),
            });
            let _ = pane
                .terminal
                .feed(format!("\x1b]0;{lx_title}\x07").as_bytes());
        }
        let lx_top = render_top_row_logical(&lx_state, 48);
        let lx_rendered = extract_left_title(&lx_top);
        assert!(
            lx_rendered.width() >= MIN_TITLE_WIDTH_WITH_AGENT,
            "lx title width {} below {MIN_TITLE_WIDTH_WITH_AGENT}: {lx_top:?}",
            lx_rendered.width()
        );
        assert!(lx_rendered.contains('…'), "expected ellipsis: {lx_top:?}");
        assert!(
            lx_top.ends_with("─agent:lx-automation┐"),
            "expected right agent badge: {lx_top:?}"
        );

        let claude_title = "claude · Implementing feature across multiple modules in workspace";
        let mut claude_state = AppState::demo();
        let claude_id = claude_state.active_tab().layout.focus();
        if let Some(pane) = claude_state.pane_mut_anywhere(claude_id) {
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
            claude_rendered.width() >= MIN_TITLE_WIDTH_WITH_AGENT,
            "claude title width {} below {MIN_TITLE_WIDTH_WITH_AGENT}: {claude_top:?}",
            claude_rendered.width()
        );
        assert!(
            claude_rendered.contains('…'),
            "expected ellipsis: {claude_top:?}"
        );
        assert!(
            claude_top.ends_with("─agent:claude┐"),
            "expected right agent badge: {claude_top:?}"
        );
    }
}
