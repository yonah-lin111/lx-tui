//! `ask` 面板：对齐 Claude Code 的清爽选项列表 + 自适应独立 Markdown 预览区（激活时**替换**输入框）。
//!
//! 纯渲染：只读 `Lx`，只写 lx 页网格。几何是唯一来源：绘制、鼠标命中与滚轮分区
//! 全部走 [`AskLayout::compute`]，事件层禁止重算。
//!
//! ```text
//! ─ Ask · Q1/4 ──────────────────────────────────────────────────────────────────────────────
//!   ✓ 1 Layout   ○ 2 Theme   Submit
//!
//!   Choose the preferred layout?
//!
//! ❯ 1. (•) Two columns (Recommended)      │ Preview ─────────────────────────────────────────
//!          Left list, right preview.      │ ┌──────────┬──────────┐
//!                                         │ │ Options  │ Preview  │
//!   2. ( ) Stacked                        │ └──────────┴──────────┘
//!          Top down flow.                 │
//! ┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄│
//!   ( ) Other...                          │
//! ───────────────────────────────────────────────────────────────────────────────────────────
//! ⇆ tab · 1-2 / ↑↓ select · ↵ confirm                                              esc cancel
//! ```
//!
//! - 无 `preview` 时清爽单栏；标题加粗、下方紧接缩进压暗完整描述，选项间空 1 行。
//! - 当前题任一选项带非空 `preview` 时：
//!   - 宽屏（`>= 90` 列）：自动切左右双栏（左选项 ~45% `│` 右独立可滚 Markdown 预览 ~55%），
//!     切换高亮选项时左侧列宽与面板高度保持稳定；
//!   - 窄屏（`< 90` 列）：仅当前高亮选项带非空 `preview` 时回落为上下分区（上选项列表 /
//!     `─ Preview ───` 分隔线 / 下独立可滚 Markdown 预览区），离开有预览项时预览区完全收起。
//! - 面板高度不超过窗格内容区的 `80%`，列表区与预览区各自独立滚动。

use ratatui::layout::Rect;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::{AskHit, AskState, AskWheelZone, Lx};
use crate::ui::markdown_render::{self, MdLine};
use crate::ui::text::agent as a;

mod render;

#[cfg(test)]
use render::cursor_cell;
pub(super) use render::draw;

/// 面板高度上限占内容区高度的百分比（最多 80%，不够就滚动）。
const HEIGHT_PERCENT: u16 = crate::tiling::LX_ASK_HEIGHT_PERCENT;
/// 题干最多显示行数。
const MAX_QUESTION_ROWS: u16 = 4;
/// 题干左缩进列数（与列表区视觉对齐）。
const QUESTION_INDENT: u16 = 2;
/// 预设选项行前缀列数：`❯ 1. (•) ` = 游标 2 + 编号 3 + 标记 3 + 空格 1。
const ROW_PREFIX_OPTION: u16 = 9;
/// `Other...` 行前缀列数：`❯ ( ) ` = 游标 2 + 标记 3 + 空格 1（与 `LX_ASK_EDITOR_INSET` 同源）。
const ROW_PREFIX_OTHER: u16 = crate::tiling::LX_ASK_EDITOR_INSET;
/// Tab 短标签最大显示列数（超出截断并补 `…`）。
const MAX_TAB_HEADER_COLS: usize = 18;
/// 面板最小可用行数：顶线 + 一行可选行 + 底栏（题目 tab 另算）。
const MIN_PANEL_ROWS: u16 = 3;
/// 启用左右双栏分屏的最小面板宽度（列）。
pub(super) const SPLIT_PREVIEW_MIN_WIDTH: u16 = 90;
/// 左右双栏时左栏选项区占总宽百分比。
const LEFT_PANE_PERCENT: u16 = 45;
/// 窄屏上下分区显示预览所需的最小主体高度（至少 2 行选项 + 1 行分隔标题 + 2 行预览）。
const MIN_STACKED_BODY_FOR_PREVIEW: u16 = 5;
/// 窄屏上下分区溢出时预览区（含分隔标题行）默认占比上限。
const STACKED_PREVIEW_PERCENT: u16 = 45;

/// 预览区排布模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PreviewMode {
    None,
    SideBySide,
    Stacked,
}

/// 列表区视觉行类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowKind {
    /// 选项标题第 `line` 行（0 基）；`line == 0` 绘制游标 + 编号 + 单/多选标记 + 标题。
    OptionLabel { index: usize, line: usize },
    /// 选项描述折行第 `line` 行（0 基；缩进对齐列 9，无机械前缀）。
    OptionDesc { index: usize, line: usize },
    /// 相邻选项块之间的 1 行呼吸留白。
    OptionGap,
    /// 预设选项与 `Other...` 之间的轻虚线分隔 `┄┄┄`。
    OtherDivider,
    /// 原地 `Other...` 行（或 0 选项纯自由文本编辑框）第 `line` 行。
    Other { line: usize },
    /// `Submit` 汇总页：题目头（状态图标 + 序号 + header）。
    ReviewHeader { index: usize },
    /// `Submit` 汇总页：题干单行摘要。
    ReviewQuestion { index: usize },
    /// `Submit` 汇总页：答案折行。
    ReviewAnswer { index: usize, line: usize },
    /// `Submit` 汇总页：相邻题之间的 1 行呼吸留白。
    ReviewGap,
}

