//! 提示词正文区几何：app 与 ui 共用的纯布局原语，不含渲染与状态。
//!
//! `app` 只依赖此处的表头/正文分割结果与少量尺寸常量；prompt 工具栏按钮、
//! 文本区与滚动条等渲染专属几何仍留在 `ui::right_panel::prompt::geometry`。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthChar;

use crate::app::state::todo::ResolvedTodoBinding;
use crate::db::todo::{TodoPriority, TodoStatus};
use crate::tiling::pane_inner_rect;

use super::{MAX_RECENT_PAGES, RECENT_MIN_VISIBLE_ENTRIES};

/// 工具栏高度：1（按钮行；分割线在下一行，不穿过按钮）。
pub const PROMPT_TOOLBAR_HEIGHT: u16 = 1;
/// 工具栏下方分割线高度：1。
pub const PROMPT_DIVIDER_HEIGHT: u16 = 1;
/// 顶部保留行数（工具栏 + 分割线）。
pub const PROMPT_HEADER_HEIGHT: u16 = PROMPT_TOOLBAR_HEIGHT + PROMPT_DIVIDER_HEIGHT;
/// 树视图顶部固定行数（搜索框 + 分割线）。
pub const PROMPT_TREE_HEADER_HEIGHT: u16 = 2;
/// 块左侧色条占位（`▎` + 0 列间隔）；右侧不再占位。
pub const PROMPT_BLOCK_GUTTER_LEFT: u16 = 1;

/// 底部固定 Todo 栏单条目最多占用的视觉行数（与右侧 Todo 面板一致）。
pub const PROMPT_TODO_MAX_ITEM_ROWS: usize = 3;
/// 底部固定 Todo 栏正文（单条）与树形连接符（聚合组）起始列偏移（相对内容区左缘 `area.x`）。
pub const PROMPT_TODO_TEXT_OFFSET: u16 = 1;
/// 底部固定 Todo 栏树形连线槽宽（`"├─ "` / `"└─ "` / `"│  "` / `"   "`）。
pub const PROMPT_TODO_GROUP_BRANCH_WIDTH: u16 = 3;
/// 合并组内优先级徽标 + 间隔的固定列宽（`"P0 "` = 3 列）。
pub const PROMPT_TODO_PRIORITY_WIDTH: u16 = 3;

/// 主视图、可选 `recent` 抽屉与可选底部固定 Todo 栏的上下分割几何。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptBodySplit {
    /// 上方主视图（文本/列表，不含右侧滚动条槽）。
    pub main: Rect,
    /// 上方主视图右侧滚动条槽。
    pub main_scrollbar: Option<Rect>,
    /// 抽屉顶部分割线行（整行 `├recent───[x]┤`）；抽屉收起时 None。
    pub recent_divider: Option<Rect>,
    /// 抽屉内容区（不含右侧滚动条槽）。
    pub recent_text: Option<Rect>,
    /// 抽屉右侧独立滚动条槽。
    pub recent_scrollbar: Option<Rect>,
    /// 抽屉实际可见条目数（0 表示空态行）。
    pub visible_entries: usize,
    /// 底部固定 Todo 栏分割线行（整行 `├todo · [ ] · P(n)───[▼]┤`）；未绑定或压制时 None。
    pub todo_divider: Option<Rect>,
    /// 底部固定 Todo 栏内容区（不含右侧滚动条槽）。
    pub todo_text: Option<Rect>,
    /// 底部固定 Todo 栏右侧独立滚动条槽。
    pub todo_scrollbar: Option<Rect>,
    /// 底部固定 Todo 栏实际可见行数。
    pub todo_visible_rows: usize,
}

/// 底部固定 Todo 栏的单行视觉布局（app 算高度、ui 渲染与命中唯一真源）。
///
/// 分割线始终保留摘要 `├todo · [ ] · P(n)───[▼]┤`；单条正文保持无前缀居中，
/// 合并组各成员首行额外携带自身 `P(n)` 徽标与 `├─` / `└─` 连接符。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoundTodoRow {
    Missing,
    Item {
        text: String,
        status: TodoStatus,
        /// 仅合并组各成员首行携带自身优先级徽标；单条与所有续行为 `None`。
        priority: Option<TodoPriority>,
        grouped: bool,
        /// 位于块左缘 `block_x` 的 3 列树形连接符（`""` / `"├─ "` / `"└─ "` / `"│  "` / `"   "`）。
        branch: &'static str,
        /// 该视觉行是否以硬换行开始（条目首行或源文本 `\n` 之后）；false 表示同一条目的软折行续行。
        hard_break: bool,
        /// 所属绑定条目的下标（单条为 0，聚合组为 `records` 下标）。
        item_index: usize,
        /// 该视觉行在条目首逻辑行内的起始显示列偏移；非首逻辑行（源文本 `\n` 之后）为 None。
        prefix_offset: Option<usize>,
    },
}

