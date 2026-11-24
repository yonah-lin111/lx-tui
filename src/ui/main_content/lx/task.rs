//! lx 页后台任务面板：**替换输入框容器的组件**。
//!
//! 它不是一个独立页面——`pane.lx.task` 有值时，`lx.rs::layout` 把输入框矩形的高度
//! 换成「tab 行 + 列表行」，`build_chat` 在这个矩形里画面板而不是画输入框。
//! 因此：
//!
//! - 上方**消息列表照旧**：置顶行、滚动条、聊天栏全部走原本的 `history` 路径；
//! - 面板只占输入框那一块，不覆盖整个 pane；
//! - 键位提示绘制在**面板下方、窗格底边框上方**的底行（与 `status.rs` 共用 `bottom_bar`），
//!   面板打开期间不显示模型名 / 用量 / 进程计数，窗格底边框保持纯净。
//!
//! ```text
//! ╭─ lx-[Native Agent] ─────────────────────── ws:…command-plan-tools ─╮
//! │ 我是 Claude，一个由 Anthropic 开发的 AI 助手…                        │
//! │ Build · deepseek-v4.1 · 2.1s · 50.3 tok/s                          │
//! │                                                                     │
//! │ ─────────────────────────────────────────────────────────────────── │
//! │ Processes · Agents                                            esc   │
//! │ ❯ while read -r line              /workspace/web        running 32s │
//! │ [select ↑↓]  [stop ^d]  [tabs ←→]  [close esc]                      │
//! ╰─────────────────────────────────────────────────────────────────────╯
//! ```
//!
//! 列表封顶 [`LIST_MAX`] 行，与 opencode composer 的 `maxHeight={5}` 同值；
//! 不额外加 padding / gap 空行——那是 Web 布局的呼吸感，在字符终端里会白吃对话空间。

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::{AgentFilter, TaskPage, TaskTab};
use crate::ui::{style, text};

/// 面板顶部边框占用的行数。
///
/// 一条横线把面板与上方消息列表分开——这条线**属于面板内部**（画在 `lay.input`
/// 矩形之内），不是第二个窗格边框，所以不会重演早期「双重边框」那个 bug。
pub(super) const TOP_BORDER: u16 = 1;
/// tab 行占用的行数（顶边框之下）。
pub(super) const TAB_ROW: u16 = 1;
/// BTW / Agents 列表的搜索行占一行。
pub(super) const SEARCH_ROW: u16 = 1;
/// 相邻键位提示之间的空档（列）。
const HINT_GAP: usize = 2;
/// item 列表最多显示的行数。
///
/// 比 opencode 的 `maxHeight={5}` 再高一档：5 行在 24 行窗格里信息量偏少，
/// 而列表区高度固定，多一点列表不会让布局跳动。
pub(crate) const LIST_MAX: usize = 6;
/// 带搜索行的列表（BTW / Agents）可见 5 行。
pub(crate) const LIST_MAX_SEARCH: usize = LIST_MAX - 1;
/// 行首高亮标记占位列数（`❯ ` 或两个空格）。
const MARKER_COLS: u16 = 2;
/// 行内各段之间的最小空档（列）。
const GAP: u16 = 2;
/// 命令段至少保留的列数：比这更窄就只剩几个字母，没有识别价值。
const COMMAND_MIN: u16 = 10;
/// 显示 cwd 所需的最小文字区宽度：再窄就整段丢弃 cwd。
const CWD_MIN_ROOM: u16 = 30;

/// item 列表高度（占原输入框那一段）：顶边框 + tab 行 + [`LIST_MAX`] 行。
///
/// **固定高度**，不随条目数变化：打开/关闭面板时上方输出容器不会被挤动一下；
/// 空态也能占满这块区域，占位提示不会孤零零吊在顶上。
pub(super) fn list_height() -> u16 {
    u16::try_from(LIST_MAX)
        .unwrap_or(LIST_MAX as u16)
        .saturating_add(TAB_ROW)
        .saturating_add(TOP_BORDER)
}

/// 后台面板高度：列表态固定 8 行；编辑态只剩 composer（3..=5 行）。
pub(super) fn task_panel_height(lx: &crate::app::state::Lx) -> u16 {
    if lx.btw_editing() {
        return composer_height(lx.btw.active_composer());
    }
    if lx.agents_editing() {
        return composer_height(
            lx.agent_edit_id()
                .and_then(|agent_id| lx.agents.composer(agent_id))
                .map(|composer| composer.editor()),
        );
    }
    list_height()
}

/// composer 高度：正文可见行 1..=3 + 上下两条边框。
fn composer_height(editor: Option<&crate::app::state::Lx>) -> u16 {
    let rows = editor
        .map(|editor| editor.visual_rows().len())
        .unwrap_or(1)
        .clamp(1, usize::from(btw::COMPOSER_MAX_ROWS));
    u16::try_from(rows).unwrap_or(1).saturating_add(2)
}

