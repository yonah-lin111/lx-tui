//! 全局按钮 tooltip 覆盖层：命中与锚点共用按钮几何；贴钮显示、末行翻上、水平夹取。

use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

use crate::app::overlay::Overlay;
use crate::app::state::{AppState, RightTab};
use crate::app::tooltip::{BlockButtonKind, TemplateButtonKind, TooltipTarget};
use crate::ui::layout::ViewLayout;
use crate::ui::right_panel::prompt::geometry::{
    PromptToolbarButton, prompt_toolbar_button_rect_with_options, prompt_toolbar_rect,
    toolbar_page_controls,
};
use crate::ui::widgets::clear;
use crate::ui::{self, left_panel, style, tab_bar, text};

/// 命中全局按钮 tooltip 目标；目标互不重叠，按固定顺序取首个命中。
pub fn target_at(
    view: &ViewLayout,
    state: &AppState,
    screen: Rect,
    column: u16,
    row: u16,
) -> Option<TooltipTarget> {
    targets(view, state, screen)
        .into_iter()
        .find_map(|(target, area)| area.contains((column, row).into()).then_some(target))
}

/// 绘制 tooltip；必须晚于下层内容、早于 toast；浮层是模态，打开时不渲染。
/// 返回绘制出的盒矩形，供调用方隐藏被其覆盖的硬件光标。
pub fn render(
    frame: &mut Frame<'_>,
    screen: Rect,
    state: &AppState,
    view: &ViewLayout,
) -> Option<Rect> {
    let command_panel_open = match state.right_tab {
        RightTab::Prompt => editor_command_panel_open(&state.prompt),
        RightTab::Docs => editor_command_panel_open(&state.docs),
        _ => false,
    };
    // 边框按钮提示例外（引用文件夹内容弹窗）：由调用方在浮层之后渲染（覆盖浮层）。
    let border_tooltip_open = matches!(state.overlay, Some(Overlay::ReferencedFolderSearch(_)));
    if command_panel_open || (state.overlay.is_some() && !border_tooltip_open) {
        return None;
    }
    let tooltip = state
        .tooltip
        .as_ref()
        .filter(|tooltip| tooltip.is_visible())?;
    let anchor = targets(view, state, screen)
        .into_iter()
        .find_map(|(target, area)| (target == tooltip.target).then_some(area))?;
    if let TooltipTarget::LxSessionCost(pane_id) = tooltip.target {
        return render_session_cost_tooltip(frame, screen, anchor, state, pane_id);
    }
    if let TooltipTarget::LxContext(pane_id) = tooltip.target {
        return render_context_tooltip(frame, screen, anchor, state, pane_id);
    }
    let title = text::TOOLTIP_TITLE;
    let hint = text::tooltip_hint(tooltip.target, state);
    let area = rect(screen, anchor, title, hint)?;
    clear::render(frame, area);
    let block = Block::bordered().border_style(style::muted());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return Some(area);
    }
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            text::ellipsize(hint, usize::from(inner.width)),
            style::text(),
        )))
        .alignment(Alignment::Center),
        inner,
    );
    Some(area)
}

/// 编辑器（Prompt / Docs）任意命令浮层面板是否处于打开态。
fn editor_command_panel_open(editor: &crate::app::prompt::Prompt) -> bool {
    editor.mention_active()
        || editor.slash_panel().is_some()
        || editor.panel().is_some()
        || editor.refer_panel().is_some()
        || editor.paste_panel().is_some()
        || editor.text_paste_panel().is_some()
}

