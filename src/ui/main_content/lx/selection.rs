//! lx 页主内容区（主消息列表与后台管理主内容区）的选区几何、反显绘制与跨屏取词。
//!
//! 选区以**内容行坐标**（`0..total_rows`）与**正文列坐标**（`0..rect.width`，已扣除右侧
//! 1 列滚动条槽）存储：
//! - 滚轮滚动视口时，锚点钉在原内容行上；拖拽中终点随滚轮延伸，松开后高亮随文字一起上下滚动；
//! - 复制时按内容行区间分段排版取词，滚出当前屏幕的内容行同样完整提取，且绝不复制滚动条符号。

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::Modifier;

use crate::app::selection::{Selection, SelectionUnit, char_class};
use crate::app::state::{Lx, TaskTab};

use super::grid::{CONTINUATION, Grid};
use super::history::{self, PaneCache};
use super::task;

mod table;

#[cfg(test)]
mod tests;

/// 分段取词的单批最大行数：控制跨屏长选区时的临时网格内存占用。
const COPY_CHUNK_ROWS: usize = 256;

/// lx 主内容区（聊天历史或后台任务主内容区）的选区几何：已扣除置顶行与右侧滚动条槽。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ContentGeom {
    /// 正文可视矩形（绝对屏幕坐标，不含置顶行与最右 1 列滚动条槽）。
    pub(crate) rect: Rect,
    /// 当前视口顶部对应的内容行索引（0 基）。
    pub(crate) scroll: usize,
    /// 内容总行数。
    pub(crate) total_rows: usize,
}

impl ContentGeom {
    /// 屏幕坐标是否落在该主内容区的正文范围内（不含滚动条列）。
    pub(crate) fn contains(&self, column: u16, row: u16) -> bool {
        self.rect.width > 0 && self.rect.height > 0 && self.rect.contains((column, row).into())
    }

    /// 屏幕坐标 →（内容行索引，正文列偏移）；越界时钳到当前可视正文区边界。
    pub(crate) fn cell(&self, column: u16, row: u16) -> (i32, u16) {
        let bottom = self.rect.bottom().saturating_sub(1);
        let local_row = row.clamp(self.rect.y, bottom).saturating_sub(self.rect.y);
        let content_row =
            i32::try_from(self.scroll.saturating_add(usize::from(local_row))).unwrap_or(i32::MAX);
        let right = self.rect.right().saturating_sub(1);
        let local_col = column.clamp(self.rect.x, right).saturating_sub(self.rect.x);
        (content_row, local_col)
    }
}

