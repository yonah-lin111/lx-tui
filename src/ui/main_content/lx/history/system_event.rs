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

/// 判断某行是否为独立成行的协议外层 XML 标签（仅用于 UI 展示清洗，不影响发给模型的原文）。
///
/// 仅匹配纯单标签行（含自闭合如 `<previews/>`），不匹配包含正文的单行开闭标签
/// （如 `<system-update>text</system-update>`）。
fn is_protocol_xml_tag_line(trimmed: &str) -> bool {
    const TAGS: &[&str] = &[
        "system-update",
        "turn_context",
        "runtime_context",
        "previews",
        "subagents",
        "external_agents",
        "reviews",
    ];
    let Some(inner) = trimmed.strip_prefix('<').and_then(|s| s.strip_suffix('>')) else {
        return false;
    };
    if inner.contains('<') || inner.contains('>') {
        return false;
    }
    let name = inner
        .strip_prefix('/')
        .unwrap_or(inner)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    TAGS.contains(&name)
}

/// 识别 Markdown 围栏代码块起始/结束标记（至少 3 个连续 `` ` `` 或 `~`）。
fn fence_marker(trimmed: &str) -> Option<(char, usize)> {
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == ch).count();
    (count >= 3).then_some((ch, count))
}

/// 纯渲染层协议 XML 外壳清洗：
/// - 剥离独立成行的已知协议外层标签（`<system-update>`、`<previews>`、`<subagents>` 等，含自闭合标签）；
/// - 跳过 Markdown 围栏代码块内部行，避免误删或误反转义示例代码；
/// - 还原转义后的 `&lt;/system-update&gt;`；
/// - 去除首尾多余空行，保留正文 Markdown 与行内代码。
pub(super) fn strip_protocol_xml_tags(raw: &str) -> String {
    let mut cleaned_lines: Vec<String> = Vec::new();
    let mut active_fence: Option<(char, usize)> = None;
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some((fence_ch, fence_len)) = active_fence {
            cleaned_lines.push(line.to_string());
            if let Some((ch, len)) = fence_marker(trimmed)
                && ch == fence_ch
                && len >= fence_len
                && trimmed.chars().skip(len).all(char::is_whitespace)
            {
                active_fence = None;
            }
            continue;
        }
        if let Some((ch, len)) = fence_marker(trimmed) {
            // 反引号围栏的 info string 不能含反引号（CommonMark 规则）。
            if ch != '`' || !trimmed[len..].contains('`') {
                active_fence = Some((ch, len));
                cleaned_lines.push(line.to_string());
                continue;
            }
        }
        if is_protocol_xml_tag_line(trimmed) {
            continue;
        }
        cleaned_lines.push(line.replace("&lt;/system-update&gt;", "</system-update>"));
    }
    let start = cleaned_lines
        .iter()
        .position(|line| !line.trim().is_empty())
        .unwrap_or(cleaned_lines.len());
    let end = cleaned_lines
        .iter()
        .rposition(|line| !line.trim().is_empty())
        .map_or(start, |idx| idx + 1);
    cleaned_lines[start..end].join("\n")
}

/// 统一 `Context update` 卡片构建器：
/// - 标题行固定为 `◆ Context update · <类型>`（标题 `style::chat_system_event()`，类型后缀 `style::muted()`，首字母大写：`Directory` / `Model` / `Reasoning`）；
/// - 折叠态：`◆ Context update · <类型>` + 单个 `└─ <单行摘要>`（超宽末尾 `…` 截断，统一 `style::muted()`）；
/// - 展开态：`◆ Context update · <类型>` + `├─ <完整折行摘要>` + `└─ prompt inject:` 与清洗 XML 后的压暗正文；
/// - 点击热区：当存在非空注入正文或折叠摘要被截断时，整卡所有文字行（含标题行与树体行）均可点击切换展开/收起；
///   无正文且摘要未截断时（如 `auto-cd:` 阶段一短路径）不可点击。
pub(super) fn context_update_card(
    width: u16,
    kind: &str,
    summary: &str,
    prompt: Option<&str>,
    expanded: bool,
) -> SystemCard {
    use crate::ui::main_content::lx::history::{StepKind, StepMark};
    use crate::ui::{style, text};
    use unicode_width::UnicodeWidthStr;

    let mark = StepMark::Done.segment(StepKind::System, 0, false);
    let mut header_segments = vec![Segment::new(
        format!("{mark}{}", text::CONTEXT_UPDATE_TITLE),
        style::chat_system_event(),
    )];
    if !kind.trim().is_empty() {
        header_segments.push(Segment::new(format!(" · {}", kind.trim()), style::muted()));
    }
    let header = wrap_spans(&header_segments, usize::from(width));

    let cleaned_prompt = prompt
        .map(strip_protocol_xml_tags)
        .filter(|text| !text.trim().is_empty());

    let avail = usize::from(body_width(width));
    let summary_trimmed = summary.trim();
    let summary_truncated = !summary_trimmed.is_empty() && summary_trimmed.width() > avail;
    let expandable = cleaned_prompt.is_some() || summary_truncated;
    let effective_expanded = expanded && expandable;

    let mut nodes: Vec<Node> = Vec::with_capacity(2);
    if !summary_trimmed.is_empty() {
        if effective_expanded {
            nodes.push(Node::text(summary_trimmed.to_string(), style::muted()));
        } else {
            let single = truncate_single_line_segments(
                &[Segment::new(summary_trimmed.to_string(), style::muted())],
                avail,
            );
            nodes.push(Node::block(vec![single]));
        }
    }

    if effective_expanded && let Some(raw) = cleaned_prompt.as_deref() {
        let mut rows = vec![vec![Segment::new(
            text::CONTEXT_UPDATE_PROMPT_HEADER,
            style::muted(),
        )]];
        let body_lines = super::tool::muted_markdown_lines(raw, body_width(width));
        rows.extend(body_lines);
        nodes.push(Node::block(rows));
    }

    let body = if nodes.is_empty() {
        Layout {
            rows: Vec::new(),
            node_rows: Vec::new(),
            total: 0,
            hidden: 0,
        }
    } else {
        tree::layout(&[Section::fixed(nodes)], width)
    };

    let click = if expandable {
        let mut cols: Vec<Option<(u16, u16)>> = header
            .iter()
            .map(|line| {
                let end = line
                    .iter()
                    .map(|seg| seg.text.width())
                    .sum::<usize>()
                    .min(usize::from(width)) as u16;
                (end > 0).then_some((0, end))
            })
            .collect();
        cols.extend(body.row_cols());
        let rows = header.len() + body.rows.len();
        (rows > 0).then_some(ClickSpan {
            offset: 0,
            rows,
            cols,
        })
    } else {
        None
    };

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
