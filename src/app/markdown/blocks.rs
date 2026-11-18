//! 统一块扫描：一次性识别代码围栏，再识别顶层 `&&&`（仅首个）与顶层 `+++`（平级）。
//!
//! 纯函数、无 IO。行角色用 `BlockKind` + `Start/Middle/End` 表示；块之间互不嵌套。
//! 未闭合块延伸到文末。

use super::supple::{parse_supple_end_line, parse_supple_start_line};
use super::template::{
    TemplateStatus, is_title_line, parse_template_end_line, parse_template_start_line,
    parse_worktree_line,
};

/// 块类型：任务块 `&&&`、补充块 `+++`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Template,
    Supple,
}

/// 块内行角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockRole {
    Start,
    Middle,
    End,
}

/// 单行块归属信息（`start`/`end` 为所属块的逻辑行索引，端点含）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockLineInfo {
    pub kind: BlockKind,
    pub role: BlockRole,
    pub start: usize,
    pub end: usize,
    /// `&&&` 状态；`+++` 恒为 `Todo`。
    pub status: TemplateStatus,
    /// 块结构分割行（标题下或绑定行上的空行）。
    pub separator: bool,
    /// 所属块是否已闭合。
    pub closed: bool,
}

/// 一个已识别的块范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockSpan {
    pub kind: BlockKind,
    pub start: usize,
    pub end: usize,
    pub status: TemplateStatus,
    /// 是否已闭合；未闭合块不产生 End 角色。
    pub closed: bool,
}

/// 一次全文扫描结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockScan {
    pub infos: Vec<Option<BlockLineInfo>>,
    pub spans: Vec<BlockSpan>,
}

/// 模板块状态计数：仅统计闭合的顶层 `&&&`（`+++`、代码围栏与未闭合块不纳入）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TemplateCounts {
    pub todo: usize,
    pub in_progress: usize,
    pub done: usize,
}

impl TemplateCounts {
    /// 合并两组计数（跨页聚合）。
    pub fn merge(self, other: Self) -> Self {
        Self {
            todo: self.todo + other.todo,
            in_progress: self.in_progress + other.in_progress,
            done: self.done + other.done,
        }
    }

    /// 是否全部为零。
    pub fn is_empty(self) -> bool {
        self.todo == 0 && self.in_progress == 0 && self.done == 0
    }
}

/// 统计正文的闭合顶层模板块状态；未闭合块不纳入完成情况。
pub fn template_counts(text: &str) -> TemplateCounts {
    let mut counts = TemplateCounts::default();
    for span in block_spans(text) {
        if span.kind != BlockKind::Template || !span.closed {
            continue;
        }
        match span.status {
            TemplateStatus::Todo => counts.todo += 1,
            TemplateStatus::InProgress => counts.in_progress += 1,
            TemplateStatus::Done => counts.done += 1,
        }
    }
    counts
}

/// 读取文本中首个闭合顶层 `&&&` 模板块的状态；无闭合模板块时返回 None。
pub fn first_closed_template_status(text: &str) -> Option<TemplateStatus> {
    block_spans(text)
        .into_iter()
        .find(|span| span.kind == BlockKind::Template && span.closed)
        .map(|span| span.status)
}

/// 将文本中首个闭合顶层 `&&&` 模板块改写为指定状态；无闭合块或状态未变化返回 None。
pub fn set_first_closed_template_status(text: &str, status: TemplateStatus) -> Option<String> {
    let span = block_spans(text)
        .into_iter()
        .find(|span| span.kind == BlockKind::Template && span.closed)?;
    if span.status == status {
        return None;
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    let line = *lines.get(span.end)?;
    let updated_line = super::template::set_template_end_status(line, status)?;
    let owned: Vec<String> = lines
        .drain(..)
        .enumerate()
        .map(|(idx, item)| {
            if idx == span.end {
                updated_line.clone()
            } else {
                item.to_string()
            }
        })
        .collect();
    Some(owned.join("\n"))
}

/// 光标所处的块上下文；决定斜杠命令的可见性。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockContext {
    /// 普通正文（不在任何块内）。
    Normal,
    /// `&&&` 任务块内。
    Template,
    /// `+++` 补充块内。
    Supple,
}

