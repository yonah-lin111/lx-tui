//! lx 页布局计算：底部输入框/面板/历史/欢迎页入口与 OpenClaw 引导区几何派生。
//!
//! 渲染与命中测试共用同一份 `Layout`，确保所见即所点。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::state::{Lx, LxEntry, OpenClawRuntimeState};
use crate::config::openclaw::OpenClawSettings;
use crate::ui::text;

use super::openclaw_hit::OpenClawUiContext;
use super::{
    BOTTOM_BAR_HEIGHT, ENTRY_GAP, ENTRY_HEIGHT, ENTRY_VGAP, INPUT_MAX_PERCENT, INPUT_MIN_BOX,
    MARGIN, MIN_INPUT_WIDTH, SECTION_GAP, ask, brand, chat_bar, history, steer_strip, task,
};

/// 一段文案的落位；水平居中于 `width`。
#[derive(Clone, Copy)]
pub(super) struct TextRect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
}

/// lx 页布局：所有组件矩形（绝对屏幕坐标）。
pub(super) struct Layout {
    pub input: Option<Rect>,
    /// `ask` 面板外框（激活时替换输入框；`input` 同时为 None）。
    pub ask: Option<Rect>,
    /// 输入框可见内容行的滚动起点（逻辑行索引）。
    pub input_scroll: usize,
    /// 输入框可见内容行数。
    pub input_visible: usize,
    /// 输入框上方聊天栏（loading 转轮 + 右端回到底部按钮）；无则为 None。
    pub chat_bar: Option<Rect>,
    /// 聊天栏上方的 pending steer 提示区（每条一行，最多 `MAX_VISIBLE` 行）；无则为 None。
    pub pending: Option<Rect>,
    /// 常驻 Todo 清单区（贴 pending/聊天栏上方，仅当前会话有非空清单时占位）。
    pub todo: Option<Rect>,
    /// 待答异步提问通知条（输入框上沿一行）；无则为 None。
    pub async_notice: Option<Rect>,
    /// 后台任务**输出容器**矩形：占用原历史区（消息列表的位置）；未打开时为 None。
    pub task_output: Option<Rect>,
    /// 后台任务 **item 列表**矩形：仍在输入框原来的位置（替换输入框）；未打开时为 None。
    pub task_list: Option<Rect>,
    pub entries: Vec<(LxEntry, Rect)>,
    pub horizontal: bool,
    /// 纯 Web 模式（`Lx::web_only`）下居中放置于主入口槽的站点行（含下划线行）。
    pub web_row: Option<Rect>,
    /// 三个 agent 入口下方的资源计数行（上方留 2 行空白）。
    pub inventory: Option<Rect>,
    /// AI Web 首页站点行下方的提示词注入说明行（上方留 1 行呼吸空行）。
    pub web_prompt_hint: Option<Rect>,
    pub icon: Option<(u16, u16)>,
    pub description: Option<TextRect>,
    /// 底部状态/提示栏矩形（位于输入框/任务列表下方、窗格底边框上方）；`ask` 或退化态为 None。
    pub bottom_bar: Option<Rect>,
    /// 空间不足时退化为居中字标。
    pub fallback: bool,
}

impl Layout {
    pub(super) fn empty(fallback: bool) -> Self {
        Self {
            input: None,
            ask: None,
            input_scroll: 0,
            input_visible: 0,
            chat_bar: None,
            pending: None,
            todo: None,
            async_notice: None,
            task_output: None,
            task_list: None,
            entries: Vec::new(),
            horizontal: true,
            web_row: None,
            inventory: None,
            web_prompt_hint: None,
            icon: None,
            description: None,
            bottom_bar: None,
            fallback,
        }
    }
}

/// 后台任务面板两段式矩形的公开快照（`(item 列表, 输出容器)`）。
///
/// 命中测试在 `event/` 里做，而 `Layout` 是 `ui/` 私有类型；这里只把命中真正需要的
/// 两个矩形交出去，渲染与命中共用 `layout` 的同一份几何。
pub struct TaskRects {
    /// item 列表：原输入框位置。
    pub list: Rect,
    /// 输出容器：原消息列表位置。
    pub output: Rect,
}

