//! 四视图置顶头交互更新：点击置顶用户消息跳回首行、点击置顶大折叠头收起并精准锚定。

use crate::app::state::{AppState, StickyTargetSurface};
use crate::tiling::PaneId;

/// 点击置顶用户消息行：将对应视图滚回该用户消息开头，退出贴底跟随并清除抑制记忆与选区。
pub fn jump_sticky_prompt(
    state: &mut AppState,
    pane: PaneId,
    surface: StickyTargetSurface,
    target_row: usize,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let changed = match surface {
        StickyTargetSurface::MainChat => {
            target.lx.chat.follow_bottom = false;
            target.lx.chat.history_scroll = target_row;
            target.lx.chat.viewport_top = Some(target_row);
            target.lx.chat.suppressed_prompt_header = None;
            true
        }
        StickyTargetSurface::TaskAgents => {
            let active = target
                .lx
                .task
                .as_ref()
                .and_then(|page| page.detail_agent_index(&target.lx.agents));
            let Some(run) = active.and_then(|idx| target.lx.agents.runs.get_mut(idx)) else {
                return false;
            };
            run.follow = false;
            run.scroll = target_row;
            run.chat.suppressed_prompt_header = None;
            true
        }
        StickyTargetSurface::TaskBtw => {
            let Some(thread) = target.lx.btw.active_thread_mut() else {
                return false;
            };
            thread.follow = false;
            thread.scroll = target_row;
            thread.chat.suppressed_prompt_header = None;
            true
        }
        StickyTargetSurface::TaskExternal => {
            let active = target
                .lx
                .task
                .as_ref()
                .and_then(|page| page.detail_external_index(&target.lx.external_agents));
            if let Some(run) = active.and_then(|idx| target.lx.external_agents.runs.get_mut(idx)) {
                run.chat.suppressed_prompt_header = None;
            }
            let Some(page) = target.lx.task.as_mut() else {
                return false;
            };
            page.external_follow = false;
            page.external_scroll = target_row;
            true
        }
    };
    if changed {
        crate::app::update::clear_lx_selection(state);
    }
    changed
}

/// 点击置顶大折叠头：立即收起该组，并将视口精准定位到收起后的 `» ...` 摘要行。
///
/// 关键技巧：在调用 `toggle_summary_group` **之前**把 `scroll` / `viewport_top`
/// 设为 `header_start` 并退出 `follow_bottom`；下一帧 `resolve_*` 重建快照前
/// `anchor_at(&old_snapshot, header_start, width)` 会精准锁定
/// `BlockSource::ToolSummaryHeader`（`offset = 0`），折叠后 `same_anchor_source`
/// 1:1 匹配到新的折叠摘要行，像素级零跳动落位。
pub fn collapse_sticky_summary(
    state: &mut AppState,
    pane: PaneId,
    surface: StickyTargetSurface,
    message_id: &str,
    anchor_call_id: &str,
    header_start: usize,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let changed = match surface {
        StickyTargetSurface::MainChat => {
            if !target
                .lx
                .chat
                .has_summary_anchor(message_id, anchor_call_id)
            {
                return false;
            }
            target.lx.chat.follow_bottom = false;
            target.lx.chat.history_scroll = header_start;
            target.lx.chat.viewport_top = Some(header_start);
            target.lx.chat.suppressed_prompt_header = None;
            target
                .lx
                .chat
                .toggle_summary_group(message_id, anchor_call_id)
        }
        StickyTargetSurface::TaskAgents => {
            let active = target
                .lx
                .task
                .as_ref()
                .and_then(|page| page.detail_agent_index(&target.lx.agents));
            let Some(run) = active.and_then(|idx| target.lx.agents.runs.get_mut(idx)) else {
                return false;
            };
            if !run.chat.has_summary_anchor(message_id, anchor_call_id) {
                return false;
            }
            run.follow = false;
            run.scroll = header_start;
            run.chat.suppressed_prompt_header = None;
            let toggled = run.chat.toggle_summary_group(message_id, anchor_call_id);
            if toggled {
                run.rows_dirty = true;
            }
            toggled
        }
        StickyTargetSurface::TaskBtw => {
            let Some(thread) = target.lx.btw.active_thread_mut() else {
                return false;
            };
            if !thread.chat.has_summary_anchor(message_id, anchor_call_id) {
                return false;
            }
            thread.follow = false;
            thread.scroll = header_start;
            thread.chat.suppressed_prompt_header = None;
            let toggled = thread.chat.toggle_summary_group(message_id, anchor_call_id);
            if toggled {
                thread.rows_dirty = true;
            }
            toggled
        }
        StickyTargetSurface::TaskExternal => {
            let active = target
                .lx
                .task
                .as_ref()
                .and_then(|page| page.detail_external_index(&target.lx.external_agents));
            let Some(run) = active.and_then(|idx| target.lx.external_agents.runs.get_mut(idx))
            else {
                return false;
            };
            if !run.chat.has_summary_anchor(message_id, anchor_call_id) {
                return false;
            }
            run.chat.suppressed_prompt_header = None;
            let toggled = run.chat.toggle_summary_group(message_id, anchor_call_id);
            if toggled && let Some(page) = target.lx.task.as_mut() {
                page.external_follow = false;
                page.external_rows_dirty = true;
                let max = page
                    .external_total_rows
                    .saturating_sub(page.external_visible);
                page.external_scroll = if page.external_total_rows > 0 {
                    header_start.min(max)
                } else {
                    header_start
                };
            }
            toggled
        }
    };
    if changed {
        crate::app::update::clear_lx_selection(state);
    }
    changed
}