/// 一条已落位的可视行（绘制与命中共用）。
struct VisualRow {
    kind: RowKind,
    hit: Option<AskHit>,
    rect: Rect,
}

/// 面板顶线内嵌的来源头与排队计数。
#[derive(Clone, Copy, Default)]
pub(super) struct AskChrome<'a> {
    pub(super) source: Option<&'a str>,
    pub(super) total: usize,
}

impl<'a> AskChrome<'a> {
    pub(super) fn of(lx: &'a Lx) -> Self {
        Self {
            source: lx.ask.as_ref().and_then(|ask| ask.source.as_deref()),
            total: lx.ask_total_count(),
        }
    }
}

/// Tab 栏滑窗落位结果。
struct TabPlacement {
    tabs: Vec<(usize, Rect)>,
    overflow_left: bool,
    overflow_right: bool,
}

/// 一次布局的全部矩形（绝对屏幕坐标）。
pub(super) struct AskLayout {
    /// 顶线区域（内嵌 `Ask · Q{cur}/{total}`、外部来源与排队计数）。
    pub(super) top_rule: Rect,
    /// Tab 行整体矩形（无 Tab 时高度为 0）。
    pub(super) tabs_row: Rect,
    /// 顶部可选中的题目 tab：`(题目下标, 矩形)`；`questions.len()` 是 `Submit` 汇总。
    pub(super) tabs: Vec<(usize, Rect)>,
    /// Tab 栏左侧/右侧是否存在滑窗溢出的隐藏项（决定是否画 `‹` / `›`）。
    pub(super) tabs_overflow_left: bool,
    pub(super) tabs_overflow_right: bool,
    /// 题干矩形（含缩进偏移；`Submit` 页或极矮窗格高度为 0）。
    pub(super) question: Rect,
    /// 选项列表区（单栏全宽 / 宽屏左栏 / 窄屏上栏）。
    pub(super) options: Rect,
    /// 列表行实际宽度（溢出出现滚动条时已扣减 1 列）。
    row_width: u16,
    /// 列表区可视行（已按滚动窗口裁剪）。
    rows: Vec<VisualRow>,
    /// 列表内容总行数（滚动条用）。
    content_rows: usize,
    /// 列表滚动起点（行）。
    scroll: usize,
    /// 预览区排布模式（无 / 左右双栏 / 上下分区）。
    pub(super) preview_mode: PreviewMode,
    /// 左右双栏时的 1 列竖分割线矩形（其他模式宽/高为 0）。
    pub(super) preview_divider: Rect,
    /// 预览区整体矩形（用于鼠标滚轮命中；无预览区时宽或高为 0）。
    pub(super) preview: Rect,
    /// 预览区顶部 1 行轻标题/分隔行。
    pub(super) preview_header: Rect,
    /// 预览正文可视区（含左右留白，不含标题行）。
    pub(super) preview_body: Rect,
    /// 预览正文实际行宽（溢出出现滚动条时已扣减 1 列）。
    pub(super) preview_text_width: u16,
    /// 当前高亮选项的 Markdown 预览渲染行（布局计算期只解析一次）。
    pub(super) preview_lines: Vec<MdLine>,
    /// 预览区垂直滚动起点（行）。
    pub(super) preview_scroll: usize,
    /// 主体与底栏之间的轻细分隔线（高度紧张时高度为 0）。
    pub(super) bottom_rule: Rect,
    pub(super) footer: Rect,
}

