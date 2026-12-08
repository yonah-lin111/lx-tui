//! 文件工具的差异卡片：标题 + **逐文件**的路径/正文块。
//!
//! ```text
//! ■ Write
//!   ├─ docs/a.md (+3 -0)
//!   └─ 1 + 状态…
//!      2 + 下一行
//! ```
//!
//! - 标题只写裸动词（`Edit` / `Write`），连续同名调用由上层合并为组头；
//! - 单文件单卡：`├─ path (+a -r)` + `└─ diff`；
//! - 多文件单卡（如 `apply_patch`）：每个文件头作为一级节点（`├─ path` / `└─ path`），
//!   diff 正文缩进为二级子节点（`│  └─` / `   └─`），前一个文件有 diff 正文时中间留一行中性 `  │`；
//! - **没有动作按钮**：整块卡片本身就是点击面——点折叠内容展开、点展开内容收起；
//!   折叠态在正文下一行写剩余行数（`… N more lines`），提示行是续行、不再单独收口；
//! - 预览只取 Added/Removed 行、按真实列宽换行，**最多 3 个物理行**；上下文不占额度；
//! - 展开显示全部已保存 hunks、1 行上下文、hunk 间 `⋮` 分隔与 EOF 元信息；
//! - 新增绿、删除红，同时保留 `+`/`-`；行号与上下文用次要信息色；
//! - 增删行铺**整行底色**，上下文行不铺；正文按扩展名做轻量语法高亮；
//! - 纯渲染：只读 `FileDiffView`，不读文件、不解析 JSON。

use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::{DiffHunkView, DiffLineView, FileChangeView, FileDiffView, ToolCallView};
use crate::chat::tools::{DiffLineKind, FileChangeKind};
use crate::ui::markdown_render::highlight_line;
use crate::ui::{style, text};

use super::super::{Grid, visible_row};
use super::{
    Segment, TREE_COLS, header_with_verb, put_segments, single_line, title_rows, wrap_spans,
};

/// 折叠态每文件最多预览的正文物理行数。
const PREVIEW_LINES: usize = 3;
/// Tab 制表位宽度（列）。
const TAB_COLS: usize = 4;
/// 路径/正文取样上限（限住超长串的每帧成本）。
const TEXT_SAMPLE_CHARS: usize = 4096;
/// 文件头里路径可用的最小列数；低于它先丢计数、再丢路径。
const MIN_PATH_COLS: usize = 8;

/// 单次调用是否有可展示的差异正文。
///
/// 旧记录没有 `diff` 字段：即使文件列表非空也只走两行摘要，不制造空展开入口。
pub(super) fn is_card(call: &ToolCallView) -> bool {
    call.file_view()
        .is_some_and(|view| !view.is_empty() && view.files.iter().any(|file| file.diff.is_some()))
}

/// 差异正文在当前宽度下是否绘制 5 列/8 列树体前缀（供尾部 hook 分支拼接判定）。
pub(super) fn uses_body_tree(call: &ToolCallView, width: u16) -> bool {
    let nested = files_of(call).len() > 1;
    draws_body_tree(width, nested)
}

/// 卡片占用的渲染行数（标题行 + 文件块）。
#[cfg(test)]
pub(super) fn rows(call: &ToolCallView, width: u16, expanded: bool) -> usize {
    rows_with_group(call, width, expanded, false)
}

pub(super) fn rows_with_group(
    call: &ToolCallView,
    width: u16,
    expanded: bool,
    in_group: bool,
) -> usize {
    if width == 0 {
        return 0;
    }
    title_rows() + layout_with_group(call, width, expanded, in_group.then_some(false)).len()
}

/// 绘制文件差异卡片；推进行数必须与 [`rows`] 严格相等。
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    loading_frame: usize,
    expanded: bool,
    animating: bool,
) {
    if rect.width == 0 {
        return;
    }
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segments = header_with_verb(
            call,
            rect.width,
            loading_frame,
            animating,
            verb_of(call),
            None,
        );
        put_segments(grid, rect.x, y, rect.width, &segments);
    }
    *row_index += 1;
    for row in layout(call, rect.width, expanded) {
        if let Some(y) = visible_row(rect, scroll, *row_index) {
            draw_row(grid, rect, y, &row);
        }
        *row_index += 1;
    }
}

