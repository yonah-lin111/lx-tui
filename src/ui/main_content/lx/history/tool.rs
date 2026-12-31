//! 工具步骤渲染：标题（方块 + 动词 + 右侧状态）与树体内容。
//!
//! ```text
//! ■ Run command · Exited 0 · 241ms
//!   ├─ $ cargo test
//!   └─ test one ... ok
//!      … 18 more lines
//! ```
//!
//! - **标题右侧**回答「这次调用什么状态」：进程退出码/耗时、`read` 的种类与目录条目数、
//!   `search` 的命中数、`plan` 的完成计数、委派卡片的调用条件；失败/中断只保留错误详情。
//! - **树体**回答「对什么做了什么」：一个节点是一段内容（命令、路径、命中、步骤块、
//!   问答对、diff 正文），首行画 `├─`/`└─`，同一节点的续行左对齐或画 `│`。
//! - 连续同名工具调用合并为“组头 + 逐调用树体”；非末尾调用体尾部有一行 `  │` 分隔，
//!   组内不插入 `snapshot::spacer()`，组与前后块空一行。
//! - 每个调用保留自己的可折叠树体；组头只占一行、不可点击。
//! - 参数/输出各自可独立折叠（[`Folds`]），折叠提示只是续行，不单独收口。
//! - 参数一律取自 [`ToolCallView::summary`]（参数派生 + 结果体补全，见
//!   `ToolSummary::from_arguments` / `absorb_result_json`）；只有摘要缺字段时才回退解析
//!   `arguments_json`，渲染热路径不做常规 JSON 解析。
//!
//! 纯渲染：只读 [`ToolCallView`]，只写 lx 页网格；不执行 IO、不改状态、不 `unwrap`。

use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::UnicodeWidthStr;

use crate::app::state::{CardSection, ToolCallView};
use crate::ui::{style, text};

use super::super::Grid;
use super::CardCols;
use super::visible_row;

mod ask;
mod command;
mod cwd;
mod external;
mod file_diff;
mod file_summary;
mod group;
mod header;
mod hooks;
mod hybrid;
mod mcp;
mod plan;
mod preview;
mod search;
mod skill;
mod subagent;
pub(crate) mod tree;
mod web_search;
mod work_mode;

pub(crate) use group::{
    GroupMode, body_agent_links, body_card_regions, body_rows, body_tree_rows, draw_body_animated,
    draw_group_header, effective_status, group_key, group_mode, is_groupable,
};
pub(crate) use header::Segment;
#[cfg(test)]
pub(super) use header::header_with_mark;
pub(super) use header::{
    Kind, header, header_with_tint, header_with_verb, put_segments, segments_cols, single_line,
    verb_label, wrap_spans,
};
pub(crate) use hooks::hooks_rows_and_regions;

#[cfg(test)]
use file_summary::{fallback_parse_count, reset_fallback_parse_count};

/// 树形前缀列数（`  │  ` 与 `  └─ ` 等宽，都是 5 列）；命令/交互/计划卡片共用。
pub(super) const TREE_COLS: usize = 5;
/// 合并组二级子树前缀列数（外层 5 列 + 内层 3 列 = 8 列）。
pub(super) const TREE_NESTED_COLS: usize = 8;

/// 卡片折叠状态：主体（文件差异 / 命令参数）与命令输出**各自独立**。
///
/// 命令卡片两块可以分开折叠；其余卡片只有整体，`output` 无意义（恒为 false）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Folds {
    pub body: bool,
    pub output: bool,
}

impl Folds {
    /// 某一块的展开状态。
    pub(crate) fn of(self, section: CardSection) -> bool {
        match section {
            CardSection::Body => self.body,
            CardSection::Output => self.output,
        }
    }
}

/// 一个可交互区域的几何（相对步骤块首：标题行是偏移 0）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RowSpan {
    pub offset: usize,
    pub rows: usize,
}

/// 卡片内的一个交互区域：点击面与它折叠的是哪一块。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CardRegion {
    pub section: CardSection,
    /// `Some(expected_shown)` 表示该区域是 `… N more lines` 结果续页行，而非折叠切换区。
    pub more_expected_shown: Option<usize>,
    pub card: RowSpan,
    /// 点击面的列范围口径（整行 / 芯片 / 逐行文字）。
    pub cols: CardCols,
    /// 点击是否真的会改变内容（false 时不登记点击面）。
    pub clickable: bool,
}

impl CardRegion {
    fn toggle(section: CardSection, card: RowSpan, cols: CardCols, clickable: bool) -> Self {
        Self {
            section,
            more_expected_shown: None,
            card,
            cols,
            clickable,
        }
    }

