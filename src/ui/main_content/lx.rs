//! lx 欢迎页：顶部品牌区（像素图标 + 文案）、标签页式入口与底部多行 markdown 输入框。
//!
//! 整页以单元格网格构建：同一份网格既用于绘制，也用于整页文本复制，
//! 因此渲染与取词不会漂移。渲染只读状态、只写 Buffer。

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;

use crate::app::selection::Selection;
use crate::app::state::{Lx, LxEntry};
use crate::ui::widgets::scrollbar;
use crate::ui::{style, text};

mod approval;
mod ask;
mod block_panel;
mod input;
mod mention;
mod openclaw_hit;
mod page_layout;
mod panels;
mod refer;
mod selection;
mod slash_cd;
mod slash_history;
mod slash_hooks;
mod slash_model;
mod slash_move;

pub(crate) use slash::model_hit_at;
pub(crate) use slash_history::{HistoryHit, history_hit_at};
pub(crate) use slash_model::ModelHit;
pub(crate) use slash_move::tab_at as slash_tab_at;

pub(crate) use approval::{
    item_at as approval_item_at, layout as approval_layout, visible as approval_visible,
};
pub(crate) use ask::{ask_editor_cell_at, ask_editor_drag_cell_at, rect as ask_rect};
pub(crate) use block_panel::{item_at as block_panel_item_at, layout as block_panel_layout};
pub(crate) use mention::{
    item_at as mention_item_at, layout as mention_layout, tab_at as mention_tab_at,
};
pub(crate) use panels::{
    command_panel_contains, input_geom, input_rect, input_scrollbar, paste_item_at, paste_layout,
};
use panels::{render_input_scrollbar, render_paste_panel, render_slash_panel_with_openclaw};
pub(crate) use refer::{item_at as refer_item_at, layout as refer_layout};
pub use selection::copy_text;
#[cfg(test)]
pub(crate) use selection::is_table_cell_at;
pub(crate) use selection::{content_geom, press_content_hit, unit_cell_range, unit_cell_range_opt};

pub(crate) mod brand;
pub(crate) mod chat_bar;
pub(crate) mod grid;
pub(crate) mod history;
mod history_hit;
pub(crate) mod notice;
pub(crate) mod slash;
pub(crate) mod status;
pub(crate) mod steer_strip;
pub(crate) mod task;
pub(crate) mod toast;
mod todo;

#[allow(unused_imports)]
pub use brand::InventoryHit;
pub use brand::OpenClawGuideAction;
#[allow(unused_imports)]
pub use brand::OpenClawGuideHit;
pub(crate) use openclaw_hit::{
    OpenClawUiContext, current_epoch_ms, openclaw_agent_pill_hit_with_ctx, openclaw_guide_hit,
    openclaw_notice_hit_with_ctx, openclaw_queue_strip_hit, openclaw_send_mode_hit,
    openclaw_status_indicator_hit_with_ctx,
};
#[cfg(test)]
pub(crate) use openclaw_hit::{
    openclaw_agent_pill_hit, openclaw_notice_hit, openclaw_notice_rect,
    openclaw_status_indicator_hit,
};
use page_layout::{Layout, history_bottom, layout, layout_with_openclaw};
#[allow(unused_imports)] // 供上层任务区布局查询复用。
pub use page_layout::{TaskRects, task_rects};

pub(crate) use history::{PaneCache, RenderCache};
use history_hit::chat_geometry_is_live;
#[cfg(test)]
pub(crate) use history_hit::sticky_prompt_jump;
pub(crate) use history_hit::{
    LxChatHit, card_target_at, chat_hit, fold_target_at, history_anchor_before, history_anchor_row,
    history_center_target, history_rows, history_scrollbar, history_view,
    task_agents_card_target_at, task_agents_scrollbar, task_btw_scrollbar,
    task_external_card_target_at, user_action_at, visible_user_message_rects,
};
pub(crate) use slash::{item_at as slash_item_at, layout as slash_layout};
pub(crate) use todo::hit as todo_hit;

/// 底部状态栏运行指标（`process / subagent / external / blocked`）点击命中检测。
pub(crate) fn status_activity_hit(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
) -> Option<crate::app::state::TaskTab> {
    let lay = layout(area, lx);
    status::status_activity_hit(lay.bottom_bar?, lx, column, row)
}

/// 底部状态行右侧会话费用金额的精确屏幕矩形（供 hover tooltip 命中与锚点定位共用）。
pub(crate) fn status_cost_rect(area: Rect, lx: &Lx) -> Option<Rect> {
    let lay = layout(area, lx);
    status::status_cost_rect(lay.bottom_bar?, lx)
}

/// 底部状态行上下文占用数字的精确屏幕矩形（仅 Native / Hybrid 主会话）。
pub(crate) fn status_context_rect(area: Rect, lx: &Lx) -> Option<Rect> {
    let lay = layout(area, lx);
    status::status_context_rect(lay.bottom_bar?, lx)
}

use grid::{CONTINUATION, Grid};

