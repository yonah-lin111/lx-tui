//! OpenClaw 后台通知中心（Notice）状态机：弹窗打开、跨主机跳转、单条清除、全清与键鼠交互。

use std::time::Instant;

use crate::app::actions::OverlayKey;
use crate::app::overlay::Overlay;
use crate::app::overlay::openclaw_notice::{OpenClawNoticeDialog, OpenClawNoticeHit};
use crate::app::state::{AppState, LxEntry, PaneView};
use crate::app::toast::{Toast, ToastKind};
use crate::tiling::PaneId;
use crate::ui::overlay::NoticeModalHit;
use crate::ui::text;

use super::openclaw_tasks::open_session_in_automation_pane;

/// 打开 OpenClaw Notice 大尺寸手风琴模态。
pub fn open_openclaw_notice_modal(state: &mut AppState, source_pane: Option<PaneId>) -> bool {
    state.overlay = Some(Overlay::OpenClawNotice(OpenClawNoticeDialog::new(
        source_pane,
    )));
    true
}

/// 点击/确认打开指定 ID 的通知：
/// 立即移除该条通知、关闭模态、定位目标 Automation 窗格并按需加载原会话或新建会话。
pub fn open_notice_by_id(
    state: &mut AppState,
    source_pane: Option<PaneId>,
    notice_id: u64,
) -> bool {
    let Some(pos) = state
        .openclaw_notices
        .iter()
        .position(|notice| notice.id == notice_id)
    else {
        return false;
    };
    let notice = state.openclaw_notices.remove(pos);
    state.overlay = None;

    let Some((ws_idx, tab_idx, pane)) = resolve_target_automation_location(state, source_pane)
    else {
        crate::app::update::show_toast_at(
            state,
            None,
            Toast::new(
                ToastKind::Warning,
                text::OPENCLAW_ALERT_NO_LX_PANE,
                None,
                Instant::now(),
            ),
        );
        return true;
    };

    if ws_idx != state.active_workspace {
        crate::app::update::switch_workspace(state, ws_idx);
    }
    if state.active_workspace().active_tab != tab_idx {
        crate::app::update::switch_tab(state, tab_idx);
    }

    let gw_raw = notice.gateway_id.trim();
    let gateway_id = if gw_raw.is_empty() {
        state.openclaw.default_gateway_id(&state.openclaw_config)
    } else {
        gw_raw.to_string()
    };
    let agent_id = notice
        .agent_id
        .clone()
        .filter(|id| !id.trim().is_empty())
        .or_else(|| {
            notice
                .session_key
                .as_deref()
                .and_then(super::openclaw::session::extract_agent_id_from_session_key)
        })
        .unwrap_or_else(|| {
            state
                .openclaw
                .default_agent_id_for(&gateway_id, &state.openclaw_config)
        });

    crate::app::update::set_lx_entry(state, pane, LxEntry::Automation);
    crate::app::update::focus_pane(state, pane);

    let session_key = notice
        .session_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if !state.openclaw.is_connected_for(&gateway_id) {
        crate::app::update::set_openclaw_target(state, pane, &gateway_id, &agent_id);
        if let Some(sk) = session_key
            && let Some(gw) = state.openclaw.gateway_mut(&gateway_id)
        {
            gw.unread_sessions.remove(sk);
        }
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.chat.loading_session = false;
        }
        let host_name = state
            .openclaw
            .gateway_name_for(&gateway_id, &state.openclaw_config);
        crate::app::update::show_toast_at(
            state,
            Some(pane),
            Toast::new(
                ToastKind::Warning,
                text::openclaw_notice_host_unavailable(
                    &host_name,
                    state.openclaw.status_for(&gateway_id),
                ),
                Some(pane),
                Instant::now(),
            ),
        );
        return true;
    }

    crate::app::update::set_openclaw_target(state, pane, &gateway_id, &agent_id);
    if notice.has_target_session
        && let Some(sk) = session_key
    {
        open_session_in_automation_pane(
            state,
            pane,
            &gateway_id,
            sk,
            Some(agent_id.as_str()),
            true,
        );
    } else {
        super::openclaw::session::new_openclaw_session(state, pane);
    }
    true
}

