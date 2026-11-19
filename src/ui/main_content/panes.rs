//! 主区窗格平铺渲染：边框、标题与 Agent 标记。
//!
//! 工作区窗格恒为终端；`lx` 对话只在独立单窗口模式由 `ui::standalone` 全屏渲染。

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Block;
use unicode_width::UnicodeWidthStr;

use crate::app::state::{AppState, Pane, PaneKind};
use crate::tiling::PaneId;
use crate::ui::{main_content, style, text, widgets};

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
        let max_title = max_title_width(*rect);
        let (title_line, displayed_title_width) = if max_title == 0 {
            (Line::default(), 0)
        } else {
            let clipped = text::truncate_to_width(&title, max_title);
            let width = clipped.width();
            (
                Line::from(Span::styled(format!(" {clipped} "), style::border_title())),
                width,
            )
        };
        let block = Block::bordered()
            .border_style(style::border(focused))
            .title(title_line);
        let inner = block.inner(*rect);
        frame.render_widget(block, *rect);
        if pane.kind == PaneKind::Terminal && pane.agent.is_some() {
            render_pane_agent_label(frame, *rect, displayed_title_width, pane);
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

/// 窗格顶边框标题内文的最大显示列数（不含两侧包裹空格与左右边框）。
fn max_title_width(rect: Rect) -> usize {
    usize::from(rect.width.saturating_sub(2)).saturating_sub(2)
}

/// 窗格顶边框右侧 Agent 标记 ` agent:xxx`：前缀强调色、值恒为默认灰
/// （不随窗格焦点变色）；右端贴右角前 1 列边框，空间不足或会覆盖左侧标题时不绘制。
fn render_pane_agent_label(
    frame: &mut Frame<'_>,
    rect: Rect,
    displayed_title_width: usize,
    pane: &Pane,
) {
    let Some(agent) = pane.agent.as_ref() else {
        return;
    };
    let spans = [
        (" ".to_string(), style::muted()),
        (
            text::PANE_AGENT_PREFIX.to_string(),
            style::border_label_prefix(),
        ),
        (
            text::agent_snapshot_label(agent).to_string(),
            style::border_label_value(),
        ),
    ];
    render_border_right_label(frame, rect, displayed_title_width, &spans);
}

/// 在窗格顶边框右侧绘制一段带样式文本；空间不足或会覆盖左侧标题时省略。
fn render_border_right_label(
    frame: &mut Frame<'_>,
    rect: Rect,
    displayed_title_width: usize,
    spans: &[(String, Style)],
) {
    use unicode_width::UnicodeWidthChar;

    let label_width: u16 = spans
        .iter()
        .map(|(content, _)| u16::try_from(content.width()).unwrap_or(u16::MAX))
        .sum();
    // 右角留 1 列边框 + 1 列间隔：标签右端落在 right()-3。
    let Some(anchor) = rect.right().checked_sub(3) else {
        return;
    };
    let Some(start) = anchor
        .checked_add(1)
        .and_then(|end| end.checked_sub(label_width))
    else {
        return;
    };
    // " {title} " 与标记之间至少留 1 列，避免覆盖左侧标题。
    let title_width = if displayed_title_width == 0 {
        0
    } else {
        u16::try_from(displayed_title_width)
            .unwrap_or(u16::MAX)
            .saturating_add(2)
    };
    if start < rect.x.saturating_add(title_width).saturating_add(1) {
        return;
    }
    let buf = frame.buffer_mut();
    let mut x = start;
    for (content, span_style) in spans {
        for symbol in content.chars() {
            let cell_width = symbol.width().unwrap_or(0);
            if cell_width == 0 {
                continue;
            }
            let width_u16 = u16::try_from(cell_width).unwrap_or(u16::MAX);
            if x.saturating_add(width_u16) > anchor.saturating_add(1) {
                return;
            }
            if let Some(cell) = buf.cell_mut((x, rect.y)) {
                cell.reset();
                cell.set_char(symbol);
                cell.set_style(*span_style);
            }
            for offset in 1..width_u16 {
                if let Some(cell) = buf.cell_mut((x.saturating_add(offset), rect.y)) {
                    cell.reset();
                    cell.set_style(*span_style);
                }
            }
            x = x.saturating_add(width_u16);
        }
    }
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
        assert_eq!(
            chars[usize::from(width - 2)],
            '─',
            "标签与右角留 1 列边框: {top:?}"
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
}