/// 合并组内调用体：跳过标题，文件头作为一级分支，diff 正文缩进为二级子树。
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    expanded: bool,
    last: bool,
) {
    if rect.width == 0 {
        return;
    }
    for row in layout_with_group(call, rect.width, expanded, Some(last)) {
        if let Some(y) = visible_row(rect, scroll, *row_index) {
            draw_row(grid, rect, y, &row);
        }
        *row_index += 1;
    }
}

/// 标题行的文字列区间（与 [`draw`] 同文案；帧不影响宽度，固定传 0/true）。
pub(super) fn header_cols(call: &ToolCallView, width: u16) -> Option<(u16, u16)> {
    let segments = header_with_verb(call, width, 0, true, verb_of(call), None);
    super::super::text_cols::segment_cols(&segments)
}

/// 正文逐行文字列区间（不含标题行）。
pub(super) fn body_cols(
    call: &ToolCallView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
) -> Vec<Option<(u16, u16)>> {
    layout_with_group(call, width, expanded, in_group.then_some(last))
        .iter()
        .map(|row| super::super::text_cols::segment_cols(&row.segments))
        .collect()
}

/// 绘制单行：底色从 `└─` 右侧的 1 列空白起铺满至行尾，不覆盖 `└─` 及左侧树连接符。
fn draw_row(grid: &mut Grid, rect: Rect, y: u16, row: &Row) {
    match row.fill {
        Some(fill) => {
            let untinted_cols = row.prefix_cols.saturating_sub(1);
            let fill_x = rect.x.saturating_add(untinted_cols).min(rect.right());
            let fill_width = rect.right().saturating_sub(fill_x);
            if fill_width > 0 {
                grid.background_row(fill_x, y, fill_width, fill);
            }
            let has_prefix = row.prefix_cols > 0;
            let mut tinted: Vec<Segment> = Vec::with_capacity(row.segments.len() + 1);
            for (index, segment) in row.segments.iter().enumerate() {
                if has_prefix && index == 0 {
                    if let Some(head) = segment.text.strip_suffix(' ') {
                        if !head.is_empty() {
                            tinted.push(Segment::new(head.to_string(), segment.style));
                        }
                        tinted.push(Segment::new(" ", segment.style.patch(fill)));
                    } else {
                        tinted.push(Segment::new(segment.text.clone(), segment.style));
                    }
                } else {
                    tinted.push(Segment::new(
                        segment.text.clone(),
                        segment.style.patch(fill),
                    ));
                }
            }
            put_segments(grid, rect.x, y, rect.width, &tinted);
        }
        None => put_segments(grid, rect.x, y, rect.width, &row.segments),
    }
}

/// 一个物理行：分段 + 树前缀列宽 + 可选正文区底色。
///
/// 底色必须与分段分开携带：`put_segments` 逐字符写入网格，不会替行尾空格铺背景；
/// `prefix_cols` 记录左侧树连接符宽度，铺底色时跳过该区域。
#[derive(Debug)]
struct Row {
    segments: Vec<Segment>,
    prefix_cols: u16,
    fill: Option<Style>,
    is_spacer: bool,
}

impl Row {
    /// 不铺底色的普通行。
    fn plain(segments: Vec<Segment>) -> Self {
        Self {
            segments,
            prefix_cols: 0,
            fill: None,
            is_spacer: false,
        }
    }

    /// 带树形前缀的单段提示行（展开态铺底色时同样跳过左侧树前缀）。
    fn prefixed(prefix: &str, content: impl Into<String>, content_style: Style) -> Self {
        Self {
            segments: prefixed(prefix, content, content_style),
            prefix_cols: u16::try_from(prefix.width()).unwrap_or(0),
            fill: None,
            is_spacer: false,
        }
    }