/// 搜索行矩形（tab 行下方一行）；仅 BTW / Agents 使用。
pub(crate) fn search_rect(rect: Rect) -> Rect {
    Rect::new(
        rect.x,
        rect.y.saturating_add(TOP_BORDER + TAB_ROW),
        rect.width,
        SEARCH_ROW.min(rect.height.saturating_sub(TOP_BORDER + TAB_ROW)),
    )
}

/// 列表正文矩形：Processes / External 为 6 行；BTW / Agents 扣掉搜索行后为 5 行。
pub(super) fn list_rows_rect(rect: Rect, tab: TaskTab) -> Rect {
    let has_search = matches!(tab, TaskTab::Agents | TaskTab::Btw);
    let search = if has_search { SEARCH_ROW } else { 0 };
    let rows = if has_search {
        LIST_MAX_SEARCH
    } else {
        LIST_MAX
    };
    let y = rect
        .y
        .saturating_add(TOP_BORDER + TAB_ROW + search)
        .min(rect.bottom());
    let height = u16::try_from(rows)
        .unwrap_or(u16::MAX)
        .min(rect.bottom().saturating_sub(y));
    Rect::new(rect.x, y, rect.width, height)
}

/// 绘制搜索行：`> ` 前缀 + 单行输入视口；返回硬件光标位置。
pub(super) fn draw_search_row(
    grid: &mut super::grid::Grid,
    rect: Rect,
    input: &crate::app::overlay::TextInput,
    placeholder: &str,
    focused: bool,
) -> Option<(u16, u16)> {
    if rect.width == 0 || rect.height == 0 {
        return None;
    }
    let mut x = rect.x;
    grid.put(x, rect.y, text::INPUT_PREFIX_ICON, style::accent());
    x = x.saturating_add(u16::try_from(text::INPUT_PREFIX_ICON.width()).unwrap_or(0));
    grid.put(x, rect.y, " ", style::text());
    x = x.saturating_add(1);
    // 文本起点与循环末尾的 `x` 分开保存：`cursor_col` 是相对文本起点的偏移，
    // 不是相对写完后末尾的偏移。
    let text_x = x;
    let width = usize::from(rect.right().saturating_sub(x));
    let view = crate::ui::widgets::input::view(input.text(), input.cursor(), width);
    if input.text().is_empty() {
        grid.put_clipped(
            x,
            rect.y,
            placeholder,
            style::muted(),
            rect.right().saturating_sub(x),
        );
    } else {
        for span in crate::ui::widgets::input::build_styled_spans(
            view.visible,
            view.start_char,
            input.selection(),
        ) {
            grid.put_clipped(
                x,
                rect.y,
                span.content.as_ref(),
                span.style,
                rect.right().saturating_sub(x),
            );
            x = x
                .saturating_add(u16::try_from(span.content.width()).unwrap_or(0))
                .min(rect.right());
        }
    }
    // 与 `input::draw` 一致返回 `(row, col)`；列以文本起点为基准，不能叠到末尾。
    focused.then(|| {
        (
            rect.y,
            text_x
                .saturating_add(view.cursor_col)
                .min(rect.right().saturating_sub(1)),
        )
    })
}

/// 输出容器**正文宽度**：常驻预留最右 1 列作滚动条槽。
///
/// 与 prompt 编辑器同一规则（"文本区固定预留最右 1 列作滚动条槽，滚动条出现/消失
/// 不改变换行"）：日志按列硬切，槽位若按需出现/消失，溢出那一刻整块日志会横向
/// 抖一格。宽度不足 2 列时不预留（留也无处画）。
pub(super) fn output_content_width(rect: Rect) -> u16 {
    if rect.width >= 2 {
        rect.width - 1
    } else {
        rect.width
    }
}

/// 输出容器里可供输出正文使用的行数；键位翻页钳制用。
pub(super) fn output_rows(rect: Rect) -> usize {
    usize::from(rect.height)
}

