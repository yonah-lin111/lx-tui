//! 聊天状态：模型名 · 思考等级 · 上下文占用，绘制在**输入框下方、窗格底边框上方**的状态行上。
//!
//! 输入框保留自己的上下 `─` 分割线；状态行独立位于底分割线下方、窗格底边框（`╰──╯`）上方，
//! 不嵌进边框线内（窗格底边框始终保持纯净）。
//! 左端依次画 `模型名 · 思考等级 · 上下文占用`（模型名用入口标签同款
//! 粉→蓝渐变，上下文占用用次要信息色；形如 `258.7k(26%)`——**不带 `context:` 前缀**，
//! 紧跟模型名之后即语义明确）；运行指标（后台任务 / 子 agent，形如
//! `1 process · 2 subagents`）紧凑贴在这组字段右侧。
//! 思考等级（variant 原始 key，如 `high`）紧跟模型名之后，**加粗黄字**（对齐
//! opencode 的 `theme.text.feedback.warning.base` + BOLD），分隔符仍用次要信息色；
//! 模型无 variants 时整段不显示。
//! 供应商名不再显示（对用户无信息量，位置让给上下文占用）。
//! 用量取最近一次同模型请求的分子、百分比 = 用量 / 模型上限（四舍五入），夹到 100%；
//! **未知用量、未知上限或零消耗整段隐藏**。
//! 宽度不足时依次丢弃上下文占用、思考等级，再硬切模型名（不使用省略号）；
//! 右侧一次性 `omitted turns` 提示优先占位，左段在扣除它之后的预算内降级；
//! 运行指标优先于模型名保留。
//! 停止生成不再有按钮：流中按 `Esc`（单击待命提示、双击停止，对齐 opencode）。
//! 各控件矩形由同一布局函数派生，左右边距与输入框对齐。

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::lx::chat::ChatStatus;
use crate::app::state::{Lx, LxEntry, OpenClawRuntimeState};
use crate::config::openclaw::OpenClawSettings;
use crate::ui::{style, text};

mod openclaw;

#[cfg(test)]
pub(super) use openclaw::layout_openclaw;
use openclaw::render_openclaw;
pub(crate) use openclaw::{
    openclaw_agent_pill_rect, openclaw_indicator_rect, openclaw_notice_rect,
};

/// 各段之间的空档（列）。
const GAP: u16 = 1;

/// 底部状态行布局：绘制行（零高表示空间不足不绘制）、左端运行指标、
/// 模型 · 上下文可用矩形。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StatusLayout {
    /// 状态绘制行（位于输入框下方、窗格底边框上方）；`height == 0` 表示不绘制。
    pub area: Rect,
    /// 左端运行指标矩形（零宽表示没有运行中的后台任务/子 agent）。
    pub activity: Rect,
    /// 思考等级文字矩形（零宽表示已隐藏）；紧跟模型名之后。
    pub variant: Rect,
    /// 上下文占用文字矩形（零宽表示已隐藏）；紧跟思考等级之后。
    pub context: Rect,
    /// 模型 · 思考等级 · 上下文可用矩形（运行指标之后）。
    pub label: Rect,
    /// 模型名实际绘制宽度（由布局的降级链得出，渲染必须用同一值，不得重算）。
    pub model_width: u16,
    /// 最右侧会话累计费用矩形（`$n.mm` / `<$0.01`；零宽表示隐藏）。
    pub cost: Rect,
    /// Automation 模式下左侧可点击 `Host / Agent` 胶囊矩形（非 Automation 模式为空）。
    pub openclaw_agent_pill: Rect,
    /// Automation 模式下右侧 `n notice` 徽标矩形（`notice_count == 0` 或非 Automation 模式为空）。
    pub openclaw_notice: Rect,
    /// Automation 模式下右侧可点击 OpenClaw 心跳/活动指示器矩形（非 Automation 模式为空）。
    pub openclaw_indicator: Rect,
}