    /// 多文件之间中性 `  │` 分隔行（不铺底色、不计点击区）。
    fn spacer(width: u16, nested: bool) -> Self {
        let segments = if draws_body_tree(width, nested) {
            vec![Segment::new(
                text::agent::TREE_BAR,
                style::chat_notice_connector(),
            )]
        } else {
            Vec::new()
        };
        Self {
            segments,
            prefix_cols: 0,
            fill: None,
            is_spacer: true,
        }
    }
}

/// 一次调用的全部物理行（标题行除外）；[`rows`]、[`draw`] 与命中共用。
fn layout(call: &ToolCallView, width: u16, expanded: bool) -> Vec<Row> {
    layout_with_group(call, width, expanded, None)
}

fn layout_with_group(
    call: &ToolCallView,
    width: u16,
    expanded: bool,
    group_last: Option<bool>,
) -> Vec<Row> {
    let mut rows = content_rows_with_group(call, width, expanded, group_last);
    let files = files_of(call);
    let nested = group_last.is_some() || files.len() > 1;
    if !expanded {
        let remaining = remaining_lines(call, width, group_last);
        if remaining > 0 {
            rows.push(Row::prefixed(
                &continuation_prefix(group_last, width, nested),
                text::agent::file_diff_more_lines(remaining),
                style::fold_hint(),
            ));
        }
    }
    if expanded {
        let header_rows: Vec<usize> = file_header_row_indexes(call, width, group_last.is_some());
        for (index, row) in rows.iter_mut().enumerate() {
            if header_rows.contains(&index) || row.is_spacer || row.fill.is_some() {
                continue;
            }
            row.fill = Some(style::chat_expanded_bg());
        }
    }
    rows
}

/// 展开态里「文件头」所在的行号（每文件一行，不铺展开底色）。
fn file_header_row_indexes(call: &ToolCallView, width: u16, in_group: bool) -> Vec<usize> {
    let files = files_of(call);
    let nested = in_group || files.len() > 1;
    let last_index = files.len().saturating_sub(1);
    let mut indexes = Vec::with_capacity(files.len());
    let mut row = 0usize;
    for (index, file) in files.iter().enumerate() {
        indexes.push(row);
        let body_len = file_body(file, width, true, nested).len();
        let has_spacer = index < last_index && body_len > 0;
        row += 1 + body_len + usize::from(has_spacer);
    }
    indexes
}

fn content_rows_with_group(
    call: &ToolCallView,
    width: u16,
    expanded: bool,
    group_last: Option<bool>,
) -> Vec<Row> {
    let files = files_of(call);
    let last_index = files.len().saturating_sub(1);
    let in_group = group_last.is_some();
    let nested = in_group || files.len() > 1;
    let tree_body = draws_body_tree(width, nested);
    let mut rows = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let last = index == last_index;
        let mut body = file_body(file, width, expanded, nested);
        let has_body = !body.is_empty();
        let connector = if nested {
            if group_last.unwrap_or(true) && last {
                text::agent::TREE_LEAF
            } else {
                text::agent::TREE_BRANCH
            }
        } else if !last || (has_body && tree_body) {
            text::agent::TREE_BRANCH
        } else {
            text::agent::TREE_LEAF
        };
        let connector_style = style::chat_notice_connector();
        let header_style = (in_group && index == 0)
            .then(|| super::tree::group_item_error_style(call))
            .flatten();
        rows.push(Row::plain(file_header(
            file,
            connector,
            connector_style,
            header_style,
            width,
        )));
        let nested_last = nested.then(|| group_last.unwrap_or(true) && last);
        apply_body_prefixes(&mut body, last, nested_last, width);
        rows.extend(body);
        if !last && has_body {
            rows.push(Row::spacer(width, nested));
        }
    }
    let tail_prefix = continuation_prefix(group_last, width, nested);
    let omitted: usize = call
        .file_view()
        .map(|view| view.omitted_files)
        .unwrap_or_default();
    if omitted > 0 {
        rows.push(Row::prefixed(
            &tail_prefix,
            text::agent::file_diff_omitted_files(omitted),
            style::agent_warn(),
        ));
    }
    // `partial`：本次补丁里有 hunk 应用后内容没变。它只存在于摘要里，
    // 差异正文本身看不出来，必须单独成行，否则模型看到的 `partial: true`
    // 在 UI 上完全消失。
    if call
        .summary
        .as_deref()
        .is_some_and(|summary| summary.partial)
    {
        rows.push(Row::prefixed(
            &tail_prefix,
            text::agent::TOOL_PARTIAL,
            style::agent_step_detail(),
        ));
    }
    rows
}