/// **输出容器**：占用原消息列表位置，显示高亮任务的输出。
///
/// 刻意**不画任何边框/横线**（用户要求移除此前的顶边栏与分隔行）：第一行直接是
/// 日志正文，与下方 item 列表之间由列表自己的顶边框分界。最右一列**常驻**滚动条槽，
/// 内容溢出时只画 thumb `▐`（与 prompt / 历史区同一套滚动条组件）。
pub(super) fn draw_output_container(grid: &mut super::grid::Grid, rect: Rect, page: &TaskPage) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let width = output_content_width(rect);
    let body = Rect::new(rect.x, rect.y, width, rect.height);
    let visible = usize::from(body.height);
    draw_output_rows(grid, body, page, page.output_scroll);
    // 滚动条：贴输出容器最右一列，只在内容溢出时画 thumb。
    //
    // 组件只操作 ratatui `Buffer`，而 lx 页画在自己的 `Grid` 上：这里按同一份
    // 几何（`scrollbar::layout`）把 thumb 写进网格，符号与样式和组件保持一致。
    if let Some(slot) = output_scrollbar_rect(rect)
        && let Some(bar) = crate::ui::widgets::scrollbar::layout(
            slot,
            page.output.len(),
            visible,
            page.output_scroll,
        )
    {
        for y in bar.thumb.y..bar.thumb.bottom() {
            grid.put_char(bar.thumb.x, y, THUMB_CHAR, style::text());
        }
    }
}

/// 把输出容器的正文（不含右侧滚动条列）从 `start` 行起画进 `body` 区域。
///
/// 正常绘制（[`draw_output_container`]）与跨屏选区取词（`selection::copy_text`）共用，
/// 保证宽字符裁剪与空态占位同源，且绝不把滚动条画进取词网格。
pub(super) fn draw_output_rows(
    grid: &mut super::grid::Grid,
    body: Rect,
    page: &TaskPage,
    start: usize,
) {
    if body.width == 0 || body.height == 0 {
        return;
    }
    let visible = usize::from(body.height);
    if page.output.is_empty() {
        if start == 0 {
            draw_placeholder(grid, body, text::LX_TASK_OUTPUT_EMPTY);
        }
        return;
    }
    let clamped = start.min(page.output.len());
    for (offset, line) in page.output.iter().skip(clamped).take(visible).enumerate() {
        let y = body.y + u16::try_from(offset).unwrap_or(0);
        let text_line = clip(line, body.width);
        put_grid(
            grid,
            body.x,
            y,
            &text_line,
            style::agent_step_detail(),
            body.right(),
        );
    }
}

/// 滚动条 thumb 字形（与 `ui::widgets::scrollbar` 同款：只画 thumb、不画轨道）。
const THUMB_CHAR: char = '▐';

/// 输出容器的滚动条槽矩形（最右一列）；宽度不足时 None。
pub(super) fn output_scrollbar_rect(rect: Rect) -> Option<Rect> {
    (rect.width >= 2 && rect.height > 0)
        .then(|| Rect::new(rect.right() - 1, rect.y, 1, rect.height))
}

/// 输出容器的滚动条几何（命中用）：内容溢出时才有。
pub(crate) fn output_scrollbar(
    rect: Rect,
    page: &TaskPage,
) -> Option<crate::ui::widgets::scrollbar::ScrollbarLayout> {
    crate::ui::widgets::scrollbar::layout(
        output_scrollbar_rect(rect)?,
        page.output.len(),
        usize::from(rect.height),
        page.output_scroll,
    )
}

