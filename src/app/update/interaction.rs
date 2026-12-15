//! 界面交互：分割线拖拽、悬停高亮、toast/tooltip 提示与 tick 定时器。

use std::time::{Duration, Instant};

use ratatui::layout::Rect;

use crate::app::state::AppState;
use crate::app::toast::Toast;
use crate::app::tooltip::{Tooltip, TooltipTarget};
use crate::tiling::{BoundaryHit, PaneId};

use super::editor::prompt_item_editing;
use super::prompt::commit_editing_prompt;
use super::selection::{clear_selection, tick_selection_autoscroll};

/// prompt 自动保存静置时长：条目编辑停止输入约 800ms 后提交落库。
const PROMPT_AUTOSAVE_DELAY: Duration = Duration::from_millis(800);

/// 交换主区窗格与 prompt 栏的左右位置：翻转所在侧、两栏都恢复展开，
/// 宽度按位置模型重置——prompt 落在左列取 `available - side_width`，落回右列取 `side_width`。
pub fn swap_prompt_side(state: &mut AppState, available: u16, side_width: u16) {
    state.prompt_left = !state.prompt_left;
    state.prompt_collapsed = false;
    state.panes_collapsed = false;
    state.prompt_width = if state.prompt_left {
        available.saturating_sub(side_width)
    } else {
        side_width
    };
}

/// 在 prompt 右栏分割线上开始拖拽；清除已有选区。
pub fn begin_prompt_resize(state: &mut AppState) {
    clear_selection(state);
    state.resizing_prompt = true;
}

/// 拖拽中更新右栏宽度；未处于拖拽时忽略。
pub fn drag_prompt(state: &mut AppState, width: u16) {
    if state.resizing_prompt {
        state.prompt_width = width;
    }
}

/// 结束右栏拖拽。
pub fn end_prompt_resize(state: &mut AppState) {
    state.resizing_prompt = false;
}

/// 在侧栏分割线上开始拖拽；清除已有选区。
pub fn begin_sidebar_resize(state: &mut AppState) {
    clear_selection(state);
    state.resizing_sidebar = true;
}

/// 拖拽中更新侧栏宽度；未处于拖拽时忽略。
pub fn drag_sidebar(state: &mut AppState, width: u16) {
    if state.resizing_sidebar {
        state.sidebar_width = width;
    }
}

/// 结束侧栏拖拽。
pub fn end_sidebar_resize(state: &mut AppState) {
    state.resizing_sidebar = false;
}

/// 在主区窗格分割线上开始拖拽；清除已有选区。
pub fn begin_pane_resize(state: &mut AppState, hit: BoundaryHit) {
    clear_selection(state);
    state.resizing_pane = Some(hit);
}

/// 拖拽中把分割线移到 `pos`（水平分割为屏幕列，垂直分割为屏幕行）；未处于该拖拽或调整失败时返回 false。
pub fn drag_pane_boundary(
    state: &mut AppState,
    hit: BoundaryHit,
    area: Rect,
    pos: u16,
    min_width: u16,
    min_height: u16,
) -> bool {
    if state.resizing_pane != Some(hit) {
        return false;
    }
    state
        .active_tab_mut()
        .layout
        .resize_boundary(hit, area, pos, min_width, min_height)
}

/// 结束主区窗格拖拽。
pub fn end_pane_resize(state: &mut AppState) {
    if state.resizing_pane.take().is_some() {
        super::workspace::mark_workspace_layout_dirty(state, state.active_workspace);
    }
}

/// 更新主区窗格分割线悬停状态；返回是否发生变化。
pub fn set_pane_hover(state: &mut AppState, hover: Option<BoundaryHit>) -> bool {
    if state.pane_hover == hover {
        return false;
    }
    state.pane_hover = hover;
    true
}

/// 更新侧栏分割线悬停状态；返回是否发生变化。
pub fn set_sidebar_hover(state: &mut AppState, hover: bool) -> bool {
    if state.sidebar_hover == hover {
        return false;
    }
    state.sidebar_hover = hover;
    true
}

/// 更新右栏分割线悬停状态；返回是否发生变化。
pub fn set_prompt_hover(state: &mut AppState, hover: bool) -> bool {
    if state.prompt_hover == hover {
        return false;
    }
    state.prompt_hover = hover;
    true
}

/// 更新侧栏工作区列表悬停项；返回是否发生变化。
pub fn set_workspace_hover(state: &mut AppState, hover: Option<usize>) -> bool {
    if state.workspace_hover == hover {
        return false;
    }
    state.workspace_hover = hover;
    true
}