/// 全部可提示按钮及其矩形；渲染与鼠标命中共用同一几何。
pub(crate) fn targets(
    view: &ViewLayout,
    state: &AppState,
    screen: Rect,
) -> Vec<(TooltipTarget, Rect)> {
    if let Some(Overlay::ReferencedFolderSearch(search)) = &state.overlay {
        let Some(layout) = ui::overlay::referenced_search_layout(screen, search) else {
            return Vec::new();
        };
        return vec![(TooltipTarget::ReferencedSearchCopyPath, layout.copy_path)];
    }
    let mut targets = Vec::new();
    if view.compact {
        if view.compact_left_button.width > 0 && view.compact_left_button.height > 0 {
            targets.push((TooltipTarget::CompactLeft, view.compact_left_button));
        }
        if view.compact_right_button.width > 0 && view.compact_right_button.height > 0 {
            targets.push((TooltipTarget::CompactRight, view.compact_right_button));
        }
    }
    for button in ui::collapse_buttons(view, state.agents_collapsed) {
        let target = match button.target {
            ui::CollapseTarget::Sidebar => TooltipTarget::CollapseSidebar,
            ui::CollapseTarget::Prompt => TooltipTarget::CollapsePrompt,
            ui::CollapseTarget::Panes => TooltipTarget::CollapsePanes,
            ui::CollapseTarget::Agents => TooltipTarget::CollapseAgents,
        };
        targets.push((target, button.area));
    }
    let right_visible = view.right_panel.width > 0 && (view.compact || !state.prompt_collapsed);
    if right_visible
        && matches!(state.right_tab, RightTab::Prompt | RightTab::Todo)
        && let Some(area) = ui::controls::prompt_pin_button_in(
            view.right_panel,
            state.prompt_pinned.is_some(),
            view.compact,
        )
    {
        targets.push((TooltipTarget::PromptPin, area));
    }
    if right_visible {
        let right_tabs = ui::right_panel::tab_bar_layout(
            view.right_panel,
            state.right_tab,
            state.right_tab_scroll,
        );
        if let Some(area) = right_tabs.scroll_left {
            targets.push((TooltipTarget::RightTabScrollLeft, area));
        }
        if let Some(area) = right_tabs.scroll_right {
            targets.push((TooltipTarget::RightTabScrollRight, area));
        }
    }

    if let Some(area) = left_panel::workspace_mode_button(view) {
        targets.push((TooltipTarget::WorkspaceMode, area));
    }
    if let Some(area) = left_panel::add_workspace_button(view) {
        targets.push((TooltipTarget::AddWorkspace, area));
    }
    if let Some(area) = ui::web_button(view, state) {
        targets.push((TooltipTarget::SidebarWeb, area));
    }
    let bar = tab_bar::layout(view, state.active_workspace(), state.tab_scroll);
    if let Some(area) = bar.add {
        targets.push((TooltipTarget::AddTab, area));
    }
    if let Some(area) = bar.scroll_left {
        targets.push((TooltipTarget::TabScrollLeft, area));
    }
    if let Some(area) = bar.scroll_right {
        targets.push((TooltipTarget::TabScrollRight, area));
    }
    if let Some(area) = ui::exit_button(view) {
        targets.push((TooltipTarget::Exit, area));
    }
    if !view.compact
        && let Some(area) = ui::swap_button(view)
    {
        targets.push((TooltipTarget::SwapPromptSide, area));
    }
    if right_visible && state.right_tab == RightTab::Todo {
        for button in [
            crate::app::tooltip::TodoButton::List,
            crate::app::tooltip::TodoButton::Global,
            crate::app::tooltip::TodoButton::Current,
            crate::app::tooltip::TodoButton::New,
            crate::app::tooltip::TodoButton::Sort,
        ] {
            if let Some(area) = ui::right_panel::todo::button_rect(view.right_panel, state, button)
            {
                targets.push((TooltipTarget::TodoButton(button), area));
            }
        }
        if state.todo.view_mode() == crate::app::state::todo::TodoViewMode::Items {
            if let Some(area) = ui::right_panel::todo::prev_day_rect(view.right_panel) {
                targets.push((TooltipTarget::TodoDayPrev, area));
            }
            if let Some(area) = ui::right_panel::todo::next_day_rect(view.right_panel) {
                targets.push((TooltipTarget::TodoDayNext, area));
            }
            if let Some((prev, next)) =
                ui::right_panel::todo::divider_week_button_rects(view.right_panel, state)
            {
                targets.push((TooltipTarget::TodoWeekPrev, prev));
                targets.push((TooltipTarget::TodoWeekNext, next));
            }
            if let Some((action, dismiss)) =
                ui::right_panel::todo::schedule::rollover_button_rects(view.right_panel, state)
            {
                targets.push((TooltipTarget::TodoRolloverMove, action));
                targets.push((TooltipTarget::TodoRolloverDismiss, dismiss));
            }
        }
    }
    if right_visible && state.right_tab == RightTab::Docs {
        use ui::right_panel::docs::geometry::{
            DocsToolbarButton, docs_toolbar_button_rect_with_options,
        };
        let mode = state.docs_panel.mode;
        let show_ref_dir = !state.active_workspace().is_remote();
        for (button, target) in [
            (DocsToolbarButton::Mode, TooltipTarget::DocsMode),
            (DocsToolbarButton::New, TooltipTarget::DocsNew),
            (DocsToolbarButton::Undo, TooltipTarget::DocsUndo),
            (DocsToolbarButton::Redo, TooltipTarget::DocsRedo),
            (DocsToolbarButton::Folders, TooltipTarget::DocsFolders),
            (DocsToolbarButton::Save, TooltipTarget::DocsSave),
        ] {
            if let Some(area) =
                docs_toolbar_button_rect_with_options(view.right_panel, button, mode, show_ref_dir)
            {
                targets.push((target, area));
            }
        }
    }
    if right_visible && state.right_tab == RightTab::Files {
        use crate::app::files::FilesViewMode;
        use ui::right_panel::files::geometry::{compute_list_layout, compute_preview_layout};
        match state.files_panel.view_mode {
            FilesViewMode::List => {
                let fav_count = state.files_panel.scoped_favorites().len();
                if let Some(layout) = compute_list_layout(
                    view.right_panel,
                    state.files_panel.show_hidden,
                    state.files_panel.favorites_open,
                    fav_count,
                ) {
                    if layout.fav_btn.width > 0 {
                        targets.push((TooltipTarget::FilesFavorites, layout.fav_btn));
                    }
                    if layout.hidden_btn.width > 0 {
                        targets.push((TooltipTarget::FilesHidden, layout.hidden_btn));
                    }
                    if layout.refresh_btn.width > 0 {
                        targets.push((TooltipTarget::FilesRefresh, layout.refresh_btn));
                    }
                    if let Some(close) = layout.favorites_close_btn {
                        targets.push((TooltipTarget::FilesFavoritesClose, close));
                    }
                }
            }
            FilesViewMode::Preview => {
                if let Some(layout) = compute_preview_layout(view.right_panel) {
                    if layout.back_btn.width > 0 {
                        targets.push((TooltipTarget::FilesPreviewBack, layout.back_btn));
                    }
                    if layout.copy_btn.width > 0 {
                        targets.push((TooltipTarget::FilesPreviewCopy, layout.copy_btn));
                    }
                }
            }
        }
    }
    if right_visible && state.right_tab == RightTab::Prompt {
        let mode = state.prompt_owner().prompt_panel.mode;
        let page_header = ui::right_panel::prompt::frame::prompt_page_header(state);
        let counter = page_header
            .as_ref()
            .map(|page| text::page_counter(page.current, page.total));
        for (button, target) in [
            (PromptToolbarButton::Mode, TooltipTarget::PromptMode),
            (PromptToolbarButton::Recent, TooltipTarget::PromptRecent),
            (PromptToolbarButton::Folders, TooltipTarget::PromptFolders),
            (
                PromptToolbarButton::TempPrompt,
                TooltipTarget::PromptTempPrompt,
            ),
            (PromptToolbarButton::Undo, TooltipTarget::PromptUndo),
            (PromptToolbarButton::Redo, TooltipTarget::PromptRedo),
            (PromptToolbarButton::Save, TooltipTarget::PromptSave),
        ] {
            if let Some(area) = prompt_toolbar_button_rect_with_options(
                view.right_panel,
                button,
                mode,
                counter.as_deref(),
                !state.prompt_owner().is_remote(),
            ) {
                targets.push((target, area));
            }
        }
        if let (Some(page), Some(counter), Some(bar)) = (
            page_header.as_ref(),
            counter.as_deref(),
            prompt_toolbar_rect(view.right_panel),
        ) && let Some(controls) = toolbar_page_controls(bar, counter, page.arrows)
        {
            for (rect, target) in [
                (controls.prev, TooltipTarget::PromptPagePrev),
                (controls.counter, TooltipTarget::PromptPageCounter),
                (controls.next, TooltipTarget::PromptPageNext),
            ] {
                if rect.width > 0 {
                    targets.push((target, rect));
                }
            }
        }
        if let Some(rect) =
            ui::right_panel::prompt::frame::prompt_recent_close_rect(view.right_panel, state)
        {
            targets.push((TooltipTarget::PromptRecentClose, rect));
        }
        if let Some(rect) =
            ui::right_panel::prompt::frame::prompt_todo_collapse_rect(view.right_panel, state)
        {
            targets.push((TooltipTarget::PromptTodoCollapse, rect));
        }
        if let Some(rect) =
            ui::right_panel::prompt::frame::prompt_todo_jump_rect(view.right_panel, state)
        {
            targets.push((TooltipTarget::PromptTodoJump, rect));
        }
        if let Some(rect) =
            ui::right_panel::prompt::frame::prompt_todo_unbind_rect(view.right_panel, state)
        {
            targets.push((TooltipTarget::PromptTodoUnbind, rect));
        }
        if mode == crate::app::prompt::PromptMode::Editor {
            if let Some(rect) =
                ui::right_panel::prompt::frame::prompt_status_rect(view.right_panel, state)
            {
                targets.push((TooltipTarget::PromptTemplateStatus, rect));
            }
            if let Some(rect) =
                ui::right_panel::prompt::frame::prompt_sync_rect(view.right_panel, state)
            {
                targets.push((TooltipTarget::PromptAgentSync, rect));
            }
            let text_area =
                ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
            for hit in ui::right_panel::prompt::template_buttons(&state.prompt, text_area) {
                targets.push((
                    TooltipTarget::TemplateButton {
                        line: hit.line,
                        button: template_button_kind(hit.button),
                    },
                    hit.rect,
                ));
            }
            for hit in ui::right_panel::prompt::block_buttons(&state.prompt, text_area) {
                targets.push((
                    TooltipTarget::BlockButton {
                        line: hit.line,
                        button: block_button_kind(hit.button),
                    },
                    hit.rect,
                ));
            }
        }
    }
    // lx 底部状态行上下文数字与会话费用金额：独立全屏模式与平铺模式共用真实状态行几何。
    if state.standalone_lx {
        if let Some(pane_id) = state.standalone_pane_id()
            && let Some(pane) = state.pane_anywhere(pane_id)
            && !lx_overlay_blocks_cost_tooltip(&pane.lx)
        {
            if let Some(ctx_area) =
                ui::main_content::lx::status_context_rect(view.main_content, &pane.lx)
            {
                targets.push((TooltipTarget::LxContext(pane_id), ctx_area));
            }
            if let Some(cost_area) =
                ui::main_content::lx::status_cost_rect(view.main_content, &pane.lx)
            {
                targets.push((TooltipTarget::LxSessionCost(pane_id), cost_area));
            }
        }
    } else if view.main_content.width > 0
        && view.main_content.height > 0
        && !(state.prompt_left && state.panes_collapsed && !view.compact)
    {
        let tab = state.active_tab();
        for (pane_id, pane_rect) in crate::tiling::pane_rects(&tab.layout, view.main_content, 1, 1)
        {
            if let Some(pane) = tab.pane(pane_id)
                && pane.is_lx_host()
                && !lx_overlay_blocks_cost_tooltip(&pane.lx)
            {
                let inner = Block::bordered().inner(pane_rect);
                if let Some(ctx_area) = ui::main_content::lx::status_context_rect(inner, &pane.lx) {
                    targets.push((TooltipTarget::LxContext(pane_id), ctx_area));
                }
                if let Some(cost_area) = ui::main_content::lx::status_cost_rect(inner, &pane.lx) {
                    targets.push((TooltipTarget::LxSessionCost(pane_id), cost_area));
                }
            }
        }
    }
    targets
}

