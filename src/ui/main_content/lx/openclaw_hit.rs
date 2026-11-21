//! OpenClaw / Automation 模式 UI 上下文与鼠标命中测试导出。

use ratatui::layout::Rect;

use crate::app::state::{Lx, LxEntry, OpenClawRuntimeState};
use crate::config::openclaw::OpenClawSettings;
use crate::openclaw::OpenClawConnStatus;

use super::brand::{self, OpenClawGuideAction};
use super::openclaw_tasks::{self, OpenClawTaskHit};
use super::page_layout::{layout, layout_with_openclaw};
use super::{input, status};

/// 供 `ui::main_content::lx` 只读消费的 OpenClaw 全局运行态快照。
#[derive(Clone, Copy)]
pub struct OpenClawUiContext<'a> {
    pub runtime: &'a OpenClawRuntimeState,
    pub config: &'a OpenClawSettings,
    pub now_ms: i64,
    pub notice_count: usize,
    pub notice_has_failure: bool,
}

/// 当前 UTC Epoch 毫秒（纯只读时钟，不修改状态）。
pub(crate) fn current_epoch_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn pane_gateway_id(lx: &Lx, openclaw: &OpenClawRuntimeState, config: &OpenClawSettings) -> String {
    let gw = lx.openclaw.selected_gateway.trim();
    if gw.is_empty() {
        openclaw.default_gateway_id(config)
    } else {
        gw.to_string()
    }
}

/// 命中测试：Automation 欢迎页当前绑定主机未连接态，坐标落在引导卡快捷按钮内则返回动作。
pub(crate) fn openclaw_guide_hit(
    area: Rect,
    lx: &Lx,
    openclaw: &OpenClawRuntimeState,
    config: &OpenClawSettings,
    column: u16,
    row: u16,
) -> Option<OpenClawGuideAction> {
    if lx.entry != LxEntry::Automation {
        return None;
    }
    let gateway_id = pane_gateway_id(lx, openclaw, config);
    let gw_status = openclaw.status_for(&gateway_id);
    if matches!(gw_status, OpenClawConnStatus::Connected) {
        return None;
    }
    let ctx = OpenClawUiContext {
        runtime: openclaw,
        config,
        now_ms: current_epoch_ms(),
        notice_count: 0,
        notice_has_failure: false,
    };
    let inv = layout_with_openclaw(area, lx, Some(ctx)).inventory?;
    let (_, hits) = brand::place_openclaw_guide(inv, gw_status);
    hits.into_iter()
        .find(|hit| hit.rect.contains((column, row).into()))
        .map(|hit| hit.action)
}

/// 命中测试：Automation 底栏左侧 `Host / Agent` 标签。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn openclaw_agent_pill_hit(
    area: Rect,
    lx: &Lx,
    openclaw: &OpenClawRuntimeState,
    config: &OpenClawSettings,
    column: u16,
    row: u16,
) -> bool {
    let ctx = OpenClawUiContext {
        runtime: openclaw,
        config,
        now_ms: current_epoch_ms(),
        notice_count: 0,
        notice_has_failure: false,
    };
    openclaw_agent_pill_hit_with_ctx(area, lx, ctx, column, row)
}

/// 携带显式上下文的底栏 `Host / Agent` 标签命中测试（供事件层与单测共用）。
pub(crate) fn openclaw_agent_pill_hit_with_ctx(
    area: Rect,
    lx: &Lx,
    ctx: OpenClawUiContext<'_>,
    column: u16,
    row: u16,
) -> bool {
    if lx.entry != LxEntry::Automation || lx.task.is_some() || lx.ask.is_some() {
        return false;
    }
    let Some(bar) = layout_with_openclaw(area, lx, Some(ctx)).bottom_bar else {
        return false;
    };
    status::openclaw_agent_pill_rect(bar, lx, Some(ctx))
        .is_some_and(|rect| rect.contains((column, row).into()))
}

/// 返回 Automation 底栏右侧 `n notice` 徽标的命中矩形（0 条或非 Automation 态返回 None）。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn openclaw_notice_rect(
    area: Rect,
    lx: &Lx,
    ctx: OpenClawUiContext<'_>,
) -> Option<Rect> {
    if lx.entry != LxEntry::Automation
        || lx.task.is_some()
        || lx.ask.is_some()
        || ctx.notice_count == 0
    {
        return None;
    }
    let bar = layout_with_openclaw(area, lx, Some(ctx)).bottom_bar?;
    status::openclaw_notice_rect(bar, lx, Some(ctx))
}