/// 空间不足时的空布局。
fn hidden(left: u16, y: u16) -> StatusLayout {
    StatusLayout {
        area: Rect::new(left, y, 0, 0),
        activity: Rect::new(left, y, 0, 1),
        variant: Rect::new(left, y, 0, 1),
        context: Rect::new(left, y, 0, 1),
        label: Rect::new(left, y, 0, 1),
        model_width: 0,
        cost: Rect::default(),
        openclaw_agent_pill: Rect::default(),
        openclaw_notice: Rect::default(),
        openclaw_indicator: Rect::default(),
    }
}

/// 计算底部状态行布局；`bar` 为底行可用矩形（通常由 `lx::layout` 给出，与输入框同宽对齐）。
///
/// 左段先放 `模型 · 思考等级 · 上下文占用`，运行指标（后台任务 / 子 agent）
/// 紧凑贴在其右侧；运行指标为 0 时整段不占位。模型名在剩余宽度内硬切，
/// 可选字段按单一降级链取舍。
pub(super) fn layout(
    bar: Rect,
    status: &ChatStatus,
    tasks: usize,
    subagents: usize,
    externals: usize,
) -> StatusLayout {
    let y = bar.y;
    let left = bar.x;
    let end = bar.right();
    if bar.height == 0 || bar.width < 6 || end <= left {
        return hidden(left, y);
    }
    let space = end.saturating_sub(left);
    // 运行指标贴在模型/上下文右侧，因此先从可用宽度里给它和分隔符留位。
    let activity = if status.blocked_subagents == 0 {
        activity_text(tasks, subagents, externals, space)
    } else {
        activity_text_with_blocked(tasks, subagents, externals, status.blocked_subagents, space)
    };
    let activity_w = activity
        .as_ref()
        .map_or(0, |value| u16::try_from(value.width()).unwrap_or(u16::MAX));
    let content_budget = if activity_w > 0 {
        space.saturating_sub(activity_w).saturating_sub(sep_w())
    } else {
        space
    };
    // 左段自左向右依次是：模型名 · 思考等级 · 上下文占用。
    //
    // 取舍用**单一降级链**算：模型名先按「什么都不显示」裁剪，再依次尝试
    // 「+ 上下文」「+ 思考等级」「+ 两者」。第一个放得下的组合即结果——
    // 这样任何字段都不会因为「别的字段可能需要空间」而被拖累，
    // 也不会出现字段被判放不下、模型名却仍被它占位压窄的错位。
    let ctx_w = field_width(context_text(status));
    let variant_w = field_width(variant_text(status));
    let cost_w = field_width(status_cost_text(status));
    let model_only = model_width(status, content_budget);
    // 候选组合优先级：最先丢最右侧费用（保上下文与思考等级），其次丢上下文，再其次丢思考等级，最后仅模型。
    let candidates = [
        (cost_w > 0, variant_w > 0, ctx_w > 0),
        (false, variant_w > 0, ctx_w > 0),
        (false, variant_w > 0, false),
        (false, false, ctx_w > 0),
        (false, false, false),
    ];
    let mut chosen = (false, false, false, model_only);
    for (keep_cost, keep_variant, keep_ctx) in candidates {
        let mut need = model_only;
        if keep_variant {
            need = need.saturating_add(sep_w()).saturating_add(variant_w);
        }
        if keep_ctx {
            need = need.saturating_add(sep_w()).saturating_add(ctx_w);
        }
        let budget = if keep_cost {
            let cost_need = cost_w.saturating_add(GAP);
            if content_budget < cost_need {
                continue;
            }
            content_budget - cost_need
        } else {
            content_budget
        };
        if need <= budget {
            chosen = (keep_cost, keep_variant, keep_ctx, model_only);
            break;
        }
    }
    let (keep_cost, keep_variant, keep_ctx, drawn_model) = chosen;
    let label_budget = if keep_cost {
        content_budget.saturating_sub(cost_w.saturating_add(GAP))
    } else {
        content_budget
    };
    // 字段起点按实际绘制宽度递推（与渲染同一口径）。
    let variant_x = if keep_variant {
        left.saturating_add(drawn_model).saturating_add(sep_w())
    } else {
        left
    };
    let context_x = if keep_ctx {
        if keep_variant {
            variant_x.saturating_add(variant_w).saturating_add(sep_w())
        } else {
            left.saturating_add(drawn_model).saturating_add(sep_w())
        }
    } else {
        left
    };
    let content_w = drawn_model
        .saturating_add(if keep_variant {
            sep_w().saturating_add(variant_w)
        } else {
            0
        })
        .saturating_add(if keep_ctx {
            sep_w().saturating_add(ctx_w)
        } else {
            0
        });
    let activity_x =
        left.saturating_add(content_w)
            .saturating_add(if activity_w > 0 && content_w > 0 {
                sep_w()
            } else {
                0
            });
    StatusLayout {
        area: Rect::new(bar.x, y, bar.width, 1),
        activity: if activity_w > 0 {
            Rect::new(activity_x, y, activity_w, 1)
        } else {
            Rect::new(left, y, 0, 1)
        },
        variant: if keep_variant {
            Rect::new(variant_x, y, variant_w, 1)
        } else {
            Rect::new(left, y, 0, 1)
        },
        context: if keep_ctx {
            Rect::new(context_x, y, ctx_w, 1)
        } else {
            Rect::new(left, y, 0, 1)
        },
        label: Rect::new(left, y, label_budget, 1),
        model_width: drawn_model,
        cost: if keep_cost {
            Rect::new(end.saturating_sub(cost_w), y, cost_w, 1)
        } else {
            Rect::default()
        },
        openclaw_agent_pill: Rect::default(),
        openclaw_notice: Rect::default(),
        openclaw_indicator: Rect::default(),
    }
}