#[cfg(test)]
pub(crate) use brand::{ICON_LX, LOGO_GAP, icon_pixel};
pub(crate) use brand::{LOGO_ROWS, LOGO_WIDTH, draw_art};

/// 输入框水平外边距、最小宽度与最小高度（1 内容行 + 上下分割线）；
/// 边距、高度比例、前缀与滚动条槽与状态层折行宽度共用同一组 `layout` 常量。
const MARGIN: u16 = crate::tiling::LX_INPUT_MARGIN;
const MIN_INPUT_WIDTH: u16 = 8;
const INPUT_MIN_BOX: u16 = crate::tiling::LX_INPUT_MIN_BOX;
/// 输入框最大高度占内容区高度的百分比。
const INPUT_MAX_PERCENT: u16 = crate::tiling::LX_INPUT_HEIGHT_PERCENT;
/// 输入框 `> ` 前缀列数与右侧滚动条预留列数。
const INPUT_PREFIX: u16 = crate::tiling::LX_INPUT_PREFIX;
const INPUT_SCROLLBAR: u16 = crate::tiling::LX_INPUT_SCROLLBAR;
/// 入口区：单行高度、横排标签间距（含分隔符）、竖排行距与区块间距。
const ENTRY_HEIGHT: u16 = 1;
const ENTRY_GAP: u16 = 3;
const ENTRY_VGAP: u16 = 1;
const SECTION_GAP: u16 = 1;
/// 输入框上下分割线字符。
const RULE: char = '─';
/// 底部状态/提示行高度（位于输入框/任务列表下方、窗格底边框上方）。
const BOTTOM_BAR_HEIGHT: u16 = 1;

/// 控制字符不得直接写入 ratatui cell（`cell_width` 会 panic），统一落为空格。
fn drawable_char(ch: char) -> char {
    if ch.is_control() { ' ' } else { ch }
}

/// 测试便捷入口：按 `lx.sandbox_mode.unwrap_or_default()` 渲染 lx 页（仅测试使用；生产主入口为 [`render_with_context`]）。
#[cfg(test)]
pub fn render(
    area: Rect,
    buf: &mut Buffer,
    lx: &Lx,
    focused: bool,
    selection: Option<&Selection>,
    cache: &mut PaneCache,
) -> Option<(u16, u16)> {
    render_with_sandbox(
        area,
        buf,
        lx,
        focused,
        selection,
        cache,
        lx.sandbox_mode.unwrap_or_default(),
    )
}

/// 按显式有效沙箱权限模式渲染 lx 页（仅测试使用；生产主入口为 [`render_with_context`]）。
#[cfg(test)]
pub fn render_with_sandbox(
    area: Rect,
    buf: &mut Buffer,
    lx: &Lx,
    focused: bool,
    selection: Option<&Selection>,
    cache: &mut PaneCache,
    sandbox_mode: crate::config::sandbox::SandboxMode,
) -> Option<(u16, u16)> {
    render_with_openclaw(area, buf, lx, focused, selection, cache, sandbox_mode, None)
}

/// 携带显式 `show_input_cwd` 开关渲染 lx 页（测试便捷入口：覆盖嵌套隐藏与独立回退）。
#[cfg(test)]
pub fn render_with_input_cwd(
    area: Rect,
    buf: &mut Buffer,
    lx: &Lx,
    focused: bool,
    selection: Option<&Selection>,
    cache: &mut PaneCache,
    show_input_cwd: bool,
) -> Option<(u16, u16)> {
    render_with_paste_items(
        area,
        buf,
        lx,
        focused,
        selection,
        cache,
        lx.sandbox_mode.unwrap_or_default(),
        None,
        &[],
        show_input_cwd,
    )
}

/// 携带 OpenClaw 运行态上下文渲染 lx 页（仅测试使用；生产主入口为 [`render_with_context`]）。
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn render_with_openclaw(
    area: Rect,
    buf: &mut Buffer,
    lx: &Lx,
    focused: bool,
    selection: Option<&Selection>,
    cache: &mut PaneCache,
    sandbox_mode: crate::config::sandbox::SandboxMode,
    openclaw: Option<OpenClawUiContext<'_>>,
) -> Option<(u16, u16)> {
    render_with_paste_items(
        area,
        buf,
        lx,
        focused,
        selection,
        cache,
        sandbox_mode,
        openclaw,
        &[],
        true,
    )
}

/// lx 页渲染只读上下文（生产调用方经 [`render_with_context`] 传入，不修改任何状态）。
#[derive(Clone, Copy)]
pub struct LxRenderContext<'a> {
    pub sandbox_mode: crate::config::sandbox::SandboxMode,
    pub openclaw: Option<OpenClawUiContext<'a>>,
    pub custom_paste_items: &'a [crate::config::paste::CustomPasteItem],
    pub ai_web_prompts: &'a crate::config::web::AiWebPromptsConfig,
    pub show_input_cwd: bool,
}