impl BoundTodoRow {
    /// 正文起点相对内容块左缘 `block_x` 的列偏移（覆盖 `branch` 与 `priority` 徽标，选区与复制自动排除）。
    pub fn text_offset(&self) -> u16 {
        match self {
            Self::Missing => 0,
            Self::Item {
                branch, priority, ..
            } => {
                let branch_w = if branch.is_empty() {
                    0
                } else {
                    PROMPT_TODO_GROUP_BRANCH_WIDTH
                };
                let badge_w = if priority.is_some() {
                    PROMPT_TODO_PRIORITY_WIDTH
                } else {
                    0
                };
                branch_w.saturating_add(badge_w)
            }
        }
    }
}

/// 底部固定 Todo 栏视觉行集合。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BoundTodoLayout {
    pub rows: Vec<BoundTodoRow>,
}

/// 计算绑定 Todo 在给定内容区宽度下的视觉行布局（单条与聚合组正文均从左缘全宽排布）。
pub fn bound_todo_layout(resolved: &ResolvedTodoBinding, content_width: u16) -> BoundTodoLayout {
    let width = usize::from(content_width);
    let mut rows = Vec::new();
    match resolved {
        ResolvedTodoBinding::Missing => {
            rows.push(BoundTodoRow::Missing);
        }
        ResolvedTodoBinding::Item { record, .. } => {
            let text_w = width
                .saturating_sub(usize::from(PROMPT_TODO_TEXT_OFFSET))
                .max(1);
            for (text, hard_break, prefix_offset) in
                wrap_todo_lines_indented(&record.text, text_w, text_w, PROMPT_TODO_MAX_ITEM_ROWS)
            {
                rows.push(BoundTodoRow::Item {
                    text,
                    status: record.status,
                    priority: None,
                    grouped: false,
                    branch: "",
                    hard_break,
                    item_index: 0,
                    prefix_offset,
                });
            }
        }
        ResolvedTodoBinding::Group { records, .. } => {
            let count = records.len();
            let base_w = width.saturating_sub(usize::from(PROMPT_TODO_TEXT_OFFSET));
            let head_w = base_w
                .saturating_sub(usize::from(PROMPT_TODO_PRIORITY_WIDTH))
                .max(1);
            let child_first_w = base_w
                .saturating_sub(usize::from(
                    PROMPT_TODO_GROUP_BRANCH_WIDTH + PROMPT_TODO_PRIORITY_WIDTH,
                ))
                .max(1);
            let child_cont_w = base_w
                .saturating_sub(usize::from(PROMPT_TODO_GROUP_BRANCH_WIDTH))
                .max(1);
            for (member_idx, record) in records.iter().enumerate() {
                let (first_w, cont_w) = if member_idx == 0 {
                    (head_w, head_w)
                } else {
                    (child_first_w, child_cont_w)
                };
                let lines = wrap_todo_lines_indented(
                    &record.text,
                    first_w,
                    cont_w,
                    PROMPT_TODO_MAX_ITEM_ROWS,
                );
                for (line_idx, (text, hard_break, prefix_offset)) in lines.into_iter().enumerate() {
                    let branch = group_branch_glyph(member_idx, count, line_idx);
                    let priority = (line_idx == 0).then_some(record.priority);
                    rows.push(BoundTodoRow::Item {
                        text,
                        status: record.status,
                        priority,
                        grouped: true,
                        branch,
                        hard_break,
                        item_index: member_idx,
                        prefix_offset,
                    });
                }
            }
        }
    }
    BoundTodoLayout { rows }
}

fn group_branch_glyph(offset: usize, count: usize, line_offset: usize) -> &'static str {
    if line_offset > 0 {
        return if offset + 1 < count { "│  " } else { "   " };
    }
    if offset == 0 {
        ""
    } else if offset + 1 < count {
        "├─ "
    } else {
        "└─ "
    }
}

