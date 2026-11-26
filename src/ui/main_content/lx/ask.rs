//! `ask` 面板：几何、绘制与命中（激活时**替换**输入框，design §4.3）。
//!
//! 纯渲染：只读 `Lx`，只写 lx 页网格。几何是唯一来源：绘制、鼠标命中与滚轮分区
//! 全部走 [`AskLayout::compute`]，事件层禁止重算。
//!
//! 版式对照后台任务面板：**只有顶部一条分隔线**，不画四周边框；取消左右分栏，
//! 选项区恒占满全宽。
//!
//! ```text
//! ────────────────────────────────────────────────────────
//!  1 布局   2 主题   Submit
//!  侧栏用哪种布局？
//! ❯ (•) 双栏
//!       推荐项，描述按全宽自动换行，续行缩进 6 列。
//!   ( ) 单栏
//!   ( ) Other...                       ← 激活后原地变成 1~3 行输入框
//!                                      ← 空行
//!   ┌──┬──┐                             ← 角色画预览与选项共用同一个滚动列表
//!   │a │b │
//!   └──┴──┘
//! ⇆ tab · ↑↓ select · ↵ confirm               esc cancel
//! ```
//!
//! `Submit` 汇总 tab 用问答回顾行替代选项，按 `Enter` 直接提交（无行内提交按钮）。
//! 内容超过「窗格高度 70%」时整块列表内部滚动（右侧**一个**滚动条），顶部 tab 始终保留。

use ratatui::layout::Rect;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::{AskHit, AskState, AskWheelZone, Lx};
use crate::ui::markdown_render::{MdLine, diagram};
use crate::ui::text::agent as a;

mod render;

#[cfg(test)]
use render::cursor_cell;
pub(super) use render::draw;

/// 面板高度上限占内容区高度的百分比（用户要求：最多 70%，不够就滚动）。
const HEIGHT_PERCENT: u16 = crate::tiling::LX_ASK_HEIGHT_PERCENT;
/// 题干最多显示行数。
const MAX_QUESTION_ROWS: u16 = 3;
/// 选项行前缀列数（高亮箭头 2 + 标记 3 + 空格 1）。
const ROW_PREFIX: u16 = 6;
/// 面板最小可用行数：分隔线 + 一行可选行 + 底栏（题目 tab 另算）。
const MIN_PANEL_ROWS: u16 = 3;

/// 选项区一行。
#[derive(Clone, Copy)]
enum RowKind {
    /// 选项第一行：标记 + 标签。
    OptionLabel(usize),
    /// 选项描述的第 `line` 个折行（续行缩进到标签列）。
    OptionDesc { index: usize, line: usize },
    /// 「其他」行原地输入框的第 `line` 个视觉行。
    Other { line: usize },
    /// 角色画预览前的空行。
    PreviewGap,
    /// 角色画预览的第 `line` 行。
    PreviewLine(usize),
    /// 当前高亮项没有预览时的占位（`(no preview)`）。
    PreviewPlaceholder,
    /// `Submit` 汇总 tab 里第 `index` 题的第 `line` 个回顾行。
    Review { index: usize, line: usize },
}

/// 一条已落位的可视行（绘制与命中共用）。
struct VisualRow {
    kind: RowKind,
    hit: Option<AskHit>,
    rect: Rect,
}

/// 面板顶部来源头与排队计数。
///
/// 外部实例提问带 `source`（`provider · title`），主 Agent 为 `None`；队列里有
/// 多条挂起提问时右侧显示 `1/N`。几何层只关心「是否多占一行」，文案由渲染层取。
#[derive(Clone, Copy, Default)]
pub(super) struct AskChrome<'a> {
    source: Option<&'a str>,
    total: usize,
}

impl<'a> AskChrome<'a> {
    pub(super) fn of(lx: &'a Lx) -> Self {
        Self {
            source: lx.ask.as_ref().and_then(|ask| ask.source.as_deref()),
            total: lx.ask_total_count(),
        }
    }

    /// 是否占用顶部一行。
    fn visible(&self) -> bool {
        self.source.is_some() || self.total > 1
    }
}