/// lx 页内存在覆盖底栏/交互的浮层面板时抑制费用 tooltip。
fn lx_overlay_blocks_cost_tooltip(lx: &crate::app::state::Lx) -> bool {
    lx.slash.is_some()
        || lx.mention_open()
        || lx.refer_panel().is_some()
        || lx.paste_panel().is_some()
        || lx.text_paste_panel().is_some()
}

/// 绘制 lx 状态栏上下文占用多行明细 tooltip（优先贴锚点左缘显示在正上方，放不下再翻下或逐级降级）。
fn render_context_tooltip(
    frame: &mut Frame<'_>,
    screen: Rect,
    anchor: Rect,
    state: &AppState,
    pane_id: crate::tiling::PaneId,
) -> Option<Rect> {
    if screen.width < 6 || screen.height < 3 {
        return None;
    }
    let above_space = anchor.y.saturating_sub(screen.y);
    let below_space = screen.bottom().saturating_sub(anchor.y.saturating_add(1));
    let max_box_height = above_space.max(below_space).min(screen.height);
    if max_box_height < 3 {
        return None;
    }
    let max_inner_width = usize::from(screen.width.saturating_sub(4));
    let max_inner_height = usize::from(max_box_height.saturating_sub(2));
    let lines = text::context_tooltip_lines(state, pane_id, max_inner_width, max_inner_height)?;
    let max_line_w = lines
        .iter()
        .map(|l| unicode_width::UnicodeWidthStr::width(l.as_str()))
        .max()
        .unwrap_or(0);
    let width = u16::try_from(max_line_w.saturating_add(4))
        .unwrap_or(u16::MAX)
        .min(screen.width);
    let height = u16::try_from(lines.len().saturating_add(2)).unwrap_or(u16::MAX);
    if width < 4 || height > screen.height {
        return None;
    }
    let y = if anchor.y >= screen.y.saturating_add(height) {
        anchor.y.saturating_sub(height)
    } else if anchor.y.saturating_add(1).saturating_add(height) <= screen.bottom() {
        anchor.y.saturating_add(1)
    } else {
        return None;
    };
    let x = anchor
        .x
        .min(screen.right().saturating_sub(width))
        .max(screen.x);
    let area = Rect::new(x, y, width, height);
    clear::render(frame, area);
    let block = Block::bordered().border_style(style::muted());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return Some(area);
    }
    let rendered_lines: Vec<Line<'static>> = lines
        .into_iter()
        .enumerate()
        .map(|(idx, line)| {
            let line_style = if idx == 0 {
                style::text()
            } else {
                style::muted()
            };
            Line::from(Span::styled(format!(" {line}"), line_style))
        })
        .collect();
    frame.render_widget(Paragraph::new(rendered_lines), inner);
    Some(area)
}