/// **item 列表**：仍在原输入框位置（顶边框 → tab 行 → 任务行）。
pub(super) fn draw_list(
    grid: &mut super::grid::Grid,
    rect: Rect,
    page: &TaskPage,
    lx: &crate::app::state::Lx,
    focused: bool,
) -> Option<(u16, u16)> {
    let agents = &lx.agents;
    if rect.width == 0 || rect.height < TOP_BORDER + TAB_ROW {
        return None;
    }
    // 编辑态：面板矩形已经收缩成 composer 高度，只画输入框本身。
    if page.tab == TaskTab::Btw && lx.btw.editing {
        return btw::draw_edit(grid, rect, lx, focused);
    }
    if page.tab == TaskTab::Agents && page.agent_edit.is_some() {
        return agents::draw_edit(grid, rect, lx, focused);
    }
    // 顶边框：一条横线把列表与上方内容分开。
    grid.put_clipped(
        rect.x,
        rect.y,
        &"─".repeat(usize::from(rect.width)),
        style::border_title(),
        rect.width,
    );

    // tab 行：当前 tab 用与顶部 tab 栏同一套激活样式。
    let tab_y = rect.y.saturating_add(TOP_BORDER);
    let available_tabs = TaskTab::tabs_for(lx.entry);
    let (tabs, close) = tab_row_rects_for(rect, lx.entry);
    for (index, tab) in available_tabs.iter().enumerate() {
        if index > 0 {
            let sep_w = u16::try_from(text::LX_TASK_TAB_SEP.width()).unwrap_or(0);
            let sep_x = tabs
                .get(index)
                .map_or(rect.x, |(_, x, _)| x.saturating_sub(sep_w));
            put_grid(
                grid,
                sep_x,
                tab_y,
                text::LX_TASK_TAB_SEP,
                style::muted(),
                rect.right(),
            );
        }
        let Some((_, x, _)) = tabs.get(index) else {
            continue;
        };
        let tab_style = if *tab == page.tab {
            style::selected_item()
        } else {
            style::muted()
        };
        put_grid(grid, *x, tab_y, tab.label(), tab_style, rect.right());
    }
    if let Some(close) = close {
        put_grid(
            grid,
            close.x,
            close.y,
            &text::LX_TASK_CLOSE.label(),
            style::muted(),
            rect.right(),
        );
    }
    if page.tab == TaskTab::Agents {
        draw_filter_pills(grid, rect, page, lx.entry);
    }

    let mut cursor = None;
    if matches!(page.tab, TaskTab::Agents | TaskTab::Btw) {
        let search = search_rect(rect);
        let (input, placeholder) = match page.tab {
            TaskTab::Agents => (&page.agents_search, text::LX_TASK_AGENTS_SEARCH_PLACEHOLDER),
            TaskTab::Btw => (&lx.btw.search, text::LX_BTW_SEARCH_PLACEHOLDER),
            TaskTab::Processes | TaskTab::External => unreachable!(),
        };
        cursor = draw_search_row(grid, search, input, placeholder, focused);
    }

    let rows = list_rows_rect(rect, page.tab);
    if rows.height == 0 {
        return cursor;
    }
    let bar = list_scrollbar(rect, lx);
    let content = match bar.as_ref() {
        Some(_) => Rect::new(rows.x, rows.y, rows.width.saturating_sub(1), rows.height),
        None => rows,
    };
    match page.tab {
        TaskTab::Processes => draw_processes(grid, content, page),
        TaskTab::Agents => agents::draw_list(grid, content, page, agents),
        TaskTab::External => external::draw_list(
            grid,
            content,
            page,
            &lx.external_agents,
            lx.chat.loading_frame,
        ),
        TaskTab::Btw => btw::draw_qa_list(grid, content, lx),
    }
    if let Some(bar) = bar {
        for y in bar.thumb.y..bar.thumb.bottom() {
            grid.put_char(bar.thumb.x, y, THUMB_CHAR, style::text());
        }
    }
    cursor
}

/// item 列表正文区域（顶边框 + tab 行之下）。
/// item 列表的滚动条槽矩形（最右一列）；宽度不足时 None。
pub(super) fn list_scrollbar_rect(rect: Rect, tab: TaskTab) -> Option<Rect> {
    let list = list_rows_rect(rect, tab);
    (list.width >= 2 && list.height > 0)
        .then(|| Rect::new(list.right() - 1, list.y, 1, list.height))
}

/// item 列表的条目总数、可见行数与视口起始偏移。
pub(crate) fn list_metrics(rect: Rect, lx: &crate::app::state::Lx) -> (usize, usize, usize) {
    let Some(page) = lx.task.as_ref() else {
        return (0, 0, 0);
    };
    let list = list_rows_rect(rect, page.tab);
    let visible = usize::from(list.height);
    match page.tab {
        TaskTab::Processes => {
            let total = page.processes.len();
            let start = window_start(page, visible);
            (total, visible, start)
        }
        TaskTab::Agents => {
            let total = lx
                .agents
                .visible_indices(page.agent_filter, page.agents_search.text())
                .len();
            let start = agents::window_start(page, &lx.agents, visible);
            (total, visible, start)
        }
        TaskTab::External => {
            let total = lx.external_agents.runs.len();
            let start = window_start_at(&page.external_window, total, visible);
            (total, visible, start)
        }
        TaskTab::Btw => {
            let total = lx.btw.filtered_qa_indices().len();
            let start = window_start_at(&lx.btw.qa_window, total, visible);
            (total, visible, start)
        }
    }
}

/// item 列表的滚动条几何（命中与绘制用）：内容溢出时才有。
pub(crate) fn list_scrollbar(
    rect: Rect,
    lx: &crate::app::state::Lx,
) -> Option<crate::ui::widgets::scrollbar::ScrollbarLayout> {
    // 编辑态只画 composer，列表滚动条既不可见也不应参与命中/拖拽。
    if lx.btw_editing() || lx.agents_editing() {
        return None;
    }
    let page = lx.task.as_ref()?;
    let slot = list_scrollbar_rect(rect, page.tab)?;
    let (total, visible, start) = list_metrics(rect, lx);
    crate::ui::widgets::scrollbar::layout(slot, total, visible, start)
}

