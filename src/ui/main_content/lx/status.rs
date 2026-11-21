//! 聊天状态：模型名 · 思考等级 · 上下文占用 · 缓存命中率，绘制在**输入框下方、窗格底边框上方**的状态行上。
//!
//! 输入框保留自己的上下 `─` 分割线；状态行独立位于底分割线下方、窗格底边框（`╰──╯`）上方，
//! 不嵌进边框线内（窗格底边框始终保持纯净）。
//! 左端依次画 `模型名 · 思考等级 · 上下文占用 · 缓存命中率`（模型名用入口标签同款
//! 粉→蓝渐变，上下文占用用次要信息色；形如 `258.7k(26%)`——**不带 `context:` 前缀**，
//! 紧跟模型名之后即语义明确）；运行指标（后台任务 / 子 agent，形如
//! `1 process · 2 subagents`）紧凑贴在这组字段右侧。
//! 思考等级（variant 原始 key，如 `high`）紧跟模型名之后，**加粗黄字**（对齐
//! opencode 的 `theme.text.feedback.warning.base` + BOLD），分隔符仍用次要信息色；
//! 模型无 variants 时整段不显示。
//! 供应商名不再显示（对用户无信息量，位置让给上下文占用）。
//! 用量取最近一次同模型请求的分子、百分比 = 用量 / 模型上限（四舍五入），夹到 100%；
//! **未知用量、未知上限或零消耗整段隐藏**。
//! 宽度不足时依次丢弃缓存命中率、上下文占用、思考等级，再硬切模型名（不使用省略号）；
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
use crate::openclaw::OpenClawConnStatus;
use crate::ui::{style, text};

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
    /// 缓存命中率文字矩形（零宽表示已隐藏）；紧跟上下文占用之后。
    pub cache: Rect,
    /// 模型 · 思考等级 · 上下文可用矩形（运行指标之后）。
    pub label: Rect,
    /// 模型名实际绘制宽度（由布局的降级链得出，渲染必须用同一值，不得重算）。
    pub model_width: u16,
    /// Automation 模式下左侧可点击 `Host / Agent` 胶囊矩形（非 Automation 模式为空）。
    pub openclaw_agent_pill: Rect,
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
        cache: Rect::new(left, y, 0, 1),
        label: Rect::new(left, y, 0, 1),
        model_width: 0,
        openclaw_agent_pill: Rect::default(),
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
        activity_text(tasks, subagents, space)
    } else {
        activity_text_with_blocked(tasks, subagents, status.blocked_subagents, space)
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
    let cache_w = field_width(cache_text(status));
    let variant_w = field_width(variant_text(status));
    let model_only = model_width(status, content_budget);
    // 候选组合保持现有优先级：cached 最先丢，其次上下文，再其次 variant。
    // 全量 → 丢 cached → 丢上下文（保 variant）→ 丢 variant（保上下文）→ 仅模型。
    let candidates = [
        (variant_w > 0, ctx_w > 0, cache_w > 0),
        (variant_w > 0, ctx_w > 0, false),
        (variant_w > 0, false, false),
        (false, ctx_w > 0, false),
        (false, false, false),
    ];
    let mut chosen = (false, false, false, model_only);
    for (keep_variant, keep_ctx, keep_cache) in candidates {
        let mut need = model_only;
        if keep_variant {
            need = need.saturating_add(sep_w()).saturating_add(variant_w);
        }
        if keep_ctx {
            need = need.saturating_add(sep_w()).saturating_add(ctx_w);
        }
        if keep_cache {
            need = need.saturating_add(sep_w()).saturating_add(cache_w);
        }
        if need <= content_budget {
            chosen = (keep_variant, keep_ctx, keep_cache, model_only);
            break;
        }
    }
    let (keep_variant, keep_ctx, keep_cache, drawn_model) = chosen;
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
    let cache_x = if keep_cache {
        if keep_ctx {
            context_x.saturating_add(ctx_w).saturating_add(sep_w())
        } else if keep_variant {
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
        })
        .saturating_add(if keep_cache {
            sep_w().saturating_add(cache_w)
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
        cache: if keep_cache {
            Rect::new(cache_x, y, cache_w, 1)
        } else {
            Rect::new(left, y, 0, 1)
        },
        label: Rect::new(left, y, content_budget, 1),
        model_width: drawn_model,
        openclaw_agent_pill: Rect::default(),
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
        });
        render_openclaw(buf, bar, lx, ctx);
        return;
    }
    let status = &lx.chat.status;
    // 右侧一次性省略提示先占位：布局只在扣除后的有效宽度内跑降级链，
    // 避免提示右对齐绘制时覆盖已经画出的上下文/缓存字段。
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
    let lay = layout(
        effective,
        status,
        lx.background_tasks,
        lx.agents.running_count(),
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
    // 运行指标：`1 process · 2 subagents`，紧凑贴在模型/上下文右侧。
    if lay.activity.width > 0 {
        if let Some(activity) = activity_text_with_blocked(
            lx.background_tasks,
            lx.agents.running_count(),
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
    if let Some(cache) = cache_text(status).filter(|_| lay.cache.width > 0 && x < limit) {
        let value = format!("{}{cache}", text::LX_CHAT_MODEL_SEP);
        put(buf, x, y, &value, style::chat_provider(), limit);
        x = x
            .saturating_add(sep_w())
            .saturating_add(u16::try_from(cache.width()).unwrap_or(u16::MAX));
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

struct OpenClawIndicatorParts {
    dot: &'static str,
    text: String,
    dot_style: Style,
    text_style: Style,
}

fn openclaw_indicator_parts(
    runtime: &OpenClawRuntimeState,
    gateway_id: &str,
    now_ms: i64,
    max_width: u16,
) -> Option<OpenClawIndicatorParts> {
    if max_width < 3 {
        return None;
    }
    let pane_status = runtime.status_for(gateway_id);
    let dot_style = style::openclaw_conn_dot(pane_status);
    let (dot, full, short, text_style) = match pane_status {
        OpenClawConnStatus::Connected => {
            let running = runtime.total_running_count();
            let cron = runtime
                .next_cron_at_ms_across_all(now_ms)
                .map(|ts| text::openclaw_next_cron_label(ts.saturating_sub(now_ms)));
            let head = if running > 0 {
                text::openclaw_running_label(running)
            } else {
                text::OPENCLAW_STATUS_ONLINE.to_string()
            };
            let full = match cron {
                Some(ref cron_label) => format!("{head}{}{cron_label}", text::LX_CHAT_MODEL_SEP),
                None => head.clone(),
            };
            (text::OPENCLAW_DOT_CONNECTED, full, head, style::text())
        }
        OpenClawConnStatus::Connecting => (
            text::OPENCLAW_DOT_RECONNECTING,
            text::OPENCLAW_STATUS_CONNECTING.to_string(),
            text::OPENCLAW_STATUS_CONNECTING.to_string(),
            style::muted(),
        ),
        OpenClawConnStatus::Reconnecting { .. } => (
            text::OPENCLAW_DOT_RECONNECTING,
            text::OPENCLAW_STATUS_RECONNECTING.to_string(),
            text::OPENCLAW_STATUS_RECONNECTING.to_string(),
            style::muted(),
        ),
        OpenClawConnStatus::Disconnected(
            crate::openclaw::OpenClawDisconnectReason::PairingRequired { .. },
        ) => (
            text::OPENCLAW_DOT_OFFLINE,
            "Pairing required".to_string(),
            "Pairing required".to_string(),
            style::openclaw_pairing_badge(),
        ),
        OpenClawConnStatus::Disconnected(_) => (
            text::OPENCLAW_DOT_OFFLINE,
            text::OPENCLAW_STATUS_OFFLINE.to_string(),
            text::OPENCLAW_STATUS_OFFLINE.to_string(),
            style::muted(),
        ),
    };
    let dot_w = u16::try_from(dot.width()).unwrap_or(1).saturating_add(1);
    let full_w = dot_w.saturating_add(u16::try_from(full.width()).unwrap_or(u16::MAX));
    let chosen = if full_w <= max_width {
        full
    } else {
        let short_w = dot_w.saturating_add(u16::try_from(short.width()).unwrap_or(u16::MAX));
        if short_w <= max_width {
            short
        } else {
            cut_width(&short, usize::from(max_width.saturating_sub(dot_w)))
        }
    };
    Some(OpenClawIndicatorParts {
        dot,
        text: chosen,
        dot_style,
        text_style,
    })
}

fn resolve_openclaw_target(
    lx: &Lx,
    runtime: &OpenClawRuntimeState,
    config: &OpenClawSettings,
) -> (String, Option<String>, String, Option<String>) {
    let gw_raw = lx.openclaw.selected_gateway.trim();
    let gateway_id = if gw_raw.is_empty() {
        runtime.default_gateway_id(config)
    } else {
        gw_raw.to_string()
    };
    let agent_id = {
        let selected = lx.openclaw.selected_agent.trim();
        if !selected.is_empty() {
            selected.to_string()
        } else if let Some(prov) = lx
            .chat
            .status
            .provider_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            prov.to_string()
        } else {
            runtime.default_agent_id_for(&gateway_id, config)
        }
    };
    let agent_info = runtime
        .gateway(&gateway_id)
        .and_then(|gw| gw.agents.iter().find(|a| a.id == agent_id));
    let agent_label = agent_info
        .map(|a| {
            let name = a.name.trim();
            if name.is_empty() {
                a.id.clone()
            } else {
                name.to_string()
            }
        })
        .unwrap_or_else(|| agent_id.clone());
    let model = lx
        .chat
        .status
        .model_name
        .clone()
        .or_else(|| lx.openclaw.model_override.clone())
        .or_else(|| agent_info.and_then(|a| a.model.clone()))
        .filter(|m| !m.trim().is_empty());
    let host_name = runtime
        .is_multi_host(config, &gateway_id)
        .then(|| runtime.gateway_name_for(&gateway_id, config));
    (gateway_id, host_name, agent_label, model)
}

fn format_agent_pill_label(host_name: Option<&str>, agent_label: &str, max_width: u16) -> String {
    let max_w = usize::from(max_width);
    if max_w == 0 {
        return String::new();
    }
    let Some(host) = host_name.map(str::trim).filter(|s| !s.is_empty()) else {
        return cut_width(agent_label, max_w);
    };
    let full = format!("{host} / {agent_label}");
    if full.width() <= max_w {
        return full;
    }
    let sep = " / ";
    let suffix_w = sep.width().saturating_add(agent_label.width());
    if max_w > suffix_w {
        let host_budget = max_w - suffix_w;
        let clipped_host = if host_budget >= 2 {
            text::truncate_to_width(host, host_budget)
        } else {
            cut_width(host, host_budget)
        };
        if !clipped_host.is_empty() {
            return format!("{clipped_host}{sep}{agent_label}");
        }
    }
    cut_width(agent_label, max_w)
}

/// 计算 Automation 模式下底部状态栏布局（含左侧可点击 `openclaw_agent_pill` 与右侧 `openclaw_indicator` 矩形）。
pub(super) fn layout_openclaw(
    bar: Rect,
    lx: &Lx,
    openclaw: super::OpenClawUiContext<'_>,
) -> StatusLayout {
    let y = bar.y;
    let left = bar.x;
    if bar.height == 0 || bar.width < 6 {
        return hidden(left, y);
    }
    let (gateway_id, host_name, agent_label, model) =
        resolve_openclaw_target(lx, openclaw.runtime, openclaw.config);
    let full_pill = format_agent_pill_label(host_name.as_deref(), &agent_label, bar.width);
    let full_pill_w = u16::try_from(full_pill.width()).unwrap_or(u16::MAX);
    // 至少给左侧 agent 留 4 列（若总宽允许）后再计算右侧指示器宽度。
    let ind_budget = if bar.width > 12 {
        bar.width
            .saturating_sub(full_pill_w.min(10))
            .saturating_sub(GAP)
    } else {
        bar.width
    };
    let parts =
        openclaw_indicator_parts(openclaw.runtime, &gateway_id, openclaw.now_ms, ind_budget);
    let ind_w = parts.as_ref().map_or(0, |p| {
        u16::try_from(p.dot.width())
            .unwrap_or(1)
            .saturating_add(1)
            .saturating_add(u16::try_from(p.text.width()).unwrap_or(0))
            .min(bar.width)
    });
    let ind_x = bar.right().saturating_sub(ind_w);
    let left_budget = if ind_w > 0 {
        ind_x.saturating_sub(left).saturating_sub(GAP)
    } else {
        bar.width
    };
    let pill_text = format_agent_pill_label(host_name.as_deref(), &agent_label, left_budget);
    let pill_w = u16::try_from(pill_text.width())
        .unwrap_or(u16::MAX)
        .min(left_budget);
    let model_w = model
        .as_ref()
        .map_or(0, |m| u16::try_from(m.width()).unwrap_or(u16::MAX));
    let ctx_w = field_width(context_text(&lx.chat.status));
    let has_model = model.is_some();
    let keep_model = has_model
        && pill_w
            .saturating_add(sep_w())
            .saturating_add(model_w.min(4))
            <= left_budget;
    let drawn_model = if keep_model {
        let avail = left_budget.saturating_sub(pill_w).saturating_sub(sep_w());
        model_w.min(avail)
    } else {
        0
    };
    let keep_ctx = keep_model
        && ctx_w > 0
        && pill_w
            .saturating_add(sep_w())
            .saturating_add(drawn_model)
            .saturating_add(sep_w())
            .saturating_add(ctx_w)
            <= left_budget;
    let ctx_x = if keep_ctx {
        left.saturating_add(pill_w)
            .saturating_add(sep_w())
            .saturating_add(drawn_model)
            .saturating_add(sep_w())
    } else {
        left
    };

    StatusLayout {
        area: Rect::new(bar.x, y, bar.width, 1),
        activity: Rect::new(left, y, 0, 1),
        variant: Rect::new(left, y, 0, 1),
        context: if keep_ctx {
            Rect::new(ctx_x, y, ctx_w, 1)
        } else {
            Rect::new(left, y, 0, 1)
        },
        cache: Rect::new(left, y, 0, 1),
        label: Rect::new(left, y, left_budget, 1),
        model_width: drawn_model,
        openclaw_agent_pill: if pill_w > 0 {
            Rect::new(left, y, pill_w, 1)
        } else {
            Rect::default()
        },
        openclaw_indicator: if ind_w > 0 {
            Rect::new(ind_x, y, ind_w, 1)
        } else {
            Rect::default()
        },
    }
}

/// 返回 Automation 模式下底栏左侧 `Host / Agent` 标签的精确命中矩形。
pub(crate) fn openclaw_agent_pill_rect(
    bar: Rect,
    lx: &Lx,
    openclaw: Option<super::OpenClawUiContext<'_>>,
) -> Option<Rect> {
    if lx.entry != LxEntry::Automation {
        return None;
    }
    let default_runtime = OpenClawRuntimeState::default();
    let default_config = OpenClawSettings::default();
    let ctx = openclaw.unwrap_or(super::OpenClawUiContext {
        runtime: &default_runtime,
        config: &default_config,
        now_ms: super::current_epoch_ms(),
    });
    let lay = layout_openclaw(bar, lx, ctx);
    (!lay.openclaw_agent_pill.is_empty()).then_some(lay.openclaw_agent_pill)
}

/// 返回 Automation 模式下底栏右侧指示器的精确命中矩形。
pub(crate) fn openclaw_indicator_rect(
    bar: Rect,
    lx: &Lx,
    openclaw: Option<super::OpenClawUiContext<'_>>,
) -> Option<Rect> {
    if lx.entry != LxEntry::Automation {
        return None;
    }
    let default_runtime = OpenClawRuntimeState::default();
    let default_config = OpenClawSettings::default();
    let ctx = openclaw.unwrap_or(super::OpenClawUiContext {
        runtime: &default_runtime,
        config: &default_config,
        now_ms: super::current_epoch_ms(),
    });
    let lay = layout_openclaw(bar, lx, ctx);
    (!lay.openclaw_indicator.is_empty()).then_some(lay.openclaw_indicator)
}

fn render_openclaw(buf: &mut Buffer, bar: Rect, lx: &Lx, openclaw: super::OpenClawUiContext<'_>) {
    let lay = layout_openclaw(bar, lx, openclaw);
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

    let (gateway_id, host_name, agent_label, model) =
        resolve_openclaw_target(lx, openclaw.runtime, openclaw.config);
    let limit = lay.label.right();
    let mut x = lay.label.x;
    let pill_text = format_agent_pill_label(host_name.as_deref(), &agent_label, lay.label.width);
    if x < limit && !pill_text.is_empty() {
        put(
            buf,
            x,
            y,
            &pill_text,
            style::openclaw_agent_pill(true),
            limit,
        );
        x = x.saturating_add(u16::try_from(pill_text.width()).unwrap_or(u16::MAX));
    }
    if let Some(model) = model.filter(|_| lay.model_width > 0 && x < limit) {
        put(
            buf,
            x,
            y,
            text::LX_CHAT_MODEL_SEP,
            style::chat_provider(),
            limit,
        );
        x = x.saturating_add(sep_w());
        let clipped_model = cut_width(&model, usize::from(lay.model_width));
        if !clipped_model.is_empty() && x < limit {
            put_model(buf, x, y, &clipped_model, limit);
            x = x.saturating_add(u16::try_from(clipped_model.width()).unwrap_or(u16::MAX));
        }
    }
    if let Some(ctx) = context_text(&lx.chat.status).filter(|_| lay.context.width > 0 && x < limit)
    {
        let value = format!("{}{ctx}", text::LX_CHAT_MODEL_SEP);
        put(buf, x, y, &value, style::chat_provider(), limit);
    }

    if !lay.openclaw_indicator.is_empty()
        && let Some(parts) = openclaw_indicator_parts(
            openclaw.runtime,
            &gateway_id,
            openclaw.now_ms,
            lay.openclaw_indicator.width,
        )
    {
        let ind_x = lay.openclaw_indicator.x;
        let ind_limit = lay.openclaw_indicator.right();
        put(buf, ind_x, y, parts.dot, parts.dot_style, ind_limit);
        let dot_w = u16::try_from(parts.dot.width()).unwrap_or(1);
        let text_x = ind_x.saturating_add(dot_w).saturating_add(1);
        if text_x < ind_limit && !parts.text.is_empty() {
            put(buf, text_x, y, &parts.text, parts.text_style, ind_limit);
        }
    }
}

/// 运行指标文字：`1 process · 2 subagents`；都为零时 None（整段隐藏）。
///
/// 宽度不足时按后台任务、子 agent 的顺序尽量保留能放下的段；
/// 单段都放不下才整段隐藏，绝不画出半截宽字符。
fn activity_text(tasks: usize, subagents: usize, available: u16) -> Option<String> {
    activity_text_with_blocked(tasks, subagents, 0, available)
}

/// 运行指标 + 阻塞提醒：`1 process · 2 subagents · 1 blocked`。
///
/// 宽度不足时按后台任务、子 agent、阻塞提醒的顺序尽量保留能放下的段。
fn activity_text_with_blocked(
    tasks: usize,
    subagents: usize,
    blocked: usize,
    available: u16,
) -> Option<String> {
    let candidates = [
        (tasks > 0).then(|| text::lx_task_count_label(tasks)),
        (subagents > 0).then(|| text::lx_subagent_count_label(subagents)),
        (blocked > 0).then(|| text::lx_subagent_blocked_label(blocked)),
    ];
    let mut out = String::new();
    let mut width = 0u16;
    for label in candidates.into_iter().flatten() {
        let extra = if out.is_empty() {
            label
        } else {
            format!("{}{label}", text::LX_CHAT_MODEL_SEP)
        };
        let extra_w = u16::try_from(extra.width()).unwrap_or(u16::MAX);
        if width.saturating_add(extra_w) <= available {
            out.push_str(&extra);
            width = width.saturating_add(extra_w);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// 上下文占用文字（`当前用量(百分比)`，用量用一位小数的 token 短格式）；
/// 未知（无上限或无用量）与**零消耗**返回 None（整段隐藏）。
///
/// 不再带 `context:` 前缀：紧跟模型名之后（`模型名 · 258.7k(26%)`），语义已明确。
fn context_text(status: &ChatStatus) -> Option<String> {
    let used = status.input_tokens.filter(|tokens| *tokens > 0)?;
    let limit = status.context_limit.filter(|limit| *limit > 0)?;
    // 四舍五入（`258.7k / 1M` → 26%，与展示口径一致）。
    let percent = used.saturating_mul(100).saturating_add(limit / 2) / limit;
    Some(format!(
        "{}({}%)",
        text::token_count_precise(used),
        percent.min(100)
    ))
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

/// 整个对话累计缓存命中率文字（`70% cached`）；无数据或 0% 返回 None。
fn cache_text(status: &ChatStatus) -> Option<String> {
    status
        .cache_hit_percent
        .filter(|percent| *percent > 0)
        .map(|percent| format!("{percent}%{}", text::LX_CHAT_CACHE_SUFFIX))
}

/// 上下文占用文字（测试用；None 表示整段隐藏）。
#[cfg(test)]
pub(super) fn context_text_for_test(status: &ChatStatus) -> Option<String> {
    context_text(status)
}

#[cfg(test)]
pub(super) fn cache_text_for_test(status: &ChatStatus) -> Option<String> {
    cache_text(status)
}

#[cfg(test)]
mod tests;