/// 展开是否真的能看到更多内容（判据只看内容行，不看「剩余行数」提示行）。
#[cfg(test)]
pub(super) fn has_more_content(call: &ToolCallView, width: u16) -> bool {
    has_more_content_with_group(call, width, false)
}

pub(super) fn has_more_content_with_group(call: &ToolCallView, width: u16, in_group: bool) -> bool {
    let group_last = in_group.then_some(false);
    content_rows_with_group(call, width, true, group_last).len()
        > content_rows_with_group(call, width, false, group_last).len()
}

/// 折叠态被省略的物理行数：展开内容行数减预览内容行数。
fn remaining_lines(call: &ToolCallView, width: u16, group_last: Option<bool>) -> usize {
    content_rows_with_group(call, width, true, group_last)
        .len()
        .saturating_sub(content_rows_with_group(call, width, false, group_last).len())
}

/// 按调用顺序、文件提交顺序扁平展开的文件列表。
fn files_of(call: &ToolCallView) -> Vec<&FileChangeView> {
    call.file_view()
        .map(|view| view.files.iter().collect())
        .unwrap_or_default()
}

/// 工具名 → 卡片动词（非文件工具回退 `Edit`）。
pub(super) fn verb_of(call: &ToolCallView) -> &'static str {
    match call.name.as_str() {
        "write" => text::agent::VERB_TOOL_WRITE,
        _ => text::agent::VERB_TOOL_EDIT,
    }
}

/// 文件头：`  ├─ path (+N -N)`；最后一个文件收口为 `  └─ `。
///
/// 路径按剩余列宽做中间省略（保留首尾层级）；放不下时先丢计数、再丢路径，
/// 连接符始终保留。**路径恒为 `chat_tool_param()`（浅黄），不随 hover/展开变色**。
fn file_header(
    file: &FileChangeView,
    connector: &str,
    connector_style: Style,
    item_style: Option<Style>,
    width: u16,
) -> Vec<Segment> {
    let limit = usize::from(width);
    let used = connector.width();
    let mut segments = vec![Segment::new(connector, connector_style)];
    let raw_path = match file.kind {
        FileChangeKind::Moved { .. } => {
            let to = file.to.as_deref().unwrap_or("");
            format!("{}{}{to}", file.path, text::agent::FILE_DIFF_MOVE_SEP)
        }
        _ => file.path.clone(),
    };
    let path = single_line(&raw_path, TEXT_SAMPLE_CHARS);
    let counts: Vec<Segment> = if file.counts_known {
        match (file.added, file.removed) {
            (Some(added), Some(removed)) => vec![
                Segment::new(
                    format!("({}", text::agent::added_label(added)),
                    style::agent_added(),
                ),
                Segment::new(" ", style::md_read_body()),
                Segment::new(
                    format!("{})", text::agent::removed_label(removed)),
                    style::agent_removed(),
                ),
            ],
            _ => Vec::new(),
        }
    } else {
        vec![Segment::new(
            text::agent::FILE_DIFF_COUNTS_UNKNOWN,
            style::agent_step_detail(),
        )]
    };
    let counts_cols: usize = counts.iter().map(Segment::cols).sum();
    let room = limit.saturating_sub(used);
    if room == 0 {
        return segments;
    }
    // 优先保住路径：计数只有在路径还剩 [`MIN_PATH_COLS`] 列时才画。
    let with_counts = room.saturating_sub(1 + counts_cols);
    let keep_counts = counts_cols > 0 && room > 1 + counts_cols && with_counts >= MIN_PATH_COLS;
    let path_room = if keep_counts { with_counts } else { room };
    let path = text::ellipsize_middle(&path, path_room);
    if !path.is_empty() {
        segments.push(Segment::new(
            path,
            item_style.unwrap_or_else(style::chat_tool_param),
        ));
    }
    if keep_counts {
        segments.push(Segment::new(" ", style::md_read_body()));
        segments.extend(counts);
    }
    segments
}