/// Agents 详情区：有高亮项时画子 agent 消息流，否则回退到进程输出容器。
pub(super) fn draw_agents_detail(
    grid: &mut super::grid::Grid,
    rect: Rect,
    lx: &crate::app::state::Lx,
    cache: &mut crate::ui::PaneCache,
) {
    let Some(page) = lx.task.as_ref() else {
        return;
    };
    match page
        .detail_agent_index(&lx.agents)
        .and_then(|index| lx.agents.runs.get(index))
    {
        Some(run) => {
            let _ = agents::draw_detail(grid, rect, run, run.scroll, lx.chat.loading_frame, cache);
        }
        None => {
            if rect.width > 0 && rect.height > 0 {
                draw_placeholder(grid, rect, text::LX_TASK_AGENTS_EMPTY);
            }
        }
    }
}

/// 底部提示行（位于面板下方、窗格底边框上方，与 `status.rs` 共用 `bottom_bar`）。
///
/// 放不下时整项从尾部丢弃，不显示半截键位。
pub(super) fn draw_footer(
    buf: &mut Buffer,
    bar: Rect,
    page: &TaskPage,
    lx: &crate::app::state::Lx,
) {
    if bar.width == 0 || bar.height == 0 {
        return;
    }
    let y = bar.y;
    let left = bar.x;
    let right = bar.right();
    // 按项拼接：窄窗格里**整项丢弃**（从右往左），绝不把 `[back esc]` 截成半截。
    let hints: &[text::Hint] = match page.tab {
        TaskTab::Processes => &text::LX_TASK_HINTS_PROCESSES,
        TaskTab::Agents if page.agent_edit.is_some() => &text::LX_TASK_HINTS_AGENTS_EDIT,
        TaskTab::Agents => &text::LX_TASK_HINTS_AGENTS,
        TaskTab::External => &text::LX_TASK_HINTS_EXTERNAL_ITEMS,
        TaskTab::Btw if lx.btw.editing => &text::LX_BTW_HINTS_EDIT,
        TaskTab::Btw => &text::LX_BTW_HINTS_LIST,
    };
    let room = usize::from(right.saturating_sub(left));
    let mut rendered = String::new();
    for hint in hints {
        let label = hint.label();
        let sep = if rendered.is_empty() { 0 } else { HINT_GAP };
        if rendered.width() + sep + label.width() > room {
            break;
        }
        if sep > 0 {
            rendered.push_str(&" ".repeat(sep));
        }
        rendered.push_str(&label);
    }
    for x in left..right {
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.reset();
            cell.set_char(' ');
            cell.set_style(Style::default());
        }
    }
    if rendered.is_empty() {
        return;
    }
    let width = u16::try_from(rendered.width()).unwrap_or(0);
    put_buf(
        buf,
        left,
        y,
        &rendered,
        style::muted(),
        left.saturating_add(width),
    );
}

/// 面板上的可点击目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskHit {
    /// 左上角的某个 tab（索引 `TaskTab::ALL`）。
    Tab(usize),
    /// 右上角的 `[esc]`：关闭面板。
    Close,
    /// BTW 页签的某个主 QA（`lx.btw.qa` 的真实下标）。
    Qa(usize),
    /// Agents 页签的某个子 agent 条目（`agents.runs` 的真实下标）。
    Agent(usize),
    /// External 页签的某个外部 agent 条目（`external_agents.runs` 的真实下标）。
    External(usize),
    /// Agents 页签的状态筛选胶囊。
    AgentFilter(AgentFilter),
    /// 搜索行：按下后按列定位文本光标。
    Search,
}

#[cfg(test)]
fn tab_row_rects(rect: Rect) -> (Vec<(usize, u16, u16)>, Option<Rect>) {
    tab_row_rects_for(rect, crate::app::state::LxEntry::Native)
}

/// 给定面板矩形、入口模式与坐标，命中顶部 tab 行对应的 [`TaskTab`]；未命中返回 None。
pub(crate) fn tab_at(
    rect: Rect,
    entry: crate::app::state::LxEntry,
    column: u16,
    row: u16,
) -> Option<TaskTab> {
    if rect.width == 0 || rect.height < TOP_BORDER + TAB_ROW {
        return None;
    }
    let (tabs, _) = tab_row_rects_for(rect, entry);
    let tab_y = rect.y.saturating_add(TOP_BORDER);
    let (index, _, _) = tabs.iter().find(|(_, x, width)| {
        let right = x.saturating_add(*width);
        row == tab_y && column >= *x && column < right
    })?;
    TaskTab::tabs_for(entry).get(*index).copied()
}