    fn more(section: CardSection, expected_shown: usize, offset: usize, cols: (u16, u16)) -> Self {
        Self {
            section,
            more_expected_shown: Some(expected_shown),
            card: RowSpan { offset, rows: 1 },
            cols: CardCols::Text(vec![Some(cols)]),
            clickable: true,
        }
    }
}

/// 工具步骤占用的渲染行数。
///
/// - 文件工具：标题 + 文件头 / 预览（折叠最多 3 个正文物理行，见 [`file_diff`]）；
/// - `exec_command` / `write_stdin`：标题 + 参数区 + 输出区（或运行中的一行引导）；
/// - `update_todo`：标题 + 步骤（长步骤换行）+ 解释行。
///
/// 命令卡片的参数区与输出区按 [`Folds`] 各自折叠；没有动作按钮、没有点击热区以外的
/// 控件——折叠/展开全靠「点该区块」，与键盘 `^o` 共用同一份展开状态。
///
/// `history::layout` 与 `history::render` 必须共用本函数：工具行一旦换行，滚动条、
/// 置顶行与 thinking 命中矩形都会漂移。
pub(super) fn rows(call: &ToolCallView, width: u16, folds: Folds) -> usize {
    rows_with_group(call, width, folds, false)
}

pub(super) fn rows_with_group(
    call: &ToolCallView,
    width: u16,
    folds: Folds,
    in_group: bool,
) -> usize {
    if width == 0 {
        return 0;
    }
    match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Command(_))
        | Some(crate::app::state::ToolDetailView::Interaction(_)) => {
            command::rows_with_group(call, width, folds, in_group)
        }
        Some(crate::app::state::ToolDetailView::Plan(_)) => {
            plan::rows_with_group(call, width, folds.body, in_group)
        }
        Some(crate::app::state::ToolDetailView::Ask(_)) => ask::rows(call, width, folds.body),
        Some(crate::app::state::ToolDetailView::Subagent(_)) => {
            subagent::rows_with_group(call, width, folds.body, in_group)
        }
        Some(crate::app::state::ToolDetailView::Hybrid(view)) => {
            hybrid::rows_with_group(call, view, width, folds.body, in_group)
        }
        Some(crate::app::state::ToolDetailView::External(view)) => {
            external::rows_with_group(call, view, width, folds.body, in_group)
        }
        Some(crate::app::state::ToolDetailView::Search(view)) => {
            search::rows_with_group(call, view, width, folds.body, in_group)
        }
        Some(crate::app::state::ToolDetailView::Mcp(view)) => {
            mcp::rows_with_group(call, view, width, folds, in_group)
        }
        Some(crate::app::state::ToolDetailView::Skill(view)) => {
            skill::rows_with_group(call, view, width, folds, in_group)
        }
        Some(crate::app::state::ToolDetailView::WebSearch(view)) => {
            web_search::rows_with_group(call, view, width, folds, in_group)
        }
        Some(crate::app::state::ToolDetailView::Cwd(_)) => cwd::rows(call, width, folds.body),
        Some(crate::app::state::ToolDetailView::WorkMode(_)) => {
            work_mode::rows(call, width, folds.body)
        }
        Some(crate::app::state::ToolDetailView::File(_)) if file_diff::is_card(call) => {
            file_diff::rows_with_group(call, width, folds.body, in_group)
        }
        None if crate::chat::plan::is_todo_tool_name(&call.name) => {
            plan::rows(call, width, folds.body)
        }
        None if call.name == "preview" => preview::rows(width),
        None if matches!(
            call.name.as_str(),
            crate::chat::tools::ask::ASK_TOOL | crate::chat::tools::ask::ASK_ASYNC_TOOL
        ) =>
        {
            ask::rows(call, width, folds.body)
        }
        None if call.name == "change_directory" => cwd::rows(call, width, folds.body),
        None if work_mode::is_work_mode_tool_name(&call.name) => {
            work_mode::rows(call, width, folds.body)
        }
        Some(crate::app::state::ToolDetailView::File(_)) | None => {
            HEADER_ROWS + file_summary::detail_rows_with_group(call, width, folds.body, in_group)
        }
    }
}

/// 标题行行数。
const HEADER_ROWS: usize = 1;