/// 绑定 Todo 正文的软折行（支持首行与续行使用不同宽度）：折行规则与 [`wrap_clamped_indented`] 一致，
/// 同时标记每行是否起始于硬换行（供拖选取词区分换行与软折行）以及在首逻辑行内的列偏移
/// （供 `<type>:` 前缀跨软折行连续着色，并避免对 `\n` 之后的次行误再匹配）。
fn wrap_todo_lines_indented(
    text: &str,
    first_width: usize,
    cont_width: usize,
    max_rows: usize,
) -> Vec<(String, bool, Option<usize>)> {
    let first_width = first_width.max(1);
    let cont_width = cont_width.max(1);
    let max_rows = max_rows.max(1);
    let line_limit = |idx: usize| if idx == 0 { first_width } else { cont_width };
    let mut lines: Vec<(String, bool, Option<usize>)> = Vec::new();
    for (raw_idx, raw_line) in text.split('\n').enumerate() {
        let mut current = String::new();
        let mut col = 0usize;
        let mut line_col = 0usize;
        let mut start_col = 0usize;
        let mut hard_break = true;
        for ch in raw_line.chars() {
            let cells = ch.width().unwrap_or(0);
            let limit = line_limit(lines.len());
            if col + cells > limit && col > 0 {
                lines.push((
                    std::mem::take(&mut current),
                    hard_break,
                    (raw_idx == 0).then_some(start_col),
                ));
                hard_break = false;
                start_col = line_col;
                col = 0;
            }
            current.push(ch);
            col += cells;
            line_col += cells;
        }
        lines.push((current, hard_break, (raw_idx == 0).then_some(start_col)));
    }
    if lines.is_empty() {
        lines.push((String::new(), true, Some(0)));
    }
    if lines.len() > max_rows {
        lines.truncate(max_rows);
        let last_width = if max_rows <= 1 {
            first_width
        } else {
            cont_width
        };
        if let Some((last, _, _)) = lines.last_mut() {
            *last = truncate_ellipsis(last, last_width);
        }
    }
    lines
}