/// 携带 OpenClaw 上下文与自定义粘贴项色板渲染 lx 页（测试兼容封装；生产调用方经 [`render_with_context`]）。
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn render_with_paste_items(
    area: Rect,
    buf: &mut Buffer,
    lx: &Lx,
    focused: bool,
    selection: Option<&Selection>,
    cache: &mut PaneCache,
    sandbox_mode: crate::config::sandbox::SandboxMode,
    openclaw: Option<OpenClawUiContext<'_>>,
    custom_paste_items: &[crate::config::paste::CustomPasteItem],
    show_input_cwd: bool,
) -> Option<(u16, u16)> {
    let default_prompts = crate::config::web::AiWebPromptsConfig::default();
    render_with_context(
        area,
        buf,
        lx,
        focused,
        selection,
        cache,
        LxRenderContext {
            sandbox_mode,
            openclaw,
            custom_paste_items,
            ai_web_prompts: &default_prompts,
            show_input_cwd,
        },
    )
}

/// 携带完整只读上下文渲染 lx 页（生产主入口）。
pub fn render_with_context(
    area: Rect,
    buf: &mut Buffer,
    lx: &Lx,
    focused: bool,
    selection: Option<&Selection>,
    cache: &mut PaneCache,
    ctx: LxRenderContext<'_>,
) -> Option<(u16, u16)> {
    if area.width == 0 || area.height == 0 {
        return None;
    }
    let BuiltPage {
        grid,
        mut cursor,
        sticky,
        bottom_bar,
    } = build_with_context(area, lx, focused, cache, ctx);
    for dy in 0..area.height {
        for dx in 0..area.width {
            let glyph = grid.cell(area.x + dx, area.y + dy);
            if let Some(cell) = buf.cell_mut((area.x + dx, area.y + dy)) {
                // 宽字符的后续列标记为 diff 跳过，禁止渲染出半个字符；同时同步写入 style 以保留背景/前景色。
                if glyph.ch == CONTINUATION {
                    cell.set_style(glyph.style);
                    cell.set_diff_option(CellDiffOption::Skip);
                    continue;
                }
                cell.set_char(drawable_char(glyph.ch));
                cell.set_style(glyph.style);
                cell.set_diff_option(CellDiffOption::None);
            }
        }
    }
    if let Some(sel) = selection
        && let Some(geom) = selection::content_geom(area, lx, cache)
    {
        selection::paint_selection(buf, &grid, geom, sel);
    }
    render_input_scrollbar(area, buf, lx);
    // 双层置顶覆盖层（用户消息 + 展开大折叠）：表现层，blit 之后直写 Buffer（不进网格 → 不参与复制与选区）。
    if let Some(overlay) = sticky.as_ref() {
        history::render_sticky_overlay(buf, lx, overlay);
    }
    // 底部状态/提示栏（位于输入框/任务列表下方、窗格底边框上方；`ask` 或退化态不绘制）。
    // 面板打开时整行归面板的键位提示（不显示模型名 / 用量 / 进程计数）；
    // 否则照旧画状态（模型 · 上下文占用 · 后台任务计数）。
    if let Some(bar) = bottom_bar {
        match lx.task.as_ref() {
            Some(page) => task::draw_footer(buf, bar, page, lx),
            None => status::render_with_openclaw(buf, bar, lx, ctx.openclaw),
        }
    }
    // 提及面板浮于基础内容之上、贴输入框上沿；与粘贴面板互斥。
    if let Some(mention_cursor) = mention::render(area, buf, lx, focused) {
        cursor = Some(mention_cursor);
    }
    render_paste_panel(area, buf, lx);
    refer::render(area, buf, lx);
    render_slash_panel_with_openclaw(area, buf, lx, ctx.openclaw);
    block_panel::render(area, buf, lx);
    approval::render(area, buf, lx);
    // 本页 toast 最后画：盖住历史、输入框与上述所有浮层，但**只在窗格内容区内**。
    // 全局 toast 覆盖层不再承载 lx 反馈（见 `app::state::Lx::toast`）。
    let toast_box = lx
        .toast
        .as_ref()
        .and_then(|toast| toast::draw(buf, area, toast));
    cursor.filter(|(row, col)| {
        let abs = (area.x.saturating_add(*col), area.y.saturating_add(*row)).into();
        !toast_box.is_some_and(|box_area| box_area.contains(abs))
    })
}

/// `TaskTab::External` 页是否有就地弹出的审批 / 提问面板。
///
/// 有值时底部列表被就地接管（ask 直接替换列表，approval 压在列表上沿），
/// 上方外部详情流保持可见可滚动。
pub(crate) fn external_popup_active(lx: &Lx) -> bool {
    lx.is_external_tab() && (!lx.approvals.is_empty() || lx.ask.is_some())
}

/// 本页 toast 盒矩形（绝对屏幕坐标）；无 toast 或空间不足返回 None。
///
/// 绘制（[`render`] 内的 `toast::draw`）与命中（点击关闭 / hover 冻结计时）共用它，
/// 保证所见即所点。
pub(crate) fn toast_rect(area: Rect, lx: &Lx) -> Option<Rect> {
    toast::rect(area, lx.toast.as_ref()?)
}