/// 正文树前缀列数：单文件单卡 5 列，多文件或合并组二级子树 8 列。
fn body_tree_cols(nested: bool) -> usize {
    if nested {
        super::TREE_NESTED_COLS
    } else {
        TREE_COLS
    }
}

/// 正文是否仍画树体连接符（极窄时让位，保证变更符号还看得见）。
fn draws_body_tree(width: u16, nested: bool) -> bool {
    usize::from(width) > body_tree_cols(nested) + 3
}

/// 把正文行包上树体前缀：单文件单卡走顶层 `├─`/`└─`，多文件或合并组内缩进为二级子树。
fn apply_body_prefixes(rows: &mut [Row], last: bool, nested_last: Option<bool>, width: u16) {
    if !draws_body_tree(width, nested_last.is_some()) {
        return;
    }
    for (index, row) in rows.iter_mut().enumerate() {
        let prefix = match nested_last {
            Some(file_last_in_group) => match (file_last_in_group, index == 0) {
                (false, true) => text::agent::TREE_NESTED_BRANCH_LEAF,
                (false, false) => text::agent::TREE_NESTED_BRANCH_PAD,
                (true, true) => text::agent::TREE_NESTED_LEAF_LEAF,
                (true, false) => text::agent::TREE_NESTED_LEAF_PAD,
            },
            None => {
                if index == 0 {
                    if last {
                        text::agent::TREE_LEAF
                    } else {
                        text::agent::TREE_BRANCH
                    }
                } else if last {
                    text::agent::TREE_PAD
                } else {
                    text::agent::TREE_BAR
                }
            }
        };
        row.prefix_cols = u16::try_from(prefix.width()).unwrap_or(0);
        row.segments
            .insert(0, Segment::new(prefix, style::chat_notice_connector()));
    }
}

/// 文件正文行（预览或完整展开），不含树体前缀。
fn file_body(file: &FileChangeView, width: u16, expanded: bool, nested: bool) -> Vec<Row> {
    let tree_cols = body_tree_cols(nested);
    let available = usize::from(width).saturating_sub(if draws_body_tree(width, nested) {
        tree_cols
    } else {
        0
    });
    let Some(diff) = file.diff.as_ref() else {
        return Vec::new();
    };
    let lang = language_of(&file.path);
    match diff {
        FileDiffView::Unavailable { reason } => vec![Row::plain(vec![Segment::new(
            text::agent::file_diff_unavailable(reason),
            style::agent_step_detail(),
        )])],
        FileDiffView::Complete { hunks, .. } | FileDiffView::Truncated { hunks, .. } => {
            if hunks.is_empty() {
                return vec![Row::plain(vec![Segment::new(
                    text::agent::FILE_DIFF_NO_CHANGES,
                    style::agent_step_detail(),
                )])];
            }
            let gutter = gutter_width(hunks);
            let mut rows = if expanded {
                expanded_body(hunks, gutter, available, lang)
            } else {
                preview_rows(hunks, gutter, available, lang)
            };
            if expanded && diff.is_truncated() {
                rows.push(Row::plain(vec![Segment::new(
                    text::agent::FILE_DIFF_TRUNCATED,
                    style::agent_warn(),
                )]));
            }
            if expanded && diff.simplified() {
                rows.push(Row::plain(vec![Segment::new(
                    text::agent::FILE_DIFF_SIMPLIFIED,
                    style::agent_step_detail(),
                )]));
            }
            rows
        }
    }
}

/// 折叠预览：只取 Added/Removed 行，最多 [`PREVIEW_LINES`] 个物理行。
fn preview_rows(
    hunks: &[DiffHunkView],
    gutter: usize,
    available: usize,
    lang: Option<&'static str>,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut budget = PREVIEW_LINES;
    let mut changes = hunks
        .iter()
        .flat_map(|hunk| hunk.lines.iter())
        .filter(|line| line.kind != DiffLineKind::Context);
    for line in changes.by_ref() {
        let physical = render_line(line, gutter, available, lang);
        if physical.len() > budget {
            rows.extend(physical.into_iter().take(budget));
            break;
        }
        budget -= physical.len();
        rows.extend(physical);
        if budget == 0 {
            break;
        }
    }
    rows
}

