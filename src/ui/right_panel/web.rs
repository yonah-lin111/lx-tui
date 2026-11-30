//! 右侧统一容器 `Web` 面板体：直接复用 `ui::main_content::lx` 渲染全局 `state.right_web`。

use ratatui::Frame;
use ratatui::layout::Rect;

use crate::app::state::AppState;
use crate::tiling;
use crate::ui::{RenderCache, main_content};

/// 渲染右侧 `Web` 面板正文区，并把相对内容区的光标坐标换算为全屏绝对坐标。
pub(super) fn render(
    frame: &mut Frame<'_>,
    panel: Rect,
    state: &AppState,
    cache: &mut RenderCache,
) -> Option<(u16, u16)> {
    let inner = tiling::pane_inner_rect(panel);
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    let pane_id = state.right_web_id;
    let selection = state
        .lx_selection
        .as_ref()
        .filter(|sel| sel.pane() == pane_id);
    main_content::lx::render_with_context(
        inner,
        frame.buffer_mut(),
        &state.right_web.lx,
        state.web_focused(),
        selection,
        cache.pane(pane_id),
        main_content::lx::LxRenderContext {
            sandbox_mode: state.effective_sandbox_for_pane(pane_id).mode,
            openclaw: None,
            custom_paste_items: &state.paste_config.custom_items,
            ai_web_prompts: &state.ai_web_prompts,
            show_input_cwd: false,
        },
    )
    .map(|(row, col)| (inner.x.saturating_add(col), inner.y.saturating_add(row)))
}

#[cfg(test)]
mod tests;