/// 面板打开时的两段矩形；未打开返回 None。
pub fn task_rects(area: Rect, lx: &Lx) -> Option<TaskRects> {
    let lay = layout(area, lx);
    let list = lay.task_list?;
    let output = lay
        .task_output
        .unwrap_or_else(|| Rect::new(list.x, list.y, list.width, 0));
    Some(TaskRects { list, output })
}

/// 计算整页布局。
pub(super) fn layout(area: Rect, lx: &Lx) -> Layout {
    layout_with_openclaw(area, lx, None)
}

/// 携带 OpenClaw 运行态计算整页布局（Automation 未连接时为引导卡片保留垂直空间）。
pub(super) fn layout_with_openclaw(
    area: Rect,
    lx: &Lx,
    openclaw: Option<OpenClawUiContext<'_>>,
) -> Layout {
    if area.width == 0 || area.height == 0 {
        return Layout::empty(true);
    }
    let margin: u16 = if area.width >= 24 { MARGIN } else { 0 };
    let content_x = area.x + margin;
    let content_w = area.width.saturating_sub(margin.saturating_mul(2));

    let external_ask = lx.is_external_tab() && lx.ask.is_some();
    let ask_active = lx.ask.is_some() && (lx.task.is_none() || external_ask);
    let hides_bottom_bar = ask_active;
    let min_height = if hides_bottom_bar {
        INPUT_MIN_BOX + 1
    } else {
        INPUT_MIN_BOX + BOTTOM_BAR_HEIGHT + 1
    };
    if area.height < min_height || content_w < MIN_INPUT_WIDTH {
        return Layout::empty(true);
    }

    let (bottom_anchor, bottom_bar) = if hides_bottom_bar {
        (area.bottom(), None)
    } else {
        let y = area.bottom().saturating_sub(BOTTOM_BAR_HEIGHT);
        (
            y,
            Some(Rect::new(content_x, y, content_w, BOTTOM_BAR_HEIGHT)),
        )
    };
    let (box_h, visible, scroll) = if lx.task.is_some() {
        let max_task = bottom_anchor.saturating_sub(area.y);
        // External 页有挂起提问时就地接管底部列表：高度按 ask 面板算，上方详情继续可见。
        let desired = if external_ask {
            ask::height(area.height, content_w, lx)
        } else {
            task::task_panel_height(lx)
        };
        (desired.min(max_task), 0, 0)
    } else if ask_active {
        (ask::height(area.height, content_w, lx), 0, 0)
    } else {
        let rows = lx.visual_rows();
        let total = rows.len().max(1);
        let max_box = (area.height.saturating_mul(INPUT_MAX_PERCENT) / 100).max(INPUT_MIN_BOX);
        let cap = usize::from(max_box.saturating_sub(2)).max(1);
        let visible = total.min(cap);
        let box_h = u16::try_from(visible).unwrap_or(u16::MAX).saturating_add(2);
        let max_scroll = total.saturating_sub(visible);
        (box_h, visible, lx.scroll().min(max_scroll))
    };
    let input = Rect::new(
        content_x,
        bottom_anchor.saturating_sub(box_h),
        content_w,
        box_h,
    );

    let mut out = Layout::empty(false);
    out.bottom_bar = bottom_bar;
    if lx.task.is_none() || external_ask {
        if ask_active {
            out.ask = Some(input);
        } else {
            out.input = Some(input);
            out.input_scroll = scroll;
            out.input_visible = visible;
        }
    }

    if chat_bar::visible(lx) {
        out.chat_bar = chat_bar::rect(area, input);
    }

    let bar_top = out.chat_bar.map_or(input.y, |bar| bar.y);
    let pending_h = steer_strip::height(lx);
    if pending_h > 0
        && let Some(y) = bar_top.checked_sub(pending_h)
        && y >= area.y
    {
        out.pending = Some(Rect::new(input.x, y, input.width, pending_h));
    }

    // 待答异步提问通知条：贴在输入框上沿之上，固定单行 `? n question(s) · shift + →`（无 task/无展开 ask 时）。
    if lx.ask.is_none() && lx.task.is_none() && !lx.async_asks.is_empty() {
        let top = stack_top(&out, input);
        if top > area.y {
            out.async_notice = Some(Rect::new(input.x, top.saturating_sub(1), input.width, 1));
        }
    }
    if super::todo::visible(lx) {
        let height = super::todo::height(lx, input.width);
        let top = stack_top(&out, input);
        if height > 0
            && let Some(y) = top.checked_sub(height).filter(|y| *y >= area.y)
        {
            out.todo = Some(Rect::new(input.x, y, input.width, height));
        }
    }

    if lx.task.is_some() {
        let bottom = stack_top(&out, input);
        let height = bottom.saturating_sub(area.y);
        if height > 0 {
            out.task_output = Some(Rect::new(input.x, area.y, input.width, height));
        }
        out.task_list = Some(input);
    }

    let region_top = area.y;

    let labels: Vec<(LxEntry, &str)> = if lx.web_only {
        Vec::new()
    } else {
        LxEntry::ALL
            .iter()
            .map(|entry| (*entry, text::lx_entry_label(*entry)))
            .collect()
    };
    let label_widths: Vec<u16> = labels
        .iter()
        .map(|(_, label)| u16::try_from(label.width()).unwrap_or(u16::MAX))
        .collect();
    let max_label = label_widths.iter().copied().max().unwrap_or(0);
    let entry_count = u16::try_from(labels.len()).unwrap_or(0);
    let entry_gaps = entry_count.saturating_sub(1);
    let horizontal_total = label_widths
        .iter()
        .fold(0u16, |sum, width| sum.saturating_add(*width))
        .saturating_add(ENTRY_GAP.saturating_mul(entry_gaps));
    let horizontal = lx.web_only || horizontal_total <= content_w;
    let entries_h = if lx.web_only || horizontal {
        ENTRY_HEIGHT
    } else {
        ENTRY_HEIGHT
            .saturating_mul(entry_count)
            .saturating_add(ENTRY_VGAP.saturating_mul(entry_gaps))
    };
    let entries_fit = lx.web_only || horizontal || max_label <= content_w;

    let tip_h = ENTRY_HEIGHT;
    let top_limit = stack_top(&out, input);

    let center = area.y + area.height / 2;
    let default_runtime = OpenClawRuntimeState::default();
    let default_config = OpenClawSettings::default();
    let oc_runtime = openclaw.map_or(&default_runtime, |ctx| ctx.runtime);
    let oc_config = openclaw.map_or(&default_config, |ctx| ctx.config);
    let gateway_id = {
        let gw = lx.openclaw.selected_gateway.trim();
        if gw.is_empty() {
            oc_runtime.default_gateway_id(oc_config)
        } else {
            gw.to_string()
        }
    };
    let gw_status = oc_runtime.status_for(&gateway_id);
    let guide_h = if !lx.web_only && lx.entry == LxEntry::Automation {
        brand::guide_height(gw_status, content_w)
    } else {
        0
    };
    let desired_below = if lx.web_only {
        // 1 行呼吸空行 + 1 行注入状态说明。
        2
    } else if guide_h > 0 {
        1u16.saturating_add(guide_h)
    } else if lx.entry == LxEntry::AiWeb {
        // 1 行空行 + 站点行 + 下划线行 + 1 行呼吸空行 + 1 行注入状态说明。
        1u16.saturating_add(1)
            .saturating_add(brand::UNDERLINE_ROWS)
            .saturating_add(2)
    } else {
        0
    };
    let max_entries_top = if desired_below > 0 {
        top_limit
            .saturating_sub(entries_h + brand::UNDERLINE_ROWS + desired_below)
            .max(region_top)
            .min(top_limit.saturating_sub(entries_h + brand::UNDERLINE_ROWS))
    } else {
        top_limit.saturating_sub(entries_h + brand::UNDERLINE_ROWS)
    };
    let entries_top = center.min(max_entries_top).max(region_top);

    let entries_ok = lx.task.is_none()
        && !history::has_history(lx)
        && !lx.chat.loading_session
        && entries_fit
        && entries_top
            .saturating_add(entries_h)
            .saturating_add(brand::UNDERLINE_ROWS)
            <= top_limit;

    let tip_top = if entries_ok {
        entries_top
            .checked_sub(SECTION_GAP + tip_h)
            .filter(|y| *y >= region_top)
    } else {
        None
    };

    out.icon = tip_top.and_then(|tip_y| {
        brand::place_icon_with_wordmark(tip_y, region_top, content_x, content_w, lx.web_only)
    });

    if let Some(y) = tip_top {
        out.description = Some(TextRect {
            x: content_x,
            y,
            width: content_w,
        });
    }
    if entries_ok {
        out.horizontal = horizontal;
        if lx.web_only {
            out.web_row = Some(Rect::new(
                content_x,
                entries_top,
                content_w,
                ENTRY_HEIGHT + brand::UNDERLINE_ROWS,
            ));
            if let Some(web_row) = out.web_row {
                let hint_y = web_row.bottom().saturating_add(1);
                if hint_y < top_limit {
                    out.web_prompt_hint = Some(Rect::new(content_x, hint_y, content_w, 1));
                }
            }
        } else {
            out.entries = place_entries(
                &labels,
                &label_widths,
                horizontal,
                content_x,
                content_w,
                entries_top,
            );
            let inventory_top = entries_top
                .saturating_add(entries_h)
                .saturating_add(brand::UNDERLINE_ROWS)
                .saturating_add(1);
            if inventory_top < top_limit {
                let max_h = top_limit.saturating_sub(inventory_top);
                let desired_h = match lx.entry {
                    LxEntry::AiWeb => (1 + brand::UNDERLINE_ROWS).min(max_h),
                    LxEntry::Automation => guide_h.min(max_h),
                    _ => 1,
                };
                if desired_h > 0 {
                    out.inventory = Some(Rect::new(content_x, inventory_top, content_w, desired_h));
                    if lx.entry == LxEntry::AiWeb && desired_h == 1 + brand::UNDERLINE_ROWS {
                        let hint_y = inventory_top.saturating_add(desired_h).saturating_add(1);
                        if hint_y < top_limit {
                            out.web_prompt_hint = Some(Rect::new(content_x, hint_y, content_w, 1));
                        }
                    }
                }
            }
        }
    }
    out
}