/// 更新侧栏未打开（灰色）worktree 行悬停路径；返回是否发生变化。
pub fn set_workspace_unopened_hover(
    state: &mut AppState,
    hover: Option<std::path::PathBuf>,
) -> bool {
    if state.workspace_unopened_hover == hover {
        return false;
    }
    state.workspace_unopened_hover = hover;
    true
}

/// 更新标签栏悬停标签；返回是否发生变化。
pub fn set_tab_hover(state: &mut AppState, hover: Option<usize>) -> bool {
    if state.tab_hover == hover {
        return false;
    }
    state.tab_hover = hover;
    true
}

/// 更新提示词列表悬停行；返回是否发生变化。
pub fn set_prompt_tree_hover(state: &mut AppState, hover: Option<usize>) -> bool {
    if state.prompt_tree_hover == hover {
        return false;
    }
    state.prompt_tree_hover = hover;
    true
}

/// 展示 toast；单条替换并重置倒计时。
pub fn show_toast(state: &mut AppState, toast: Toast) {
    if let Some(pane) = toast.anchor
        && let Some(target) = state.pane_mut_anywhere(pane)
    {
        target.lx.toast = None;
    }
    state.toast = Some(toast);
}

/// 在指定窗格**自己的** toast 槽展示反馈（单条替换并重置倒计时）。
///
/// lx 页的反馈必须停在触发它的窗格里（见 `AppState.toast` 与 `Lx.toast` 的注释）：
/// 全局槽只有一个，且锚点容器放不下时会降级到屏幕顶部居中、横跨整个窗口。
/// 窗格不存在时静默丢弃——没有可落地的页面，就不该凭空造一条全局提示。
pub fn show_lx_toast(state: &mut AppState, pane: PaneId, toast: Toast) {
    if state.is_right_web_pane(pane) && !state.is_right_web_visible() {
        state.right_web.lx.toast = None;
        let mut global = toast;
        global.anchor = None;
        show_toast(state, global);
        return;
    }
    if state.toast.as_ref().and_then(|current| current.anchor) == Some(pane) {
        state.toast = None;
    }
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.toast = Some(toast);
    }
}

/// 关闭当前全局 toast；返回是否确实清除。
pub fn dismiss_toast(state: &mut AppState) -> bool {
    state.toast.take().is_some()
}

/// 锚点可选的反馈分派：
/// - 若当前打开了居中模态弹窗（`Overlay` 非 `Menu`），一律走全局 `AppState.toast`（`anchor: None`），
///   在屏幕顶部居中绘制且晚于模态渲染，避免落在底层固定容器里被模态压暗或遮挡；
/// - 否则有锚点且锚点窗格是 lx 页 → 落该窗格自己的槽；
/// - 锚点窗格已关闭且不是 prompt 栏 → 清空 anchor 后降级到全局槽，避免指向已不存在的容器；
/// - 其余情况（无锚点、锚点是终端视图或 prompt 栏）保持全局 toast。
pub fn show_toast_at(state: &mut AppState, anchor: Option<PaneId>, toast: Toast) {
    let mut toast = toast;
    if state
        .overlay
        .as_ref()
        .is_some_and(|overlay| !matches!(overlay, crate::app::overlay::Overlay::Menu(_)))
    {
        toast.anchor = None;
        show_toast(state, toast);
        return;
    }
    match anchor {
        Some(pane) if state.is_lx_pane(pane) => {
            show_lx_toast(state, pane, toast);
        }
        Some(pane) => {
            if state.pane_anywhere(pane).is_none()
                && pane != state.prompt.id()
                && pane != state.docs.id()
            {
                toast.anchor = None;
            }
            show_toast(state, toast);
        }
        None => show_toast(state, toast),
    }
}

/// 把反馈送到所有绑定该会话的 lx 窗格（会话级效应没有单一窗格可比锚定）。
///
/// 返回是否确实投递到了至少一个窗格；没有 lx 窗格绑定时调用方应回退到全局 toast。
pub fn show_lx_toast_for_session(state: &mut AppState, session_id: &str, toast: Toast) -> bool {
    let panes: Vec<PaneId> = state
        .all_lx_pane_ids()
        .into_iter()
        .filter(|pane| {
            state.is_lx_pane(*pane)
                && state
                    .pane_anywhere(*pane)
                    .is_some_and(|target| target.lx.chat.session_id.as_deref() == Some(session_id))
        })
        .collect();
    if panes.is_empty() {
        return false;
    }
    for pane in panes {
        show_lx_toast(state, pane, toast.clone());
    }
    true
}