/// 绘制 lx 右下角会话费用多行明细 tooltip（优先贴右缘显示在金额正上方，放不下再翻下或隐藏）。
fn render_session_cost_tooltip(
    frame: &mut Frame<'_>,
    screen: Rect,
    anchor: Rect,
    state: &AppState,
    pane_id: crate::tiling::PaneId,
) -> Option<Rect> {
    if screen.width < 6 || screen.height < 4 {
        return None;
    }
    // 内边距：左右边框 2 列 + 左右留白 2 列 = 4 列。
    let max_inner_width = usize::from(screen.width.saturating_sub(4));
    let lines = text::session_cost_tooltip_lines(state, pane_id, max_inner_width)?;
    let max_line_w = lines
        .iter()
        .map(|l| unicode_width::UnicodeWidthStr::width(l.as_str()))
        .max()
        .unwrap_or(0);
    let width = u16::try_from(max_line_w.saturating_add(4))
        .unwrap_or(u16::MAX)
        .min(screen.width);
    let height = u16::try_from(lines.len().saturating_add(2)).unwrap_or(u16::MAX);
    if width < 4 || height > screen.height {
        return None;
    }
    // 优先贴右边缘放在金额正上方；上方不够高时翻到下方。
    let y = if anchor.y >= screen.y.saturating_add(height) {
        anchor.y.saturating_sub(height)
    } else if anchor.y.saturating_add(1).saturating_add(height) <= screen.bottom() {
        anchor.y.saturating_add(1)
    } else {
        return None;
    };
    let x = anchor
        .right()
        .saturating_sub(width)
        .min(screen.right().saturating_sub(width))
        .max(screen.x);
    let area = Rect::new(x, y, width, height);
    clear::render(frame, area);
    let block = Block::bordered().border_style(style::muted());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return Some(area);
    }
    let rendered_lines: Vec<Line<'static>> = lines
        .into_iter()
        .enumerate()
        .map(|(idx, line)| {
            let line_style = if idx == 0 {
                style::text()
            } else {
                style::muted()
            };
            Line::from(Span::styled(format!(" {line}"), line_style))
        })
        .collect();
    frame.render_widget(Paragraph::new(rendered_lines), inner);
    Some(area)
}