/// 分隔符（` · `）的显示宽度。
fn sep_w() -> u16 {
    u16::try_from(text::LX_CHAT_MODEL_SEP.width()).unwrap_or(0)
}

/// 一段可选文字的显示宽度（None → 0）。
fn field_width(value: Option<String>) -> u16 {
    value
        .as_ref()
        .map_or(0, |value| u16::try_from(value.width()).unwrap_or(u16::MAX))
}

/// 模型名实际绘制宽度（按左侧可用宽度 `avail` 裁剪；不预扣任何可选字段）。
///
/// 可选字段（思考等级/上下文）是否显示由 [`layout`] 的降级链决定，
/// 模型名本身**只按总可用宽度裁剪一次**，避免字段之间互相压缩。
fn model_width(status: &ChatStatus, avail: u16) -> u16 {
    let model = status
        .model_name
        .clone()
        .unwrap_or_else(|| text::LX_CHAT_NO_MODEL_SHORT.to_string());
    let model = cut_width(&model, usize::from(avail));
    u16::try_from(model.width()).unwrap_or(u16::MAX)
}

/// 思考等级文字（variant 原始 key）；无 variants 时 None（整段不显示）。
fn variant_text(status: &ChatStatus) -> Option<String> {
    status
        .variant
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// 在底部状态行 `bar` 内绘制状态（位于输入框下方、窗格底边框上方）。
#[cfg(test)]
pub(crate) fn render(buf: &mut Buffer, bar: Rect, lx: &Lx) {
    render_with_openclaw(buf, bar, lx, None);
}

/// 携带 OpenClaw 运行态上下文绘制底部状态行（Automation 模式展示 `<agent> · <model>` + 右侧可点击心跳指示器）。
pub(crate) fn render_with_openclaw(
    buf: &mut Buffer,
    bar: Rect,
    lx: &Lx,
    openclaw: Option<super::OpenClawUiContext<'_>>,
) {
    if bar.height == 0 {
        return;
    }
    if lx.entry == LxEntry::Automation {
        let default_runtime = OpenClawRuntimeState::default();
        let default_config = OpenClawSettings::default();
        let ctx = openclaw.unwrap_or(super::OpenClawUiContext {
            runtime: &default_runtime,
            config: &default_config,
            now_ms: super::current_epoch_ms(),
            notice_count: 0,
            notice_has_failure: false,
        });
        render_openclaw(buf, bar, lx, ctx);
        return;
    }
    let status = &lx.chat.status;
    let (effective, notice, notice_w, notice_reserve) = effective_bar_for_status(bar, status);
    let lay = layout(
        effective,
        status,
        lx.background_tasks,
        lx.agents.running_count(),
        lx.external_agents.running_count(),
    );
    if lay.area.height == 0 {
        return;
    }
    let y = lay.area.y;
    for x in bar.x..bar.right() {
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.reset();
            cell.set_char(' ');
            cell.set_style(Style::default());
        }
    }
    // 运行指标：`1 process · 2 subagents · 1 external`，紧凑贴在模型/上下文右侧。
    if lay.activity.width > 0 {
        if let Some(activity) = activity_text_with_blocked(
            lx.background_tasks,
            lx.agents.running_count(),
            lx.external_agents.running_count(),
            lx.chat.status.blocked_subagents,
            lay.activity.width,
        ) {
            put(
                buf,
                lay.activity.x,
                y,
                &activity,
                style::chat_provider(),
                lay.activity.right(),
            );
        }
        if lay.activity.x > lay.label.x {
            put(
                buf,
                lay.activity.x.saturating_sub(sep_w()),
                y,
                text::LX_CHAT_MODEL_SEP,
                style::chat_provider(),
                lay.activity.x,
            );
        }
    }
    // 供应商已移除；上下文占用紧跟模型名（`模型名 · 258.7k(26%)`）。
    let context = context_text(status);
    // 模型名宽度直接取布局的结论（`model_width`），不在这里重算——
    // 重算必然与降级链的判断分叉，导致「布局判放不下、渲染却画出来」的错位。
    let model = status
        .model_name
        .clone()
        .unwrap_or_else(|| text::LX_CHAT_NO_MODEL_SHORT.to_string());
    let model = cut_width(&model, usize::from(lay.model_width));
    let mut x = lay.label.x;
    let limit = lay.label.right();
    if !model.is_empty() && x < limit {
        put_model(buf, x, y, &model, limit);
        x = x.saturating_add(u16::try_from(model.width()).unwrap_or(u16::MAX));
    }
    // 是否画上下文以 `layout` 的结论为唯一真相：`keep_ctx` 为假时它已被判为放不下，
    // 这里若还按剩余列硬塞，会画出半截 `· 10` 而模型名已被剪没。
    // 思考等级同理：`lay.variant.width` 为 0 表示放不下，整段不画。
    if let Some(variant) = variant_text(status).filter(|_| lay.variant.width > 0 && x < limit) {
        let value = format!("{}{variant}", text::LX_CHAT_MODEL_SEP);
        put(buf, x, y, &value, style::chat_provider(), limit);
        let variant_x = x.saturating_add(sep_w());
        put(buf, variant_x, y, &variant, style::chat_variant(), limit);
        x = variant_x.saturating_add(u16::try_from(variant.width()).unwrap_or(0));
    }
    if let Some(context) = context.filter(|_| lay.context.width > 0 && x < limit) {
        let value = format!("{}{context}", text::LX_CHAT_MODEL_SEP);
        put(buf, x, y, &value, style::chat_provider(), limit);
        x = x
            .saturating_add(sep_w())
            .saturating_add(u16::try_from(context.width()).unwrap_or(u16::MAX));
    }
    if lay.cost.width > 0
        && let Some(cost) = status_cost_text(status)
    {
        put(buf, lay.cost.x, y, &cost, style::muted(), lay.cost.right());
    }
    let end = bar.right();
    let notice_x = end.saturating_sub(notice_w);
    let notice_left = if lay.activity.width > 0 {
        lay.activity.right().saturating_add(GAP)
    } else {
        x.saturating_add(GAP)
    };
    if let Some(notice) =
        notice.filter(|_| notice_reserve > 0 && notice_w > 0 && notice_x >= notice_left)
    {
        put(buf, notice_x, y, &notice, style::muted(), end);
    }
}