/// 把历史滚动条渲染到网格（贴右缘一列；轨道留空、只画 thumb）。
///
/// 与公共 `scrollbar` 组件同口径：轨道不画符号，只保留占位列与命中几何。
fn render_history_scrollbar(grid: &mut Grid, bar: &scrollbar::ScrollbarLayout) {
    for y in bar.thumb.y..bar.thumb.bottom() {
        grid.set(bar.thumb.x, y, '▐', style::text());
    }
}

/// `ask` 面板命中：选项行 / Other / Submit / 题目标签；面板未激活为 None。
pub(crate) fn ask_hit(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
) -> Option<crate::app::state::AskHit> {
    ask::hit(area, lx, column, row)
}

/// `ask` 面板滚轮分区；指针在面板外为 None（事件层按区域继续路由到可见历史区，仍阻断穿透到底部隐藏输入框）。
pub(crate) fn ask_wheel_zone(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
) -> Option<crate::app::state::AskWheelZone> {
    ask::wheel_zone(area, lx, column, row)
}

/// 命中测试：坐标落在某个入口标签内则返回该入口。
///
/// 入口区在后台任务面板打开时由 [`layout_with_openclaw`] 置空（面板接管了那块区域），
/// 因此这里自然拿不到命中——点击不会再穿透到 agent 切换。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn entry_hit(area: Rect, lx: &Lx, column: u16, row: u16) -> Option<LxEntry> {
    entry_hit_with_openclaw(area, lx, None, column, row)
}

/// 携带 OpenClaw 运行态上下文的入口标签命中测试（避免未连接引导卡高度差导致小屏坐标漂移）。
pub fn entry_hit_with_openclaw(
    area: Rect,
    lx: &Lx,
    openclaw: Option<OpenClawUiContext<'_>>,
    column: u16,
    row: u16,
) -> Option<LxEntry> {
    layout_with_openclaw(area, lx, openclaw)
        .entries
        .into_iter()
        .find(|(_, rect)| rect.contains((column, row).into()))
        .map(|(entry, _)| entry)
}

/// 命中测试：欢迎页 `AGENTS.md · mcp · skills` 资源计数段命中。
pub(crate) fn inventory_hit(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
) -> Option<crate::app::overlay::LxInventoryKind> {
    if lx.web_only
        || !matches!(lx.entry, LxEntry::Native | LxEntry::Hybrid)
        || history::has_history(lx)
        || lx.chat.loading_session
        || lx.task.is_some()
    {
        return None;
    }
    let lay = layout(area, lx);
    if lay.fallback {
        return None;
    }
    let rect = lay.inventory?;
    if !rect.contains((column, row).into()) {
        return None;
    }
    brand::layout_inventory(rect, lx.startup)
        .1
        .into_iter()
        .find(|hit| hit.rect.contains((column, row).into()))
        .map(|hit| hit.kind)
}

/// 命中测试：AI Web 入口下，坐标落在某个站点标签内则返回该站点。
pub(crate) fn ai_web_site_hit(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
) -> Option<crate::app::state::AiWebSite> {
    if !lx.web_only && lx.entry != LxEntry::AiWeb {
        return None;
    }
    let lay = layout(area, lx);
    let row_rect = lay.web_row.or(lay.inventory)?;
    brand::place_ai_web_sites(row_rect)
        .into_iter()
        .find(|(_, rect)| rect.contains((column, row).into()))
        .map(|(site, _)| site)
}

/// `build` 的输出结果：网格、光标相对坐标、置顶行与底部状态/提示栏矩形。
struct BuiltPage {
    grid: Grid,
    cursor: Option<(u16, u16)>,
    sticky: Option<history::StickyOverlay>,
    bottom_bar: Option<Rect>,
}

/// 构建整页网格；返回网格、聚焦时的输入光标相对坐标、置顶行与底部状态/提示栏矩形。
#[cfg(test)]
fn build_with_openclaw(
    area: Rect,
    lx: &Lx,
    focused: bool,
    cache: &mut PaneCache,
    sandbox_mode: crate::config::sandbox::SandboxMode,
    openclaw: Option<OpenClawUiContext<'_>>,
) -> BuiltPage {
    let default_prompts = crate::config::web::AiWebPromptsConfig::default();
    build_with_context(
        area,
        lx,
        focused,
        cache,
        LxRenderContext {
            sandbox_mode,
            openclaw,
            custom_paste_items: &[],
            ai_web_prompts: &default_prompts,
            show_input_cwd: true,
        },
    )
}