/// 完整展开：全部已保存 hunks、hunk 间 `⋮` 与 EOF 元信息。
fn expanded_body(
    hunks: &[DiffHunkView],
    gutter: usize,
    available: usize,
    lang: Option<&'static str>,
) -> Vec<Row> {
    let mut rows = Vec::new();
    for (index, hunk) in hunks.iter().enumerate() {
        if index > 0 {
            rows.push(Row::plain(vec![Segment::new(
                text::agent::FILE_DIFF_HUNK_SEP,
                style::agent_step_detail(),
            )]));
        }
        for line in &hunk.lines {
            rows.extend(render_line(line, gutter, available, lang));
            if line.no_final_newline {
                rows.push(Row::plain(vec![Segment::new(
                    text::agent::FILE_DIFF_NO_FINAL_NEWLINE,
                    style::agent_step_detail(),
                )]));
            }
        }
    }
    rows
}

/// 正文续行前缀（单卡单文件无竖线，多文件/合并组内保留对应二级留白）。
fn continuation_prefix(group_last: Option<bool>, width: u16, nested: bool) -> String {
    if !draws_body_tree(width, nested) {
        return String::new();
    }
    if nested {
        match group_last {
            Some(false) => text::agent::TREE_NESTED_BRANCH_PAD.to_string(),
            Some(true) | None => text::agent::TREE_NESTED_LEAF_PAD.to_string(),
        }
    } else {
        " ".repeat(TREE_COLS)
    }
}

/// 行号槽宽度：按全部已保存行号的十进制位数；没有行号时 1 列。
fn gutter_width(hunks: &[DiffHunkView]) -> usize {
    hunks
        .iter()
        .flat_map(|hunk| hunk.lines.iter())
        .flat_map(|line| [line.old_line, line.new_line])
        .flatten()
        .max()
        .map_or(1, |max| max.to_string().len())
}

/// 一行差异 → 若干物理行（按可用列宽换行，续行保留空 gutter、不重复符号）。
fn render_line(
    line: &DiffLineView,
    gutter: usize,
    available: usize,
    lang: Option<&'static str>,
) -> Vec<Row> {
    let (sign, number, content_style, fill) = match line.kind {
        DiffLineKind::Added => (
            "+",
            line.new_line,
            style::agent_added(),
            Some(style::agent_added_bg()),
        ),
        DiffLineKind::Removed => (
            "-",
            line.old_line,
            style::agent_removed(),
            Some(style::agent_removed_bg()),
        ),
        DiffLineKind::Context => (" ", line.new_line, style::md_read_body(), None),
    };
    let number = number.unwrap_or(0);
    let number_text = format!("{number:>gutter$} ");
    let full_cols = number_text.width() + 2;
    let (number_text, separate, head_cols, content_width) = if available > full_cols + 1 {
        (number_text, true, full_cols, available - full_cols)
    } else if available > 3 {
        (String::new(), true, 2, available - 2)
    } else {
        (String::new(), false, 1, available.saturating_sub(1))
    };
    let safe = safe_text(&line.text);
    let spans: Vec<Segment> = highlight_spans(lang, &safe, content_style)
        .into_iter()
        .map(|(text, span_style)| Segment::new(text, tint(span_style, fill)))
        .collect();
    let wrapped = wrap_spans(&spans, content_width.max(1));
    wrapped
        .into_iter()
        .enumerate()
        .map(|(index, chunk)| {
            let mut segments = Vec::with_capacity(chunk.len() + 2);
            let head_style = tint(style::agent_step_detail(), fill);
            if index == 0 {
                segments.push(Segment::new(number_text.clone(), head_style));
                segments.push(Segment::new(sign, tint(content_style, fill)));
                if separate {
                    segments.push(Segment::new(" ", tint(style::md_read_body(), fill)));
                }
            } else {
                segments.push(Segment::new(" ".repeat(head_cols), head_style));
            }
            segments.extend(chunk);
            Row {
                segments,
                prefix_cols: 0,
                fill,
                is_spacer: false,
            }
        })
        .collect()
}

