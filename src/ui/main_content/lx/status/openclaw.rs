//! OpenClaw / Automation 模式底部状态栏布局与渲染（从 `status.rs` 拆分）。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::UnicodeWidthStr;

use crate::app::state::{Lx, LxEntry, OpenClawRuntimeState};
use crate::config::openclaw::OpenClawSettings;
use crate::openclaw::OpenClawConnStatus;
use crate::ui::{style, text};

use super::{
    GAP, StatusLayout, context_text, cut_width, field_width, hidden, put, put_model, sep_w,
};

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
    if max_width == 0 {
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
            text::OPENCLAW_STATUS_PAIRING_REQUIRED.to_string(),
            text::OPENCLAW_STATUS_PAIRING_REQUIRED.to_string(),
            style::openclaw_pairing_badge(),
        ),
        OpenClawConnStatus::Disconnected(_) => (
            text::OPENCLAW_DOT_OFFLINE,
            text::OPENCLAW_STATUS_OFFLINE.to_string(),
            text::OPENCLAW_STATUS_OFFLINE.to_string(),
            style::muted(),
        ),
    };
    if max_width < 3 {
        return Some(OpenClawIndicatorParts {
            dot,
            text: String::new(),
            dot_style,
            text_style,
        });
    }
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

fn indicator_display_width(parts: Option<&OpenClawIndicatorParts>, max_width: u16) -> u16 {
    parts.map_or(0, |p| {
        let dot_w = u16::try_from(p.dot.width()).unwrap_or(1);
        if p.text.is_empty() {
            dot_w.min(max_width)
        } else {
            dot_w
                .saturating_add(1)
                .saturating_add(u16::try_from(p.text.width()).unwrap_or(0))
                .min(max_width)
        }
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

/// 计算 Automation 模式下底部状态栏布局（含左侧 `openclaw_agent_pill` 与右侧 `openclaw_notice · openclaw_indicator`）。
pub(crate) fn layout_openclaw(
    bar: Rect,
    lx: &Lx,
    openclaw: super::super::OpenClawUiContext<'_>,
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
    // 至少给左侧 agent 留位后再计算右侧指示器与 Notice 宽度。
    let right_budget = if bar.width > 12 {
        bar.width
            .saturating_sub(full_pill_w.min(10))
            .saturating_sub(GAP)
    } else {
        bar.width
    };

    let notice_label =
        (openclaw.notice_count > 0).then(|| text::openclaw_notice_label(openclaw.notice_count));
    let raw_notice_w = notice_label
        .as_ref()
        .map_or(0, |s| u16::try_from(s.width()).unwrap_or(u16::MAX));

    let (notice_w, parts) = if raw_notice_w == 0 {
        let parts =
            openclaw_indicator_parts(openclaw.runtime, &gateway_id, openclaw.now_ms, right_budget);
        (0, parts)
    } else {
        let sep = sep_w();
        let with_sep = raw_notice_w.saturating_add(sep);
        if right_budget > with_sep {
            let ind_budget = right_budget.saturating_sub(with_sep);
            let parts = openclaw_indicator_parts(
                openclaw.runtime,
                &gateway_id,
                openclaw.now_ms,
                ind_budget,
            );
            (raw_notice_w, parts)
        } else if bar.width > with_sep {
            // 窄屏优先保留完整 `n notice` 与状态圆点（先牺牲状态后缀与左侧附加信息）。
            let ind_budget = bar.width.saturating_sub(with_sep).min(1);
            let parts = openclaw_indicator_parts(
                openclaw.runtime,
                &gateway_id,
                openclaw.now_ms,
                ind_budget,
            );
            (raw_notice_w, parts)
        } else if bar.width >= raw_notice_w {
            (raw_notice_w, None)
        } else {
            (bar.width, None)
        }
    };

    let ind_w = indicator_display_width(parts.as_ref(), bar.width);
    let ind_x = bar.right().saturating_sub(ind_w);
    let notice_x = if notice_w > 0 {
        if ind_w > 0 {
            ind_x.saturating_sub(sep_w()).saturating_sub(notice_w)
        } else {
            bar.right().saturating_sub(notice_w)
        }
    } else {
        bar.right()
    };
    let right_start = if notice_w > 0 {
        notice_x
    } else if ind_w > 0 {
        ind_x
    } else {
        bar.right()
    };
    let left_budget = if right_start < bar.right() {
        right_start.saturating_sub(left).saturating_sub(GAP)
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
        openclaw_notice: if notice_w > 0 {
            Rect::new(notice_x, y, notice_w, 1)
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
    openclaw: Option<super::super::OpenClawUiContext<'_>>,
) -> Option<Rect> {
    if lx.entry != LxEntry::Automation {
        return None;
    }
    let default_runtime = OpenClawRuntimeState::default();
    let default_config = OpenClawSettings::default();
    let ctx = openclaw.unwrap_or(super::super::OpenClawUiContext {
        runtime: &default_runtime,
        config: &default_config,
        now_ms: super::super::current_epoch_ms(),
        notice_count: 0,
        notice_has_failure: false,
    });
    let lay = layout_openclaw(bar, lx, ctx);
    (!lay.openclaw_agent_pill.is_empty()).then_some(lay.openclaw_agent_pill)
}

/// 返回 Automation 模式下底栏右侧 `n notice` 徽标的精确命中矩形（0 条时为 None）。
pub(crate) fn openclaw_notice_rect(
    bar: Rect,
    lx: &Lx,
    openclaw: Option<super::super::OpenClawUiContext<'_>>,
) -> Option<Rect> {
    if lx.entry != LxEntry::Automation {
        return None;
    }
    let default_runtime = OpenClawRuntimeState::default();
    let default_config = OpenClawSettings::default();
    let ctx = openclaw.unwrap_or(super::super::OpenClawUiContext {
        runtime: &default_runtime,
        config: &default_config,
        now_ms: super::super::current_epoch_ms(),
        notice_count: 0,
        notice_has_failure: false,
    });
    let lay = layout_openclaw(bar, lx, ctx);
    (!lay.openclaw_notice.is_empty()).then_some(lay.openclaw_notice)
}

/// 返回 Automation 模式下底栏右侧指示器的精确命中矩形。
pub(crate) fn openclaw_indicator_rect(
    bar: Rect,
    lx: &Lx,
    openclaw: Option<super::super::OpenClawUiContext<'_>>,
) -> Option<Rect> {
    if lx.entry != LxEntry::Automation {
        return None;
    }
    let default_runtime = OpenClawRuntimeState::default();
    let default_config = OpenClawSettings::default();
    let ctx = openclaw.unwrap_or(super::super::OpenClawUiContext {
        runtime: &default_runtime,
        config: &default_config,
        now_ms: super::super::current_epoch_ms(),
        notice_count: 0,
        notice_has_failure: false,
    });
    let lay = layout_openclaw(bar, lx, ctx);
    (!lay.openclaw_indicator.is_empty()).then_some(lay.openclaw_indicator)
}

pub(super) fn render_openclaw(
    buf: &mut Buffer,
    bar: Rect,
    lx: &Lx,
    openclaw: super::super::OpenClawUiContext<'_>,
) {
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

    if !lay.openclaw_notice.is_empty() && openclaw.notice_count > 0 {
        let notice_text = text::openclaw_notice_label(openclaw.notice_count);
        put(
            buf,
            lay.openclaw_notice.x,
            y,
            &notice_text,
            style::openclaw_notice_badge(openclaw.notice_has_failure),
            lay.openclaw_notice.right(),
        );
        if !lay.openclaw_indicator.is_empty() {
            put(
                buf,
                lay.openclaw_notice.right(),
                y,
                text::LX_CHAT_MODEL_SEP,
                style::muted(),
                lay.openclaw_indicator.x,
            );
        }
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