fn build_with_context(
    area: Rect,
    lx: &Lx,
    focused: bool,
    cache: &mut PaneCache,
    ctx: LxRenderContext<'_>,
) -> BuiltPage {
    let lay = page_layout::layout_with_openclaw(area, lx, ctx.openclaw);
    if lay.fallback {
        let mut grid = Grid::new(area);
        let y = area.y + area.height.saturating_sub(1) / 2;
        grid.put_centered(area.x, area.width, y, text::LX_TITLE, style::strong());
        return BuiltPage {
            grid,
            cursor: None,
            sticky: None,
            bottom_bar: None,
        };
    }
    let bottom_bar = lay.bottom_bar;
    if history::has_history(lx) || lx.chat.loading_session {
        let (grid, cursor, sticky) = build_chat(area, lx, focused, &lay, cache, ctx);
        return BuiltPage {
            grid,
            cursor,
            sticky,
            bottom_bar,
        };
    }
    let mut grid = Grid::new(area);

    if let Some((ix, iy)) = lay.icon {
        brand::draw_icon(&mut grid, ix, iy, lx.entry);
        if lx.web_only {
            brand::draw_web_wordmark(&mut grid, ix, iy);
        }
    }
    if let Some(rect) = lay.description {
        brand::draw_tip(
            &mut grid,
            Rect::new(rect.x, rect.y, rect.width, 1),
            lx.entry,
        );
    }

    if lx.web_only {
        if let Some(rect) = lay.web_row {
            brand::draw_ai_web_sites(&mut grid, rect, lx.ai_web_site, lx.is_home());
        }
    } else {
        let can_sub_underline = lay
            .inventory
            .is_some_and(|rect| rect.height > brand::UNDERLINE_ROWS);
        let web_sub_focus = lx.entry == LxEntry::AiWeb && lx.ai_web_site_focus && can_sub_underline;
        brand::draw_entries(
            &mut grid,
            lx.entry,
            &lay.entries,
            lay.horizontal,
            !web_sub_focus,
        );
        if let Some(rect) = lay.inventory {
            match lx.entry {
                LxEntry::AiWeb => {
                    brand::draw_ai_web_sites(&mut grid, rect, lx.ai_web_site, web_sub_focus)
                }
                LxEntry::Automation => {
                    let default_runtime = crate::app::state::OpenClawRuntimeState::default();
                    let default_config = crate::config::openclaw::OpenClawSettings::default();
                    let runtime = ctx.openclaw.map_or(&default_runtime, |oc| oc.runtime);
                    let config = ctx.openclaw.map_or(&default_config, |oc| oc.config);
                    let gateway_id = {
                        let gw = lx.openclaw.selected_gateway.trim();
                        if gw.is_empty() {
                            runtime.default_gateway_id(config)
                        } else {
                            gw.to_string()
                        }
                    };
                    let status = runtime.status_for(&gateway_id);
                    if !matches!(status, crate::openclaw::OpenClawConnStatus::Connected) {
                        brand::draw_openclaw_guide(&mut grid, rect, status, lx.chat.loading_frame);
                    }
                }
                _ => brand::draw_inventory(&mut grid, rect, lx.startup),
            }
        }
    }
    let ai_web_indicator = (lx.entry == LxEntry::AiWeb)
        .then(|| crate::app::state::resolve_ai_web_prompt_indicator(lx, ctx.ai_web_prompts));
    if let (Some(indicator), Some(rect)) = (ai_web_indicator, lay.web_prompt_hint) {
        let can_toggle = focused
            && lx.is_web_home_toggleable()
            && !lx.shell_mode()
            && !lx.mention_visible()
            && !lx.refer_active()
            && lx.slash.is_none()
            && lx.panel.is_none()
            && lx.paste_panel().is_none()
            && lx.text_paste_panel().is_none();
        brand::draw_ai_web_prompt_hint(&mut grid, rect, indicator, can_toggle);
    }

    if let Some(rect) = lay.pending {
        steer_strip::draw(&mut grid, rect, lx);
    }
    if let Some(rect) = lay.async_notice {
        draw_async_notice(&mut grid, rect, lx);
    }
    todo::draw(&mut grid, lay.todo, lx);
    chat_bar::draw(&mut grid, lay.chat_bar, lx);
    let mut cursor = None;
    let mut sticky = None;
    // 后台任务面板打开时输入框已被替换：与 `build_chat` 同一条路径，
    // 否则会画出上下两条`─`和一个空占位，而面板本身不画——按键却全被
    // `apply_task_page_input` 吞掉，只剩一个死画面。
    if let Some(page) = lx.task.as_ref()
        && let Some(rect) = lay.task_output
    {
        sticky = task::draw_task_output_with_paste_items(
            &mut grid,
            rect,
            page,
            lx,
            cache,
            ctx.custom_paste_items,
        );
    }
    if let Some(rect) = lay.ask {
        cursor = ask::draw(
            &mut grid,
            rect,
            area.height,
            lx,
            focused && !approval::visible(lx),
        )
        .map(|(row, col)| (row.saturating_sub(area.y), col.saturating_sub(area.x)));
    } else if let Some(page) = lx.task.as_ref() {
        if let Some(rect) = lay.task_list {
            cursor = task::draw_list_with_paste_items(
                &mut grid,
                rect,
                page,
                lx,
                focused,
                ctx.custom_paste_items,
            )
            .map(|(row, col)| (row.saturating_sub(area.y), col.saturating_sub(area.x)));
        }
    } else if let Some(input) = lay.input {
        cursor = input::draw_with_paste_items(
            &mut grid,
            input,
            lx,
            focused,
            lay.input_scroll,
            lay.input_visible,
            ctx.custom_paste_items,
        )
        .map(|(row, col)| (row.saturating_sub(area.y), col.saturating_sub(area.x)));
        if lx.entry.uses_local_chat() {
            draw_local_input_top_labels(&mut grid, input, lx, ctx.sandbox_mode, ctx.show_input_cwd);
        } else if let Some(indicator) = ai_web_indicator {
            input::draw_ai_web_prompt_label(&mut grid, input, indicator);
        }
    }
    BuiltPage {
        grid,
        cursor,
        sticky,
        bottom_bar,
    }
}

