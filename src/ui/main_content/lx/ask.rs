//! `ask` 面板：全宽清爽选项列表 + 底部独立可滚 Markdown 预览区（激活时**替换**输入框）。
//!
//! 纯渲染：只读 `Lx`，只写 lx 页网格。几何是唯一来源：绘制、鼠标命中与滚轮分区
//! 全部走 [`AskLayout::compute`]，事件层禁止重算。
//!
//! ```text
//! ─ Ask · Q1/4 ──────────────────────────────────────────────────────────────────────
//!   ✓ Layout   ○ Theme   Submit
//!
//!   Choose the preferred layout?
//!
//! ❯ (•) Two columns (Recommended)
//!       Left list, right preview.
//!
//!   ( ) Stacked
//!       Top down flow.
//! ┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄
//!   ( ) Other...
//! ─ Preview ─────────────────────────────────────────────────────────────────────────
//!   ┌──────────┬──────────┐
//!   │ Options  │ Preview  │
//!   └──────────┴──────────┘
//! ───────────────────────────────────────────────────────────────────────────────────
//! ⇆ tab · 1-2 / ↑↓ select · ↵ confirm                                      esc cancel
//! ```
//!
//! - 不管窗格宽度，选项区恒占满 100% 全宽横向排布（不做左右分栏）；标题加粗、下方紧接
//!   缩进压暗完整描述，选项间空 1 行。
//! - 仅当前高亮选项带非空 `preview` 时，在所有选项下方以 `─ Preview ───` 展示全宽独立
//!   可滚 Markdown 预览区；离开有预览项时预览区完全收起。
//! - 面板高度不超过窗格内容区的 `80%`，选项区与预览区各自独立滚动。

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
/// 预设选项行前缀列数：`❯ (•) ` = 游标 2 + 标记 3 + 空格 1（与 `LX_ASK_EDITOR_INSET` 同源）。
const ROW_PREFIX_OPTION: u16 = crate::tiling::LX_ASK_EDITOR_INSET;
/// `Other...` 行前缀列数：`❯ ( ) ` = 游标 2 + 标记 3 + 空格 1（与 `LX_ASK_EDITOR_INSET` 同源）。
const ROW_PREFIX_OTHER: u16 = crate::tiling::LX_ASK_EDITOR_INSET;
/// `Submit` 汇总页题干与答案行的左缩进列数（与行前缀常量同源）。
const REVIEW_INDENT: u16 = crate::tiling::LX_ASK_EDITOR_INSET;
/// `Submit` 汇总页备注前缀 `Note: ` 的显示列宽。
const NOTE_PREFIX_COLS: u16 = 6;
/// `Submit` 汇总页备注正文左缩进（`REVIEW_INDENT` + `Note: ` 前缀）。
const NOTE_CONTENT_INDENT: u16 = REVIEW_INDENT + NOTE_PREFIX_COLS;
/// `Submit` 汇总页区块标题左缩进：对齐题目头 `✓ <header>` 的标题文字列。
const REVIEW_TITLE_INDENT: u16 = QUESTION_INDENT + 2;
/// Tab 短标签最大显示列数（超出截断并补 `…`）。
const MAX_TAB_HEADER_COLS: usize = 18;
/// 面板最小可用行数：顶线 + 一行可选行 + 底栏（题目 tab 另算）。
const MIN_PANEL_ROWS: u16 = 3;
/// 上下分区显示底部预览所需的最小主体高度（至少 2 行选项 + 1 行分隔标题 + 2 行预览）。
const MIN_STACKED_BODY_FOR_PREVIEW: u16 = 5;
/// 上下分区溢出时预览区（含分隔标题行）默认占比上限。
const STACKED_PREVIEW_PERCENT: u16 = 45;

/// 预览区排布模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PreviewMode {
    None,
    Stacked,
}