/// 一次布局的全部矩形（绝对屏幕坐标）。
pub(super) struct AskLayout {
    /// 来源头（分隔线下方一行）；无来源且无排队时高度为 0。
    pub(super) header: Rect,
    /// 顶部可选中的题目 tab：`(题目下标, 矩形)`；`questions.len()` 是 `Submit` 汇总。
    pub(super) tabs: Vec<(usize, Rect)>,
    question: Rect,
    /// 统一可滚列表（选项 / Other / 预览 / 回顾），恒占满全宽。
    pub(super) options: Rect,
    /// 列表行实际宽度（溢出出现滚动条时已扣减 1 列）。
    row_width: u16,
    /// 列表区可视行（已按滚动窗口裁剪）。
    rows: Vec<VisualRow>,
    /// 列表内容总行数（滚动条用）。
    content_rows: usize,
    /// 列表滚动起点（行）。
    scroll: usize,
    pub(super) footer: Rect,
    /// 当前选项字符画预览的已渲染行（布局计算期只解析一次，供行模型取长度与绘制 O(1) 读取）。
    preview_lines: Vec<MdLine>,
}

impl AskLayout {
    /// 按面板外框、状态与顶部来源头计算内部几何。
    pub(super) fn compute(rect: Rect, ask: &AskState, chrome: AskChrome<'_>) -> Self {
        // 顶部一条分隔线占第一行，其余从下一行开始（与后台任务面板同款）。
        let inner = Rect::new(
            rect.x,
            rect.y.saturating_add(1),
            rect.width,
            rect.height.saturating_sub(1),
        );
        let mut lay = Self {
            header: Rect::new(inner.x, inner.y, inner.width, 0),
            tabs: Vec::new(),
            question: Rect::new(inner.x, inner.y, inner.width, 0),
            options: Rect::new(inner.x, inner.y, inner.width, 0),
            row_width: inner.width,
            rows: Vec::new(),
            content_rows: 0,
            scroll: 0,
            footer: Rect::new(inner.x, inner.bottom().saturating_sub(1), inner.width, 1),
            preview_lines: Vec::new(),
        };
        if inner.width == 0 || inner.height < 2 {
            return lay;
        }
        let footer_y = inner.bottom().saturating_sub(1);
        let tabs_need = u16::from(ask.tab_len() > 1);
        let mut y = inner.y;
        // 极矮窗格里 header/tab 必须为「选项至少 1 行 + 底栏」让路：先放 header
        // 要求剩余行够 header +（可能的）tabs + 1 行选项，否则整段省略。
        if chrome.visible() && footer_y.saturating_sub(y) > 1 + tabs_need {
            lay.header = Rect::new(inner.x, y, inner.width, 1);
            y = y.saturating_add(1);
        }
        // tab 只在可切 tab 时出现（多题 / 单题多选，含 `Submit` 汇总）；仍保证至少 1 行选项。
        if tabs_need > 0 && footer_y.saturating_sub(y) >= 2 {
            lay.tabs = place_tabs(ask, inner.x, y, inner.width);
            y = y.saturating_add(1);
        }

        if y > footer_y {
            return lay;
        }
        // 题干让位规则：先保证列表至少留一行可操作。极矮窗格（扣掉分隔线、tab 与
        // 底栏后只剩 1–2 行）里如果题干硬占一行，列表就是 0 行——面板可见、按键
        // 被整块接管、却什么都选不了，等于一个吃键的死面板。
        let need = question_rows(ask, inner.width);
        let available = footer_y.saturating_sub(y);
        let question_h = if available >= 2 {
            need.min(available.saturating_sub(1))
        } else {
            0
        };
        lay.question = Rect::new(inner.x, y, inner.width, question_h);
        y = y.saturating_add(question_h);

        let body_h = footer_y.saturating_sub(y);
        if body_h == 0 {
            return lay;
        }
        lay.options = Rect::new(lay.question.x, y, lay.question.width, body_h);
        if !ask.is_confirm()
            && ask.question_has_preview()
            && let Some(content) = ask.preview()
        {
            lay.preview_lines = diagram::render_preview_diagram(content);
        }
        place_rows(&mut lay, ask);
        lay
    }
}