/// 聊天模式构建：历史区 + 输入框（底部状态/提示行在 `bottom_bar` 上，由 `render` 绘制）。
fn build_chat(
    area: Rect,
    lx: &Lx,
    focused: bool,
    lay: &Layout,
    cache: &mut PaneCache,
    ctx: LxRenderContext<'_>,
) -> (Grid, Option<(u16, u16)>, Option<history::StickyOverlay>) {
    let mut grid = Grid::new(area);
    // 输入框、ask 面板与后台任务列表占据同一矩形：历史区上沿与宽度都跟它走。
    let bottom_box = lay.input.or(lay.ask).or(lay.task_list);
    let bottom = history_bottom(area, lay);
    // 历史区与输入框同宽对齐（列 = 输入框列），高度到 pending 提示区 / 聊天栏 / 输入框上沿。
    let history_rect = Rect::new(
        bottom_box.map(|input| input.x).unwrap_or(area.x),
        area.y,
        bottom_box.map(|input| input.width).unwrap_or(area.width),
        bottom.saturating_sub(area.y),
    );
    // 历史视图：滚动偏移 / body（置顶行让位）/ 置顶行结论，统一由纯函数给出。
    //
    // 后台任务面板打开时**不画历史**（面板占用同一块矩形），但历史几何仍照常
    // 计算：滚动偏移与 `follow_bottom` 全程不动，关闭面板后消息列表原样回来。
    let mut sticky = if lx.task.is_some() {
        None
    } else if lx.chat.loading_session {
        if history_rect.width > 0 && history_rect.height > 0 {
            let y = history_rect.y + history_rect.height.saturating_sub(1) / 2;
            let label =
                text::truncate_to_width(text::LX_SESSION_LOADING, usize::from(history_rect.width));
            grid.put_centered(
                history_rect.x,
                history_rect.width,
                y,
                &label,
                style::muted(),
            );
        }
        None
    } else {
        let history_view = history::view(history_rect, lx, cache);
        history::render_with_paste_items(
            &mut grid,
            history_view.body,
            lx,
            history_view.scroll,
            cache,
            ctx.custom_paste_items,
        );
        // 历史滚动条贴右缘一列（内容溢出时；轨道只覆盖 body）。
        if let Some(bar) = history::scrollbar(
            history_view.body,
            history_view.total_rows,
            usize::from(history_view.body.height),
            history_view.scroll,
        ) {
            render_history_scrollbar(&mut grid, &bar);
        }
        let headers = history::sticky_headers(&history_view);
        (!headers.is_empty()).then_some(history::StickyOverlay {
            surface: history::StickySurface::MainChat,
            headers,
        })
    };

    // pending steer 提示区：在历史之后、聊天栏/输入框之前绘制（不写选区、不进复制）。
    if let Some(rect) = lay.pending {
        steer_strip::draw(&mut grid, rect, lx);
    }
    if let Some(rect) = lay.async_notice {
        draw_async_notice(&mut grid, rect, lx);
    }
    todo::draw(&mut grid, lay.todo, lx);
    chat_bar::draw(&mut grid, lay.chat_bar, lx);
    let mut cursor = None;
    // 后台任务面板：输出容器占原消息列表位置，item 列表仍在原输入框位置。
    // `TaskTab::External` 有挂起提问时，底部列表被 ask 面板就地替换，上方详情流保留。
    if let Some(page) = lx.task.as_ref()
        && let Some(rect) = lay.task_output
    {
        sticky = task::draw_task_output_with_paste_items(
            &mut grid,
            rect,
            page,
            lx,
            cache,
            ctx.custom_paste_items,
        );
    }
    if let Some(rect) = lay.ask {
        cursor = ask::draw(
            &mut grid,
            rect,
            area.height,
            lx,
            focused && !approval::visible(lx),
        )
        .map(|(row, col)| (row.saturating_sub(area.y), col.saturating_sub(area.x)));
    } else if let Some(page) = lx.task.as_ref() {
        if let Some(rect) = lay.task_list {
            cursor = task::draw_list_with_paste_items(
                &mut grid,
                rect,
                page,
                lx,
                focused,
                ctx.custom_paste_items,
            )
            .map(|(row, col)| (row.saturating_sub(area.y), col.saturating_sub(area.x)));
        }
    } else if let Some(input) = lay.input
        && lay.input_visible > 0
    {
        // 输入框容器（面板未打开时）。
        cursor = input::draw_with_paste_items(
            &mut grid,
            input,
            lx,
            focused,
            lay.input_scroll,
            lay.input_visible,
            ctx.custom_paste_items,
        )
        .map(|(row, col)| (row.saturating_sub(area.y), col.saturating_sub(area.x)));
        if lx.entry.uses_local_chat() {
            draw_local_input_top_labels(&mut grid, input, lx, ctx.sandbox_mode, ctx.show_input_cwd);
        } else if lx.entry == LxEntry::AiWeb {
            let indicator =
                crate::app::state::resolve_ai_web_prompt_indicator(lx, ctx.ai_web_prompts);
            input::draw_ai_web_prompt_label(&mut grid, input, indicator);
        }
    }
    (grid, cursor, sticky)
}