/// 关闭指定窗格的 toast；返回是否确实清除。
pub fn dismiss_lx_toast(state: &mut AppState, pane: PaneId) -> bool {
    state
        .pane_mut_anywhere(pane)
        .is_some_and(|target| target.lx.toast.take().is_some())
}

/// 更新指定窗格 toast 的悬停状态；返回是否发生变化。
pub fn set_lx_toast_hover(state: &mut AppState, pane: PaneId, hovered: bool) -> bool {
    let Some(toast) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.toast.as_mut())
    else {
        return false;
    };
    if toast.hovered() == hovered {
        return false;
    }
    toast.set_hovered(hovered);
    true
}

/// 清除已过期的 lx 窗格 toast；返回是否发生变化。
fn expire_lx_toasts(state: &mut AppState, now: Instant) -> bool {
    let mut changed = false;
    for pane in state.all_lx_pane_ids() {
        if let Some(target) = state.pane_mut_anywhere(pane)
            && target
                .lx
                .toast
                .as_ref()
                .is_some_and(|toast| toast.is_expired(now))
        {
            target.lx.toast = None;
            changed = true;
        }
    }
    changed
}

/// 更新 toast 悬停状态；返回是否发生变化。
pub fn set_toast_hover(state: &mut AppState, hovered: bool) -> bool {
    let Some(toast) = state.toast.as_mut() else {
        return false;
    };
    if toast.hovered() == hovered {
        return false;
    }
    toast.set_hovered(hovered);
    true
}

/// 更新 tooltip 悬停目标：目标不变保持计时，变化则整体替换并重新计时；返回是否变化。
pub fn set_tooltip_target(
    state: &mut AppState,
    target: Option<TooltipTarget>,
    now: Instant,
) -> bool {
    match (state.tooltip.as_ref().map(|tooltip| tooltip.target), target) {
        (None, None) => false,
        (Some(current), Some(target)) if current == target => false,
        (_, target) => {
            state.tooltip = target.map(|target| Tooltip::new(target, now));
            true
        }
    }
}

/// 立即清除 tooltip（左键按下、拖拽或浮层接管）；返回是否发生变化。
pub fn clear_tooltip(state: &mut AppState) -> bool {
    state.tooltip.take().is_some()
}

/// 清除已过期的 toast、提升到时的 tooltip、推进拖选边缘自动滚动；返回是否发生变化。
pub fn tick(state: &mut AppState, now: Instant) -> bool {
    let expired = state
        .toast
        .as_ref()
        .is_some_and(|toast| toast.is_expired(now));
    if expired {
        state.toast = None;
    }
    // 窗格内的 lx 反馈与全局 toast 同一套到期语义（hover 期间不过期）。
    let lx_expired = expire_lx_toasts(state, now);
    let revealed = state
        .tooltip
        .as_mut()
        .is_some_and(|tooltip| tooltip.reveal(now));
    let title_synced = super::agent_title::tick_agent_title_sync(state, now);
    let saved = tick_prompt_autosave(state, now);
    let docs_saved = tick_docs_autosave(state, now);
    let scrolled = tick_selection_autoscroll(state, now);
    // `/resume` 面板停留期间刷新"现在"，相对时间随之自然推进。
    let retimed = tick_slash_panel_clock(state);
    let recapped = super::chat::recap::tick_recap(state, now);
    let catalog_refreshed = tick_models_catalog_refresh(state, now);
    let hooks_ticked =
        super::chat::tick_hooks(state, u64::try_from(crate::db::now_ms()).unwrap_or(0));
    let todo_date_synced = super::todo::sync_todo_today_date(state);
    expired
        || lx_expired
        || revealed
        || title_synced
        || saved
        || docs_saved
        || scrolled
        || retimed
        || recapped
        || catalog_refreshed
        || hooks_ticked
        || todo_date_synced
}

/// 后台定期刷新内置模型目录间隔（5 分钟）。
pub const MODELS_CATALOG_REFRESH_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// 检查后台模型目录刷新到期时刻：到点推入一次静默刷新效应并顺延 5 分钟。
pub(crate) fn tick_models_catalog_refresh(state: &mut AppState, now: Instant) -> bool {
    let Some(due) = state.models_catalog_refresh_due else {
        return false;
    };
    if now < due {
        return false;
    }
    state.models_catalog_refresh_due = Some(now + MODELS_CATALOG_REFRESH_INTERVAL);
    state
        .effects
        .push(crate::app::effects::Effect::RefreshModelsCatalog {
            pane: None,
            provider_id: None,
        });
    true
}