/// 运行指标文字：`1 process · 2 subagents · 1 external`；都为零时 None（整段隐藏）。
///
/// 宽度不足时按后台任务、子 agent、外部 agent 的顺序尽量保留能放下的段；
/// 单段都放不下才整段隐藏，绝不画出半截宽字符。
fn activity_text(
    tasks: usize,
    subagents: usize,
    externals: usize,
    available: u16,
) -> Option<String> {
    activity_text_with_blocked(tasks, subagents, externals, 0, available)
}

/// 底部状态栏运行指标的单个可点击分段（与渲染共用同一坐标计算，保证所见即所点）。
#[derive(Debug, Clone, PartialEq, Eq)]
struct ActivitySegment {
    tab: crate::app::state::TaskTab,
    label: String,
    rect: Rect,
}

/// 底部状态栏运行指标命中检测：点击 `process / subagent / external / blocked` 返回对应的后台任务页 Tab。
pub(crate) fn status_activity_hit(
    bar: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
) -> Option<crate::app::state::TaskTab> {
    if bar.width == 0
        || bar.height == 0
        || lx.entry == crate::app::state::LxEntry::Automation
        || lx.task.is_some()
    {
        return None;
    }
    let tasks = lx.background_tasks;
    let subagents = lx.agents.running_count();
    let externals = lx.external_agents.running_count();
    let blocked = lx.chat.status.blocked_subagents;
    let lay = layout(bar, &lx.chat.status, tasks, subagents, externals);
    if lay.activity.width == 0 || row != lay.activity.y {
        return None;
    }
    let segments = activity_segments(
        tasks,
        subagents,
        externals,
        blocked,
        lay.activity.x,
        lay.activity.y,
        lay.activity.width,
    );
    segments
        .into_iter()
        .find(|seg| column >= seg.rect.x && column < seg.rect.x.saturating_add(seg.rect.width))
        .map(|seg| seg.tab)
}