/// 回退解析参数 JSON 的**体积门槛**：参数还在流式接收（还没有摘要）时，只对这么大的
/// 参数体做兜底解析。多文件 `edit` 的 patch 最坏 1 MiB，每帧解析会白烧 CPU（P3-4）；
/// 而路径/patch 目标都在参数开头，小体积足够撑起「先看到一点」的体验。
pub(super) const MAX_FALLBACK_PARSE_BYTES: usize = 8 * 1024;
/// 参数 / 工具名 / 错误原因的字符取样上限（限住超长串的每帧成本）。
pub(super) const TEXT_SAMPLE_CHARS: usize = 512;
/// 单条输出行的字符上限：超长单行先取样再折行，避免每帧在渲染热路径展开巨量文本。
/// 截断处显式补 `…`，不静默吞掉内容。
pub(super) const MAX_OUTPUT_LINE_CHARS: usize = 8 * 1024;

/// 输出单行取样与控制字符净化（超过上限按字符截断并补 `…`；`\t` 及控制字符转单空格，
/// 避免 `Grid::put_clipped` 将 0 宽控制字符跳过导致词粘连或与折行列宽失配）。
///
/// 行尾内联的 `…[truncated]` / `[...truncated]` / `[truncated]` 一律剥离 `[truncated]` 标签（保留
/// 被截断行的末尾 `…`），截断状态统一由折叠提示行 `… N more lines [truncated]` 承载。
pub(super) fn sample_output_line(line: &str) -> String {
    let (cleaned, had_ellipsis) = if let Some(prefix) = line
        .strip_suffix("…[truncated]")
        .or_else(|| line.strip_suffix("[...truncated]"))
    {
        (prefix, !prefix.is_empty())
    } else if let Some(prefix) = line.strip_suffix(text::agent::INLINE_TRUNCATED) {
        (prefix, prefix.ends_with('…'))
    } else {
        (line, false)
    };
    let mut text = String::with_capacity(cleaned.len().min(MAX_OUTPUT_LINE_CHARS + 4));
    let mut clipped = false;
    for (count, ch) in cleaned.chars().enumerate() {
        if count == MAX_OUTPUT_LINE_CHARS {
            text.push('…');
            clipped = true;
            break;
        }
        text.push(if ch.is_control() { ' ' } else { ch });
    }
    if had_ellipsis && !clipped && !text.is_empty() && !text.ends_with('…') {
        text.push('…');
    }
    text
}

/// 判断是否为输出末尾合成的独立截断/省略标记行（避免与折叠提示行重复）。
fn is_trailing_omission_marker(line: &str) -> bool {
    let trimmed = line.trim();
    matches!(trimmed, "…[truncated]" | "[...truncated]" | "[truncated]")
        || (trimmed.starts_with("…[") && trimmed.ends_with(" omitted]"))
}

/// 将多行原始输出按行做单行长度采样（上限 [`MAX_OUTPUT_LINE_CHARS`]）并剥离末尾空行与尾部独立截断标记行，
/// 供 [`muted_markdown_lines`] 进行有界 Markdown 渲染。
pub(super) fn sample_markdown_source(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let mut out = Vec::new();
    for line in raw.split('\n') {
        let line = line.trim_end_matches('\r');
        let trimmed = line.trim();
        if matches!(trimmed, "…[truncated]" | "[...truncated]" | "[truncated]") {
            continue;
        }
        if trimmed == "…[output truncated]" {
            // `rtk::filter_generic` 在前 8 KiB 与后 8 KiB 之间插入的分隔行保留为 `…`，防止首尾残行无分隔粘连。
            out.push("…".to_string());
            continue;
        }
        out.push(sample_output_line(line));
    }
    while out
        .last()
        .is_some_and(|line| line.is_empty() || is_trailing_omission_marker(line))
    {
        out.pop();
    }
    out.join("\n")
}

/// 将 markdown 源码按给定列宽排版为思考块同款的压暗多段物理行（`span_style.patch(style::muted())`）。
///
/// 展开内容中的水平线（`---`）保持字面量，不拉满整行 `─` 边框线；
/// 每条返回的 `Vec<Segment>` 对应一个已按 `width` 折好行的物理行（含 `MdLine::indent` 前导空格），
/// 显示总列宽 `<= width.max(1)`；送入 `tree::Node::block` 后经 `wrap_spans(logical, body)` 保持 1:1 物理行映射。
pub(super) fn muted_markdown_lines(source: &str, width: u16) -> Vec<Vec<Segment>> {
    if source.trim().is_empty() {
        return Vec::new();
    }
    crate::ui::markdown_render::render_wrapped_literal_rules(source, width.max(1))
        .into_iter()
        .map(md_line_segments)
        .collect()
}