/// 列表区视觉行类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowKind {
    /// 选项标题第 `line` 行（0 基）；`line == 0` 绘制游标 + 单/多选标记 + 标题。
    OptionLabel { index: usize, line: usize },
    /// 选项描述折行第 `line` 行（0 基；缩进对齐 `ROW_PREFIX_OPTION`，无机械前缀）。
    OptionDesc { index: usize, line: usize },
    /// 相邻选项块之间（以及最后一个选项与 `Other...` 之间）的 1 行呼吸留白。
    OptionGap,
    /// 原地 `Other...` 行（或 0 选项纯自由文本编辑框）第 `line` 行。
    Other { line: usize },
    /// `Submit` 汇总页：题目头（状态图标 + header）。
    ReviewHeader { index: usize },
    /// `Submit` 汇总页：题干单行摘要。
    ReviewQuestion { index: usize },
    /// `Submit` 汇总页：答案折行。
    ReviewAnswer { index: usize, line: usize },
    /// `Submit` 汇总页：第 `index` 题下方的备注输入框第 `line` 行。
    ReviewNote { index: usize, line: usize },
    /// `Submit` 汇总页：总备注标题行。
    OverallNoteHeader,
    /// `Submit` 汇总页：总备注输入框第 `line` 行。
    OverallNote { line: usize },
    /// `Submit` 汇总页：最底部提交按钮行。
    SubmitButton,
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
    pub(super) index: usize,
    pub(super) total: usize,
    pub(super) async_mode: bool,
}

impl<'a> AskChrome<'a> {
    pub(super) fn of(lx: &'a Lx) -> Self {
        let async_mode = lx.ask.as_ref().is_some_and(|ask| ask.async_mode);
        let (index, total) = if async_mode {
            lx.async_ask_position()
        } else {
            let total = lx.ask_total_count();
            (usize::from(total > 0), total)
        };
        Self {
            source: lx.ask.as_ref().and_then(|ask| ask.source.as_deref()),
            index,
            total,
            async_mode,
        }
    }
}