/// tab 行各段几何：`(tab 索引/标签的起始列, 宽度)` + `[esc]` 矩形。
///
/// 渲染与命中共用同一份计算，避免"画在这、点在那"。
fn tab_row_rects_for(
    rect: Rect,
    entry: crate::app::state::LxEntry,
) -> (Vec<(usize, u16, u16)>, Option<Rect>) {
    let tab_y = rect.y.saturating_add(TOP_BORDER);
    let available = TaskTab::tabs_for(entry);
    let mut x = rect.x;
    let mut tabs = Vec::with_capacity(available.len());
    for (index, tab) in available.iter().enumerate() {
        if index > 0 {
            let sep_w = u16::try_from(text::LX_TASK_TAB_SEP.width()).unwrap_or(0);
            x = x.saturating_add(sep_w);
        }
        let label_w = u16::try_from(tab.label().width()).unwrap_or(0);
        tabs.push((index, x, label_w));
        x = x.saturating_add(label_w);
    }
    let close_label = text::LX_TASK_CLOSE.label();
    let esc_w = u16::try_from(close_label.width()).unwrap_or(0);
    let esc_x = rect.right().saturating_sub(esc_w);
    let close = (esc_x > x).then(|| Rect::new(esc_x, tab_y, esc_w, 1));
    (tabs, close)
}

/// tab 行右侧筛选胶囊几何：`(筛选器, 起始列, 宽度)`。
///
/// 从右向左排布（紧邻 `[close esc]`），空间不足时整体不画也不命中。
#[cfg(test)]
fn filter_row_rects(rect: Rect, page: &TaskPage) -> Vec<(AgentFilter, u16, u16)> {
    filter_row_rects_for(rect, page, crate::app::state::LxEntry::Native)
}

fn filter_row_rects_for(
    rect: Rect,
    page: &TaskPage,
    entry: crate::app::state::LxEntry,
) -> Vec<(AgentFilter, u16, u16)> {
    if page.tab != TaskTab::Agents {
        return Vec::new();
    }
    let (tabs, close) = tab_row_rects_for(rect, entry);
    let Some((_, last_x, last_w)) = tabs.last().copied() else {
        return Vec::new();
    };
    let tabs_end = last_x.saturating_add(last_w);
    let right = close.map_or(rect.right(), |close| close.x.saturating_sub(GAP));
    let sep_w = u16::try_from(text::LX_TASK_TAB_SEP.width()).unwrap_or(0);
    let labels: Vec<(AgentFilter, u16)> = AgentFilter::ALL
        .iter()
        .map(|filter| {
            (
                *filter,
                u16::try_from(filter.label().width()).unwrap_or(u16::MAX),
            )
        })
        .collect();
    let total = labels
        .iter()
        .map(|(_, width)| *width)
        .sum::<u16>()
        .saturating_add(sep_w.saturating_mul(labels.len().saturating_sub(1) as u16));
    if right < total {
        return Vec::new();
    }
    let start = right - total;
    if start <= tabs_end.saturating_add(GAP) {
        return Vec::new();
    }
    let mut x = start;
    let mut rects = Vec::with_capacity(labels.len());
    for (index, (filter, width)) in labels.into_iter().enumerate() {
        if index > 0 {
            x = x.saturating_add(sep_w);
        }
        rects.push((filter, x, width));
        x = x.saturating_add(width);
    }
    rects
}

/// 绘制 `all · active · done` 筛选胶囊。
fn draw_filter_pills(
    grid: &mut super::grid::Grid,
    rect: Rect,
    page: &TaskPage,
    entry: crate::app::state::LxEntry,
) {
    let y = rect.y.saturating_add(TOP_BORDER);
    let sep_w = u16::try_from(text::LX_TASK_TAB_SEP.width()).unwrap_or(0);
    for (index, (filter, x, width)) in filter_row_rects_for(rect, page, entry)
        .into_iter()
        .enumerate()
    {
        if index > 0 {
            put_grid(
                grid,
                x.saturating_sub(sep_w),
                y,
                text::LX_TASK_TAB_SEP,
                style::muted(),
                x,
            );
        }
        let pill_style = if filter == page.agent_filter {
            style::text().add_modifier(Modifier::BOLD)
        } else {
            style::muted()
        };
        put_grid(grid, x, y, filter.label(), pill_style, x + width);
    }
}