/// 单行 [`crate::ui::markdown_render::MdLine`] 转为思考块同款的压暗 [`Segment`] 序列：
/// - `line.indent > 0` 时在行首补等宽空格段（`style::muted()`）；
/// - 每个非空分段保留自身 markdown 语法前景色与修饰符，并叠加 `style::muted()`（`DIM`）。
pub(super) fn md_line_segments(line: crate::ui::markdown_render::MdLine) -> Vec<Segment> {
    let mut segments = Vec::with_capacity(line.spans.len() + usize::from(line.indent > 0));
    if line.indent > 0 {
        segments.push(Segment::new(
            " ".repeat(usize::from(line.indent)),
            style::muted(),
        ));
    }
    let mut pending_table = line.table;
    let mut col = 0u16;
    for (value, span_style) in line.spans {
        let cols = u16::try_from(value.width()).unwrap_or(u16::MAX);
        let next_col = col.saturating_add(cols);
        if !value.is_empty() {
            let mut seg = Segment::new(value, span_style.patch(style::muted()));
            if let Some(table_ref) = pending_table.take() {
                seg.table = Some(table_ref);
            }
            seg.link = line
                .links
                .iter()
                .find(|l| col >= l.start_col && col < l.end_col)
                .map(|l| l.url.clone());
            segments.push(seg);
        }
        col = next_col;
    }
    segments
}

/// 绘制工具步骤并推进内容行号；推进的行数与 [`rows`] 严格相等。
///
/// `animating` 是"呼吸相位是否还在推进"（调用方传 `lx.chat.status.streaming`）：
/// 动画停止时方块恒实心，避免定格成 `□`（见 [`crate::ui::main_content::lx::history::StepMark::glyph`]）。
///
/// 生产渲染走 [`draw_animated`]（显式传动画状态）；本函数只在测试里当便捷入口，
/// 因此门控在 `cfg(test)`，避免未使用代码进二进制。
#[cfg(test)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    loading_frame: usize,
    folds: Folds,
) {
    draw_animated(
        grid,
        rect,
        scroll,
        row_index,
        call,
        loading_frame,
        folds,
        true,
    );
}

/// 同上，但显式给出动画推进状态（渲染层按 `lx.chat.status.streaming` 传入）。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_animated(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    loading_frame: usize,
    folds: Folds,
    animating: bool,
) {
    match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Command(_))
        | Some(crate::app::state::ToolDetailView::Interaction(_)) => {
            command::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                folds,
                animating,
            );
            return;
        }
        Some(crate::app::state::ToolDetailView::Plan(_)) => {
            plan::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                animating,
                folds.body,
            );
            return;
        }
        Some(crate::app::state::ToolDetailView::Ask(_)) => {
            ask::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                animating,
                folds.body,
            );
            return;
        }
        Some(crate::app::state::ToolDetailView::Subagent(_)) => {
            subagent::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                folds.body,
                animating,
            );
            return;
        }
        Some(crate::app::state::ToolDetailView::Hybrid(view)) => {
            hybrid::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                view,
                loading_frame,
                folds.body,
                animating,
            );
            return;
        }
        Some(crate::app::state::ToolDetailView::External(view)) => {
            external::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                view,
                loading_frame,
                folds.body,
                animating,
            );
            return;
        }
        Some(crate::app::state::ToolDetailView::Search(view)) => {
            search::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                view,
                loading_frame,
                folds.body,
                animating,
            );
            return;
        }
        Some(crate::app::state::ToolDetailView::Mcp(view)) => {
            mcp::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                view,
                loading_frame,
                folds,
                animating,
            );
            return;
        }
        Some(crate::app::state::ToolDetailView::Skill(view)) => {
            skill::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                view,
                loading_frame,
                folds,
                animating,
            );
            return;
        }
        Some(crate::app::state::ToolDetailView::WebSearch(view)) => {
            web_search::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                view,
                loading_frame,
                folds,
                animating,
            );
            return;
        }
        Some(crate::app::state::ToolDetailView::Cwd(_)) => {
            cwd::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                folds.body,
                animating,
            );
            return;
        }
        Some(crate::app::state::ToolDetailView::WorkMode(_)) => {
            work_mode::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                folds.body,
                animating,
            );
            return;
        }
        Some(crate::app::state::ToolDetailView::File(_)) if file_diff::is_card(call) => {
            file_diff::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                folds.body,
                animating,
            );
            return;
        }
        None if crate::chat::plan::is_todo_tool_name(&call.name) => {
            plan::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                animating,
                folds.body,
            );
            return;
        }
        None if matches!(
            call.name.as_str(),
            crate::chat::tools::ask::ASK_TOOL | crate::chat::tools::ask::ASK_ASYNC_TOOL
        ) =>
        {
            ask::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                animating,
                folds.body,
            );
            return;
        }
        None if call.name == "preview" => {
            preview::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                animating,
            );
            return;
        }
        None if call.name == "change_directory" => {
            cwd::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                folds.body,
                animating,
            );
            return;
        }
        None if work_mode::is_work_mode_tool_name(&call.name) => {
            work_mode::draw(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                folds.body,
                animating,
            );
            return;
        }
        Some(crate::app::state::ToolDetailView::File(_)) | None => {}
    }
    if rect.width == 0 {
        return;
    }
    // 文件工具：第 1 行方块 + 动词，其后是 `  └─ 详情`（最多 2 行，超长可展开）。
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segments = header(call, rect.width, loading_frame, animating);
        put_segments(grid, rect.x, y, rect.width, &segments);
    }
    *row_index += 1;
    // 普通工具的 `└─` 行**就是工具参数**，不铺展开底色（用户要求「不要覆盖到工具参数」）。
    for segments in file_summary::detail(call, rect.width, folds.body) {
        if let Some(y) = visible_row(rect, scroll, *row_index) {
            put_segments(grid, rect.x, y, rect.width, &segments);
        }
        *row_index += 1;
    }
}