impl AskLayout {
    /// 按面板外框、状态与顶线来源信息计算内部几何。
    pub(super) fn compute(rect: Rect, ask: &AskState, _chrome: AskChrome<'_>) -> Self {
        let top_rule = Rect::new(rect.x, rect.y, rect.width, u16::from(rect.height > 0));
        let inner = Rect::new(
            rect.x,
            rect.y.saturating_add(1),
            rect.width,
            rect.height.saturating_sub(1),
        );
        let mut lay = Self {
            top_rule,
            tabs_row: Rect::new(inner.x, inner.y, inner.width, 0),
            tabs: Vec::new(),
            tabs_overflow_left: false,
            tabs_overflow_right: false,
            question: Rect::new(inner.x, inner.y, inner.width, 0),
            options: Rect::new(inner.x, inner.y, inner.width, 0),
            row_width: inner.width,
            rows: Vec::new(),
            content_rows: 0,
            scroll: 0,
            preview_mode: PreviewMode::None,
            preview_divider: Rect::default(),
            preview: Rect::default(),
            preview_header: Rect::default(),
            preview_body: Rect::default(),
            preview_text_width: 0,
            preview_lines: Vec::new(),
            preview_scroll: 0,
            bottom_rule: Rect::new(inner.x, inner.bottom().saturating_sub(1), inner.width, 0),
            footer: Rect::new(inner.x, inner.bottom().saturating_sub(1), inner.width, 1),
        };
        if inner.width == 0 || inner.height < 2 {
            return lay;
        }
        let footer_y = inner.bottom().saturating_sub(1);
        let tabs_need = u16::from(ask.tab_len() > 1);
        let mut y = inner.y;

        let tabs_shown = tabs_need > 0 && footer_y.saturating_sub(y) >= 2;
        if tabs_shown {
            lay.tabs_row = Rect::new(inner.x, y, inner.width, 1);
            let placed = place_tabs(ask, inner.x, y, inner.width);
            lay.tabs = placed.tabs;
            lay.tabs_overflow_left = placed.overflow_left;
            lay.tabs_overflow_right = placed.overflow_right;
            y = y.saturating_add(1);
        }

        if y >= footer_y {
            return lay;
        }

        let (q_x, q_w) = question_span(inner.x, inner.width);
        let q_need = question_rows(ask, q_w);
        let available = footer_y.saturating_sub(y);
        let question_h = if q_need > 0 && available >= 2 {
            q_need.min(available.saturating_sub(1))
        } else {
            0
        };

        let mut slack = available.saturating_sub(question_h.saturating_add(1));
        let show_bottom_rule = slack >= 1;
        if show_bottom_rule {
            slack = slack.saturating_sub(1);
        }
        let show_q_gap = question_h > 0 && slack >= 1;
        if show_q_gap {
            slack = slack.saturating_sub(1);
        }
        let show_tab_gap = tabs_shown && slack >= 1;

        if show_tab_gap {
            y = y.saturating_add(1);
        }
        lay.question = Rect::new(q_x, y, q_w, question_h);
        y = y.saturating_add(question_h);
        if show_q_gap {
            y = y.saturating_add(1);
        }

        let body_bottom = if show_bottom_rule {
            lay.bottom_rule = Rect::new(inner.x, footer_y.saturating_sub(1), inner.width, 1);
            footer_y.saturating_sub(1)
        } else {
            footer_y
        };
        let body_h = body_bottom.saturating_sub(y);
        if body_h == 0 {
            return lay;
        }

        let body = Rect::new(inner.x, y, inner.width, body_h);
        let highlighted_preview = (!ask.is_confirm())
            .then(|| active_preview_text(ask))
            .flatten();

        if !ask.is_confirm() && ask.question_has_preview() && body.width >= SPLIT_PREVIEW_MIN_WIDTH
        {
            // 宽屏左右双栏：左侧选项（~45%）│ 右侧预览区（~55%，独立可滚）。
            let (left_w, right_w) = split_widths(body.width);
            lay.preview_mode = PreviewMode::SideBySide;
            lay.options = Rect::new(body.x, body.y, left_w, body.height);
            let div_x = body.x.saturating_add(left_w);
            lay.preview_divider = Rect::new(div_x, body.y, 1, body.height);
            let right_x = div_x.saturating_add(1);
            lay.preview = Rect::new(right_x, body.y, right_w, body.height);
            lay.preview_header = Rect::new(right_x, body.y, right_w, 1);
            let body_x = right_x.saturating_add(u16::from(right_w > 2));
            let body_w = right_w.saturating_sub(u16::from(right_w > 2));
            lay.preview_body = Rect::new(
                body_x,
                body.y.saturating_add(1),
                body_w,
                body.height.saturating_sub(1),
            );
            populate_preview(&mut lay, ask, highlighted_preview);
        } else if let Some(content) = highlighted_preview
            && body.height >= MIN_STACKED_BODY_FOR_PREVIEW
        {
            // 窄屏上下分区：上方选项列表 + 中间 1 行 `─ Preview ───` + 下方独立可滚预览区。
            let options_need = u16::try_from(rows_model(ask, body.width).len()).unwrap_or(u16::MAX);
            let indent = stacked_preview_indent(body.width);
            let probe_w = body.width.saturating_sub(indent).max(1);
            let preview_line_need =
                u16::try_from(render_preview_markdown(content, probe_w).len()).unwrap_or(u16::MAX);
            let preview_need = 1u16.saturating_add(preview_line_need.max(1));
            let (opt_h, prev_h) = allocate_stacked_heights(body.height, options_need, preview_need);
            lay.preview_mode = PreviewMode::Stacked;
            lay.options = Rect::new(body.x, body.y, body.width, opt_h);
            let prev_y = body.y.saturating_add(opt_h);
            lay.preview = Rect::new(body.x, prev_y, body.width, prev_h);
            lay.preview_header = Rect::new(body.x, prev_y, body.width, 1);
            lay.preview_body = Rect::new(
                body.x.saturating_add(indent),
                prev_y.saturating_add(1),
                body.width.saturating_sub(indent),
                prev_h.saturating_sub(1),
            );
            populate_preview(&mut lay, ask, Some(content));
        } else {
            lay.options = body;
        }

        place_rows(&mut lay, ask);
        lay
    }
}