/// 命中测试：Automation 底栏右侧 `n notice` 徽标。
#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn openclaw_notice_hit(
    area: Rect,
    lx: &Lx,
    openclaw: &OpenClawRuntimeState,
    config: &OpenClawSettings,
    notice_count: usize,
    notice_has_failure: bool,
    column: u16,
    row: u16,
) -> bool {
    let ctx = OpenClawUiContext {
        runtime: openclaw,
        config,
        now_ms: current_epoch_ms(),
        notice_count,
        notice_has_failure,
    };
    openclaw_notice_hit_with_ctx(area, lx, ctx, column, row)
}

/// 携带显式上下文的底栏 `n notice` 徽标命中测试（供事件层与单测共用）。
pub(crate) fn openclaw_notice_hit_with_ctx(
    area: Rect,
    lx: &Lx,
    ctx: OpenClawUiContext<'_>,
    column: u16,
    row: u16,
) -> bool {
    openclaw_notice_rect(area, lx, ctx).is_some_and(|rect| rect.contains((column, row).into()))
}

/// 命中测试：Automation 底栏右侧心跳/活动指示器。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn openclaw_status_indicator_hit(
    area: Rect,
    lx: &Lx,
    openclaw: &OpenClawRuntimeState,
    config: &OpenClawSettings,
    column: u16,
    row: u16,
) -> bool {
    let ctx = OpenClawUiContext {
        runtime: openclaw,
        config,
        now_ms: current_epoch_ms(),
        notice_count: 0,
        notice_has_failure: false,
    };
    openclaw_status_indicator_hit_with_ctx(area, lx, ctx, column, row)
}

/// 携带显式时间戳与通知状态的底栏指示器命中测试（供事件层与单测共用）。
pub(crate) fn openclaw_status_indicator_hit_with_ctx(
    area: Rect,
    lx: &Lx,
    ctx: OpenClawUiContext<'_>,
    column: u16,
    row: u16,
) -> bool {
    if lx.entry != LxEntry::Automation || lx.task.is_some() || lx.ask.is_some() {
        return false;
    }
    let Some(bar) = layout_with_openclaw(area, lx, Some(ctx)).bottom_bar else {
        return false;
    };
    status::openclaw_indicator_rect(bar, lx, Some(ctx))
        .is_some_and(|rect| rect.contains((column, row).into()))
}

/// 命中测试：Automation 底边框发送策略徽标（`Send: Steer` / `Send: Queue` / `Send: Interrupt`，空闲与运行中均可见）。
pub(crate) fn openclaw_send_mode_hit(area: Rect, lx: &Lx, column: u16, row: u16) -> bool {
    if lx.entry != LxEntry::Automation || lx.task.is_some() || lx.ask.is_some() {
        return false;
    }
    let Some(input_rect) = layout(area, lx).input else {
        return false;
    };
    input::openclaw_send_mode_rect(input_rect, lx)
        .is_some_and(|rect| rect.contains((column, row).into()))
}

/// 命中测试：Automation 待发排队预览条（点击展开 `SlashPanel::OpenClawQueue`）。
pub(crate) fn openclaw_queue_strip_hit(area: Rect, lx: &Lx, column: u16, row: u16) -> bool {
    if lx.entry != LxEntry::Automation
        || lx.task.is_some()
        || lx.ask.is_some()
        || lx.openclaw.queued.is_empty()
    {
        return false;
    }
    layout(area, lx)
        .pending
        .is_some_and(|rect| rect.contains((column, row).into()))
}

/// 命中测试：3 标签 `/tasks` 面板标签页、作用域切换胶囊与条目行。
pub(crate) fn openclaw_task_panel_hit(
    area: Rect,
    lx: &Lx,
    openclaw: &OpenClawRuntimeState,
    config: &OpenClawSettings,
    column: u16,
    row: u16,
) -> Option<OpenClawTaskHit> {
    openclaw_tasks::panel_hit(area, lx, openclaw, config, current_epoch_ms(), column, row)
}