/// 刷新打开中的 `/resume` / `/fork` 面板时间戳；返回是否有面板需要重绘。
///
/// 只改面板自身的时间快照，不触碰列表内容与窗口状态——渲染层据此得到新的相对时间。
fn tick_slash_panel_clock(state: &mut AppState) -> bool {
    let now_ms = crate::db::now_ms();
    let ids = state.all_lx_pane_ids();
    let mut changed = false;
    for id in ids {
        let Some(pane) = state.pane_mut_anywhere(id) else {
            continue;
        };
        let panel_changed = match pane.lx.slash.as_mut() {
            Some(crate::app::state::SlashPanel::History(panel)) if panel.now_ms != now_ms => {
                // 同一毫秒内不重复标记变化，避免空转重绘。
                panel.now_ms = now_ms;
                true
            }
            Some(crate::app::state::SlashPanel::Fork(panel)) if panel.now_ms != now_ms => {
                panel.now_ms = now_ms;
                true
            }
            _ => false,
        };
        changed |= panel_changed;
    }
    changed
}

/// 自动保存轮询：条目编辑视图下缓冲静置达标后提交落库并回到已保存态；
/// 临时提示词与树视图不参与；粘贴提案未收束时占位文本不得落库；返回是否触发保存。
fn tick_prompt_autosave(state: &mut AppState, now: Instant) -> bool {
    if !prompt_item_editing(state)
        || state.prompt.paste_proposal_open()
        || !state.prompt.autosave_due(now, PROMPT_AUTOSAVE_DELAY)
    {
        return false;
    }
    // 不预先标记已保存：保存成功回执由服务按修订号确认；失败保持脏状态重试。
    commit_editing_prompt(state);
    true
}

/// Docs 自动保存轮询：编辑视图下缓冲静置 800ms 后提交落库；粘贴提案未收束时不落库。
fn tick_docs_autosave(state: &mut AppState, now: Instant) -> bool {
    if !super::docs::docs_item_editing(state)
        || state.docs.paste_proposal_open()
        || !state.docs.autosave_due(now, PROMPT_AUTOSAVE_DELAY)
    {
        return false;
    }
    super::docs::commit_editing_doc(state);
    true
}