/// 面板高度：内容需要多少给多少，但**不超过窗格内容区的 80%**；超出部分各自滚动。
pub(super) fn height(area_h: u16, width: u16, lx: &Lx) -> u16 {
    let Some(ask) = lx.ask.as_ref() else {
        return 0;
    };
    let max_h = area_h.saturating_mul(HEIGHT_PERCENT) / 100;
    let tabs = u16::from(ask.tab_len() > 1);
    let tab_gap = tabs;
    let (_, q_w) = question_span(0, width);
    let q_rows = question_rows(ask, q_w);
    let q_gap = u16::from(q_rows > 0);
    let body_need =
        if !ask.is_confirm() && ask.question_has_preview() && width >= SPLIT_PREVIEW_MIN_WIDTH {
            let (left_w, right_w) = split_widths(width);
            let left_rows = u16::try_from(rows_model(ask, left_w).len()).unwrap_or(u16::MAX);
            let right_text_w = right_w.saturating_sub(u16::from(right_w > 2)).max(1);
            // 宽屏左右双栏按当前题最大预览高度取稳定高度，避免 ↑↓ 切换选项时面板上下跳动。
            let max_preview_rows = ask
                .question()
                .map(|question| {
                    question
                        .options
                        .iter()
                        .filter_map(|opt| {
                            opt.preview
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                        })
                        .map(|p| {
                            let count = render_preview_markdown(p, right_text_w).len();
                            u16::try_from(count).unwrap_or(u16::MAX)
                        })
                        .max()
                        .unwrap_or(0)
                })
                .unwrap_or(0);
            left_rows.max(1u16.saturating_add(max_preview_rows))
        } else {
            let opt_rows = u16::try_from(rows_model(ask, width).len()).unwrap_or(u16::MAX);
            if let Some(content) = (!ask.is_confirm())
                .then(|| active_preview_text(ask))
                .flatten()
            {
                let indent = stacked_preview_indent(width);
                let prev_w = width.saturating_sub(indent).max(1);
                let prev_rows = u16::try_from(render_preview_markdown(content, prev_w).len())
                    .unwrap_or(u16::MAX);
                opt_rows.saturating_add(1).saturating_add(prev_rows.max(1))
            } else {
                opt_rows
            }
        };
    // 1 顶线 + tabs + tab_gap + question + q_gap + body + 1 底线 + 1 底栏。
    let need = 1u16
        .saturating_add(tabs)
        .saturating_add(tab_gap)
        .saturating_add(q_rows)
        .saturating_add(q_gap)
        .saturating_add(body_need)
        .saturating_add(1)
        .saturating_add(1);
    let viable = MIN_PANEL_ROWS.saturating_add(tabs);
    need.min(max_h).max(viable.min(area_h)).min(area_h).max(1)
}

/// 面板外框（输入框原位置）；未激活为 None。
pub(crate) fn rect(area: Rect, lx: &Lx) -> Option<Rect> {
    super::layout(area, lx).ask
}

/// 命中：选项行 / Other / 题目 tab。
pub(super) fn hit(area: Rect, lx: &Lx, column: u16, row: u16) -> Option<AskHit> {
    let ask = lx.ask.as_ref()?;
    let rect = rect(area, lx)?;
    let lay = AskLayout::compute(rect, ask, AskChrome::of(lx));
    let point = (column, row).into();
    lay.rows
        .iter()
        .find_map(|line| line.hit.filter(|_| line.rect.contains(point)))
        .or_else(|| {
            lay.tabs
                .iter()
                .find_map(|(index, target)| target.contains(point).then_some(AskHit::Tab(*index)))
        })
}

/// 命中行内 `Other` 输入框单元格 `(visual_row, content_col)`；未编辑或未落在
/// 输入框正文列返回 None。
pub(crate) fn ask_editor_cell_at(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
) -> Option<(usize, u16)> {
    let ask = lx.ask.as_ref()?;
    if !ask.editing {
        return None;
    }
    let rect = rect(area, lx)?;
    let lay = AskLayout::compute(rect, ask, AskChrome::of(lx));
    let point = (column, row).into();
    let target = lay
        .rows
        .iter()
        .find(|line| matches!(line.kind, RowKind::Other { .. }) && line.rect.contains(point))?;
    let content_x = target.rect.x.saturating_add(ROW_PREFIX_OTHER);
    if column < content_x {
        return None;
    }
    let (visual_row, col) = ask_editor_drag_cell_at(area, lx, column, row)?;
    Some((visual_row, u16::try_from(col).unwrap_or(u16::MAX)))
}