/// 按顺序计算能放进 `available` 宽度的运行指标分段及其屏幕矩形。
fn activity_segments(
    tasks: usize,
    subagents: usize,
    externals: usize,
    blocked: usize,
    origin_x: u16,
    y: u16,
    available: u16,
) -> Vec<ActivitySegment> {
    use crate::app::state::TaskTab;
    let candidates = [
        (tasks > 0).then(|| (TaskTab::Processes, text::lx_task_count_label(tasks))),
        (subagents > 0).then(|| (TaskTab::Agents, text::lx_subagent_count_label(subagents))),
        (externals > 0).then(|| (TaskTab::External, text::lx_external_count_label(externals))),
        (blocked > 0).then(|| (TaskTab::Agents, text::lx_subagent_blocked_label(blocked))),
    ];
    let sep = sep_w();
    let mut out = Vec::new();
    let mut used = 0u16;
    for (tab, label) in candidates.into_iter().flatten() {
        let label_w = u16::try_from(label.width()).unwrap_or(u16::MAX);
        let prefix_w = if out.is_empty() { 0 } else { sep };
        let next_used = used.saturating_add(prefix_w).saturating_add(label_w);
        if next_used <= available {
            let seg_x = origin_x.saturating_add(used).saturating_add(prefix_w);
            out.push(ActivitySegment {
                tab,
                label,
                rect: Rect::new(seg_x, y, label_w, 1),
            });
            used = next_used;
        }
    }
    out
}