/// 计算当前活动主内容区（主消息列表或后台管理主内容区）的选区几何；欢迎页返回 None。
pub(crate) fn content_geom(area: Rect, lx: &Lx, cache: &mut PaneCache) -> Option<ContentGeom> {
    if let Some(page) = lx.task.as_ref() {
        let output_rect = super::layout(area, lx).task_output?;
        if output_rect.width == 0 || output_rect.height == 0 {
            return None;
        }
        if page.tab == TaskTab::Btw {
            let thread = lx.btw.active_thread()?;
            let rect = history::content_rect(output_rect);
            if rect.width == 0 || rect.height == 0 {
                return None;
            }
            if thread.chat.messages.is_empty() {
                return Some(ContentGeom {
                    rect,
                    scroll: 0,
                    total_rows: 1,
                });
            }
            let source = history::HistorySource::from_chat(&thread.chat, &thread.compact)
                .with_surface(history::HistorySurface::Btw)
                .with_viewport(history::HistoryViewport {
                    scroll: thread.scroll,
                    follow_bottom: thread.follow,
                });
            let view = history::view_source_ready(output_rect, source, cache);
            let rect = history::content_rect(view.body);
            if rect.width == 0 || rect.height == 0 || view.total_rows == 0 {
                return None;
            }
            return Some(ContentGeom {
                rect,
                scroll: view.scroll,
                total_rows: view.total_rows,
            });
        }
        if page.tab == TaskTab::Agents {
            let run = page
                .detail_agent_index(&lx.agents)
                .and_then(|index| lx.agents.runs.get(index))?;
            if !history::HistorySource::from_run(run).has_history() {
                let rect = history::content_rect(output_rect);
                return (rect.width > 0 && rect.height > 0).then_some(ContentGeom {
                    rect,
                    scroll: 0,
                    total_rows: 1,
                });
            }
            let source =
                history::HistorySource::from_run(run).with_viewport(history::HistoryViewport {
                    scroll: run.scroll,
                    follow_bottom: run.follow,
                });
            let view = history::view_source_ready(output_rect, source, cache);
            let rect = history::content_rect(view.body);
            if rect.width == 0 || rect.height == 0 || view.total_rows == 0 {
                return None;
            }
            return Some(ContentGeom {
                rect,
                scroll: view.scroll,
                total_rows: view.total_rows,
            });
        }
        if page.tab == TaskTab::External {
            if let Some(view) = task::external::ready_view(output_rect, lx, cache) {
                let rect = history::content_rect(view.body);
                if rect.width == 0 || rect.height == 0 || view.total_rows == 0 {
                    return None;
                }
                return Some(ContentGeom {
                    rect,
                    scroll: view.scroll,
                    total_rows: view.total_rows,
                });
            }
            let rect = history::content_rect(output_rect);
            if rect.width == 0 || rect.height == 0 {
                return None;
            }
            let (visible, total_rows) = task::external::detail_rows(output_rect, lx, cache);
            let visible = usize::from(rect.height).min(visible.max(1));
            let scroll = task::external::detail_top(page, total_rows, visible);
            return Some(ContentGeom {
                rect,
                scroll,
                total_rows,
            });
        }
        let width = task::output_content_width(output_rect);
        let rect = Rect::new(output_rect.x, output_rect.y, width, output_rect.height);
        if rect.width == 0 || rect.height == 0 {
            return None;
        }
        let total_rows = page.output.len().max(1);
        let scroll = if page.output.is_empty() {
            0
        } else {
            page.output_scroll.min(page.output.len())
        };
        return Some(ContentGeom {
            rect,
            scroll,
            total_rows,
        });
    }
    // 恢复会话加载中：旧历史仍留在状态里但画面只画 loading 占位，禁止选区几何穿透。
    if !super::history_hit::chat_geometry_is_live(lx) {
        return None;
    }
    // 选区几何在滚轮/拖拽事件里每帧都要算：只读已就绪快照，不在此同步重排。
    let view = super::history_hit::history_view_ready(area, lx, cache)?;
    let rect = history::content_rect(view.body);
    if rect.width == 0 || rect.height == 0 || view.total_rows == 0 {
        return None;
    }
    Some(ContentGeom {
        rect,
        scroll: view.scroll,
        total_rows: view.total_rows,
    })
}