/// 当前打开的块：类型与起始行。
#[derive(Clone, Copy)]
enum Open {
    Template(usize),
    Supple(usize),
}

/// 扫描全文，返回每行块归属与块范围。
pub fn block_scan(text: &str) -> BlockScan {
    let lines: Vec<&str> = text.split('\n').collect();
    let infos = vec![None; lines.len()];
    let mut spans: Vec<BlockSpan> = Vec::new();
    let mut fence: Option<(u8, usize)> = None;
    let mut open: Option<Open> = None;
    // 已出现过 `&&&`（含未闭合）：之后的 `&&&` 起始行按普通文本处理（一页一个任务块）。
    let mut template_seen = false;

    for (index, line) in lines.iter().enumerate() {
        if let Some((marker, length)) = fence {
            if fence_delimiter(line).is_some_and(|(m, l)| m == marker && l >= length) {
                fence = None;
            }
            continue;
        }
        if let Some(delim) = fence_delimiter(line) {
            fence = Some(delim);
            continue;
        }
        match open {
            Some(Open::Template(start)) => {
                if let Some(end) = parse_template_end_line(line) {
                    spans.push(BlockSpan {
                        kind: BlockKind::Template,
                        start,
                        end: index,
                        status: end.status,
                        closed: true,
                    });
                    open = None;
                }
            }
            Some(Open::Supple(start)) => {
                if parse_supple_end_line(line).is_some() {
                    spans.push(BlockSpan {
                        kind: BlockKind::Supple,
                        start,
                        end: index,
                        status: TemplateStatus::Todo,
                        closed: true,
                    });
                    open = None;
                }
            }
            None => {
                if !template_seen && parse_template_start_line(line).is_some() {
                    template_seen = true;
                    open = Some(Open::Template(index));
                } else if parse_supple_start_line(line).is_some() {
                    open = Some(Open::Supple(index));
                }
            }
        }
    }

    let last = lines.len().saturating_sub(1);
    match open {
        Some(Open::Template(start)) => spans.push(BlockSpan {
            kind: BlockKind::Template,
            start,
            end: last,
            status: TemplateStatus::Todo,
            closed: false,
        }),
        Some(Open::Supple(start)) => spans.push(BlockSpan {
            kind: BlockKind::Supple,
            start,
            end: last,
            status: TemplateStatus::Todo,
            closed: false,
        }),
        None => {}
    }

    let mut scan = BlockScan { infos, spans };
    fill_roles(&mut scan);
    mark_separators(&lines, &mut scan);
    scan
}

/// 逐行块归属（便捷入口）。
pub fn block_line_infos(text: &str) -> Vec<Option<BlockLineInfo>> {
    block_scan(text).infos
}

/// 填充行归属：块之间互不重叠，按文档顺序一轮遍历。
fn fill_roles(scan: &mut BlockScan) {
    for span in &scan.spans {
        for line in span.start..=span.end {
            let Some(slot) = scan.infos.get_mut(line) else {
                continue;
            };
            let role = if line == span.start {
                BlockRole::Start
            } else if span.closed && line == span.end {
                BlockRole::End
            } else {
                BlockRole::Middle
            };
            *slot = Some(BlockLineInfo {
                kind: span.kind,
                role,
                start: span.start,
                end: span.end,
                status: span.status,
                separator: false,
                closed: span.closed,
            });
        }
    }
}

/// 标记块结构分割行：标题行之下或 `{wt:}` 绑定行之上的块内空行。
fn mark_separators(lines: &[&str], scan: &mut BlockScan) {
    for index in 0..scan.infos.len() {
        let Some(info) = scan.infos[index] else {
            continue;
        };
        if info.role != BlockRole::Middle
            || !lines.get(index).is_some_and(|line| line.trim().is_empty())
        {
            continue;
        }
        let after_title = index > 0
            && scan
                .infos
                .get(index - 1)
                .copied()
                .flatten()
                .is_some_and(|prev| {
                    prev.kind == info.kind
                        && lines.get(index - 1).is_some_and(|line| is_title_line(line))
                });
        let before_binding = scan
            .infos
            .get(index + 1)
            .copied()
            .flatten()
            .is_some_and(|next| {
                next.kind == info.kind
                    && lines
                        .get(index + 1)
                        .is_some_and(|line| parse_worktree_line(line).is_some())
            });
        if (after_title || before_binding)
            && let Some(Some(slot)) = scan.infos.get_mut(index)
        {
            slot.separator = true;
        }
    }
}