/// 纯只读多行软折行（不追加编辑器尾部空行），超出 `max_rows` 时末行以 `…` 截断。
pub(crate) fn wrap_clamped_indented(
    text: &str,
    first_width: usize,
    cont_width: usize,
    max_rows: usize,
) -> Vec<String> {
    let first_width = first_width.max(1);
    let cont_width = cont_width.max(1);
    let max_rows = max_rows.max(1);
    let line_limit = |idx: usize| if idx == 0 { first_width } else { cont_width };
    let mut lines = Vec::new();
    for raw_line in text.split('\n') {
        let mut current = String::new();
        let mut col = 0usize;
        for ch in raw_line.chars() {
            let cells = ch.width().unwrap_or(0);
            let limit = line_limit(lines.len());
            if col + cells > limit && col > 0 {
                lines.push(std::mem::take(&mut current));
                col = 0;
            }
            current.push(ch);
            col += cells;
        }
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    if lines.len() > max_rows {
        lines.truncate(max_rows);
        let last_width = if max_rows <= 1 {
            first_width
        } else {
            cont_width
        };
        if let Some(last) = lines.last_mut() {
            *last = truncate_ellipsis(last, last_width);
        }
    }
    lines
}

fn truncate_ellipsis(line: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in line.chars() {
        let cells = ch.width().unwrap_or(0);
        if used + cells > width - 1 {
            break;
        }
        out.push(ch);
        used += cells;
    }
    out.push('…');
    out
}

/// 分割主视图与底部抽屉（无绑定 Todo 时使用）。
pub fn prompt_body_split(panel: Rect, recent_open: bool, recent_count: usize) -> PromptBodySplit {
    prompt_body_split_with_todo(panel, recent_open, recent_count, 0, false)
}

/// 分割主视图、可选 `recent` 抽屉（中下）与可选绑定 Todo 固定栏（最底）。
///
/// 布局顺序自上而下：`main` → `[recent]` → `[bound todo]`；折叠时保留 1 行分割线贴底，
/// 极端矮屏先保证上方至少 2 行，放不下时自动收起底部 Todo 栏。
pub fn prompt_body_split_with_todo(
    panel: Rect,
    recent_open: bool,
    recent_count: usize,
    bound_todo_rows: usize,
    todo_collapsed: bool,
) -> PromptBodySplit {
    let inner = pane_inner_rect(panel);
    let body = prompt_body_rect(inner);
    if body.height == 0 {
        return suppressed_split(body);
    }

    let (body_above_todo, todo_divider, todo_text, todo_scrollbar, todo_visible_rows) =
        if bound_todo_rows > 0 && todo_collapsed && body.height >= 3 {
            let div_y = body.bottom() - 1;
            let divider = Rect::new(body.x, div_y, body.width, 1);
            let above = Rect {
                height: body.height - 1,
                ..body
            };
            (above, Some(divider), None, None, 0)
        } else if bound_todo_rows > 0 && !todo_collapsed && body.height >= 4 {
            let max_todo = (body.height / 2).min(body.height.saturating_sub(2));
            // 1 行顶部分割线 + bound_todo_rows 行条目（底部不额外留空行）。
            let desired = u16::try_from(bound_todo_rows.saturating_add(1)).unwrap_or(u16::MAX);
            let todo_height = desired.min(max_todo);
            if todo_height >= 2 {
                let div_y = body.bottom() - todo_height;
                let divider = Rect::new(body.x, div_y, body.width, 1);
                let content_height = todo_height - 1;
                let content = Rect::new(body.x, div_y + 1, body.width, content_height);
                let scrollbar = right_scrollbar_rect(body, content.y, content.height);
                let text = body_text_rect(content);
                let above = Rect {
                    height: body.height - todo_height,
                    ..body
                };
                (
                    above,
                    Some(divider),
                    Some(text),
                    scrollbar,
                    usize::from(content.height),
                )
            } else {
                (body, None, None, None, 0)
            }
        } else {
            (body, None, None, None, 0)
        };

    let mut split = split_main_and_recent(body_above_todo, recent_open, recent_count);
    split.todo_divider = todo_divider;
    split.todo_text = todo_text;
    split.todo_scrollbar = todo_scrollbar;
    split.todo_visible_rows = todo_visible_rows;
    split
}

fn split_main_and_recent(body: Rect, recent_open: bool, recent_count: usize) -> PromptBodySplit {
    if !recent_open || body.height == 0 {
        return suppressed_split(body);
    }
    let main = body_text_rect(body);
    let max_height = body.height / 2;
    // 与 recent_page_rows 的截断保持一致，避免布局与渲染行数不一致。
    let recent_count = recent_count.min(MAX_RECENT_PAGES);
    let (visible, drawer_height) = if recent_count == 0 {
        (0, 2)
    } else {
        let capacity = usize::from(max_height.saturating_sub(1) / 2);
        if capacity < RECENT_MIN_VISIBLE_ENTRIES {
            return suppressed_split(body);
        }
        let visible = recent_count.max(RECENT_MIN_VISIBLE_ENTRIES).min(capacity);
        (visible, 1 + 2 * visible as u16)
    };
    if drawer_height > max_height {
        return suppressed_split(body);
    }
    let divider_y = body.bottom().saturating_sub(drawer_height);
    let divider = Rect::new(body.x, divider_y, body.width, 1);
    let content = Rect::new(
        body.x,
        divider_y.saturating_add(1),
        body.width,
        drawer_height.saturating_sub(1),
    );
    let scrollbar = right_scrollbar_rect(body, content.y, content.height);
    let recent_text = body_text_rect(content);
    PromptBodySplit {
        main: Rect {
            height: main.height.saturating_sub(drawer_height),
            ..main
        },
        main_scrollbar: right_scrollbar_rect(
            body,
            main.y,
            main.height.saturating_sub(drawer_height),
        ),
        recent_divider: Some(divider),
        recent_text: Some(recent_text),
        recent_scrollbar: scrollbar,
        visible_entries: visible,
        todo_divider: None,
        todo_text: None,
        todo_scrollbar: None,
        todo_visible_rows: 0,
    }
}

/// 右缘 1 列滚动条矩形；正文区宽度不足 2 列时返回 None（避免零宽 `right() - 1` 下溢）。
fn right_scrollbar_rect(body: Rect, y: u16, height: u16) -> Option<Rect> {
    (body.width >= 2).then(|| Rect::new(body.right().saturating_sub(1), y, 1, height))
}

/// 抽屉收起或空间不足时的分割结果：主视图占满内容区。
fn suppressed_split(body: Rect) -> PromptBodySplit {
    let main = body_text_rect(body);
    PromptBodySplit {
        main,
        main_scrollbar: right_scrollbar_rect(body, main.y, main.height),
        recent_divider: None,
        recent_text: None,
        recent_scrollbar: None,
        visible_entries: 0,
        todo_divider: None,
        todo_text: None,
        todo_scrollbar: None,
        todo_visible_rows: 0,
    }
}

/// 内容区扣除顶部表头后的文本/滚动条区域；
/// 高度不足时表头隐藏、退回全部内容区。
pub fn prompt_body_rect(inner: Rect) -> Rect {
    if inner.height > PROMPT_HEADER_HEIGHT {
        Rect {
            y: inner.y.saturating_add(PROMPT_HEADER_HEIGHT),
            height: inner.height - PROMPT_HEADER_HEIGHT,
            ..inner
        }
    } else {
        inner
    }
}

/// 内容区扣除右侧滚动条槽后的可绘制区域（宽 < 2 时不预留）。
pub fn body_text_rect(body: Rect) -> Rect {
    if body.width >= 2 {
        Rect {
            width: body.width - 1,
            ..body
        }
    } else {
        body
    }
}

#[cfg(test)]
mod tests;