/// 绘制带形态 3 挂载 Hook（标题徽标、异常外露行与展开子树）的工具步骤；推进行数与 [`hooks_rows_and_regions`] 累加口径严格一致。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_animated_with_hooks(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    loading_frame: usize,
    folds: Folds,
    animating: bool,
    tool_hooks: &[&crate::app::state::HookEventView],
    hooks_expanded: bool,
) {
    if rect.width == 0 {
        return;
    }
    let base_start = *row_index;
    draw_animated(
        grid,
        rect,
        scroll,
        row_index,
        call,
        loading_frame,
        folds,
        animating,
    );
    if tool_hooks.is_empty() {
        return;
    }
    let base_end = *row_index;
    hooks::draw_header_badge(grid, rect, scroll, base_start, call, tool_hooks);
    hooks::draw_body_hooks(
        grid,
        rect,
        scroll,
        row_index,
        base_start,
        base_end,
        call,
        tool_hooks,
        hooks_expanded,
    );
}

/// 标题行行数（子模块共用）。
pub(super) fn title_rows() -> usize {
    HEADER_ROWS
}

/// 输出区与附属说明的基础文字档位：折叠与展开均保持 `style::muted()`（dim），
/// 不在展开后切换为默认亮白前景 `style::text()`，避免抢夺主回答正文的视觉焦点；
/// 参数/路径恒为浅黄（[`style::chat_tool_param`]）。
pub(super) fn output_style(_expanded: bool) -> Style {
    style::muted()
}

/// 该调用的内容是否**能靠展开看到更多**（不能时不登记点击面）。
///
/// 判据必须是**内容行**的比较，而不是 `rows()`：折叠态末尾有一行「剩余行数」提示，
/// 直接比 `rows()` 会让「展开」反而比「折叠」少一行（真实 bug：卡片因此不可点）。
/// 各卡片按自己的语义提供内容行数：文件差异比 hunks、普通工具比详情、命令比折行命令。
#[cfg(test)]
pub(super) fn has_expandable_content(call: &ToolCallView, width: u16) -> bool {
    has_expandable_content_with_group(call, width, false)
}

pub(super) fn has_expandable_content_with_group(
    call: &ToolCallView,
    width: u16,
    in_group: bool,
) -> bool {
    if width == 0 {
        return false;
    }
    match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Command(_))
        | Some(crate::app::state::ToolDetailView::Interaction(_)) => {
            command::params_expandable(call, width)
                || command::output_expandable_with_group(call, width, in_group)
        }
        Some(crate::app::state::ToolDetailView::Plan(view)) => plan::has_more(view, width),

        Some(crate::app::state::ToolDetailView::Ask(_))
        | Some(crate::app::state::ToolDetailView::Skill(_)) => false,
        None if crate::chat::plan::is_todo_tool_name(&call.name)
            || call.name == crate::chat::tools::ask::ASK_TOOL
            || call.name == crate::chat::tools::ask::ASK_ASYNC_TOOL
            || call.name == "preview" =>
        {
            false
        }
        Some(crate::app::state::ToolDetailView::Hybrid(view)) => {
            hybrid::has_more_with_group(call, view, width, in_group)
        }
        Some(crate::app::state::ToolDetailView::External(view)) => {
            external::has_more_with_group(call, view, width, in_group)
        }
        Some(crate::app::state::ToolDetailView::Subagent(_)) => {
            subagent::has_more_with_group(call, width, in_group)
        }
        Some(crate::app::state::ToolDetailView::Search(view)) => {
            search::has_more_with_group(call, view, width, in_group)
        }
        Some(crate::app::state::ToolDetailView::Mcp(view)) => {
            mcp::has_more_with_group(call, view, width, in_group)
        }
        Some(crate::app::state::ToolDetailView::WebSearch(view)) => {
            let layout =
                web_search::layout_with_group(call, view, width, Folds::default(), in_group, false);
            layout.queries_expandable
                || layout.result_expandable
                || layout.result_more_row.is_some()
        }
        Some(crate::app::state::ToolDetailView::Cwd(_)) => cwd::has_more(call, width),
        Some(crate::app::state::ToolDetailView::WorkMode(_)) => work_mode::has_more(call, width),
        Some(crate::app::state::ToolDetailView::File(_)) if file_diff::is_card(call) => {
            file_diff::has_more_content_with_group(call, width, in_group)
        }
        None if call.name == "change_directory" => cwd::has_more(call, width),
        None if work_mode::is_work_mode_tool_name(&call.name) => work_mode::has_more(call, width),
        Some(crate::app::state::ToolDetailView::File(_)) | None => {
            file_summary::detail_content_rows_with_group(call, width, true, in_group)
                > file_summary::detail_content_rows_with_group(call, width, false, in_group)
        }
    }
}