/// 绘制待答异步提问通知条（固定单行）：`? N question(s) · shift + →`。
fn draw_async_notice(grid: &mut Grid, rect: Rect, lx: &Lx) {
    use unicode_width::UnicodeWidthStr;

    if rect.width <= 1 || rect.height == 0 {
        return;
    }
    let count = lx.async_asks.len();
    if count == 0 {
        return;
    }
    let x = rect.x.saturating_add(1);
    let max_w = rect.width.saturating_sub(1);
    let head = format!("? {}", text::agent::ask_async_notice_title(count));
    grid.put_clipped(x, rect.y, &head, style::accent(), max_w);
    let head_w = u16::try_from(head.width()).unwrap_or(u16::MAX);
    let rest_w = max_w.saturating_sub(head_w);
    if rest_w > 0 {
        let hint = format!(" · {}", text::agent::ASK_ASYNC_NOTICE_HINT);
        grid.put_clipped(
            x.saturating_add(head_w),
            rect.y,
            &hint,
            style::muted(),
            rest_w,
        );
    }
}

/// 本地会话输入框顶边标签：右侧绘制沙箱权限模式，独立终端回退时左侧附带当前工作目录。
fn draw_local_input_top_labels(
    grid: &mut Grid,
    input: Rect,
    lx: &Lx,
    sandbox_mode: crate::config::sandbox::SandboxMode,
    show_input_cwd: bool,
) {
    if !lx.entry.uses_local_chat() {
        return;
    }
    let (current_cwd, is_switched) = if show_input_cwd {
        (
            lx.cwd_switch
                .active_cwd
                .as_deref()
                .or(lx.cwd_switch.startup_cwd.as_deref())
                .or_else(|| lx.mention().root()),
            lx.cwd_switch.active_cwd.is_some(),
        )
    } else {
        (None, false)
    };
    input::draw_top_rule_labels(
        grid,
        input,
        Some(lx.work_mode),
        sandbox_mode,
        lx.sandbox_allow_all,
        current_cwd,
        is_switched,
    );
}

/// 聊天历史区矩形（与输入框同宽对齐；无消息或退化态返回 None）；滚轮/命中/滚动条用。
pub fn history_rect(area: Rect, lx: &Lx) -> Option<Rect> {
    if !history::has_history(lx) {
        return None;
    }
    let lay = layout(area, lx);
    if lay.fallback {
        return None;
    }
    let bottom_box = lay.input.or(lay.ask).or(lay.task_list);
    // pending 提示区 > 聊天栏 > 输入框上沿。
    let bottom = history_bottom(area, &lay);
    let height = bottom.saturating_sub(area.y);
    if height == 0 {
        return None;
    }
    // 与输入框同宽对齐：x/width 取输入框列（扣掉两端外边距），右侧含滚动条预留列。
    let (x, width) = match bottom_box {
        Some(input) => (input.x, input.width),
        None => (area.x, area.width),
    };
    Some(Rect::new(x, area.y, width, height))
}

/// 聊天历史滚轮命中区（与输入框同宽；上沿到输入框上沿，含聊天栏一行）。
///
/// 与 [`history_rect`] 的区别：滚轮区含输入框上方聊天栏（loading/回到底部按钮）一行，
/// 保证在聊天栏上滚轮同样滚动历史；渲染/滚动条仍用不含聊天栏的 [`history_rect`]。
pub fn history_wheel_region(area: Rect, lx: &Lx) -> Option<Rect> {
    if !chat_geometry_is_live(lx) {
        return None;
    }
    let lay = layout(area, lx);
    if lay.fallback {
        return None;
    }
    let bottom_box = lay.input.or(lay.ask);
    let (x, width) = match bottom_box {
        Some(input) => (input.x, input.width),
        None => (area.x, area.width),
    };
    let bottom = bottom_box.map(|input| input.y).unwrap_or(area.bottom());
    let height = bottom.saturating_sub(area.y);
    (height > 0).then(|| Rect::new(x, area.y, width, height))
}