/// 在已绘制的缓冲区上按内容行坐标反显选区（仅作用于正文列，绝不反显右侧滚动条列）。
///
/// 对 Markdown 表格行自动按三级单元格选区（`SingleCell` / `ColumnLocked` / `Grid`）
/// 仅反显命中的单元格真实文本区间，跳过所有表格框线与补齐留白。
pub(super) fn paint_selection(
    buf: &mut Buffer,
    grid: &Grid,
    geom: ContentGeom,
    selection: &Selection,
) {
    if selection.range().is_none() {
        return;
    }
    let anchor = selection.anchor();
    let cursor = selection.cursor();
    let (start, end) = if anchor <= cursor {
        (anchor, cursor)
    } else {
        (cursor, anchor)
    };
    let x_offset = geom.rect.x.saturating_sub(grid.area().x);
    let grid_y_offset = geom.rect.y.saturating_sub(grid.area().y);
    for dy in 0..geom.rect.height {
        let Ok(content_row) = i32::try_from(geom.scroll.saturating_add(usize::from(dy))) else {
            break;
        };
        let y = geom.rect.y.saturating_add(dy);
        let grid_dy = y.saturating_sub(grid.area().y);
        if let Some(table_row) = grid.table_row_at(grid_dy) {
            let local_table_row = super::grid::GridTableRow {
                base_col: table_row.base_col.saturating_sub(x_offset),
                line_ref: table_row.line_ref.clone(),
            };
            let actual_bounds = table::rendered_table_row_bounds(
                grid,
                geom.scroll,
                grid_y_offset,
                geom.rect.height,
                x_offset,
                &local_table_row,
                content_row,
            );
            let Some(plan) = table::resolve_table_selection(
                &local_table_row,
                content_row,
                actual_bounds,
                anchor,
                cursor,
            ) else {
                continue;
            };
            let line_offset = table_row.line_ref.line_offset;
            for (raw_col0, raw_col1) in plan.selected_col_ranges(line_offset) {
                let (g_col0, g_col1) = table::align_wide_char_cols(
                    grid,
                    grid_dy,
                    x_offset.saturating_add(raw_col0),
                    x_offset.saturating_add(raw_col1),
                );
                let col0 = g_col0.saturating_sub(x_offset);
                let col1 = g_col1
                    .saturating_sub(x_offset)
                    .min(geom.rect.width.saturating_sub(1));
                for dx in col0..=col1 {
                    let x = geom.rect.x.saturating_add(dx);
                    if let Some(cell) = buf.cell_mut((x, y))
                        && cell.diff_option != CellDiffOption::Skip
                    {
                        let reversed = cell.style().add_modifier(Modifier::REVERSED);
                        cell.set_style(reversed);
                    }
                }
            }
            continue;
        }
        let Ok(row_usize) = usize::try_from(content_row) else {
            continue;
        };
        let raw_meta = grid.row_meta_at(grid_dy);
        let local_meta = super::grid::GridRowMeta {
            content_min_col: raw_meta.content_min_col.saturating_sub(x_offset),
            content_max_col: raw_meta
                .content_max_col
                .map(|limit| limit.saturating_sub(x_offset)),
            selectable: raw_meta.selectable,
            soft_wrap: raw_meta.soft_wrap,
        };
        if let Some((eff_col0, eff_col1)) =
            effective_row_bounds(row_usize, start, end, geom.rect.width, local_meta)
        {
            let max_col_limit = local_meta
                .content_max_col
                .map(|limit| limit.min(geom.rect.width))
                .unwrap_or(geom.rect.width)
                .saturating_sub(1);
            let (g_col0, g_col1) = table::align_wide_char_cols(
                grid,
                grid_dy,
                x_offset.saturating_add(eff_col0),
                x_offset.saturating_add(eff_col1),
            );
            let col0 = g_col0
                .saturating_sub(x_offset)
                .max(local_meta.content_min_col);
            let col1 = g_col1.saturating_sub(x_offset).min(max_col_limit);
            for dx in col0..=col1 {
                let x = geom.rect.x.saturating_add(dx);
                if let Some(cell) = buf.cell_mut((x, y))
                    && cell.diff_option != CellDiffOption::Skip
                {
                    let reversed = cell.style().add_modifier(Modifier::REVERSED);
                    cell.set_style(reversed);
                }
            }
        }
    }
}

/// 在已算好的 `geom` 下对单行 `cell.0` 执行一次 1 行 `Grid` 渲染，返回 `(超链接 URL, 是否落在表格内)`。
fn probe_row_cell(
    geom: &ContentGeom,
    lx: &Lx,
    cell: (i32, u16),
    cache: &mut PaneCache,
) -> (Option<String>, bool) {
    if geom.rect.width == 0 || geom.total_rows == 0 || cell.0 < 0 {
        return (None, false);
    }
    let Ok(row) = usize::try_from(cell.0) else {
        return (None, false);
    };
    if row >= geom.total_rows {
        return (None, false);
    }
    let chunk_rect = Rect::new(0, 0, geom.rect.width, 1);
    let mut grid = Grid::new(chunk_rect);
    render_chunk(&mut grid, chunk_rect, lx, row, cache);
    let link = grid.link_at(cell.1, 0).map(str::to_string);
    let in_table = grid.table_row_at(0).is_some_and(|tr| {
        let right = tr.base_col.saturating_add(tr.line_ref.table.total_width);
        let in_bounds = cell.1 >= tr.base_col && cell.1 < right;
        let is_cells = matches!(
            tr.line_ref.table.lines.get(tr.line_ref.line_offset),
            Some(crate::ui::markdown_render::TableLineKind::Cells { .. })
        );
        in_bounds && is_cells
    });
    (link, in_table)
}