/// 子 agent 卡片里的 agent 链接（相对步骤块首的行偏移）。
pub(super) fn agent_links(call: &ToolCallView, width: u16) -> Vec<(usize, String)> {
    agent_links_with_group(call, width, false)
}

/// 外部 ACP Agent 卡片里的 agent 链接（相对步骤块首的行偏移）。
pub(super) fn external_agent_links_with_group(
    call: &ToolCallView,
    width: u16,
    in_group: bool,
) -> Vec<(usize, String)> {
    match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Hybrid(view)) => {
            hybrid::external_agent_links_with_group(call, view, width, in_group)
        }
        _ => Vec::new(),
    }
}

pub(super) fn agent_links_with_group(
    call: &ToolCallView,
    width: u16,
    in_group: bool,
) -> Vec<(usize, String)> {
    match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Subagent(_)) => {
            subagent::agent_links_with_group(call, width, in_group)
        }
        _ => Vec::new(),
    }
}

/// 联网搜索卡片的点击面：查询块（Body）与结果块（Output）各自独立折叠。
fn web_search_regions(
    call: &ToolCallView,
    view: &crate::app::state::WebSearchDetailView,
    width: u16,
    folds: Folds,
    in_group: bool,
    last: bool,
) -> Vec<CardRegion> {
    let layout = web_search::layout_with_group(call, view, width, folds, in_group, last);
    let mut regions = split_regions(
        web_search::header_cols(call, view, width),
        layout.queries_rows,
        layout.result_rows,
        layout.queries_cols,
        layout.result_cols,
        layout.queries_expandable,
        layout.result_expandable,
    );
    if let Some((local_row, cols)) = layout.result_more_row {
        let more_offset = HEADER_ROWS + layout.queries_rows + local_row;
        regions.push(CardRegion::more(
            CardSection::Output,
            view.result.len(),
            more_offset,
            cols,
        ));
    }
    regions
}

/// 两块独立折叠卡片的点击面几何：第一块连同标题行，第二块紧随其后。
#[allow(clippy::too_many_arguments)]
fn split_regions(
    title_cols: Option<(u16, u16)>,
    first_rows: usize,
    second_rows: usize,
    first_cols: Vec<Option<(u16, u16)>>,
    second_cols: Vec<Option<(u16, u16)>>,
    first_expandable: bool,
    second_expandable: bool,
) -> Vec<CardRegion> {
    let mut regions = Vec::new();
    // 标题行始终属于「真正能展开」的那一块：查询未超预算而结果超预算时，
    // 标题不能跟着不可展开的查询块变成死点击面。
    if first_rows > 0
        && !first_expandable
        && second_expandable
        && let Some(cols) = title_cols
    {
        regions.push(CardRegion::toggle(
            CardSection::Output,
            RowSpan {
                offset: 0,
                rows: HEADER_ROWS,
            },
            CardCols::Text(vec![Some(cols)]),
            true,
        ));
    }
    let mut offset = 0usize;
    if first_rows > 0 {
        let rows = HEADER_ROWS + first_rows;
        let mut cols = Vec::with_capacity(rows);
        cols.push(title_cols);
        cols.extend(first_cols);
        cols.resize(rows, None);
        regions.push(CardRegion::toggle(
            CardSection::Body,
            RowSpan { offset: 0, rows },
            CardCols::Text(cols),
            first_expandable,
        ));
        offset = rows;
    }
    if second_rows > 0 {
        let rows = if offset == 0 {
            HEADER_ROWS + second_rows
        } else {
            second_rows
        };
        let mut cols = Vec::with_capacity(rows);
        if offset == 0 {
            cols.push(title_cols);
        }
        cols.extend(second_cols);
        cols.resize(rows, None);
        regions.push(CardRegion::toggle(
            CardSection::Output,
            RowSpan { offset, rows },
            CardCols::Text(cols),
            second_expandable,
        ));
    }
    regions
}