/// 最近一次定时到期时间（toast 消失、tooltip 显示、自动滚动或 prompt 自动保存）；
/// 事件循环据此安排唤醒。
pub fn next_deadline(state: &AppState) -> Option<Instant> {
    let toast = state.toast.as_ref().and_then(Toast::next_deadline);
    // 窗格内的 lx 反馈同样需要唤醒：否则没人 tick，提示会一直挂在屏幕上。
    let lx_toast = state
        .all_lx_pane_ids()
        .into_iter()
        .filter_map(|pane| state.pane_anywhere(pane))
        .filter_map(|target| target.lx.toast.as_ref())
        .filter_map(Toast::next_deadline)
        .min();
    let tooltip = state.tooltip.as_ref().and_then(Tooltip::next_deadline);
    let autoscroll = state
        .selection_autoscroll
        .map(|autoscroll| autoscroll.next_at);
    let lx_autoscroll = state
        .lx_selection_autoscroll
        .map(|autoscroll| autoscroll.next_at);
    let drag_autoscroll = state.drag_autoscroll.map(|autoscroll| autoscroll.next_at);
    let autosave = prompt_item_editing(state)
        .then(|| state.prompt.autosave_deadline(PROMPT_AUTOSAVE_DELAY))
        .flatten();
    let docs_autosave = super::docs::docs_item_editing(state)
        .then(|| state.docs.autosave_deadline(PROMPT_AUTOSAVE_DELAY))
        .flatten();
    let title_sync = (!state.prompt.paste_proposal_open())
        .then(|| state.agent_title_sync.map(|pending| pending.due_at))
        .flatten();
    let slash_clock = state
        .all_lx_pane_ids()
        .into_iter()
        .filter_map(|pane| state.pane_anywhere(pane))
        .any(|target| {
            matches!(
                target.lx.slash.as_ref(),
                Some(
                    crate::app::state::SlashPanel::History(_)
                        | crate::app::state::SlashPanel::Fork(_)
                )
            )
        })
        .then(|| Instant::now() + std::time::Duration::from_secs(5));
    let recap = state.recap_due_at;
    let recap_elapsed = state
        .all_pane_ids()
        .into_iter()
        .filter_map(|pane| state.pane_anywhere(pane))
        .any(|target| target.lx.recap.pending.is_some())
        .then(|| Instant::now() + std::time::Duration::from_secs(1));
    // 新建 Agent 标签的启动命令：空闲等待必须由这个到期点唤醒，否则会睡到下一个事件。
    let agent_launch = state
        .all_active_pty_pane_ids()
        .into_iter()
        .filter_map(|pane| state.pane_anywhere(pane))
        .filter_map(|target| target.pending_launch.as_ref())
        .map(|launch| launch.at)
        .min();
    // 启动恢复的终端 Agent 5 秒宽限截止时刻：无新输出时也必须按时唤醒收敛幽灵条目。
    let restoring_agent = state
        .all_active_pty_pane_ids()
        .into_iter()
        .filter_map(|pane| state.pane_anywhere(pane))
        .filter(|target| target.kind == crate::app::state::PaneKind::Terminal && !target.exited)
        .filter_map(|target| target.restoring_agent.map(|(_, deadline)| deadline))
        .min();
    // `@` 面板 5s TTL 后台重扫：仅对当前聚焦/可见且处于等待 TTL 状态的编辑器安排唤醒。
    let prompt_rescan = state
        .prompt_focused()
        .then(|| state.prompt.next_mention_rescan_deadline())
        .flatten();
    let docs_rescan = state
        .docs_focused()
        .then(|| state.docs.next_mention_rescan_deadline())
        .flatten();
    let lx_rescan = state
        .active_tab()
        .layout
        .pane_ids()
        .into_iter()
        .chain(state.is_right_web_visible().then_some(state.right_web_id))
        .filter(|pane| state.is_lx_pane(*pane))
        .filter_map(|pane| state.pane_anywhere(pane))
        .flat_map(|target| {
            let main = target.lx.mention().next_rescan_deadline();
            let btw = target
                .lx
                .btw_editing()
                .then(|| {
                    target
                        .lx
                        .btw
                        .active_composer()
                        .and_then(|composer| composer.mention().next_rescan_deadline())
                })
                .flatten();
            let agent = target
                .lx
                .agents_editing()
                .then(|| {
                    target
                        .lx
                        .agent_edit_id()
                        .and_then(|id| target.lx.agents.composer(id))
                        .and_then(|composer| composer.editor().mention().next_rescan_deadline())
                })
                .flatten();
            [main, btw, agent]
        })
        .flatten()
        .min();
    let hooks_deadline = super::chat::next_hooks_deadline(
        state,
        Instant::now(),
        u64::try_from(crate::db::now_ms()).unwrap_or(0),
    );
    let catalog_refresh = state.models_catalog_refresh_due;
    [
        toast,
        lx_toast,
        tooltip,
        autoscroll,
        lx_autoscroll,
        drag_autoscroll,
        autosave,
        docs_autosave,
        title_sync,
        slash_clock,
        recap,
        recap_elapsed,
        agent_launch,
        restoring_agent,
        prompt_rescan,
        docs_rescan,
        lx_rescan,
        hooks_deadline,
        catalog_refresh,
    ]
    .into_iter()
    .flatten()
    .min()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_models_catalog_refresh_fires_once_and_advances_deadline() {
        let mut state = AppState::demo();
        let base = Instant::now();
        assert!(!tick_models_catalog_refresh(&mut state, base));

        let due = base + Duration::from_secs(10);
        state.models_catalog_refresh_due = Some(due);
        assert_eq!(next_deadline(&state), Some(due));
        assert!(!tick_models_catalog_refresh(&mut state, base));
        assert!(state.effects.is_empty());

        assert!(tick_models_catalog_refresh(&mut state, due));
        assert_eq!(
            state.models_catalog_refresh_due,
            Some(due + MODELS_CATALOG_REFRESH_INTERVAL)
        );
        assert_eq!(
            state
                .effects
                .iter()
                .filter(|effect| matches!(
                    effect,
                    crate::app::effects::Effect::RefreshModelsCatalog {
                        pane: None,
                        provider_id: None
                    }
                ))
                .count(),
            1
        );
        // 再次以同一时刻 tick 不会重复触发。
        assert!(!tick_models_catalog_refresh(&mut state, due));
    }
}