#[cfg(test)]
pub(crate) fn is_table_cell_at(
    area: Rect,
    lx: &Lx,
    cell: (i32, u16),
    cache: &mut PaneCache,
) -> bool {
    let Some(geom) = content_geom(area, lx, cache) else {
        return false;
    };
    probe_row_cell(&geom, lx, cell, cache).1
}

/// 是否按下用于“打开外部链接/文件”的 `Ctrl` 修饰键。
pub(crate) fn is_open_modifier(modifiers: crossterm::event::KeyModifiers) -> bool {
    modifiers.contains(crossterm::event::KeyModifiers::CONTROL)
}

/// 解析主内容区鼠标按下命中的内容行、列以及可折叠/可打开目标：
/// - 按住 `Ctrl` 点击 Markdown 超链接时优先返回 [`CardTarget::OpenUrl`]；
/// - AI Web 预览图文件名（[`CardTarget::Attachment`]）与已下载原图按钮（[`CardTarget::DownloadOriginalImage`] 的 `Downloaded` 态）
///   仅在按住 `Ctrl` 时触发定位打开，普通左键点击退回文本选区；
/// - 未下载态 `[↓ Download original]` 按钮保留普通左键单击即可触发下载。
pub(crate) fn press_content_hit(
    area: Rect,
    lx: &Lx,
    column: u16,
    row: u16,
    modifiers: crossterm::event::KeyModifiers,
    cache: &mut PaneCache,
) -> Option<(i32, u16, Option<crate::app::state::CardTarget>)> {
    let geom = content_geom(area, lx, cache)?;
    if !geom.contains(column, row) {
        return None;
    }
    let (content_row, content_col) = geom.cell(column, row);
    let open_mod = is_open_modifier(modifiers);
    let (link_url, in_table) = probe_row_cell(&geom, lx, (content_row, content_col), cache);
    if open_mod
        && let Some(url) =
            link_url.filter(|url| url.starts_with("https://") || url.starts_with("http://"))
    {
        return Some((
            content_row,
            content_col,
            Some(crate::app::state::CardTarget::OpenUrl { url }),
        ));
    }
    let raw_card = if in_table {
        None
    } else if lx.is_btw_tab() {
        super::history_hit::task_btw_card_target_at(area, lx, column, row, cache)
    } else if lx.is_external_tab() {
        super::task_external_card_target_at(area, lx, column, row, cache)
    } else if lx.task.is_some() {
        super::task_agents_card_target_at(area, lx, column, row, cache)
    } else {
        super::card_target_at(area, lx, column, row, cache)
    };
    let card = raw_card.filter(|target| match target {
        crate::app::state::CardTarget::Attachment { .. } => open_mod,
        crate::app::state::CardTarget::DownloadOriginalImage { attachment_id } => {
            let downloaded = matches!(
                lx.chat.image_originals.get(attachment_id).map(|o| &o.state),
                Some(crate::app::state::OriginalImageDownloadState::Downloaded { .. })
            );
            !downloaded || open_mod
        }
        _ => true,
    });
    Some((content_row, content_col, card))
}

/// 按选区粒度（单字 / 词 / 行）在主内容区计算 `cell` 所在词或行的列闭区间。
///
/// 折叠区间仍返回原坐标，供拖拽/滚轮等非“建立选区”路径使用；需要区分
/// “不可选中的装饰行/左栏”与“合法的单字符词”时使用 [`unit_cell_range_opt`]。
pub(crate) fn unit_cell_range(
    area: Rect,
    lx: &Lx,
    cell: (i32, u16),
    unit: SelectionUnit,
    cache: &mut PaneCache,
) -> ((i32, u16), (i32, u16)) {
    unit_cell_range_opt(area, lx, cell, unit, cache).unwrap_or((cell, cell))
}