/// 顶栏多异步提问切换器几何（` ‹ cur/total › `）。
pub(super) fn async_switcher_label(index: usize, total: usize) -> String {
    format!(" ‹ {index}/{total} › ")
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
    /// 多异步提问时顶线右侧 `‹` 命中区（上一条）。
    pub(super) prev_async_hit: Option<Rect>,
    /// 多异步提问时顶线右侧 `›` 命中区（下一条）。
    pub(super) next_async_hit: Option<Rect>,
    /// Tab 行整体矩形（无 Tab 时高度为 0）。
    pub(super) tabs_row: Rect,
    /// 顶部可选中的题目 tab：`(题目下标, 矩形)`；`questions.len()` 是 `Submit` 汇总。
    pub(super) tabs: Vec<(usize, Rect)>,
    /// Tab 栏左侧/右侧是否存在滑窗溢出的隐藏项（决定是否画 `‹` / `›`）。
    pub(super) tabs_overflow_left: bool,
    pub(super) tabs_overflow_right: bool,
    /// 题干矩形（含缩进偏移；`Submit` 页或极矮窗格高度为 0）。
    pub(super) question: Rect,
    /// 选项列表区（恒占满全宽）。
    pub(super) options: Rect,
    /// 列表行实际宽度（溢出出现滚动条时已扣减 1 列）。
    row_width: u16,
    /// 列表区可视行（已按滚动窗口裁剪）。
    rows: Vec<VisualRow>,
    /// 列表内容总行数（滚动条用）。
    content_rows: usize,
    /// 列表滚动起点（行）。
    scroll: usize,
    /// 预览区排布模式（无 / 底部独立分区）。
    pub(super) preview_mode: PreviewMode,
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
    pub(super) fn compute(rect: Rect, ask: &AskState, chrome: AskChrome<'_>) -> Self {
        let top_rule = Rect::new(rect.x, rect.y, rect.width, u16::from(rect.height > 0));
        let (prev_async_hit, next_async_hit) = if chrome.async_mode
            && chrome.total > 1
            && top_rule.height > 0
            && top_rule.width >= 6
        {
            let counter = async_switcher_label(chrome.index.max(1), chrome.total);
            let cw = u16::try_from(counter.width()).unwrap_or(u16::MAX);
            if cw.saturating_add(4) < top_rule.width {
                let cx = top_rule.right().saturating_sub(cw).saturating_sub(1);
                let prev_w = 3u16.min(cw);
                let next_w = 3u16.min(cw.saturating_sub(prev_w));
                (
                    Some(Rect::new(cx, top_rule.y, prev_w, 1)),
                    Some(Rect::new(
                        cx.saturating_add(cw.saturating_sub(next_w)),
                        top_rule.y,
                        next_w,
                        1,
                    )),
                )
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };
        let inner = Rect::new(
            rect.x,
            rect.y.saturating_add(1),
            rect.width,
            rect.height.saturating_sub(1),
        );
        let mut lay = Self {
            top_rule,
            prev_async_hit,
            next_async_hit,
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
            preview: Rect::default(),
            preview_header: Rect::default(),
            preview_body: Rect::default(),
            preview_text_width: 0,
            preview_lines: Vec::new(),
            preview_scroll: 0,
            bottom_rule: Rect::new(inner.x, inner.bottom().saturating_sub(1), inner.width, 0),
            footer: Rect::new(
                inner.x,
                inner.bottom().saturating_sub(1),
                inner.width,
                u16::from(inner.height > 0),
            ),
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

        if let Some(content) = highlighted_preview
            && body.height >= MIN_STACKED_BODY_FOR_PREVIEW
        {
            // 全宽上下分区：上方全宽选项列表 + 中间 1 行 `─ Preview ───` + 下方全宽独立可滚 Markdown 预览区。
            let options_need = u16::try_from(rows_model(ask, body.width).len()).unwrap_or(u16::MAX);
            let indent = stacked_preview_indent(body.width);
            let probe_w = body.width.saturating_sub(indent).max(1);
            let initial_lines = render_preview_markdown(content, probe_w);
            let preview_line_need = u16::try_from(initial_lines.len()).unwrap_or(u16::MAX);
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
            populate_preview_from_rendered(&mut lay, ask, content, probe_w, initial_lines);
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
    let opt_rows = u16::try_from(rows_model(ask, width).len()).unwrap_or(u16::MAX);
    let body_need = if let Some(content) = (!ask.is_confirm())
        .then(|| active_preview_text(ask))
        .flatten()
    {
        let indent = stacked_preview_indent(width);
        let prev_w = width.saturating_sub(indent).max(1);
        let prev_rows =
            u16::try_from(render_preview_markdown(content, prev_w).len()).unwrap_or(u16::MAX);
        opt_rows.saturating_add(1).saturating_add(prev_rows.max(1))
    } else {
        opt_rows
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
    if lay.prev_async_hit.is_some_and(|r| r.contains(point)) {
        return Some(AskHit::PrevAsyncAsk);
    }
    if lay.next_async_hit.is_some_and(|r| r.contains(point)) {
        return Some(AskHit::NextAsyncAsk);
    }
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
    let target = lay.rows.iter().find(|line| {
        active_editor_row_matches(ask, line.kind)
            && editor_row_line(line.kind).is_some()
            && line.rect.contains(point)
    })?;
    let content_x = target
        .rect
        .x
        .saturating_add(active_editor_content_offset(ask));
    if column < content_x {
        return None;
    }
    let (visual_row, col) = ask_editor_drag_cell_at(area, lx, column, row)?;
    Some((visual_row, u16::try_from(col).unwrap_or(u16::MAX)))
}

/// 拖拽选区时把鼠标坐标钳制到可见活动编辑器行与正文列范围，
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
        .find(|line| active_editor_row_matches(ask, line.kind))?;
    let last = lay
        .rows
        .iter()
        .rev()
        .find(|line| active_editor_row_matches(ask, line.kind))?;
    let clamped_row = row.clamp(first.rect.y, last.rect.y);
    let target = lay
        .rows
        .iter()
        .find(|line| active_editor_row_matches(ask, line.kind) && line.rect.y == clamped_row)?;
    let line = editor_row_line(target.kind)?;
    let content_x = target
        .rect
        .x
        .saturating_add(active_editor_content_offset(ask));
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

/// 活动输入框的精确正文列宽（已扣减前缀与右侧滚动条列）。
#[cfg(test)]
pub fn editor_content_width(area: Rect, lx: &Lx) -> Option<u16> {
    let ask = lx.ask.as_ref()?;
    let rect = rect(area, lx)?;
    let lay = AskLayout::compute(rect, ask, AskChrome::of(lx));
    Some(
        lay.row_width
            .saturating_sub(active_editor_content_offset(ask))
            .max(1),
    )
}

/// 选项列表的 `(窗口起点, 总行数, 可视行数)`；面板未激活或无列表区返回 None。
pub(super) fn list_window(area: Rect, lx: &Lx) -> Option<(usize, usize, usize)> {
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
    preview_window_from_layout(&lay)
}

/// 单次布局产出的 `ask` 滚动窗口与编辑器列宽汇总。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AskWindows {
    pub list: (usize, usize, usize),
    pub preview: Option<(usize, usize, usize)>,
    pub editor_width: u16,
}

/// 单次布局同时返回列表窗口、预览窗口与行内 `Other` 编辑器精确列宽（供事件循环每帧同步）。
pub(super) fn windows_and_editor_width(area: Rect, lx: &Lx) -> Option<AskWindows> {
    let ask = lx.ask.as_ref()?;
    let rect = rect(area, lx)?;
    let lay = AskLayout::compute(rect, ask, AskChrome::of(lx));
    Some(AskWindows {
        list: (
            lay.scroll,
            lay.content_rows,
            usize::from(lay.options.height),
        ),
        preview: preview_window_from_layout(&lay),
        editor_width: lay
            .row_width
            .saturating_sub(active_editor_content_offset(ask))
            .max(1),
    })
}

fn preview_window_from_layout(lay: &AskLayout) -> Option<(usize, usize, usize)> {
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
/// [`AskWheelZone::Options`]，面板外 None（事件层按区域继续路由到可见历史区，仍阻断穿透到底部隐藏输入框）。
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

/// 底部预览正文的左缩进列数（与题干 2 列缩进对齐）。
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

/// 填充布局中的 Markdown 预览行：复用探测阶段已渲染结果，仅在溢出扣减滚动条列时重排。
fn populate_preview_from_rendered(
    lay: &mut AskLayout,
    ask: &AskState,
    content: &str,
    rendered_width: u16,
    mut lines: Vec<MdLine>,
) {
    let visible = usize::from(lay.preview_body.height);
    let mut text_w = lay.preview_body.width;
    if text_w == 0 {
        return;
    }
    if text_w != rendered_width {
        lines = render_preview_markdown(content, text_w);
    }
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
        let w = if ch == '\t' {
            1
        } else {
            UnicodeWidthChar::width(ch).unwrap_or(0)
        };
        if used + w > budget && w > 0 {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

/// Tab 完整文案：` ✓ header ` / ` ○ header `；最后一格是 ` Submit `。
fn tab_label(ask: &AskState, index: usize) -> String {
    match ask.questions.get(index) {
        Some(question) => {
            let icon = if ask.is_question_answered(index) {
                a::ASK_TAB_DONE
            } else {
                a::ASK_TAB_TODO
            };
            let short = truncate_to_width(question.header.trim(), MAX_TAB_HEADER_COLS);
            format!(" {icon} {short} ")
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
        let ans_w = usize::from(width.saturating_sub(REVIEW_INDENT)).max(1);
        let note_w = usize::from(width.saturating_sub(NOTE_CONTENT_INDENT)).max(1);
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
            for line in 0..review_note_line_count(ask, index, note_w) {
                out.push(RowKind::ReviewNote { index, line });
            }
        }
        out.push(RowKind::ReviewGap);
        out.push(RowKind::OverallNoteHeader);
        for line in 0..overall_note_line_count(ask, note_w) {
            out.push(RowKind::OverallNote { line });
        }
        out.push(RowKind::ReviewGap);
        out.push(RowKind::SubmitButton);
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
        out.push(RowKind::OptionGap);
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

/// `Submit` 汇总里某题备注输入框的视觉行数。
fn review_note_line_count(ask: &AskState, index: usize, width: usize) -> usize {
    let editing_this =
        ask.editing && ask.confirm_focus == crate::app::state::ConfirmFocus::QuestionNote(index);
    if editing_this {
        return other_window(ask).1;
    }
    note_editor_line_count(ask.question_notes.get(index), width)
}

/// `Submit` 汇总里总备注输入框的视觉行数。
fn overall_note_line_count(ask: &AskState, width: usize) -> usize {
    let editing_this =
        ask.editing && ask.confirm_focus == crate::app::state::ConfirmFocus::OverallNote;
    if editing_this {
        return other_window(ask).1;
    }
    note_editor_line_count(Some(ask.overall_note.as_ref()), width)
}

/// 备注编辑器非编辑态下的折行行数（空态 1 行，上限 `MAX_OTHER_EDIT_ROWS`）。
fn note_editor_line_count(editor: Option<&crate::app::state::AskEditor>, width: usize) -> usize {
    editor
        .map(|editor| editor.text())
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .map(|text| {
            wrap(&text, width)
                .len()
                .clamp(1, AskState::MAX_OTHER_EDIT_ROWS)
        })
        .unwrap_or(1)
}

/// 当前活动编辑器对应的可见行种类是否匹配（点击/拖拽/光标定位共用）。
fn active_editor_row_matches(ask: &AskState, kind: RowKind) -> bool {
    if !ask.is_confirm() {
        return matches!(kind, RowKind::Other { .. });
    }
    match ask.confirm_focus {
        crate::app::state::ConfirmFocus::QuestionNote(index) => {
            matches!(kind, RowKind::ReviewNote { index: row_index, .. } if row_index == index)
        }
        crate::app::state::ConfirmFocus::OverallNote => {
            matches!(kind, RowKind::OverallNote { .. })
        }
        crate::app::state::ConfirmFocus::SubmitButton => false,
    }
}

/// 当前活动编辑器正文相对行左缘的列偏移。
fn active_editor_content_offset(ask: &AskState) -> u16 {
    if ask.is_confirm() {
        NOTE_CONTENT_INDENT
    } else {
        ROW_PREFIX_OTHER
    }
}

/// 可见行对应的编辑器内视觉行号。
fn editor_row_line(kind: RowKind) -> Option<usize> {
    match kind {
        RowKind::Other { line }
        | RowKind::ReviewNote { line, .. }
        | RowKind::OverallNote { line } => Some(line),
        _ => None,
    }
}

/// 预设选项正文的可用宽度（缩进 `ROW_PREFIX_OPTION` 列后占满剩余宽度）。
fn option_text_width(width: u16) -> usize {
    usize::from(width.saturating_sub(ROW_PREFIX_OPTION)).max(1)
}

/// `Other` 行内输入框正文的可用宽度（缩进 `ROW_PREFIX_OTHER` 列后占满剩余宽度）。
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
        | RowKind::ReviewHeader { .. }
        | RowKind::ReviewQuestion { .. }
        | RowKind::ReviewAnswer { .. }
        | RowKind::ReviewNote { .. }
        | RowKind::OverallNoteHeader
        | RowKind::OverallNote { .. }
        | RowKind::SubmitButton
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
            RowKind::ReviewNote { index, .. } => Some(AskHit::ReviewNote(*index)),
            RowKind::OverallNoteHeader | RowKind::OverallNote { .. } => Some(AskHit::OverallNote),
            RowKind::SubmitButton => Some(AskHit::SubmitButton),
            RowKind::OptionGap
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
        let focused = if ask.is_confirm() {
            match (ask.confirm_focus, *kind) {
                (
                    crate::app::state::ConfirmFocus::QuestionNote(focus),
                    RowKind::ReviewNote { index, .. },
                ) => focus == index,
                (
                    crate::app::state::ConfirmFocus::OverallNote,
                    RowKind::OverallNoteHeader | RowKind::OverallNote { .. },
                ) => true,
                (crate::app::state::ConfirmFocus::SubmitButton, RowKind::SubmitButton) => true,
                _ => false,
            }
        } else {
            item_index(ask, *kind) == Some(highlight)
        };
        if focused {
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
            let cell = if ch == '\t' {
                1
            } else {
                UnicodeWidthChar::width(ch).unwrap_or(0)
            };
            if col + cell > width && col > 0 && cell > 0 {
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