/// 运行指标 + 阻塞提醒：`1 process · 2 subagents · 1 external · 1 blocked`。
///
/// 宽度不足时按后台任务、子 agent、外部 agent、阻塞提醒的顺序尽量保留能放下的段。
fn activity_text_with_blocked(
    tasks: usize,
    subagents: usize,
    externals: usize,
    blocked: usize,
    available: u16,
) -> Option<String> {
    let segments = activity_segments(tasks, subagents, externals, blocked, 0, 0, available);
    if segments.is_empty() {
        return None;
    }
    let mut out = String::new();
    for (idx, seg) in segments.into_iter().enumerate() {
        if idx > 0 {
            out.push_str(text::LX_CHAT_MODEL_SEP);
        }
        out.push_str(&seg.label);
    }
    Some(out)
}

/// 底栏费用展示文本：仅显示纯金额（`<$0.01` / `$n.mm`）；无正金额（含全未知或零消耗）时隐藏。
/// 详细来源构成与定价覆盖率移至 hover tooltip 展示。
fn status_cost_text(status: &ChatStatus) -> Option<String> {
    crate::ui::text::chat::session_cost_label(status.session_cost_micro_usd)
}

/// 扣除右侧一次性 `omitted_turns` 提示预留宽度后的有效状态栏矩形（渲染与费用热区共用）。
fn effective_bar_for_status(bar: Rect, status: &ChatStatus) -> (Rect, Option<String>, u16, u16) {
    let notice = status
        .omitted_turns
        .map(|omitted| format!("{} {omitted}", text::LX_CHAT_OMITTED_PREFIX));
    let notice_w = notice
        .as_ref()
        .map_or(0, |value| u16::try_from(value.width()).unwrap_or(u16::MAX));
    let usable = bar.width;
    let notice_need = notice_w.saturating_add(GAP);
    // 预留提示后仍需留出最小状态宽度（6 列），否则放弃右侧提示优先保留模型名，
    // 避免 17..=22 列宽度下触发 `layout` 退化导致整行空白。
    let notice_reserve = if notice_w > 0 && usable.saturating_sub(notice_need) >= 6 {
        notice_need
    } else {
        0
    };
    let effective = Rect::new(
        bar.x,
        bar.y,
        bar.width.saturating_sub(notice_reserve),
        bar.height,
    );
    (effective, notice, notice_w, notice_reserve)
}

/// 底部状态行右侧费用金额的精确字符矩形（渲染与 hover tooltip 命中共用同一布局计算）。
pub(super) fn status_cost_rect(bar: Rect, lx: &Lx) -> Option<Rect> {
    if bar.width == 0
        || bar.height == 0
        || lx.entry == crate::app::state::LxEntry::Automation
        || lx.task.is_some()
    {
        return None;
    }
    let (effective, _, _, _) = effective_bar_for_status(bar, &lx.chat.status);
    let tasks = lx.background_tasks;
    let subagents = lx.agents.running_count();
    let externals = lx.external_agents.running_count();
    let lay = layout(effective, &lx.chat.status, tasks, subagents, externals);
    (lay.cost.width > 0 && lay.cost.height > 0).then_some(lay.cost)
}

/// 底部状态行上下文占用数字的精确字符矩形（仅 Native / Hybrid 主会话，不含左侧分隔符与上方 `↓N tok`）。
pub(super) fn status_context_rect(bar: Rect, lx: &Lx) -> Option<Rect> {
    if bar.width == 0
        || bar.height == 0
        || lx.entry == crate::app::state::LxEntry::Automation
        || lx.task.is_some()
        || lx.chat.session_id.as_deref().is_some_and(|sid| {
            crate::app::state::is_openclaw_session(sid) || crate::app::state::is_ai_web_session(sid)
        })
    {
        return None;
    }
    let (effective, _, _, _) = effective_bar_for_status(bar, &lx.chat.status);
    let tasks = lx.background_tasks;
    let subagents = lx.agents.running_count();
    let externals = lx.external_agents.running_count();
    let lay = layout(effective, &lx.chat.status, tasks, subagents, externals);
    (lay.context.width > 0 && lay.context.height > 0).then_some(lay.context)
}