/// [`unit_cell_range`] 的可判定版本：装饰行/左侧 `▎` 栏等不可选位置返回 `None`。
pub(crate) fn unit_cell_range_opt(
    area: Rect,
    lx: &Lx,
    cell: (i32, u16),
    unit: SelectionUnit,
    cache: &mut PaneCache,
) -> Option<((i32, u16), (i32, u16))> {
    if unit == SelectionUnit::Character {
        return Some((cell, cell));
    }
    let geom = content_geom(area, lx, cache)?;
    if geom.rect.width == 0 || geom.total_rows == 0 {
        return None;
    }
    let max_col = geom.rect.width - 1;
    let row = usize::try_from(cell.0.max(0))
        .unwrap_or(0)
        .min(geom.total_rows - 1);
    let row_i32 = i32::try_from(row).unwrap_or(cell.0);
    let clamped_cell = (row_i32, cell.1);
    let chunk_rect = Rect::new(0, 0, geom.rect.width, 1);
    let mut grid = Grid::new(chunk_rect);
    render_chunk(&mut grid, chunk_rect, lx, row, cache);
    if let Some(table_row) = grid.table_row_at(0)
        && let Some(range) = table::table_unit_cell_range(&grid, table_row, clamped_cell, unit)
    {
        if unit == SelectionUnit::Line && range.0.0 <= range.1.0 {
            let r_first = usize::try_from(range.0.0.max(0))
                .unwrap_or(0)
                .min(geom.total_rows - 1);
            let r_last = usize::try_from(range.1.0.max(0))
                .unwrap_or(0)
                .min(geom.total_rows - 1)
                .max(r_first);
            let r_rows = u16::try_from(r_last - r_first + 1).unwrap_or(1);
            let r_rect = Rect::new(0, 0, geom.rect.width, r_rows);
            let mut r_grid = Grid::new(r_rect);
            render_chunk(&mut r_grid, r_rect, lx, r_first, cache);
            let bounds = table::rendered_table_row_bounds(
                &r_grid, r_first, 0, r_rows, 0, table_row, row_i32,
            );
            let c_start = range.0.0.clamp(bounds.0, bounds.1);
            let c_end = range.1.0.clamp(bounds.0, bounds.1).max(c_start);
            return Some(((c_start, range.0.1), (c_end, range.1.1)));
        }
        return Some(range);
    }
    let meta = grid.row_meta_at(0);
    if !meta.selectable {
        return None;
    }
    let min_col = meta.content_min_col;
    let max_allowed = meta
        .content_max_col
        .map(|limit| limit.min(geom.rect.width))
        .unwrap_or(geom.rect.width);
    if max_allowed == 0 || min_col >= max_allowed {
        return None;
    }
    let row_max_col = (max_allowed - 1).min(max_col);
    match unit {
        SelectionUnit::Character => Some((cell, cell)),
        SelectionUnit::Line => Some(((cell.0, min_col), (cell.0, row_max_col))),
        SelectionUnit::Word => {
            if cell.1 < min_col || cell.1 > row_max_col {
                return None;
            }
            let mut tokens: Vec<(u16, u16, crate::app::selection::CharClass)> =
                Vec::with_capacity(usize::from(max_allowed.saturating_sub(min_col)));
            for x in min_col..max_allowed {
                let ch = grid.cell(x, 0).ch;
                if ch == CONTINUATION {
                    if let Some(last) = tokens.last_mut() {
                        last.1 = x;
                    }
                } else {
                    tokens.push((x, x, char_class(ch)));
                }
            }
            if tokens.is_empty() {
                return None;
            }
            let target_col = cell.1.clamp(min_col, row_max_col);
            let idx = tokens
                .iter()
                .position(|(start, end, _)| *start <= target_col && target_col <= *end)
                .unwrap_or(tokens.len() - 1);
            let target_class = tokens[idx].2;
            let mut left = idx;
            while left > 0 && tokens[left - 1].2 == target_class {
                left -= 1;
            }
            let mut right = idx;
            while right + 1 < tokens.len() && tokens[right + 1].2 == target_class {
                right += 1;
            }
            Some(((cell.0, tokens[left].0), (cell.0, tokens[right].1)))
        }
    }
}