/// 输入框上方堆叠区（Todo 清单 → pending 提示区 → 聊天栏 → 输入框）的最上沿。
pub(super) fn stack_top(lay: &Layout, input: Rect) -> u16 {
    if let Some(todo) = lay.todo {
        return todo.y;
    }
    if let Some(notice) = lay.async_notice {
        return notice.y;
    }
    if let Some(pending) = lay.pending {
        return pending.y;
    }
    lay.chat_bar.map_or(input.y, |bar| bar.y)
}

/// 历史区底边：Todo 清单/异步通知条/pending 提示区上沿 > 聊天栏上沿 > 输入框/ask/task 列表上沿。
pub(super) fn history_bottom(area: Rect, lay: &Layout) -> u16 {
    if let Some(todo) = lay.todo {
        return todo.y;
    }
    if let Some(notice) = lay.async_notice {
        return notice.y;
    }
    if let Some(pending) = lay.pending {
        return pending.y;
    }
    let bottom_box = lay.input.or(lay.ask).or(lay.task_list);
    if bottom_box.is_some() {
        lay.chat_bar.map_or_else(
            || bottom_box.map(|rect| rect.y).unwrap_or(area.bottom()),
            |bar| bar.y,
        )
    } else {
        area.bottom()
    }
}

/// 放置入口标签：横排整体居中、竖排逐行居中。
fn place_entries(
    labels: &[(LxEntry, &str)],
    label_widths: &[u16],
    horizontal: bool,
    x0: u16,
    width: u16,
    top: u16,
) -> Vec<(LxEntry, Rect)> {
    let mut out = Vec::with_capacity(labels.len());
    if horizontal {
        let gaps = u16::try_from(labels.len().saturating_sub(1)).unwrap_or(0);
        let total = label_widths
            .iter()
            .fold(0u16, |sum, entry| sum.saturating_add(*entry))
            .saturating_add(ENTRY_GAP.saturating_mul(gaps));
        let mut x = x0 + width.saturating_sub(total) / 2;
        for ((entry, _), label_w) in labels.iter().zip(label_widths) {
            out.push((*entry, Rect::new(x, top, *label_w, ENTRY_HEIGHT)));
            x = x.saturating_add(*label_w).saturating_add(ENTRY_GAP);
        }
    } else {
        let mut y = top;
        for ((entry, _), label_w) in labels.iter().zip(label_widths) {
            let x = x0 + width.saturating_sub(*label_w) / 2;
            out.push((*entry, Rect::new(x, y, *label_w, ENTRY_HEIGHT)));
            y = y.saturating_add(ENTRY_HEIGHT).saturating_add(ENTRY_VGAP);
        }
    }
    out
}