/// 删除单条通知：列表为空时自动关闭 Notice 模态，否则钳制选中项。
pub fn dismiss_notice_by_id(state: &mut AppState, notice_id: u64) -> bool {
    let Some(pos) = state
        .openclaw_notices
        .iter()
        .position(|notice| notice.id == notice_id)
    else {
        return false;
    };
    state.openclaw_notices.remove(pos);
    let len = state.openclaw_notices.len();
    if len == 0 {
        if matches!(state.overlay, Some(Overlay::OpenClawNotice(_))) {
            state.overlay = None;
        }
        return true;
    }
    if let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_mut() {
        if pos < dialog.selected {
            dialog.selected = dialog.selected.saturating_sub(1);
        }
        dialog.manual_scroll = false;
        dialog.clamp(len);
    }
    true
}

/// 清空全部 OpenClaw 通知并关闭 Notice 模态。
pub fn clear_all_notices(state: &mut AppState) -> bool {
    if state.openclaw_notices.is_empty() {
        return false;
    }
    state.openclaw_notices.clear();
    if matches!(state.overlay, Some(Overlay::OpenClawNotice(_))) {
        state.overlay = None;
    }
    true
}

/// 选中并展开指定下标的通知条目；可选同步当前渲染视口基线，避免点击可见条目时画面突跳。
pub fn select_openclaw_notice_row(
    state: &mut AppState,
    index: usize,
    base_scroll: Option<usize>,
) -> bool {
    let len = state.openclaw_notices.len();
    if index >= len {
        return false;
    }
    let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    if let Some(scroll) = base_scroll {
        dialog.scroll = scroll;
    }
    let changed = dialog.selected != index || dialog.manual_scroll;
    dialog.selected = index;
    dialog.manual_scroll = false;
    dialog.clamp(len);
    changed
}

/// 按行增量滚动 Notice 模态列表视口（高亮不动）。
pub fn scroll_openclaw_notice(
    state: &mut AppState,
    base_scroll: usize,
    delta: isize,
    max_scroll: usize,
) -> bool {
    let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.scroll_by_from(base_scroll, delta, max_scroll)
}

/// 直接设置 Notice 模态列表视口起点（滚动条点击定位）。
pub fn set_openclaw_notice_scroll(state: &mut AppState, scroll: usize, max_scroll: usize) -> bool {
    let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    let next = scroll.min(max_scroll);
    let changed = next != dialog.scroll || !dialog.manual_scroll;
    dialog.scroll = next;
    dialog.manual_scroll = true;
    changed
}

/// 更新 Notice 模态的鼠标悬停条目与悬停动作按钮；返回是否发生变化。
pub fn hover_openclaw_notice(
    state: &mut AppState,
    hovered_row: Option<usize>,
    hovered_action: Option<OpenClawNoticeHit>,
) -> bool {
    let len = state.openclaw_notices.len();
    let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    let hovered_row = hovered_row.filter(|idx| *idx < len);
    let hovered_action = hovered_action.filter(|action| match action {
        OpenClawNoticeHit::InlineOpen(idx) | OpenClawNoticeHit::InlineDismiss(idx) => *idx < len,
        OpenClawNoticeHit::FooterOpen
        | OpenClawNoticeHit::FooterDismiss
        | OpenClawNoticeHit::FooterClearAll => len > 0,
        OpenClawNoticeHit::FooterClose => true,
    });
    let changed = dialog.hovered_row != hovered_row || dialog.hovered_action != hovered_action;
    dialog.hovered_row = hovered_row;
    dialog.hovered_action = hovered_action;
    changed
}

/// 处理 Notice 模态的键盘命令（由 `input` 映射后的 `OverlayKey`）。
pub fn apply_openclaw_notice_key(state: &mut AppState, key: OverlayKey) -> bool {
    let Some((source_pane, selected)) = (match state.overlay.as_ref() {
        Some(Overlay::OpenClawNotice(dialog)) => Some((dialog.source_pane, dialog.selected)),
        _ => None,
    }) else {
        return false;
    };
    let len = state.openclaw_notices.len();
    match key {
        OverlayKey::Esc => {
            state.overlay = None;
            true
        }
        OverlayKey::Up | OverlayKey::Char('k' | 'K') => {
            let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_mut() else {
                return false;
            };
            dialog.select_prev(len)
        }
        OverlayKey::Down | OverlayKey::Char('j' | 'J') => {
            let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_mut() else {
                return false;
            };
            dialog.select_next(len)
        }
        OverlayKey::PageUp => {
            let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_mut() else {
                return false;
            };
            select_notice_row(dialog, len, dialog.selected.saturating_sub(5))
        }
        OverlayKey::PageDown => {
            let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_mut() else {
                return false;
            };
            let next = dialog.selected.saturating_add(5).min(len.saturating_sub(1));
            select_notice_row(dialog, len, next)
        }
        OverlayKey::Home => {
            let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_mut() else {
                return false;
            };
            select_notice_row(dialog, len, 0)
        }
        OverlayKey::End => {
            let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_mut() else {
                return false;
            };
            select_notice_row(dialog, len, len.saturating_sub(1))
        }
        OverlayKey::Enter => {
            let Some(notice_id) = state.openclaw_notices.get(selected).map(|n| n.id) else {
                return false;
            };
            open_notice_by_id(state, source_pane, notice_id)
        }
        OverlayKey::Remove
        | OverlayKey::Backspace
        | OverlayKey::Delete
        | OverlayKey::Char('d' | 'D') => {
            let Some(notice_id) = state.openclaw_notices.get(selected).map(|n| n.id) else {
                return false;
            };
            dismiss_notice_by_id(state, notice_id)
        }
        OverlayKey::Char('c' | 'C') => clear_all_notices(state),
        _ => false,
    }
}