/// 提取主内容区选区文本（内容行坐标、正文列坐标）；空选区返回空串。
///
/// 按内容行区间分段渲染到仅含正文列的网格（不含滚动条槽），因此：
/// - 滚轮滚出当前视口的选中行仍能完整复制；
/// - 右侧滚动条字符 `▐` 永远不会混入复制文本；
/// - Markdown 表格行自动按三级单元格选区去边框提取（软折行无缝拼接、`<br>` 保换行、同行多列 `\t`）；
/// - 代码块顶边/头部行整行跳过，正文行剥离 `STEP_GUTTER` 与左侧 `▎`，保留代码缩进与空行。
pub fn copy_text(
    area: Rect,
    lx: &Lx,
    range: ((i32, u16), (i32, u16)),
    cache: &mut PaneCache,
) -> String {
    let (anchor, cursor) = range;
    let (start, end) = if anchor <= cursor {
        (anchor, cursor)
    } else {
        (cursor, anchor)
    };
    let Some(geom) = content_geom(area, lx, cache) else {
        return String::new();
    };
    if geom.total_rows == 0 || geom.rect.width == 0 {
        return String::new();
    }
    let total_i32 = i32::try_from(geom.total_rows).unwrap_or(i32::MAX);
    if end.0 < 0 || start.0 >= total_i32 {
        return String::new();
    }
    let first_row = usize::try_from(start.0.max(0))
        .unwrap_or(0)
        .min(geom.total_rows - 1);
    let last_row = usize::try_from(end.0.max(0))
        .unwrap_or(0)
        .min(geom.total_rows - 1);
    let mut lines: Vec<String> = Vec::new();
    let mut prev_reached_end = false;
    let mut chunk_start = first_row;
    while chunk_start <= last_row {
        let chunk_end = chunk_start
            .saturating_add(COPY_CHUNK_ROWS - 1)
            .min(last_row);
        let chunk_rows = u16::try_from(chunk_end - chunk_start + 1).unwrap_or(u16::MAX);
        let chunk_rect = Rect::new(0, 0, geom.rect.width, chunk_rows);
        let mut grid = Grid::new(chunk_rect);
        render_chunk(&mut grid, chunk_rect, lx, chunk_start, cache);
        let mut row = chunk_start;
        while row <= chunk_end {
            let y = u16::try_from(row - chunk_start).unwrap_or(0);
            if let Some(table_row) = grid.table_row_at(y).cloned() {
                let row_i32 = i32::try_from(row).unwrap_or(i32::MAX);
                let actual_bounds = table::rendered_table_row_bounds(
                    &grid,
                    chunk_start,
                    0,
                    chunk_rows,
                    0,
                    &table_row,
                    row_i32,
                );
                if let Some(plan) = table::resolve_table_selection(
                    &table_row,
                    row_i32,
                    actual_bounds,
                    anchor,
                    cursor,
                ) {
                    let (sel_first_off, sel_last_off) = plan.selected_line_offset_range();
                    let sel_first_row = plan
                        .table_start_row
                        .saturating_add(i32::try_from(sel_first_off).unwrap_or(0))
                        .max(actual_bounds.0);
                    let sel_last_row = plan
                        .table_start_row
                        .saturating_add(i32::try_from(sel_last_off).unwrap_or(0))
                        .min(actual_bounds.1)
                        .max(sel_first_row);
                    let t_first = usize::try_from(sel_first_row.max(0))
                        .unwrap_or(0)
                        .min(geom.total_rows - 1);
                    let t_last = usize::try_from(sel_last_row.max(0))
                        .unwrap_or(0)
                        .min(geom.total_rows - 1)
                        .max(t_first);
                    let t_rows = u16::try_from(t_last - t_first + 1).unwrap_or(u16::MAX);
                    let t_rect = Rect::new(0, 0, geom.rect.width, t_rows);
                    let mut t_grid = Grid::new(t_rect);
                    render_chunk(&mut t_grid, t_rect, lx, t_first, cache);

                    let mut present_offsets = Vec::with_capacity(usize::from(t_rows));
                    for ty in 0..t_rows {
                        let abs_row = t_first.saturating_add(usize::from(ty));
                        let abs_row_i32 = i32::try_from(abs_row).unwrap_or(i32::MAX);
                        if let Some(tr) = t_grid.table_row_at(ty) {
                            let off_i32 = i32::try_from(tr.line_ref.line_offset).unwrap_or(0);
                            if abs_row_i32.saturating_sub(off_i32) == plan.table_start_row
                                && tr.base_col == plan.base_col
                                && table::same_table_meta(&tr.line_ref.table, &plan.table)
                            {
                                present_offsets.push(tr.line_ref.line_offset);
                            }
                        }
                    }
                    if !present_offsets.is_empty() {
                        present_offsets.sort_unstable();
                        present_offsets.dedup();
                        lines.extend(table::extract_table_lines(
                            &t_grid,
                            t_first,
                            &plan,
                            &present_offsets,
                        ));
                        prev_reached_end = false;
                        let table_end_in_sel = usize::try_from(plan.table_end_row.max(0))
                            .unwrap_or(row)
                            .min(last_row)
                            .max(row);
                        let next_row = table_end_in_sel.saturating_add(1);
                        if next_row > chunk_end {
                            chunk_start = next_row;
                            break;
                        }
                        row = next_row;
                        continue;
                    }
                }
            }
            let meta = grid.row_meta_at(y);
            if !meta.selectable {
                prev_reached_end = false;
                row = row.saturating_add(1);
                continue;
            }
            let row_i32 = i32::try_from(row).unwrap_or(i32::MAX);
            let max_allowed = meta
                .content_max_col
                .map(|limit| limit.min(geom.rect.width))
                .unwrap_or(geom.rect.width);
            if let Some((eff_col0, eff_col1)) =
                effective_row_bounds(row, start, end, geom.rect.width, meta)
            {
                let (col0, col1) = table::align_wide_char_cols(&grid, y, eff_col0, eff_col1);
                let clamped_col0 = col0.max(meta.content_min_col);
                let clamped_col1 = col1.min(max_allowed.saturating_sub(1));
                let mut line = String::new();
                for col in clamped_col0..=clamped_col1 {
                    let ch = grid.cell(col, y).ch;
                    if ch != CONTINUATION {
                        line.push(ch);
                    }
                }
                let raw_text = line.trim_end().to_string();
                let started_at_content_min = clamped_col0 == meta.content_min_col;
                let reached_row_end = row_i32 < end.0 || eff_col1 >= max_allowed.saturating_sub(1);
                if meta.soft_wrap != crate::ui::markdown_render::SoftWrapJoin::None
                    && prev_reached_end
                    && started_at_content_min
                    && let Some(prev) = lines.last_mut()
                {
                    match meta.soft_wrap {
                        crate::ui::markdown_render::SoftWrapJoin::Space => {
                            if !prev.is_empty()
                                && !raw_text.is_empty()
                                && !prev.chars().last().is_some_and(char::is_whitespace)
                                && !raw_text.chars().next().is_some_and(char::is_whitespace)
                            {
                                prev.push(' ');
                            }
                            prev.push_str(&raw_text);
                        }
                        crate::ui::markdown_render::SoftWrapJoin::Direct => {
                            prev.push_str(&raw_text);
                        }
                        crate::ui::markdown_render::SoftWrapJoin::None => {}
                    }
                } else {
                    lines.push(raw_text);
                }
                prev_reached_end = reached_row_end;
            } else if start.0 < end.0 && row_i32 > start.0 && row_i32 < end.0 {
                lines.push(String::new());
                prev_reached_end = false;
            } else {
                prev_reached_end = false;
            }
            row = row.saturating_add(1);
        }
        if row > chunk_end {
            chunk_start = chunk_end.saturating_add(1);
        }
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

/// 将指定内容行区间 `[chunk_start, chunk_start + chunk_rect.height)` 渲染到无滚动条的网格。
fn render_chunk(
    grid: &mut Grid,
    chunk_rect: Rect,
    lx: &Lx,
    chunk_start: usize,
    cache: &mut PaneCache,
) {
    if let Some(page) = lx.task.as_ref() {
        if page.tab == TaskTab::Agents {
            let Some(run) = page
                .detail_agent_index(&lx.agents)
                .and_then(|index| lx.agents.runs.get(index))
            else {
                return;
            };
            if run.chat.messages.is_empty() {
                if chunk_start == 0 {
                    task::agents::draw_empty_detail(grid, chunk_rect, run, lx.chat.loading_frame);
                }
            } else {
                let source = history::HistorySource::from_run(run);
                let body_rect = Rect::new(
                    0,
                    0,
                    chunk_rect.width.saturating_add(history::SCROLLBAR_COLUMNS),
                    chunk_rect.height,
                );
                history::render_source_ready(grid, body_rect, source, chunk_start, cache);
            }
        } else if page.tab == TaskTab::Btw {
            let Some(thread) = lx.btw.active_thread() else {
                return;
            };
            if thread.chat.messages.is_empty() {
                return;
            }
            let source = history::HistorySource::from_chat(&thread.chat, &thread.compact)
                .with_surface(history::HistorySurface::Btw);
            let body_rect = Rect::new(
                0,
                0,
                chunk_rect.width.saturating_add(history::SCROLLBAR_COLUMNS),
                chunk_rect.height,
            );
            history::render_source_ready(grid, body_rect, source, chunk_start, cache);
        } else if page.tab == TaskTab::External {
            task::external::draw_detail_rows(grid, chunk_rect, lx, chunk_start, cache);
        } else {
            task::draw_output_rows(grid, chunk_rect, page, chunk_start);
        }
        return;
    }
    let source = history::HistorySource::from(lx);
    let body_rect = Rect::new(
        0,
        0,
        chunk_rect.width.saturating_add(history::SCROLLBAR_COLUMNS),
        chunk_rect.height,
    );
    history::render_source_ready(grid, body_rect, source, chunk_start, cache);
}

/// 计算单行在选区与 `GridRowMeta` 约束下的有效列区间 `(col0, col1)`（闭区间）。
/// 不可选行或选区完全落在装饰槽内时返回 `None`。
fn effective_row_bounds(
    row: usize,
    start: (i32, u16),
    end: (i32, u16),
    width: u16,
    meta: super::grid::GridRowMeta,
) -> Option<(u16, u16)> {
    if !meta.selectable {
        return None;
    }
    let (raw_col0, raw_col1) = row_col_bounds(row, start, end, width)?;
    let max_allowed = meta
        .content_max_col
        .map(|limit| limit.min(width))
        .unwrap_or(width);
    if max_allowed == 0 || meta.content_min_col >= max_allowed {
        return None;
    }
    let col0 = raw_col0.max(meta.content_min_col);
    let col1 = raw_col1.min(max_allowed - 1);
    (col0 <= col1).then_some((col0, col1))
}

/// 单行在选区 `(start, end)` 内的包含列范围 `(col0, col1)`（钳到 `0..width`）。
fn row_col_bounds(
    row: usize,
    start: (i32, u16),
    end: (i32, u16),
    width: u16,
) -> Option<(u16, u16)> {
    let row_i32 = i32::try_from(row).ok()?;
    if row_i32 < start.0 || row_i32 > end.0 || width == 0 {
        return None;
    }
    let max_col = width - 1;
    let col0 = if row_i32 == start.0 { start.1 } else { 0 };
    let col1 = if row_i32 == end.0 {
        end.1.min(max_col)
    } else {
        max_col
    };
    (col0 <= col1 && col0 <= max_col).then_some((col0, col1))
}