/// 面板点击命中：**item 列表**的 tab 行与右端 `[close esc]`；点在别处返回 None。
///
/// 输出容器不再有边框与自己的 `[close esc]`（用户要求移除多余横线），因此那一侧
/// 没有可点区域；`esc` 键仍可关闭面板。
pub(crate) fn hit(
    rect: Rect,
    lx: &crate::app::state::Lx,
    column: u16,
    row: u16,
) -> Option<TaskHit> {
    let page = lx.task.as_ref()?;
    if rect.width == 0 || rect.height < TOP_BORDER + TAB_ROW {
        return None;
    }
    // 编辑态隐藏 tab / 搜索 / 列表，只允许输入框自身的命中。
    if (page.tab == TaskTab::Btw && lx.btw.editing)
        || (page.tab == TaskTab::Agents && page.agent_edit.is_some())
    {
        return None;
    }
    let (_, close) = tab_row_rects_for(rect, lx.entry);
    if let Some(close) = close
        && close.contains((column, row).into())
    {
        return Some(TaskHit::Close);
    }
    let tab_y = rect.y.saturating_add(TOP_BORDER);
    if let Some(tab) = tab_at(rect, lx.entry, column, row)
        && let Some(index) = TaskTab::tabs_for(lx.entry).iter().position(|t| *t == tab)
    {
        return Some(TaskHit::Tab(index));
    }
    if page.tab == TaskTab::Agents
        && let Some((filter, _, _)) = filter_row_rects_for(rect, page, lx.entry)
            .into_iter()
            .find(|(_, x, width)| row == tab_y && column >= *x && column < x.saturating_add(*width))
    {
        return Some(TaskHit::AgentFilter(filter));
    }
    if matches!(page.tab, TaskTab::Agents | TaskTab::Btw) {
        let search = search_rect(rect);
        if search.contains((column, row).into()) {
            return Some(TaskHit::Search);
        }
    }
    let rows = list_rows_rect(rect, page.tab);
    if !rows.contains((column, row).into()) || column < rect.x || column >= rect.right() {
        return None;
    }
    // 排除右侧滚动条所在列：点击滚动条不能误触条目选中。
    if let Some(bar) = list_scrollbar(rect, lx)
        && column >= bar.track.x
    {
        return None;
    }
    let visible = usize::from(rows.height);
    let offset = usize::from(row.saturating_sub(rows.y));
    match page.tab {
        TaskTab::Agents => {
            let start = agents::window_start(page, &lx.agents, visible);
            lx.agents
                .visible_indices(page.agent_filter, page.agents_search.text())
                .get(start.saturating_add(offset))
                .copied()
                .map(TaskHit::Agent)
        }
        TaskTab::Btw => {
            let start = window_start_at(
                &lx.btw.qa_window,
                lx.btw.filtered_qa_indices().len(),
                visible,
            );
            lx.btw
                .filtered_qa_indices()
                .get(start.saturating_add(offset))
                .copied()
                .map(TaskHit::Qa)
        }
        TaskTab::External => {
            external::row_at(rows, page, &lx.external_agents, column, row).map(TaskHit::External)
        }
        TaskTab::Processes => None,
    }
}

/// 进程列表：每行 `❯ 命令 · cwd · running 12s`，行尾右对齐时长。
///
/// 宽度分配按优先级：命令先占、cwd 次之、时长最后——窄窗格里先牺牲 cwd，
/// 再硬切命令，时长始终可见（它回答"这个进程是不是刚起的"）。
fn draw_processes(grid: &mut super::grid::Grid, list: Rect, page: &TaskPage) {
    if page.processes.is_empty() {
        draw_placeholder(grid, list, text::LX_TASK_PROCESSES_EMPTY);
        return;
    }
    let visible = usize::from(list.height);
    let start = window_start(page, visible);
    for (offset, process) in page.processes.iter().skip(start).take(visible).enumerate() {
        let index = start + offset;
        let y = list.y + u16::try_from(offset).unwrap_or(0);
        let selected = index == page.window.active;
        if selected {
            put_grid(
                grid,
                list.x,
                y,
                text::AGENT_SELECTED_MARKER,
                style::accent(),
                list.right(),
            );
        }
        let row_x = list.x.saturating_add(MARKER_COLS);
        let row_w = list.width.saturating_sub(MARKER_COLS);
        if row_w == 0 {
            continue;
        }
        let age = format!(
            "{}{}",
            text::LX_TASK_AGE_PREFIX,
            process.age_label(page.now_ms)
        );
        let age_w = u16::try_from(age.width()).unwrap_or(u16::MAX);
        let show_age = age_w <= row_w;
        let text_w = row_w.saturating_sub(if show_age {
            age_w.saturating_add(GAP)
        } else {
            0
        });
        let row_style = if selected {
            style::text()
        } else {
            style::muted()
        };
        // 命令段与 cwd 段共享 `text_w`：命令是识别进程的依据，必须留足；
        // 余量不够看清命令时整段丢弃 cwd（窄窗格里 cwd 最不重要）。
        let cwd_w = if text_w >= CWD_MIN_ROOM {
            (text_w.saturating_sub(GAP) / 2).min(text_w.saturating_sub(COMMAND_MIN))
        } else {
            0
        };
        let command_w = text_w.saturating_sub(if cwd_w > 0 {
            cwd_w.saturating_add(GAP)
        } else {
            0
        });
        // 命令列固定宽度、cwd 从命令列的固定偏移起——各行 cwd 左缘对齐成列，
        // 扫一眼就能对比不同进程的工作目录。
        let command = clip(&process.command, command_w);
        put_grid(grid, row_x, y, &command, row_style, row_x + command_w);
        if cwd_w > 0 {
            let cwd = clip(&process.cwd, cwd_w);
            put_grid(
                grid,
                row_x.saturating_add(command_w).saturating_add(GAP),
                y,
                &cwd,
                style::muted(),
                row_x + text_w,
            );
        }
        if show_age {
            put_grid(
                grid,
                list.right().saturating_sub(age_w),
                y,
                &age,
                style::muted(),
                list.right(),
            );
        }
    }
}