/// 上下文占用文字（`当前用量(百分比)`，用量用一位小数的 token 短格式）；
/// 无用量或零消耗返回 None（整段隐藏）；有消耗但缺少上下文上限时降级展示精确 token 数。
///
/// 不再带 `context:` 前缀：紧跟模型名之后（`模型名 · 258.7k(26%)` 或 `模型名 · 12.3k`），语义已明确。
fn context_text(status: &ChatStatus) -> Option<String> {
    let used = status.input_tokens.filter(|tokens| *tokens > 0)?;
    match status.context_limit.filter(|limit| *limit > 0) {
        Some(limit) => {
            // 四舍五入（`258.7k / 1M` → 26%，与展示口径一致）。
            let percent = used.saturating_mul(100).saturating_add(limit / 2) / limit;
            Some(format!(
                "{}({}%)",
                text::token_count_precise(used),
                percent.min(100)
            ))
        }
        None => Some(text::token_count_precise(used)),
    }
}

/// 逐字符覆盖写入模型名：粉→蓝渐变与入口标签同款（按**可见**标签长度取样，
/// 硬切后的模型名同样跑完整渐变）。
fn put_model(buf: &mut Buffer, mut x: u16, y: u16, model: &str, limit: u16) {
    let length = model.chars().count();
    for (position, ch) in model.chars().enumerate() {
        let width = ch.width().unwrap_or(0) as u16;
        if width == 0 {
            continue;
        }
        if x.saturating_add(width) > limit {
            break;
        }
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.reset();
            cell.set_char(ch);
            cell.set_style(style::model_label_style(position, length));
            cell.set_diff_option(CellDiffOption::None);
        }
        for offset in 1..width {
            if let Some(cell) = buf.cell_mut((x.saturating_add(offset), y)) {
                cell.reset();
                cell.set_char(' ');
                cell.set_style(style::model_label_style(position, length));
                cell.set_diff_option(CellDiffOption::Skip);
            }
        }
        x = x.saturating_add(width);
    }
}

/// 逐字符覆盖写入（宽字符占两列、不跨 `limit` 半写）。
fn put(buf: &mut Buffer, mut x: u16, y: u16, content: &str, style: Style, limit: u16) {
    for ch in content.chars() {
        let width = ch.width().unwrap_or(0) as u16;
        if width == 0 {
            continue;
        }
        if x.saturating_add(width) > limit {
            break;
        }
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.reset();
            cell.set_char(ch);
            cell.set_style(style);
            cell.set_diff_option(CellDiffOption::None);
        }
        for offset in 1..width {
            if let Some(cell) = buf.cell_mut((x.saturating_add(offset), y)) {
                cell.reset();
                cell.set_char(' ');
                cell.set_style(style);
                cell.set_diff_option(CellDiffOption::Skip);
            }
        }
        x = x.saturating_add(width);
    }
}

/// 按显示宽度硬切（无省略号；宽字符按两列计）。
fn cut_width(value: &str, max: usize) -> String {
    if value.width() <= max {
        return value.to_string();
    }
    let mut out = String::new();
    let mut width = 0;
    for ch in value.chars() {
        let cell = ch.width().unwrap_or(0);
        if width + cell > max {
            break;
        }
        out.push(ch);
        width += cell;
    }
    out
}

/// 上下文占用文字（测试用；None 表示整段隐藏）。
#[cfg(test)]
pub(super) fn context_text_for_test(status: &ChatStatus) -> Option<String> {
    context_text(status)
}

#[cfg(test)]
mod tests;
