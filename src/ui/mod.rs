//! 渲染层：只读取状态，禁止修改状态或执行 IO。

pub mod controls;
pub mod layout;
pub mod left_panel;
pub mod main_content;
pub mod markdown;
pub mod markdown_render;
pub mod mention;
pub mod overlay;
pub mod right_panel;
pub mod style;
pub mod tab_bar;
pub mod text;
pub mod toast;
pub mod tooltip;
pub mod trust;
pub mod widgets;

pub(crate) mod standalone;

pub use controls::*;

#[cfg(test)]
pub(crate) use controls::collapsed_content_x;

pub use left_panel::{
    add_workspace_button, agent_item_index_at, agent_list_rows, agent_scrollbar, agent_target_at,
    agents_blank_at, agents_section_at, left_panel_boundary_at, workspace_drop_index,
    workspace_group_toggle_at, workspace_history_blank_at, workspace_history_drop_index,
    workspace_history_group_toggle_at, workspace_history_list_rect, workspace_history_row_at,
    workspace_history_scrollbar, workspace_history_search_char_at, workspace_history_visible_rows,
    workspace_item_at, workspace_list_blank_at, workspace_list_rect, workspace_list_rows,
    workspace_mode_button, workspace_scrollbar, workspace_section_at, workspace_unopened_at,
};

#[cfg(test)]
pub use left_panel::agent_item_at;

pub use main_content::lx::{OpenClawAlertAction, openclaw_alert_hit, openclaw_alert_rect};

use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::widgets::{Paragraph, Wrap};

use crate::app::state::AppState;
use crate::config::Config;

pub(crate) use main_content::lx::{PaneCache, RenderCache};

/// 渲染整个界面（一次性缓存；供测试与无事件循环的调用方使用）。
pub fn render(frame: &mut Frame<'_>, state: &AppState, config: &Config) {
    render_cached(frame, state, config, &mut RenderCache::default());
}

/// 渲染整个界面；`cache` 跨帧复用历史几何快照。
pub(crate) fn render_cached(
    frame: &mut Frame<'_>,
    state: &AppState,
    config: &Config,
    cache: &mut RenderCache,
) {
    if state.standalone_lx {
        standalone::render(frame, state, config, cache);
        return;
    }
    let area = frame.area();
    if area.width < config.min_width || area.height < config.min_height {
        render_min_size_notice(frame, area, config);
        return;
    }

    let view = layout::compute_with_panel(
        area,
        config,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
        state.compact_panel(),
    );
    let pane_rects = if view.main_content.width == 0 || view.main_content.height == 0 {
        Vec::new()
    } else {
        crate::tiling::pane_rects(
            &state.active_tab().layout,
            view.main_content,
            config.min_pane_width,
            config.min_pane_height,
        )
    };
    if view.compact {
        widgets::compact_header::render(frame, &view, state);
    }

    let sidebar_cursor = if view.left_panel.width > 0 {
        if state.sidebar_collapsed && !view.compact {
            controls::render_collapsed_strip(frame, view.left_panel, true);
            None
        } else {
            let cursor = left_panel::render(frame, view.left_panel, state);
            controls::render_web_button(frame, &view, state);
            cursor
        }
    } else {
        None
    };
    tab_bar::render(frame, &view, state);
    if !view.compact {
        controls::render_exit_button(frame, &view);
    }
    // 主区折叠：只画右缘窄条，不渲染窗格内容（PTY 尺寸保持折叠前）。
    let pane_cursor = if state.prompt_left && state.panes_collapsed && !view.compact {
        controls::render_collapsed_strip(frame, view.main_content, false);
        None
    } else {
        main_content::panes::render_panes(frame, &pane_rects, state)
    };
    let prompt_cursor = right_panel::render(frame, &view, state)
        .or(pane_cursor)
        .or(sidebar_cursor);
    if !view.compact {
        controls::render_swap_button(frame, &view);
        controls::render_resize_hint(frame, &view, state);
    }
    controls::render_panel_buttons(frame, &view, state);
    // 引用文件夹浮层的边框按钮 tooltip 需绘制在浮层之上（常规 tooltip 早于浮层绘制会被盖住）。
    let border_tooltip_open = matches!(
        state.overlay,
        Some(
            crate::app::overlay::Overlay::ReferencedFolderMenu(_)
                | crate::app::overlay::Overlay::ReferencedFolderSearch(_)
        )
    );
    let tooltip_area = (!view.compact && !border_tooltip_open)
        .then(|| tooltip::render(frame, area, state, &view))
        .flatten();
    let overlay_cursor = overlay::render(frame, area, state);
    let alert_area = main_content::lx::draw_alert_banner(area, frame.buffer_mut(), state);
    let toast_area = toast::render(frame, area, state, &view, &pane_rects, config);
    let menu_tooltip_area = (!view.compact && border_tooltip_open)
        .then(|| tooltip::render(frame, area, state, &view))
        .flatten();

    // 浮层是模态：重命名等单行输入浮层接管硬件光标，其余浮层不显示光标。
    // 若光标位置被后绘制的 tooltip/toast/alert 盒覆盖，一并隐藏，避免硬件光标穿透浮层。
    let base_cursor = match state.overlay {
        Some(_) => overlay_cursor,
        None => prompt_cursor,
    };
    let cursor = base_cursor.filter(|position| {
        !tooltip_area
            .into_iter()
            .chain(menu_tooltip_area)
            .chain(alert_area)
            .chain(toast_area)
            .any(|box_area| box_area.contains((*position).into()))
    });
    if let Some(position) = cursor {
        frame.set_cursor_position(position);
    }
}

/// 终端尺寸不足时的提示。
pub(crate) fn render_min_size_notice(frame: &mut Frame<'_>, area: Rect, config: &Config) {
    render_min_size_notice_dims(frame, area, config.min_width, config.min_height);
}

/// 指定最小宽高阈值的终端尺寸不足提示（独立 `lx` 窗口使用自身 `8×5` 下限）。
pub(crate) fn render_min_size_notice_dims(
    frame: &mut Frame<'_>,
    area: Rect,
    min_width: u16,
    min_height: u16,
) {
    let message = format!("{} ({}x{})", text::MIN_SIZE_HINT, min_width, min_height);
    let line = Rect {
        y: area.y + area.height / 2,
        height: 1.min(area.height),
        ..area
    };
    frame.render_widget(
        Paragraph::new(message)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true }),
        line,
    );
}

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod tests;