/// 分段样式叠加整行底色（分段自身不设背景，`patch` 只补 bg、不覆盖 fg）。
fn tint(segment: Style, fill: Option<Style>) -> Style {
    match fill {
        Some(fill) => segment.patch(fill),
        None => segment,
    }
}

/// 按扩展名取轻量语法高亮的语言标记；`None` = 纯文本（不做假高亮）。
fn language_of(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let (_, ext) = name.rsplit_once('.')?;
    Some(match ext.to_ascii_lowercase().as_str() {
        "md" | "markdown" | "mdx" => "md",
        "rs" => "rs",
        "js" | "jsx" | "mjs" | "cjs" => "js",
        "ts" | "tsx" => "ts",
        "java" | "kt" | "kts" | "scala" => "java",
        "py" => "py",
        "sh" | "bash" | "zsh" | "fish" => "sh",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "json" => "json",
        "c" | "h" | "cc" | "cpp" | "hpp" | "go" | "cs" | "swift" => "c",
        _ => return None,
    })
}

/// 一行源码的高亮分段：`.md` 走 markdown 词法，其余交给共享的代码高亮器。
fn highlight_spans(lang: Option<&'static str>, text: &str, plain: Style) -> Vec<(String, Style)> {
    if lang == Some("md") {
        return markdown_spans(text, plain);
    }
    highlight_line(lang, text)
        .into_iter()
        .map(|(text, style)| {
            let style = if style == style::md_read_code_block() {
                plain
            } else {
                style
            };
            (text, style)
        })
        .collect()
}

/// markdown 行内高亮：把词法 token 的区间映射回原文分段。
fn markdown_spans(text: &str, plain: Style) -> Vec<(String, Style)> {
    if text.is_empty() {
        return Vec::new();
    }
    let tokens = crate::ui::markdown::scan(text)
        .into_iter()
        .next()
        .unwrap_or_default();
    let mut spans: Vec<(String, Style)> = Vec::new();
    let mut cursor = 0usize;
    for token in tokens {
        let end = token.range.end.min(text.len());
        if end <= cursor {
            continue;
        }
        let start = token.range.start.min(text.len()).max(cursor);
        if start >= end {
            continue;
        }
        if let Some(gap) = text.get(cursor..start).filter(|gap| !gap.is_empty()) {
            spans.push((gap.to_string(), plain));
        }
        if let Some(part) = text.get(start..end) {
            // diff 行由 `tint` 统一铺整行底色（上下文行无底色）；剥掉编辑器徽标 bg，避免泄漏到 `.md` diff 行。
            let mut token_style = crate::ui::right_panel::prompt::token_style(token.kind);
            token_style.bg = None;
            spans.push((part.to_string(), token_style));
            cursor = end;
        }
    }
    if let Some(tail) = text.get(cursor..).filter(|tail| !tail.is_empty()) {
        spans.push((tail.to_string(), plain));
    }
    if spans.is_empty() {
        spans.push((text.to_string(), plain));
    }
    spans
}

/// 带树形前缀的单段提示行。
fn prefixed(prefix: &str, content: impl Into<String>, content_style: Style) -> Vec<Segment> {
    vec![
        Segment::new(prefix.to_string(), style::chat_notice_connector()),
        Segment::new(content.into(), content_style),
    ]
}

/// 安全文本：Tab 按 4 列制表位展开，其余控制字符转空格（不执行 ESC/ANSI）。
fn safe_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut col = 0usize;
    for ch in text.chars() {
        match ch {
            '\t' => {
                let next = (col / TAB_COLS + 1) * TAB_COLS;
                for _ in col..next {
                    out.push(' ');
                }
                col = next;
            }
            ch if ch.is_control() => {
                out.push(' ');
                col += 1;
            }
            ch => {
                out.push(ch);
                col += ch.width().unwrap_or(1);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
