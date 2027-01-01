//! 系统事件卡片（`/compact`、`/model`、`/rewind`）共用的「标题 + 树体」排版。
//!
//! ```text
//! ◆ Model switched
//!   ├─ model: gpt-5 · 16:59
//!   ├─ instructions: core/model, core/agents_md
//!   └─ switched Claude Sonnet 4 -> GPT-5
//!      … 6 more lines
//! ```
//!
//! 标题是唯一不带连接符的行（菱形标记 + 事件名，`chat_system_event`）；元信息节点始终可见，
//! 只有正文内容（压缩摘要 / 注入提示词）按工具卡同一套预算折叠：折叠态保留前
//! [`super::tool::tree::Preview`] 行 + `… N more lines`，展开后铺开全部。
//! 树体走 [`tree`]（`├─` / `└─` / `│`），行数、点击面与绘制都从同一份 [`SystemCard`]
//! 取：点击面只覆盖可折叠正文（与命令卡片参数/输出的点击区同一口径），标题与元信息
//! 不响应点击。

use ratatui::layout::Rect;

use crate::ui::main_content::lx::Grid;
use crate::ui::main_content::lx::history::tool::tree::{self, Layout, Node, Preview, Section};
use crate::ui::main_content::lx::history::tool::{Segment, put_segments, wrap_spans};

use super::visible_row;

/// 内容折叠预算：折叠态保留前 N 个物理行（与普通工具详情同一口径）。
pub(super) const CONTENT_PREVIEW_ROWS: usize = 2;

/// 一张系统事件卡片：标题行（已折行）+ 树体（已排版）。
#[derive(Debug)]
pub(crate) struct SystemCard {
    header: Vec<Vec<Segment>>,
    body: Layout,
    /// 可折叠正文在卡片内的行区间与逐行文字列（相对卡首，含 `… N more lines` 提示行）。
    click: Option<ClickSpan>,
    /// 合并组内每条各自可折叠的点击区：`(event_id, expanded, span)`。
    extra_clicks: Vec<(String, bool, ClickSpan)>,
}

/// 可折叠正文的点击范围：起始行、行数与逐行文字列区间。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ClickSpan {
    pub(super) offset: usize,
    pub(super) rows: usize,
    pub(super) cols: Vec<Option<(u16, u16)>>,
}

/// 将标题分段裁剪到单行（超出 `max_width` 时以 `…` 截断），确保折叠态卡片严格占 1 行。
fn truncate_single_line_segments(segments: &[Segment], max_width: usize) -> Vec<Segment> {
    let limit = max_width.max(1);
    let total_w: usize = segments
        .iter()
        .map(|seg| unicode_width::UnicodeWidthStr::width(seg.text.as_str()))
        .sum();
    if total_w <= limit {
        return segments.to_vec();
    }
    let ellipsis_budget = limit.saturating_sub(1);
    let mut out = Vec::new();
    let mut used = 0usize;
    for seg in segments {
        let mut buf = String::new();
        for ch in seg.text.chars() {
            let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
            if used + cw > ellipsis_budget {
                if !buf.is_empty() {
                    out.push(Segment::new(buf, seg.style));
                }
                out.push(Segment::new("…", seg.style));
                return out;
            }
            buf.push(ch);
            used += cw;
        }
        if !buf.is_empty() {
            out.push(Segment::new(buf, seg.style));
        }
    }
    out
}

/// `Context update` 卡片中的单行变更摘要（如 `Directory · User`、`Model`、`Reasoning`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ChangeLine<'a> {
    pub label: &'a str,
    pub from: Option<&'a str>,
    pub to: &'a str,
}

/// 统计冻结提示词片段的逻辑行数（不随终端宽度变化，末尾换行不额外计空行）。
pub(super) fn prompt_logical_lines(prompt: &str) -> usize {
    let trimmed = prompt.trim_end_matches(['\r', '\n']);
    if trimmed.trim().is_empty() {
        return 0;
    }
    trimmed.lines().count().max(1)
}