/// 拖拽选区时把鼠标坐标钳制到可见 `Other` 行与正文列范围 `[rect.x + ROW_PREFIX_OTHER, rect.right()]`，
/// 返回 `(visual_row, content_col)`。
pub fn ask_editor_drag_cell_at(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
) -> Option<(usize, usize)> {
    let ask = lx.ask.as_ref()?;
    if !ask.editing {
        return None;
    }
    let rect = rect(area, lx)?;
    let lay = AskLayout::compute(rect, ask, AskChrome::of(lx));
    let first = lay
        .rows
        .iter()
        .find(|line| matches!(line.kind, RowKind::Other { .. }))?;
    let last = lay
        .rows
        .iter()
        .rev()
        .find(|line| matches!(line.kind, RowKind::Other { .. }))?;
    let clamped_row = row.clamp(first.rect.y, last.rect.y);
    let target = lay
        .rows
        .iter()
        .find(|line| matches!(line.kind, RowKind::Other { .. }) && line.rect.y == clamped_row)?;
    let RowKind::Other { line } = target.kind else {
        return None;
    };
    let content_x = target.rect.x.saturating_add(ROW_PREFIX_OTHER);
    if target.rect.right() <= content_x {
        return None;
    }
    let clamped_col = column.clamp(content_x, target.rect.right());
    let (start, _) = other_window(ask);
    Some((
        start.saturating_add(line),
        usize::from(clamped_col.saturating_sub(content_x)),
    ))
}

/// 行内 `Other` 输入框的精确正文列宽（已扣减 `ROW_PREFIX_OTHER` 与右侧滚动条列）。
pub fn editor_content_width(area: Rect, lx: &Lx) -> Option<u16> {
    let ask = lx.ask.as_ref()?;
    let rect = rect(area, lx)?;
    let lay = AskLayout::compute(rect, ask, AskChrome::of(lx));
    Some(lay.row_width.saturating_sub(ROW_PREFIX_OTHER).max(1))
}

/// 选项列表的 `(窗口起点, 总行数, 可视行数)`；面板未激活或无列表区返回 None。
pub(super) fn list_window(area: Rect, lx: &Lx) -> Option<(usize, usize, usize)> {
    let _ = editor_content_width(area, lx)?;
    let ask = lx.ask.as_ref()?;
    let rect = rect(area, lx)?;
    let lay = AskLayout::compute(rect, ask, AskChrome::of(lx));
    Some((
        lay.scroll,
        lay.content_rows,
        usize::from(lay.options.height),
    ))
}

/// 独立预览区的 `(窗口起点, 总行数, 可视行数)`；无激活预览区返回 None。
pub(super) fn preview_window(area: Rect, lx: &Lx) -> Option<(usize, usize, usize)> {
    let ask = lx.ask.as_ref()?;
    let rect = rect(area, lx)?;
    let lay = AskLayout::compute(rect, ask, AskChrome::of(lx));
    if lay.preview_body.height == 0 || lay.preview_lines.is_empty() {
        return None;
    }
    Some((
        lay.preview_scroll,
        lay.preview_lines.len(),
        usize::from(lay.preview_body.height),
    ))
}

/// 滚轮分区：落在独立预览区返回 [`AskWheelZone::Preview`]，其余面板内区域返回
/// [`AskWheelZone::Options`]，面板外 None（事件层据此吞掉）。
pub(super) fn wheel_zone(area: Rect, lx: &Lx, column: u16, row: u16) -> Option<AskWheelZone> {
    let ask = lx.ask.as_ref()?;
    let rect = rect(area, lx)?;
    let point = (column, row).into();
    if !rect.contains(point) {
        return None;
    }
    let lay = AskLayout::compute(rect, ask, AskChrome::of(lx));
    if lay.preview.width > 0 && lay.preview.height > 0 && lay.preview.contains(point) {
        Some(AskWheelZone::Preview)
    } else {
        Some(AskWheelZone::Options)
    }
}

/// 宽屏左右双栏宽度拆分（扣减中间 1 列 `│` 分割线，保证左栏至少 24 列、右栏至少 20 列）。
fn split_widths(total_width: u16) -> (u16, u16) {
    let usable = total_width.saturating_sub(1);
    let left_w = usable
        .saturating_mul(LEFT_PANE_PERCENT)
        .saturating_div(100)
        .max(24)
        .min(usable.saturating_sub(20));
    let right_w = usable.saturating_sub(left_w);
    (left_w, right_w)
}

/// 窄屏上下分区预览正文的左缩进列数（与题干 2 列缩进对齐）。
fn stacked_preview_indent(width: u16) -> u16 {
    if width >= 8 { QUESTION_INDENT } else { 0 }
}

