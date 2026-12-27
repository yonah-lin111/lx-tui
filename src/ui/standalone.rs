//! 独立单窗口 `lx` 全屏渲染：无工作区外框，直接铺满终端。
//!
//! 只读状态、只写 Buffer；工作区模式的侧栏、标签栏与 Prompt 右栏一律不参与。

use ratatui::Frame;
use ratatui::layout::Rect;

use crate::app::state::AppState;
use crate::config::Config;
use crate::ui::layout::ViewLayout;
use crate::ui::{self, main_content, overlay, toast, tooltip};

/// 独立 `lx` 窗口无工作区三栏外框时的最小可用尺寸。
pub(crate) const MIN_WIDTH: u16 = 8;
pub(crate) const MIN_HEIGHT: u16 = 5;

/// 独立窗口使用的空壳布局：主内容占满屏幕，其余容器为零矩形。
pub(crate) fn view(area: Rect) -> ViewLayout {
    ViewLayout {
        left_panel: Rect::ZERO,
        tab_bar: Rect::ZERO,
        main_content: area,
        right_panel: Rect::ZERO,
        right_panel_left: false,
        compact_header: Rect::ZERO,
        compact_left_button: Rect::ZERO,
        compact_right_button: Rect::ZERO,
        compact_exit_button: Rect::ZERO,
        compact: false,
    }
}

/// 渲染独立 `lx` 窗口；返回硬件光标位置（由事件循环写入终端）。
pub(crate) fn render(
    frame: &mut Frame<'_>,
    state: &AppState,
    config: &Config,
    cache: &mut ui::RenderCache,
) {
    let area = frame.area();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        ui::render_min_size_notice_dims(frame, area, MIN_WIDTH, MIN_HEIGHT);
        return;
    }
    let Some(pane_id) = state.standalone_pane_id() else {
        return;
    };
    let Some(pane) = state.pane_anywhere(pane_id) else {
        return;
    };
    let selection = state
        .lx_selection
        .as_ref()
        .filter(|selection| selection.pane() == pane_id);
    let oc_ctx = main_content::lx::OpenClawUiContext {
        runtime: &state.openclaw,
        config: &state.openclaw_config,
        now_ms: main_content::lx::current_epoch_ms(),
        notice_count: state.openclaw_notices.len(),
        notice_has_failure: state.openclaw_notices.iter().any(|n| n.kind.is_failure()),
    };
    let lx_cursor = main_content::lx::render_with_context(
        area,
        frame.buffer_mut(),
        &pane.lx,
        true,
        selection,
        cache.pane(pane_id),
        main_content::lx::LxRenderContext {
            sandbox_mode: state.effective_sandbox_for_pane(pane_id).mode,
            openclaw: Some(oc_ctx),
            custom_paste_items: &state.paste_config.custom_items,
            ai_web_prompts: &state.ai_web_prompts,
            show_input_cwd: !state.nested_in_tui,
        },
    )
    .map(|(row, col)| (area.x.saturating_add(col), area.y.saturating_add(row)));

    // 模态浮层晚于对话页绘制；浮层打开时硬件光标归浮层输入框。
    let view = view(area);
    let tooltip_area = tooltip::render(frame, area, state, &view);
    let overlay_cursor = overlay::render(frame, area, state);
    let rects = [(pane_id, area)];
    let toast_area = toast::render(frame, area, state, &view, &rects, config);

    let cursor = match state.overlay {
        Some(_) => overlay_cursor,
        None => lx_cursor,
    };
    if let Some(position) = cursor.filter(|position| {
        !tooltip_area
            .into_iter()
            .chain(toast_area)
            .any(|box_area| box_area.contains((*position).into()))
    }) {
        frame.set_cursor_position(position);
    }
}

#[cfg(test)]
mod tests;
