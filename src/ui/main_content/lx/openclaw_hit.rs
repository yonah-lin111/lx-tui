//! OpenClaw / Automation 模式 UI 上下文与鼠标命中测试导出。

use ratatui::layout::Rect;

use crate::app::state::{Lx, LxEntry, OpenClawRuntimeState};
use crate::config::openclaw::OpenClawSettings;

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
}

/// 当前 UTC Epoch 毫秒（纯只读时钟，不修改状态）。
pub(crate) fn current_epoch_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// 命中测试：Automation 欢迎页已连接态，坐标落在某个 Agent 标签内则返回其 `agent_id`。
#[allow(dead_code)]
pub(crate) fn openclaw_agent_hit(
    area: Rect,
    lx: &Lx,
    openclaw: &OpenClawRuntimeState,
    column: u16,
    row: u16,
) -> Option<String> {
    if lx.entry != LxEntry::Automation || !openclaw.is_connected() {
        return None;
    }
    let default_config = OpenClawSettings::default();
    let ctx = OpenClawUiContext {
        runtime: openclaw,
        config: &default_config,
        now_ms: current_epoch_ms(),
    };
    let inv = layout_with_openclaw(area, lx, Some(ctx)).inventory?;
    brand::place_openclaw_agents(inv, &openclaw.agents)
        .into_iter()
        .find(|hit| hit.rect.contains((column, row).into()))
        .map(|hit| hit.agent_id)
}

/// 命中测试：Automation 欢迎页未连接态，坐标落在引导卡快捷按钮内则返回动作。
#[allow(dead_code)]
pub(crate) fn openclaw_guide_hit(
    area: Rect,
    lx: &Lx,
    openclaw: &OpenClawRuntimeState,
    config: &OpenClawSettings,
    column: u16,
    row: u16,
) -> Option<OpenClawGuideAction> {
    if lx.entry != LxEntry::Automation || openclaw.is_connected() {
        return None;
    }
    let ctx = OpenClawUiContext {
        runtime: openclaw,
        config,
        now_ms: current_epoch_ms(),
    };
    let inv = layout_with_openclaw(area, lx, Some(ctx)).inventory?;
    let (_, hits) = brand::place_openclaw_guide(inv, &openclaw.status);
    hits.into_iter()
        .find(|hit| hit.rect.contains((column, row).into()))
        .map(|hit| hit.action)
}

/// 命中测试：Automation 底栏右侧心跳/活动指示器。
#[allow(dead_code)]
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
    };
    openclaw_status_indicator_hit_with_ctx(area, lx, ctx, column, row)
}

/// 携带显式时间戳的底栏指示器命中测试（供单测做确定性坐标校验）。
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
    let Some(bar) = layout(area, lx).bottom_bar else {
        return false;
    };
    status::openclaw_indicator_rect(bar, lx, Some(ctx))
        .is_some_and(|rect| rect.contains((column, row).into()))
}

/// 命中测试：Automation 流中底边框发送策略徽标（`Steer` / `Queue` / `Interrupt`）。
#[allow(dead_code)]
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
#[allow(dead_code)]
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
#[allow(dead_code)]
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