/// 窄屏上下分区高度分配：两者装得下时紧凑贴合；溢出时优先满足较短的一侧，都长时按 55/45 拆分。
fn allocate_stacked_heights(body_h: u16, options_need: u16, preview_need: u16) -> (u16, u16) {
    let min_opt = 2u16.min(body_h.saturating_sub(3));
    let min_prev = 3u16.min(body_h.saturating_sub(min_opt));
    if options_need.saturating_add(preview_need) <= body_h {
        let opt_h = options_need.max(min_opt);
        return (opt_h, body_h.saturating_sub(opt_h));
    }
    let max_opt_share = body_h.saturating_sub(min_prev);
    let default_prev_cap = (body_h.saturating_mul(STACKED_PREVIEW_PERCENT) / 100)
        .max(min_prev)
        .min(body_h.saturating_sub(min_opt));
    if options_need <= body_h.saturating_sub(default_prev_cap) {
        let opt_h = options_need.max(min_opt).min(max_opt_share);
        return (opt_h, body_h.saturating_sub(opt_h));
    }
    if preview_need <= default_prev_cap {
        let prev_h = preview_need.max(min_prev);
        return (body_h.saturating_sub(prev_h), prev_h);
    }
    (body_h.saturating_sub(default_prev_cap), default_prev_cap)
}

/// 当前高亮选项的非空预览正文。
fn active_preview_text(ask: &AskState) -> Option<&str> {
    ask.preview().map(str::trim).filter(|text| !text.is_empty())
}

/// 使用项目 Markdown 渲染管线将预览按实际宽度软折行（支持代码块/列表/表格/框图）。
fn render_preview_markdown(content: &str, width: u16) -> Vec<MdLine> {
    markdown_render::render_wrapped(content, width.max(1))
}

/// 填充布局中的 Markdown 预览行、溢出滚动条扣宽与钳制后的滚动起点。
fn populate_preview(lay: &mut AskLayout, ask: &AskState, content: Option<&str>) {
    let Some(content) = content else {
        lay.preview_text_width = lay.preview_body.width;
        return;
    };
    let visible = usize::from(lay.preview_body.height);
    let mut text_w = lay.preview_body.width;
    if text_w == 0 {
        return;
    }
    let mut lines = render_preview_markdown(content, text_w);
    if visible > 0 && lines.len() > visible && text_w > 1 {
        text_w = text_w.saturating_sub(1);
        lines = render_preview_markdown(content, text_w);
    }
    lay.preview_text_width = text_w;
    let max_scroll = lines.len().saturating_sub(visible);
    lay.preview_scroll = ask.preview_scroll().min(max_scroll);
    lay.preview_lines = lines;
}