/// 光标处所在行（按换行计数）。
fn line_index(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].matches('\n').count()
}

/// offset 所在行的块归属；不在块内返回 None。
pub fn block_at(text: &str, offset: usize) -> Option<BlockLineInfo> {
    if offset > text.len() || !text.is_char_boundary(offset) {
        return None;
    }
    let line = line_index(text, offset);
    block_line_infos(text).get(line).copied().flatten()
}

/// offset 的块上下文。
pub fn block_context(text: &str, offset: usize) -> BlockContext {
    match block_at(text, offset).map(|info| info.kind) {
        Some(BlockKind::Template) => BlockContext::Template,
        Some(BlockKind::Supple) => BlockContext::Supple,
        None => BlockContext::Normal,
    }
}

/// offset 所在的块范围；不在块内返回 None。
pub fn block_span_at(text: &str, offset: usize) -> Option<BlockSpan> {
    let info = block_at(text, offset)?;
    Some(BlockSpan {
        kind: info.kind,
        start: info.start,
        end: info.end,
        status: info.status,
        closed: info.closed,
    })
}

/// offset 所在补充块（`+++`）的起始逻辑行；不在补充块内返回 None。
pub fn supple_block_start_at(text: &str, offset: usize) -> Option<usize> {
    let span = block_span_at(text, offset)?;
    (span.kind == BlockKind::Supple).then_some(span.start)
}

/// 全部块范围（文档顺序）。
pub fn block_spans(text: &str) -> Vec<BlockSpan> {
    block_scan(text).spans
}

/// 指定逻辑行所在的块范围。
pub fn block_span_at_line(text: &str, line: usize) -> Option<BlockSpan> {
    let info = block_scan(text).infos.get(line).copied().flatten()?;
    Some(BlockSpan {
        kind: info.kind,
        start: info.start,
        end: info.end,
        status: info.status,
        closed: info.closed,
    })
}

/// 删除整个块并最多吸收一侧空行的字节范围：优先吞掉块后一个换行与其后的空行，
/// 文末块则吞掉块前一个换行。
pub fn block_deletion_range(text: &str, span: BlockSpan) -> std::ops::Range<usize> {
    let mut from = line_start_at(text, span.start);
    let mut to = line_end_at(text, span.end);
    if to < text.len() {
        to += 1;
        if text[to..].starts_with('\n') {
            to += 1;
        }
    } else if from > 0 {
        from -= 1;
        if from > 0 && text[..from].ends_with('\n') {
            from -= 1;
        }
    }
    from..to
}

/// 逻辑行起始字节偏移（越界返回文末）。
pub(super) fn line_start_at(text: &str, line: usize) -> usize {
    let mut start = 0;
    for (index, content) in text.split('\n').enumerate() {
        if index == line {
            return start;
        }
        start += content.len() + 1;
    }
    text.len()
}

/// 逻辑行结束字节偏移（不含换行；越界返回文末）。
pub(super) fn line_end_at(text: &str, line: usize) -> usize {
    let mut start = 0;
    for (index, content) in text.split('\n').enumerate() {
        if index == line {
            return start + content.len();
        }
        start += content.len() + 1;
    }
    text.len()
}

/// 代码围栏定界行：至多 3 个前导空格后的至少 3 个同种 `` ` ``/`~`。
pub fn fence_delimiter(line: &str) -> Option<(u8, usize)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let marker = trimmed.bytes().next()?;
    if marker != b'`' && marker != b'~' {
        return None;
    }
    let length = trimmed.bytes().take_while(|byte| *byte == marker).count();
    (length >= 3).then_some((marker, length))
}

#[cfg(test)]
mod tests;