/// 面板高度：内容需要多少给多少，但**不超过窗格内容区的 70%**；超出部分靠列表滚动。
///
/// 唯一例外是「最小可用高度」：分隔线 + 至少一行可选行 + 底栏（多题再加 tab 行）。
/// 70% 上限的本意是不让面板挤掉历史；而在极矮窗格里死守 70% 会得到「可见、吃键、
/// 什么都选不了」的面板——那种情况下宁可多占一行。两者取 `max`，再夹到窗格高度内。
pub(super) fn height(area_h: u16, width: u16, lx: &Lx) -> u16 {
    let Some(ask) = lx.ask.as_ref() else {
        return 0;
    };
    let max_h = area_h.saturating_mul(HEIGHT_PERCENT) / 100;
    let header = u16::from(AskChrome::of(lx).visible());
    let tabs = u16::from(ask.tab_len() > 1);
    let preview_lines = if !ask.is_confirm()
        && ask.question_has_preview()
        && let Some(content) = ask.preview()
    {
        diagram::render_preview_diagram(content).len()
    } else {
        0
    };
    let rows = u16::try_from(rows_model(ask, width, preview_lines).len()).unwrap_or(u16::MAX);
    let need = 1u16
        .saturating_add(header)
        .saturating_add(tabs)
        .saturating_add(question_rows(ask, width))
        .saturating_add(rows)
        .saturating_add(1);
    // 1 分隔线 + 来源头 + tabs + 1 行可选行 + 1 底栏。
    let viable = MIN_PANEL_ROWS.saturating_add(header).saturating_add(tabs);
    need.min(max_h).max(viable.min(area_h)).min(area_h).max(1)
}

/// 面板外框（输入框原位置）；未激活为 None。
pub(crate) fn rect(area: Rect, lx: &Lx) -> Option<Rect> {
    super::layout(area, lx).ask
}

/// 命中：选项行 / Other / Submit / 题目 tab。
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
    let content_x = target.rect.x.saturating_add(ROW_PREFIX);
    if column < content_x {
        return None;
    }
    let (visual_row, col) = ask_editor_drag_cell_at(area, lx, column, row)?;
    Some((visual_row, u16::try_from(col).unwrap_or(u16::MAX)))
}

/// 拖拽选区时把鼠标坐标钳制到可见 `Other` 行与正文列范围 `[rect.x + ROW_PREFIX, rect.right()]`，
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
    let content_x = target.rect.x.saturating_add(ROW_PREFIX);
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

/// 行内 `Other` 输入框的精确正文列宽（已扣减 `ROW_PREFIX` 与右侧滚动条列）。
pub fn editor_content_width(area: Rect, lx: &Lx) -> Option<u16> {
    let ask = lx.ask.as_ref()?;
    let rect = rect(area, lx)?;
    let lay = AskLayout::compute(rect, ask, AskChrome::of(lx));
    Some(lay.row_width.saturating_sub(ROW_PREFIX).max(1))
}

/// 选项列表的 `(窗口起点, 总行数, 可视行数)`；面板未激活或无列表区返回 None。
///
/// 与渲染共用 [`AskLayout::compute`] 的同一份几何，因此滚轮的基准与绘制永远一致。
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

/// 滚轮分区：面板内一律返回 [`AskWheelZone::Options`]（选项与预览共用一个视口），
/// 面板外 None（事件层据此吞掉）。
pub(super) fn wheel_zone(area: Rect, lx: &Lx, column: u16, row: u16) -> Option<AskWheelZone> {
    lx.ask.as_ref()?;
    let rect = rect(area, lx)?;
    rect.contains((column, row).into())
        .then_some(AskWheelZone::Options)
}

/// tab 文案：` N header `；最后一格是 `Submit` 汇总。
fn tab_label(ask: &AskState, index: usize) -> String {
    match ask.questions.get(index) {
        Some(question) => format!(" {} {} ", index + 1, question.header),
        None => a::ASK_TAB_SUBMIT.to_string(),
    }
}

/// tab 落位；总宽超出时只画放得下的（命中同步）。
fn place_tabs(ask: &AskState, x: u16, y: u16, width: u16) -> Vec<(usize, Rect)> {
    let mut out = Vec::with_capacity(ask.tab_len());
    let mut cx = x;
    for index in 0..ask.tab_len() {
        let label = tab_label(ask, index);
        let w = u16::try_from(label.width()).unwrap_or(u16::MAX);
        if w > width.saturating_sub(cx.saturating_sub(x)) {
            break;
        }
        out.push((index, Rect::new(cx, y, w, 1)));
        cx = cx.saturating_add(w).saturating_add(1);
    }
    out
}