/// 命令/交互卡片的点击面：参数区与输入/输出区各自独立折叠。
fn command_regions(
    call: &ToolCallView,
    width: u16,
    blocks: command::Blocks,
    in_group: bool,
) -> Vec<CardRegion> {
    let mut regions = vec![CardRegion::toggle(
        CardSection::Body,
        RowSpan {
            offset: HEADER_ROWS,
            rows: blocks.params,
        },
        CardCols::Text(blocks.params_cols),
        command::params_expandable(call, width),
    )];
    if blocks.output > 0 {
        regions.push(CardRegion::toggle(
            CardSection::Output,
            RowSpan {
                offset: HEADER_ROWS + blocks.params,
                rows: blocks.output,
            },
            CardCols::Text(blocks.output_cols),
            command::output_expandable_with_group(call, width, in_group),
        ));
    }
    regions
}

/// 卡片的可交互区域（几何相对步骤块首）。
///
/// 命令卡片把「命令参数」与「输出」拆成两块：各自的点击面与折叠状态互不影响，
/// 都不随鼠标悬停变色。文件工具是整块一个区域；运行中的命令卡片整卡点击打开
/// 后台任务面板。
pub(super) fn card_regions(
    call: &ToolCallView,
    width: u16,
    folds: Folds,
    step_rows: usize,
) -> Vec<CardRegion> {
    card_regions_with_group(call, width, folds, step_rows, false, false)
}