/// 后台任务输出容器的可见行数（键位翻页钳制用）；面板未打开返回 None。
///
/// 与渲染共用 [`layout`] → `task::output_rows` 同一份几何，因此"翻到哪停"与
/// "画到哪停"永远是同一个数。
pub fn task_output_rows(area: Rect, lx: &Lx) -> Option<usize> {
    let rect = layout(area, lx).task_output?;
    Some(task::output_rows(rect))
}

/// Agents 详情区矩形（内边距扣除后的可用区域）；不在该页返回 None。
pub fn task_output_inner(area: Rect, lx: &Lx) -> Option<Rect> {
    task::task_output_rect(area, lx)
}

/// Agents 详情区的 `(可见行数, 总行数, 快照是否最新)`；不在 Agents 页或无高亮项返回 None。
pub fn task_agents_rows(
    area: Rect,
    lx: &Lx,
    cache: &mut PaneCache,
) -> Option<(usize, usize, bool)> {
    task::agents_rows(area, lx, cache)
}

/// Agents 详情区变化前的阅读锚点（只读上一帧快照）。
pub(crate) fn task_agents_anchor_before(
    area: Rect,
    lx: &Lx,
    cache: &mut PaneCache,
    scroll: usize,
) -> Option<history::HistoryAnchor> {
    task::agents_anchor_before(area, lx, cache, scroll)
}

/// Agents 详情区变化后的锚点行。
pub(crate) fn task_agents_anchor_row(
    area: Rect,
    lx: &Lx,
    cache: &mut PaneCache,
    anchor: &history::HistoryAnchor,
) -> Option<usize> {
    task::agents_anchor_row(area, lx, cache, anchor)
}

/// BTW 页签的 composer 矩形（输入浮层锚点）；不在 BTW 页返回 None。
pub fn task_btw_composer_rect(area: Rect, lx: &Lx) -> Option<Rect> {
    if !lx.is_btw_tab() {
        return None;
    }
    layout(area, lx)
        .task_list
        .and_then(|rect| task::btw::composer_rect(rect, lx))
        .filter(|rect| rect.height > 0)
}

/// Agents 页签的 composer 矩形（输入浮层锚点/宽度同步）；不在编辑态返回 None。
pub fn task_agent_composer_rect(area: Rect, lx: &Lx) -> Option<Rect> {
    layout(area, lx)
        .task_list
        .and_then(|rect| task::agents::composer_rect(rect, lx))
        .filter(|rect| rect.height > 0)
}

/// BTW 对话区的 `(可见行数, 总行数, 快照是否最新)`；不在 BTW 页或无活动线程返回 None。
pub fn task_btw_rows(area: Rect, lx: &Lx, cache: &mut PaneCache) -> Option<(usize, usize, bool)> {
    task::btw_rows(area, lx, cache)
}

/// BTW 详情区变化前的阅读锚点。
pub(crate) fn task_btw_anchor_before(
    area: Rect,
    lx: &Lx,
    cache: &mut PaneCache,
    scroll: usize,
) -> Option<history::HistoryAnchor> {
    task::btw_anchor_before(area, lx, cache, scroll)
}

/// BTW 详情区变化后的锚点行。
pub(crate) fn task_btw_anchor_row(
    area: Rect,
    lx: &Lx,
    cache: &mut PaneCache,
    anchor: &history::HistoryAnchor,
) -> Option<usize> {
    task::btw_anchor_row(area, lx, cache, anchor)
}

/// 后台任务面板 item 列表的滚动条几何；未打开或内容装得下时返回 None。
pub fn task_list_scrollbar(
    area: Rect,
    lx: &Lx,
) -> Option<crate::ui::widgets::scrollbar::ScrollbarLayout> {
    let rects = task_rects(area, lx)?;
    task::list_scrollbar(rects.list, lx)
}

/// `ask` 选项列表的 `(窗口起点, 总行数, 可视行数)`；滚轮基准与绘制同源。
pub fn ask_list_window(area: Rect, lx: &Lx) -> Option<(usize, usize, usize)> {
    ask::list_window(area, lx)
}

/// `ask` 独立预览区的 `(窗口起点, 总行数, 可视行数)`；滚轮基准与绘制同源。
pub fn ask_preview_window(area: Rect, lx: &Lx) -> Option<(usize, usize, usize)> {
    ask::preview_window(area, lx)
}

/// 一次布局同时返回 `ask` 列表窗口、独立预览窗口与 `Other` 编辑器精确正文列宽（避免每帧重复计算）。
pub fn ask_windows_and_editor_width(area: Rect, lx: &Lx) -> Option<ask::AskWindows> {
    ask::windows_and_editor_width(area, lx)
}

/// 异步提问通知条命中：坐标落在通知条内返回 true（点击展开队首异步题）。
pub(crate) fn async_notice_hit(area: Rect, lx: &Lx, column: u16, row: u16) -> bool {
    layout(area, lx)
        .async_notice
        .is_some_and(|rect| rect.contains((column, row).into()))
}

#[cfg(test)]
pub(crate) use tests::render_history_for_test;

#[cfg(test)]
mod tests;