/// 列表模型：每个视觉行一条（绘制、滚动与命中共用同一份几何）。
///
/// 选项、`Other`、空行、角色画预览与 `Submit` 回顾都在**同一个**可滚
/// 列表里，因此只可能有一条滚动条，滚轮/翻页也只会同时挪动整块内容。
fn rows_model(ask: &AskState, width: u16, preview_line_count: usize) -> Vec<RowKind> {
    if ask.is_confirm() {
        let mut out = Vec::new();
        for index in 0..ask.questions.len() {
            for line in 0..review_lines(ask, index, usize::from(width)).len() {
                out.push(RowKind::Review { index, line });
            }
        }
        return out;
    }
    let Some(question) = ask.question() else {
        return Vec::new();
    };
    let desc_w = desc_width(width);
    let mut out = Vec::new();
    for (index, option) in question.options.iter().enumerate() {
        out.push(RowKind::OptionLabel(index));
        if !option.description.trim().is_empty() {
            for line in 0..wrap(option.description.trim(), desc_w).len() {
                out.push(RowKind::OptionDesc { index, line });
            }
        }
    }
    for line in 0..other_rows(ask, desc_w) {
        out.push(RowKind::Other { line });
    }
    if ask.question_has_preview() {
        out.push(RowKind::PreviewGap);
        match ask.preview() {
            Some(_) => {
                for line in 0..preview_line_count.max(1) {
                    out.push(RowKind::PreviewLine(line));
                }
            }
            None => out.push(RowKind::PreviewPlaceholder),
        }
    }
    out
}

/// `Submit` 汇总里某题的回顾文本（`header: answers`，未作答显示 `(no answer)`）。
fn review_lines(ask: &AskState, index: usize, width: usize) -> Vec<String> {
    let header = ask
        .questions
        .get(index)
        .map(|question| question.header.as_str())
        .unwrap_or_default();
    let answers = ask.answers_at(index);
    let value = if answers.is_empty() {
        a::ASK_NO_ANSWER.to_string()
    } else {
        answers.join(", ")
    };
    wrap(&format!("{header}: {value}"), width)
}

/// 描述 / 行内输入框正文的可用宽度（缩进 6 列后占满剩余宽度）。
fn desc_width(width: u16) -> usize {
    usize::from(width.saturating_sub(ROW_PREFIX)).max(1)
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

/// 行种类 → 它所属的逻辑条目下标（`↑`/`↓` 的高亮单位）。
///
/// 预览 / 回顾行不属于任何可高亮项：它们只参与滚动。
fn item_index(ask: &AskState, kind: RowKind) -> Option<usize> {
    match kind {
        RowKind::OptionLabel(index) | RowKind::OptionDesc { index, .. } => Some(index),
        RowKind::Other { .. } => Some(ask.other_row()),
        RowKind::PreviewGap | RowKind::PreviewLine(_) | RowKind::PreviewPlaceholder => None,
        RowKind::Review { .. } => None,
    }
}

/// 可见行落位：按高亮自动滚动，保证高亮项完整可见。
fn place_rows(lay: &mut AskLayout, ask: &AskState) {
    let visible = usize::from(lay.options.height);
    let mut width = lay.options.width;
    let preview_count = lay.preview_lines.len();
    let mut model = rows_model(ask, width, preview_count);
    // 内容溢出时右侧要让出一列给滚动条：折行宽度必须同步收窄，否则模型与绘制
    // 会按两个宽度各算一遍（最后一列被裁掉、描述折行数也对不上）。
    if model.len() > visible && width > 1 {
        width = width.saturating_sub(1);
        model = rows_model(ask, width, preview_count);
    }
    lay.row_width = width;
    let total = model.len();
    lay.content_rows = total;
    if visible == 0 || total == 0 {
        return;
    }
    let scroll = match ask.viewport() {
        // 显式视口（滚轮 / 翻页）优先：浏览不移动高亮。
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
            RowKind::OptionLabel(i) | RowKind::OptionDesc { index: i, .. } => {
                Some(AskHit::Option(*i))
            }
            RowKind::Other { .. } => Some(AskHit::Other),
            RowKind::PreviewGap
            | RowKind::PreviewLine(_)
            | RowKind::PreviewPlaceholder
            | RowKind::Review { .. } => None,
        };
        lay.rows.push(VisualRow {
            kind: *kind,
            hit,
            rect,
        });
    }
}

/// 高亮项完整可见所需的窗口起点：先保证末行进入视口，再保证首行不越出顶部。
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
fn wrap(text: &str, width: usize) -> Vec<String> {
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