/// app 侧目标枚举与 ui 按钮种类的映射。
fn template_button_kind(
    button: ui::right_panel::prompt::TemplateBlockButton,
) -> TemplateButtonKind {
    match button {
        ui::right_panel::prompt::TemplateBlockButton::Copy => TemplateButtonKind::Copy,
        ui::right_panel::prompt::TemplateBlockButton::Clean => TemplateButtonKind::Clean,
        ui::right_panel::prompt::TemplateBlockButton::Delete => TemplateButtonKind::Delete,
    }
}

/// 补充块按钮 → app 侧种类。
fn block_button_kind(button: ui::right_panel::prompt::BlockButton) -> BlockButtonKind {
    match button {
        ui::right_panel::prompt::BlockButton::Copy => BlockButtonKind::Copy,
        ui::right_panel::prompt::BlockButton::Clean => BlockButtonKind::Clean,
        ui::right_panel::prompt::BlockButton::Delete => BlockButtonKind::Delete,
    }
}

/// tooltip 矩形：按钮下一行、以按钮中心水平对齐并夹取进屏幕；下方放不下时翻到按钮上方。
/// 宽度取标题与正文较长者加边框内边距（对齐 toast 盒宽语义）。
fn rect(screen: Rect, anchor: Rect, title: &str, hint: &str) -> Option<Rect> {
    if screen.width == 0 || screen.height == 0 {
        return None;
    }
    let text = title.chars().count().max(hint.chars().count());
    let width = u16::try_from(text.saturating_add(4))
        .unwrap_or(u16::MAX)
        .min(screen.width);
    if width == 0 {
        return None;
    }
    let height = 3.min(screen.height);
    let below = anchor.y.saturating_add(1);
    let y = if below.saturating_add(height) <= screen.bottom() {
        below
    } else {
        anchor.y.saturating_sub(height).max(screen.y)
    };
    let centered = anchor
        .x
        .saturating_add(anchor.width.saturating_sub(width) / 2);
    let x = centered
        .min(screen.right().saturating_sub(width))
        .max(screen.x);
    Some(Rect::new(x, y, width, height))
}

#[cfg(test)]
mod tests;