/// 按显示列宽截断文本，超出时以 `…` 结尾。
pub(super) fn truncate_to_width(text: &str, max_cols: usize) -> String {
    if max_cols == 0 {
        return String::new();
    }
    if text.width() <= max_cols {
        return text.to_string();
    }
    if max_cols == 1 {
        return "…".to_string();
    }
    let budget = max_cols - 1;
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(1).max(1);
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

/// Tab 完整文案：` ✓ 1 header ` / ` ○ 1 header `；最后一格是 ` Submit `。
fn tab_label(ask: &AskState, index: usize) -> String {
    match ask.questions.get(index) {
        Some(question) => {
            let icon = if ask.is_question_answered(index) {
                a::ASK_TAB_DONE
            } else {
                a::ASK_TAB_TODO
            };
            let short = truncate_to_width(question.header.trim(), MAX_TAB_HEADER_COLS);
            format!(" {icon} {} {short} ", index + 1)
        }
        None => a::ASK_TAB_SUBMIT.to_string(),
    }
}

/// Tab 横向滑窗落位：放得下时从左依次摆放；总宽溢出时以当前激活 Tab 为中心滑窗，
/// 并在左右端预留 2 列指示符 `‹ ` / ` ›`，确保激活 Tab 100% 完整可见且命中矩形精确同步。
fn place_tabs(ask: &AskState, x: u16, y: u16, width: u16) -> TabPlacement {
    let count = ask.tab_len();
    if count == 0 || width == 0 {
        return TabPlacement {
            tabs: Vec::new(),
            overflow_left: false,
            overflow_right: false,
        };
    }
    let widths: Vec<u16> = (0..count)
        .map(|i| u16::try_from(tab_label(ask, i).width()).unwrap_or(u16::MAX))
        .collect();
    let gap: u16 = 2;
    let total_w: u16 = widths
        .iter()
        .copied()
        .enumerate()
        .fold(0u16, |acc, (i, w)| {
            let sep = if i > 0 { gap } else { 0 };
            acc.saturating_add(sep).saturating_add(w)
        });

    let avail_w = width;
    if total_w <= avail_w {
        let mut tabs = Vec::with_capacity(count);
        let mut cx = x;
        for (i, w) in widths.into_iter().enumerate() {
            tabs.push((i, Rect::new(cx, y, w, 1)));
            cx = cx.saturating_add(w).saturating_add(gap);
        }
        return TabPlacement {
            tabs,
            overflow_left: false,
            overflow_right: false,
        };
    }

    let active = if ask.is_confirm() {
        count.saturating_sub(1)
    } else {
        ask.current.min(count.saturating_sub(1))
    };
    let mut start = active;
    let mut end = active + 1;
    let window_needed = |s: usize, e: usize| -> u16 {
        let left_arrow = if s > 0 { 2u16 } else { 0 };
        let right_arrow = if e < count { 2u16 } else { 0 };
        let body = (s..e).enumerate().fold(0u16, |acc, (k, idx)| {
            let sep = if k > 0 { 1u16 } else { 0 };
            acc.saturating_add(sep).saturating_add(widths[idx])
        });
        left_arrow.saturating_add(body).saturating_add(right_arrow)
    };
    loop {
        let mut expanded = false;
        if end < count && window_needed(start, end + 1) <= avail_w {
            end += 1;
            expanded = true;
        }
        if start > 0 && window_needed(start - 1, end) <= avail_w {
            start -= 1;
            expanded = true;
        }
        if !expanded {
            break;
        }
    }

    let overflow_left = start > 0;
    let overflow_right = end < count;
    let left_pad = if overflow_left { 2u16 } else { 0 };
    let right_pad = if overflow_right { 2u16 } else { 0 };
    let inner_right = x.saturating_add(avail_w.saturating_sub(right_pad));
    let mut cx = x.saturating_add(left_pad);
    let mut tabs = Vec::with_capacity(end - start);
    for (idx, &w) in widths.iter().enumerate().take(end).skip(start) {
        let remaining = inner_right.saturating_sub(cx);
        if remaining == 0 {
            break;
        }
        let draw_w = w.min(remaining);
        tabs.push((idx, Rect::new(cx, y, draw_w, 1)));
        cx = cx.saturating_add(draw_w).saturating_add(1);
    }
    TabPlacement {
        tabs,
        overflow_left,
        overflow_right,
    }
}

/// 列表模型：每个视觉行一条（绘制、滚动与命中共用同一份几何，不含预览行）。
fn rows_model(ask: &AskState, width: u16) -> Vec<RowKind> {
    if ask.is_confirm() {
        let mut out = Vec::new();
        let ans_w = usize::from(width.saturating_sub(5)).max(1);
        for index in 0..ask.questions.len() {
            if index > 0 {
                out.push(RowKind::ReviewGap);
            }
            out.push(RowKind::ReviewHeader { index });
            if ask
                .questions
                .get(index)
                .is_some_and(|q| !q.question.trim().is_empty())
            {
                out.push(RowKind::ReviewQuestion { index });
            }
            for line in 0..review_answer_lines(ask, index, ans_w).len() {
                out.push(RowKind::ReviewAnswer { index, line });
            }
        }
        return out;
    }
    let Some(question) = ask.question() else {
        return Vec::new();
    };
    let opt_w = option_text_width(width);
    let other_w = other_text_width(width);
    let mut out = Vec::new();
    for (index, option) in question.options.iter().enumerate() {
        if index > 0 {
            out.push(RowKind::OptionGap);
        }
        let label_lines = wrap(option.label.trim(), opt_w).len().max(1);
        for line in 0..label_lines {
            out.push(RowKind::OptionLabel { index, line });
        }
        let desc = option.description.trim();
        if !desc.is_empty() {
            let desc_lines = wrap(desc, opt_w).len();
            for line in 0..desc_lines {
                out.push(RowKind::OptionDesc { index, line });
            }
        }
    }
    if !question.options.is_empty() {
        out.push(RowKind::OtherDivider);
    }
    for line in 0..other_rows(ask, other_w) {
        out.push(RowKind::Other { line });
    }
    out
}

/// `Submit` 汇总里某题的答案折行文本（`→ answers` 或 `(no answer)`）。
fn review_answer_lines(ask: &AskState, index: usize, width: usize) -> Vec<String> {
    let answers = ask.answers_at(index);
    let text = if answers.is_empty() {
        a::ASK_NO_ANSWER.to_string()
    } else {
        format!("→ {}", answers.join(", "))
    };
    wrap(&text, width)
}

/// 预设选项正文的可用宽度（缩进 9 列后占满剩余宽度）。
fn option_text_width(width: u16) -> usize {
    usize::from(width.saturating_sub(ROW_PREFIX_OPTION)).max(1)
}

/// `Other` 行内输入框正文的可用宽度（缩进 6 列后占满剩余宽度）。
fn other_text_width(width: u16) -> usize {
    usize::from(width.saturating_sub(ROW_PREFIX_OTHER)).max(1)
}

/// 题干的 `(x, width)`：宽度充裕时左缩进 2 列。
fn question_span(x: u16, width: u16) -> (u16, u16) {
    if width > QUESTION_INDENT + 4 {
        (
            x.saturating_add(QUESTION_INDENT),
            width.saturating_sub(QUESTION_INDENT),
        )
    } else {
        (x, width)
    }
}

/// 「其他」行的视觉行数：编辑态按软折行视口，非编辑态按已写文本折行，空态 1 行。
fn other_rows(ask: &AskState, width: usize) -> usize {
    if ask.editing {
        return other_window(ask).1;
    }
    other_text(ask)
        .map(|text| {
            wrap(&text, width)
                .len()
                .clamp(1, AskState::MAX_OTHER_EDIT_ROWS)
        })
        .unwrap_or(1)
}

/// 「其他」行已写文本（去首尾空白；空串视为未写）。
fn other_text(ask: &AskState) -> Option<String> {
    let text = ask.editor()?.text();
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// 行内输入框的可见窗口：`(起始视觉行, 可见行数)`；复用编辑器的 3 行滑动视口。
fn other_window(ask: &AskState) -> (usize, usize) {
    let Some(editor) = ask.editor() else {
        return (0, 1);
    };
    let total = editor.visual_rows().len().max(1);
    let visible = total.clamp(1, AskState::MAX_OTHER_EDIT_ROWS);
    let start = editor.scroll().min(total.saturating_sub(visible));
    (start, visible)
}

/// 行种类 → 它所属的逻辑条目下标（`↑`/`↓` 的高亮与跟随滚动单位）。
fn item_index(ask: &AskState, kind: RowKind) -> Option<usize> {
    match kind {
        RowKind::OptionLabel { index, .. } | RowKind::OptionDesc { index, .. } => Some(index),
        RowKind::Other { .. } => Some(ask.other_row()),
        RowKind::OptionGap
        | RowKind::OtherDivider
        | RowKind::ReviewHeader { .. }
        | RowKind::ReviewQuestion { .. }
        | RowKind::ReviewAnswer { .. }
        | RowKind::ReviewGap => None,
    }
}

/// 可见行落位：按高亮自动滚动，保证高亮项完整可见。
fn place_rows(lay: &mut AskLayout, ask: &AskState) {
    let visible = usize::from(lay.options.height);
    let mut width = lay.options.width;
    let mut model = rows_model(ask, width);
    if model.len() > visible && width > 1 {
        width = width.saturating_sub(1);
        model = rows_model(ask, width);
    }
    lay.row_width = width;
    let total = model.len();
    lay.content_rows = total;
    if visible == 0 || total == 0 {
        return;
    }
    let scroll = match ask.viewport() {
        Some(start) => start.min(total.saturating_sub(visible)),
        None => follow_scroll(ask, &model, visible),
    };
    lay.scroll = scroll;
    for (index, kind) in model.iter().enumerate() {
        if index < scroll {
            continue;
        }
        let line = index - scroll;
        if line >= visible {
            break;
        }
        let rect = Rect::new(
            lay.options.x,
            lay.options
                .y
                .saturating_add(u16::try_from(line).unwrap_or(u16::MAX)),
            width,
            1,
        );
        let hit = match kind {
            RowKind::OptionLabel { index: i, .. } | RowKind::OptionDesc { index: i, .. } => {
                Some(AskHit::Option(*i))
            }
            RowKind::Other { .. } => Some(AskHit::Other),
            RowKind::OptionGap
            | RowKind::OtherDivider
            | RowKind::ReviewHeader { .. }
            | RowKind::ReviewQuestion { .. }
            | RowKind::ReviewAnswer { .. }
            | RowKind::ReviewGap => None,
        };
        lay.rows.push(VisualRow {
            kind: *kind,
            hit,
            rect,
        });
    }
}

/// 高亮项完整可见所需的窗口起点：先保证末行进入视口，再保证首行不越出顶部（长预览时标题优先置顶）。
fn follow_scroll(ask: &AskState, model: &[RowKind], visible: usize) -> usize {
    let highlight = ask.highlight.get(ask.current).copied().unwrap_or(0);
    let mut start_row = None;
    let mut end_row = 0usize;
    for (index, kind) in model.iter().enumerate() {
        if item_index(ask, *kind) == Some(highlight) {
            start_row.get_or_insert(index);
            end_row = index + 1;
        }
    }
    let Some(start_row) = start_row else {
        return 0;
    };
    let mut scroll = end_row.saturating_sub(visible);
    if start_row < scroll {
        scroll = start_row;
    }
    scroll
}

/// 题干占用行数（最多 [`MAX_QUESTION_ROWS`] 行）；`Submit` 汇总 tab 没有题干。
fn question_rows(ask: &AskState, width: u16) -> u16 {
    if ask.is_confirm() {
        return 0;
    }
    let Some(question) = ask.question() else {
        return 1;
    };
    let rows = wrap(&question.question, usize::from(width.max(1))).len();
    u16::try_from(rows)
        .unwrap_or(MAX_QUESTION_ROWS)
        .clamp(1, MAX_QUESTION_ROWS)
}

/// 按显示列换行（宽字符按两列，保留原空格；`\n` 是硬换行）。
pub(super) fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for raw in text.split('\n') {
        let mut current = String::new();
        let mut col = 0usize;
        for ch in raw.chars() {
            let cell = UnicodeWidthChar::width(ch).unwrap_or(1).max(1);
            if col + cell > width && col > 0 {
                out.push(std::mem::take(&mut current));
                col = 0;
            }
            current.push(ch);
            col += cell;
        }
        out.push(current);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

#[cfg(test)]
mod tests;