/// 空态/占位提示：水平居中、垂直取首行（与列表同一起点，视线不跳）。
pub(super) fn draw_placeholder(grid: &mut super::grid::Grid, list: Rect, label: &str) {
    let width = u16::try_from(label.width()).unwrap_or(u16::MAX);
    let x = list.x + list.width.saturating_sub(width) / 2;
    put_grid(grid, x, list.y, label, style::muted(), list.right());
}

/// 列表窗口起点：高亮在视口内时不动，否则贴边滚动（与 `PanelWindow` 同口径）。
///
/// 显式视口（滚轮）优先；否则以高亮为准做最小滚动。
fn window_start(page: &TaskPage, visible: usize) -> usize {
    window_start_at(&page.window, page.processes.len(), visible)
}

/// 给定窗口状态与条目数求视口起点；BTW 的 `qa_window` 与进程/Agents 共用。
pub(super) fn window_start_at(
    window: &crate::app::state::PanelWindow,
    len: usize,
    visible: usize,
) -> usize {
    if visible == 0 || len <= visible {
        return 0;
    }
    if let Some(start) = window.viewport {
        return start.min(len.saturating_sub(visible));
    }
    let active = window.active.min(len - 1);
    active.saturating_sub(visible - 1).min(len - visible)
}

/// 逐字符写入网格并裁剪到 `limit` 列；返回写入结束后的下一列。
fn put_grid(
    grid: &mut super::grid::Grid,
    x: u16,
    y: u16,
    content: &str,
    style: Style,
    limit: u16,
) -> u16 {
    let width = limit.saturating_sub(x);
    grid.put_clipped(x, y, content, style, width);
    x.saturating_add(u16::try_from(content.width()).unwrap_or(0))
        .min(limit)
}

/// 逐字符写入缓冲区并裁剪到 `limit` 列；返回写入结束后的下一列。
fn put_buf(buf: &mut Buffer, x: u16, y: u16, content: &str, style: Style, limit: u16) -> u16 {
    let mut cx = x;
    for ch in content.chars() {
        let width = ch.width().unwrap_or(0) as u16;
        if width == 0 {
            continue;
        }
        if cx.saturating_add(width) > limit {
            break;
        }
        if let Some(cell) = buf.cell_mut((cx, y)) {
            cell.reset();
            cell.set_char(ch);
            cell.set_style(style);
            cell.set_diff_option(CellDiffOption::None);
        }
        for offset in 1..width {
            if let Some(cell) = buf.cell_mut((cx.saturating_add(offset), y)) {
                cell.reset();
                // 写空格而不是网格私有的 `CONTINUATION`（`'\0'`），并标 Skip 防止 diff 擦掉宽字符右半格。
                cell.set_char(' ');
                cell.set_style(style);
                cell.set_diff_option(CellDiffOption::Skip);
            }
        }
        cx = cx.saturating_add(width);
    }
    cx
}

/// 按显示宽度硬切（无省略号；宽字符不半写）。
fn clip(value: &str, max: u16) -> String {
    if max == 0 {
        return String::new();
    }
    if u16::try_from(value.width()).unwrap_or(u16::MAX) <= max {
        return value.to_string();
    }
    let mut out = String::new();
    let mut width = 0u16;
    for ch in value.chars() {
        let cell = ch.width().unwrap_or(0) as u16;
        if width.saturating_add(cell) > max {
            break;
        }
        out.push(ch);
        width = width.saturating_add(cell);
    }
    out
}

pub(super) mod agents;
pub(crate) mod btw;
pub(super) mod detail;
pub(crate) mod external;

pub(super) use detail::{
    agents_anchor_before, agents_anchor_row, agents_rows, btw_anchor_before, btw_anchor_row,
    btw_rows,
};

#[cfg(test)]
mod tests;

/// 详情区（原历史矩形）的实际绘制区域；不在带详情页的 tab 返回 None。
///
/// BTW、Agents 与 External 共用上方输出区：折叠命中、量行与绘制必须拿同一份几何。
pub(super) fn task_output_rect(area: Rect, lx: &crate::app::state::Lx) -> Option<Rect> {
    let page = lx.task.as_ref()?;
    if !matches!(page.tab, TaskTab::Agents | TaskTab::External | TaskTab::Btw) {
        return None;
    }
    super::layout(area, lx).task_output
}