/// 处理 Notice 模态的鼠标命中结果。
pub fn apply_openclaw_notice_hit(state: &mut AppState, hit: NoticeModalHit) -> bool {
    let Some((source_pane, selected)) = (match state.overlay.as_ref() {
        Some(Overlay::OpenClawNotice(dialog)) => Some((dialog.source_pane, dialog.selected)),
        _ => None,
    }) else {
        return false;
    };
    match hit {
        NoticeModalHit::Outside | NoticeModalHit::FooterClose => {
            state.overlay = None;
            true
        }
        NoticeModalHit::InsideBlank | NoticeModalHit::ScrollbarTrack { .. } => false,
        NoticeModalHit::ItemRow(idx) => select_openclaw_notice_row(state, idx, None),
        NoticeModalHit::InlineOpen(idx) => {
            let Some(notice_id) = state.openclaw_notices.get(idx).map(|n| n.id) else {
                return false;
            };
            open_notice_by_id(state, source_pane, notice_id)
        }
        NoticeModalHit::InlineDismiss(idx) => {
            let Some(notice_id) = state.openclaw_notices.get(idx).map(|n| n.id) else {
                return false;
            };
            dismiss_notice_by_id(state, notice_id)
        }
        NoticeModalHit::FooterOpen => {
            let Some(notice_id) = state.openclaw_notices.get(selected).map(|n| n.id) else {
                return false;
            };
            open_notice_by_id(state, source_pane, notice_id)
        }
        NoticeModalHit::FooterDismiss => {
            let Some(notice_id) = state.openclaw_notices.get(selected).map(|n| n.id) else {
                return false;
            };
            dismiss_notice_by_id(state, notice_id)
        }
        NoticeModalHit::FooterClearAll => clear_all_notices(state),
    }
}

/// 选中指定通知条目并清除手动滚动锁；越界索引钳制到合法范围。
fn select_notice_row(dialog: &mut OpenClawNoticeDialog, len: usize, index: usize) -> bool {
    let next = index.min(len.saturating_sub(1));
    let changed = dialog.selected != next || dialog.manual_scroll;
    dialog.selected = next;
    dialog.manual_scroll = false;
    changed
}

fn pane_location(state: &AppState, target: PaneId) -> Option<(usize, usize, PaneId)> {
    for (ws_idx, ws) in state.workspaces.iter().enumerate() {
        for (tab_idx, tab) in ws.tabs.iter().enumerate() {
            if tab.pane(target).is_some_and(|p| p.view == PaneView::Lx) {
                return Some((ws_idx, tab_idx, target));
            }
        }
    }
    None
}

fn resolve_target_automation_location(
    state: &AppState,
    source_pane: Option<PaneId>,
) -> Option<(usize, usize, PaneId)> {
    if let Some(id) = source_pane
        && let Some(loc) = pane_location(state, id)
    {
        return Some(loc);
    }
    let active_ws = state.active_workspace;
    let active_tab = state.active_workspace().active_tab;
    let focused = state.active_tab().layout.focus();
    if state.is_lx_pane(focused) {
        return Some((active_ws, active_tab, focused));
    }
    for id in state.active_tab().layout.pane_ids() {
        if state.is_lx_pane(id) {
            return Some((active_ws, active_tab, id));
        }
    }
    for (ws_idx, ws) in state.workspaces.iter().enumerate() {
        for (tab_idx, tab) in ws.tabs.iter().enumerate() {
            for id in tab.layout.pane_ids() {
                if tab.pane(id).is_some_and(|p| p.view == PaneView::Lx) {
                    return Some((ws_idx, tab_idx, id));
                }
            }
        }
    }
    None
}