pub(super) fn card_regions_with_group(
    call: &ToolCallView,
    width: u16,
    folds: Folds,
    step_rows: usize,
    in_group: bool,
    last: bool,
) -> Vec<CardRegion> {
    if width == 0 {
        return Vec::new();
    }
    match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Command(view)) => {
            let blocks = command::blocks_with_group(call, width, folds, in_group, last);
            if view.state.is_running() {
                // 长任务：整卡都是「打开后台任务面板」的点击面。
                return vec![CardRegion::toggle(
                    CardSection::Body,
                    RowSpan {
                        offset: 0,
                        rows: HEADER_ROWS + blocks.params + blocks.output,
                    },
                    CardCols::Full,
                    true,
                )];
            }
            command_regions(call, width, blocks, in_group)
        }
        Some(crate::app::state::ToolDetailView::Interaction(_)) => command_regions(
            call,
            width,
            command::blocks_with_group(call, width, folds, in_group, last),
            in_group,
        ),
        Some(crate::app::state::ToolDetailView::Plan(view)) => {
            if !plan::has_more(view, width) {
                return Vec::new();
            }
            let cols = card_text_cols(
                plan::header_cols(call, width),
                plan::body_cols(view, width, folds.body),
                step_rows,
            );
            vec![CardRegion::toggle(
                CardSection::Body,
                RowSpan {
                    offset: 0,
                    rows: step_rows,
                },
                cols,
                true,
            )]
        }
        Some(crate::app::state::ToolDetailView::Ask(_)) => Vec::new(),
        None if crate::chat::plan::is_todo_tool_name(&call.name)
            || call.name == crate::chat::tools::ask::ASK_TOOL
            || call.name == crate::chat::tools::ask::ASK_ASYNC_TOOL =>
        {
            Vec::new()
        }
        Some(crate::app::state::ToolDetailView::Subagent(_)) => {
            if !has_expandable_content_with_group(call, width, in_group) {
                return Vec::new();
            }
            let cols = card_text_cols(
                subagent::header_cols(call, width),
                subagent::body_cols(call, width, folds.body, in_group, last),
                step_rows,
            );
            vec![CardRegion::toggle(
                CardSection::Body,
                RowSpan {
                    offset: 0,
                    rows: step_rows,
                },
                cols,
                true,
            )]
        }
        Some(crate::app::state::ToolDetailView::Search(view)) => {
            if !has_expandable_content_with_group(call, width, in_group) {
                return Vec::new();
            }
            let cols = card_text_cols(
                search::header_cols(call, view, width),
                search::body_cols(call, view, width, folds.body, in_group, last),
                step_rows,
            );
            vec![CardRegion::toggle(
                CardSection::Body,
                RowSpan {
                    offset: 0,
                    rows: step_rows,
                },
                cols,
                true,
            )]
        }
        Some(crate::app::state::ToolDetailView::Mcp(view)) => {
            if !has_expandable_content_with_group(call, width, in_group) {
                return Vec::new();
            }
            let geom = mcp::body_geometry(call, view, width, folds.body, in_group, last);
            let cols = card_text_cols(mcp::header_cols(call, width), geom.toggle_cols, step_rows);
            let mut regions = vec![CardRegion::toggle(
                CardSection::Body,
                RowSpan {
                    offset: 0,
                    rows: step_rows,
                },
                cols,
                true,
            )];
            if let Some((local_row, more_cols)) = geom.more_row {
                regions.push(CardRegion::more(
                    CardSection::Body,
                    view.result.len(),
                    HEADER_ROWS + local_row,
                    more_cols,
                ));
            }
            regions
        }
        Some(crate::app::state::ToolDetailView::Skill(_)) => Vec::new(),
        Some(crate::app::state::ToolDetailView::Hybrid(view)) => {
            if !has_expandable_content_with_group(call, width, in_group) {
                return Vec::new();
            }
            let cols = card_text_cols(
                hybrid::header_cols(call, view, width),
                hybrid::body_cols(call, view, width, folds.body, in_group, last),
                step_rows,
            );
            vec![CardRegion::toggle(
                CardSection::Body,
                RowSpan {
                    offset: 0,
                    rows: step_rows,
                },
                cols,
                true,
            )]
        }
        Some(crate::app::state::ToolDetailView::External(view)) => {
            if !has_expandable_content_with_group(call, width, in_group) {
                return Vec::new();
            }
            let cols =
                external::card_cols(call, view, width, folds.body, in_group, last, step_rows);
            vec![CardRegion::toggle(
                CardSection::Body,
                RowSpan {
                    offset: 0,
                    rows: step_rows,
                },
                cols,
                true,
            )]
        }
        Some(crate::app::state::ToolDetailView::WebSearch(view)) => {
            if !has_expandable_content_with_group(call, width, in_group) {
                return Vec::new();
            }
            web_search_regions(call, view, width, folds, in_group, last)
        }
        Some(crate::app::state::ToolDetailView::Cwd(_)) => Vec::new(),
        None if call.name == "change_directory" => Vec::new(),
        Some(crate::app::state::ToolDetailView::WorkMode(_)) => {
            if !work_mode::has_more(call, width) {
                return Vec::new();
            }
            let cols = card_text_cols(
                work_mode::header_cols(call, width),
                work_mode::body_cols(call, width, folds.body),
                step_rows,
            );
            vec![CardRegion::toggle(
                CardSection::Body,
                RowSpan {
                    offset: 0,
                    rows: step_rows,
                },
                cols,
                true,
            )]
        }
        None if work_mode::is_work_mode_tool_name(&call.name) => {
            if !work_mode::has_more(call, width) {
                return Vec::new();
            }
            let cols = card_text_cols(
                work_mode::header_cols(call, width),
                work_mode::body_cols(call, width, folds.body),
                step_rows,
            );
            vec![CardRegion::toggle(
                CardSection::Body,
                RowSpan {
                    offset: 0,
                    rows: step_rows,
                },
                cols,
                true,
            )]
        }
        Some(crate::app::state::ToolDetailView::File(_)) | None => {
            // 展开前后行数不变就不登记：留下一个点了没反应的点击面只会误导。
            if !has_expandable_content_with_group(call, width, in_group) {
                return Vec::new();
            }
            let (header, body) = if file_diff::is_card(call) {
                (
                    file_diff::header_cols(call, width),
                    file_diff::body_cols(call, width, folds.body, in_group, last),
                )
            } else {
                (
                    file_summary::header_cols(call, width),
                    file_summary::body_cols(call, width, folds.body, in_group, last),
                )
            };
            let cols = card_text_cols(header, body, step_rows);
            vec![CardRegion::toggle(
                CardSection::Body,
                RowSpan {
                    offset: 0,
                    rows: step_rows,
                },
                cols,
                true,
            )]
        }
    }
}

/// 整卡点击面的逐行文字列：标题行 + 正文行，长度按登记行数收敛。
fn card_text_cols(
    header: Option<(u16, u16)>,
    body: Vec<Option<(u16, u16)>>,
    rows: usize,
) -> CardCols {
    let mut cols = Vec::with_capacity(rows);
    cols.push(header);
    cols.extend(body);
    cols.resize(rows, None);
    CardCols::Text(cols)
}

#[cfg(test)]
mod tests;