/// 统一 `Context update` 卡片构建器（design §4.1 / §4.1.1 / §4.2）：
/// - 标题行：`◆ Context update`（统一使用 `StepMark::Done` + `StepKind::System`）；
/// - 固定变更摘要行（不可点击）；
/// - 若存在非空 `prompt`，末节点首行固定为 `Prompt · N lines`（窄屏退为 `Prompt`），
///   展开后将压暗正文挂到该末节点的续行（`└─` 续行不补竖线）；
/// - 点击热区**仅覆盖 `Prompt` 标签所在单行的文本列**，不影响其他 `SystemCard` 调用方。
pub(super) fn context_update_card(
    width: u16,
    changes: &[ChangeLine<'_>],
    prompt: Option<&str>,
    expanded: bool,
) -> SystemCard {
    use crate::ui::main_content::lx::history::{StepKind, StepMark};
    use crate::ui::{style, text};
    use unicode_width::UnicodeWidthStr;

    let mark = StepMark::Done.segment(StepKind::System, 0, false);
    let header_segments = vec![Segment::new(
        format!("{mark}{}", text::CONTEXT_UPDATE_TITLE),
        style::chat_system_event(),
    )];
    let header = wrap_spans(&header_segments, usize::from(width));

    let label_col = changes
        .iter()
        .map(|item| item.label.width())
        .max()
        .unwrap_or(0);

    let mut nodes: Vec<Node> = Vec::with_capacity(changes.len() + 1);
    for item in changes {
        let pad = label_col.saturating_sub(item.label.width()) + 3;
        let mut segs = vec![Segment::new(
            format!("{}{}", item.label, " ".repeat(pad)),
            style::muted(),
        )];
        match item.from.map(str::trim).filter(|s| !s.is_empty()) {
            Some(prev) => {
                segs.push(Segment::new(prev, style::muted()));
                segs.push(Segment::new(" -> ", style::chat_system_event()));
                segs.push(Segment::new(item.to, style::muted()));
            }
            None => {
                segs.push(Segment::new("-> ", style::chat_system_event()));
                segs.push(Segment::new(item.to, style::muted()));
            }
        }
        nodes.push(Node::new(segs));
    }

    let prompt_text = prompt
        .map(|p| p.trim_end_matches(['\r', '\n']))
        .filter(|p| !p.trim().is_empty());
    let prompt_node_index = prompt_text.map(|raw| {
        let line_count = prompt_logical_lines(raw);
        let avail = usize::from(body_width(width));
        let full_label = text::context_update_prompt_header(line_count, false);
        let label = if full_label.width() <= avail {
            full_label
        } else {
            text::context_update_prompt_header(line_count, true)
        };
        let mut rows = vec![vec![Segment::new(label, style::chat_system_event())]];
        if expanded {
            let body_lines = super::tool::muted_markdown_lines(raw, body_width(width));
            rows.extend(body_lines);
        }
        let idx = nodes.len();
        nodes.push(Node::block(rows));
        idx
    });

    let sections = vec![Section::fixed(nodes)];
    let body = tree::layout(&sections, width);

    // 仅将 `Prompt` 标签所在单行的文本列注册为点击热区（展开正文、树连接符、空白均不响应）。
    let click = prompt_node_index.and_then(|node_idx| {
        let row_idx = *body.node_rows.get(node_idx)?;
        let row_col = body.row_cols().get(row_idx).copied().flatten()?;
        Some(ClickSpan {
            offset: header.len() + row_idx,
            rows: 1,
            cols: vec![Some(row_col)],
        })
    });

    SystemCard {
        header,
        body,
        click,
        extra_clicks: Vec::new(),
    }
}

impl SystemCard {
    /// 按宽度排版标题与树体分块；`fixed` 是常显元信息，`content` 是可折叠正文
    /// （已按 [`tree::content_width`] 折好的物理行，空表示没有正文）。
    pub(super) fn new(
        width: u16,
        header: Vec<Segment>,
        fixed: Vec<Node>,
        content: Vec<Vec<Segment>>,
        expanded: bool,
    ) -> Self {
        Self::new_with_preview(
            width,
            header,
            fixed,
            content,
            expanded,
            CONTENT_PREVIEW_ROWS,
        )
    }

    /// 按自定义折叠行数构造系统事件卡片。
    pub(super) fn new_with_preview(
        width: u16,
        header: Vec<Segment>,
        fixed: Vec<Node>,
        content: Vec<Vec<Segment>>,
        expanded: bool,
        preview_rows: usize,
    ) -> Self {
        let foldable = content.len() > preview_rows;
        let fixed_count = fixed.len();
        let mut sections = vec![Section::fixed(fixed)];
        if !content.is_empty() {
            sections.push(Section::new(
                vec![Node::block(content)],
                (!expanded).then(|| Preview::head(preview_rows)),
            ));
        }
        let header = wrap_spans(&header, usize::from(width));
        let body = tree::layout(&sections, width);
        // 只有正文确实超出折叠预算时才登记点击面：点击区从正文首个物理行到卡片末尾
        // （含折叠提示行），标题与元信息保持不可点击。
        let click = foldable
            .then(|| {
                let first = body.node_rows.get(fixed_count).copied().unwrap_or(0);
                ClickSpan {
                    offset: header.len() + first,
                    rows: body.rows.len().saturating_sub(first),
                    cols: body.row_cols().get(first..).unwrap_or(&[]).to_vec(),
                }
            })
            .filter(|span| span.rows > 0);
        Self {
            header,
            body,
            click,
            extra_clicks: Vec::new(),
        }
    }

    /// 可整体折叠/展开的卡片（如 `◆ Context injected`）：
    /// 折叠态仅展示标题行（无 `├─`/`└─`），点击标题行展开；展开态展示标题 + 树体节点，点击整卡任意行收起。
    pub(super) fn collapsible_sections(
        width: u16,
        header: Vec<Segment>,
        nodes: Vec<Node>,
        expanded: bool,
    ) -> Self {
        let has_nodes = !nodes.is_empty();
        let header = if expanded {
            wrap_spans(&header, usize::from(width))
        } else {
            vec![truncate_single_line_segments(&header, usize::from(width))]
        };
        let body = if expanded && has_nodes {
            let sections = vec![Section::fixed(nodes)];
            tree::layout(&sections, width)
        } else {
            Layout {
                rows: Vec::new(),
                node_rows: Vec::new(),
                total: 0,
                hidden: 0,
            }
        };
        let mut cols: Vec<Option<(u16, u16)>> = header
            .iter()
            .map(|line| {
                let end = line
                    .iter()
                    .map(|seg| unicode_width::UnicodeWidthStr::width(seg.text.as_str()))
                    .sum::<usize>()
                    .min(usize::from(width)) as u16;
                (end > 0).then_some((0, end))
            })
            .collect();
        cols.extend(body.row_cols());
        let rows = header.len() + body.rows.len();
        let click = (rows > 0 && has_nodes).then_some(ClickSpan {
            offset: 0,
            rows,
            cols,
        });
        Self {
            header,
            body,
            click,
            extra_clicks: Vec::new(),
        }
    }

    /// 由外部已排好的合并组树行构造卡片（多条 Hook 合并组专用）。
    pub(super) fn from_group_rows(
        width: u16,
        header: Vec<Segment>,
        rows: Vec<tree::Row>,
        extra_clicks: Vec<(String, bool, ClickSpan)>,
    ) -> Self {
        let header = wrap_spans(&header, usize::from(width));
        let body = Layout {
            rows,
            node_rows: Vec::new(),
            total: 0,
            hidden: 0,
        };
        Self {
            header,
            body,
            click: None,
            extra_clicks,
        }
    }

    /// 卡片占用的物理行数（标题 + 树体）。
    pub(super) fn rows(&self) -> usize {
        self.header.len() + self.body.rows.len()
    }

    /// 可折叠正文的点击区（相对卡首）；没有可折叠内容时为 None。
    pub(super) fn click_span(&self) -> Option<ClickSpan> {
        self.click.clone()
    }

    /// 合并组内各条目独立的可折叠点击区。
    pub(super) fn extra_click_spans(&self) -> &[(String, bool, ClickSpan)] {
        &self.extra_clicks
    }

    /// 指定树体节点的精确点击区（相对卡首，兼容标题与节点多行折行及文字宽度）。
    pub(super) fn node_click_span(&self, node_index: usize) -> Option<ClickSpan> {
        let start = *self.body.node_rows.get(node_index)?;
        let end = self
            .body
            .node_rows
            .get(node_index + 1)
            .copied()
            .unwrap_or(self.body.rows.len());
        if end <= start {
            return None;
        }
        Some(ClickSpan {
            offset: self.header.len().saturating_add(start),
            rows: end - start,
            cols: self.body.row_cols().get(start..end).unwrap_or(&[]).to_vec(),
        })
    }

    /// 绘制并推进内容行号；行数恒等于 [`Self::rows`]。
    pub(super) fn draw(
        &self,
        grid: &mut Grid,
        content: Rect,
        scroll: usize,
        row_index: &mut usize,
    ) {
        for line in &self.header {
            if let Some(y) = visible_row(content, scroll, *row_index) {
                put_segments(grid, content.x, y, content.width, line);
            }
            *row_index += 1;
        }
        tree::draw(grid, content, scroll, row_index, &self.body.rows);
    }
}

/// 详情正文的可用列数（与 [`tree::layout`] 的折行口径一致）。
pub(super) fn body_width(width: u16) -> u16 {
    u16::try_from(tree::content_width(width)).unwrap_or(u16::MAX)
}
