//! 编辑器共享软折行引擎：列表悬挂缩进、围栏识别与 ASCII 词边界软折（纯函数，无 UI 依赖）。
//!
//! 供右侧 `Prompt` 编辑器与 `lx` 输入框共同使用，保证两处视觉折行、坐标映射与项间呼吸空行语义一致。

use super::list::parse_list_item;
use super::text::{char_width, display_width};

/// 续行保留的最小正文字宽：窄窗下若扣除悬挂缩进后剩余不足此宽，则退回 `hang = 0`。
const MIN_CONT_WIDTH: usize = 4;

/// 单条逻辑行软折后产出的一段视觉切片（字节区间相对投影全文，连续不丢字节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WrappedSlice {
    pub(crate) start: usize,
    pub(crate) end: usize,
    /// 续行相对内容起点的悬挂缩进列数（首行与非列表行恒为 0）。
    pub(crate) hang: u16,
}

/// 逻辑行的列表折行元数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct ListWrapMeta {
    /// 列表标记结束字节偏移（首行词折断点不得回退到此偏移及之前，避免孤儿标记）。
    pub(crate) marker_end: usize,
    /// 续行悬挂缩进列数（窄窗自动降级为 0）。
    pub(crate) hang: u16,
}

/// 按原始逻辑行扫描围栏代码块归属（`true` 表示围栏起止行或围栏内部行）。
pub(crate) fn fence_lines(masked: &str) -> Vec<bool> {
    let mut fence: Option<(u8, usize)> = None;
    masked
        .split('\n')
        .map(|line| {
            if let Some((marker, length)) = fence {
                if crate::app::markdown::fence_delimiter(line)
                    .is_some_and(|(m, l)| m == marker && l >= length)
                {
                    fence = None;
                }
                true
            } else if let Some(delim) = crate::app::markdown::fence_delimiter(line) {
                fence = Some(delim);
                true
            } else {
                false
            }
        })
        .collect()
}

/// 检查原始字节区间是否触碰任何围栏代码块（起止围栏行或围栏内正文行）。
pub(crate) fn range_touches_fence(masked_text: &str, range: std::ops::Range<usize>) -> bool {
    if range.start >= range.end || range.end > masked_text.len() {
        return false;
    }
    let fences = fence_lines(masked_text);
    let mut line_start = 0;
    for (idx, line) in masked_text.split('\n').enumerate() {
        let line_end = line_start + line.len();
        let line_span_end = if line_end < masked_text.len() {
            line_end + 1
        } else {
            line_end
        };
        if line_start < range.end
            && range.start < line_span_end
            && fences.get(idx).copied().unwrap_or(false)
        {
            return true;
        }
        if line_span_end >= range.end {
            break;
        }
        line_start = line_end + 1;
    }
    false
}

/// 裁剪字节区间首尾空白，返回非空子区间（保留外侧空格与换行）。
pub(crate) fn trimmed_subrange(
    text: &str,
    range: std::ops::Range<usize>,
) -> Option<std::ops::Range<usize>> {
    let raw = text.get(range.clone())?;
    let lead = raw.len() - raw.trim_start().len();
    let trail = raw.len() - raw.trim_end().len();
    let start = range.start.saturating_add(lead);
    let end = range.end.saturating_sub(trail);
    (start < end).then_some(start..end)
}

/// 计算单条逻辑行的列表悬挂缩进元数据。
///
/// `allow_list` 为假时（围栏代码块、展开芯片预览、模板起止行、纯文本或 Shell 输入模式）
/// 直接返回空元数据，不触发悬挂缩进。
pub(crate) fn list_wrap_meta(segment: &str, row_width: usize, allow_list: bool) -> ListWrapMeta {
    if !allow_list {
        return ListWrapMeta::default();
    }
    let Some(item) = parse_list_item(segment) else {
        return ListWrapMeta::default();
    };
    let raw_hang = display_width(&segment[..item.marker_end]);
    let hang = if raw_hang > 0 && raw_hang.saturating_add(MIN_CONT_WIDTH) <= row_width {
        u16::try_from(raw_hang).unwrap_or(0)
    } else {
        0
    };
    ListWrapMeta {
        marker_end: item.marker_end,
        hang,
    }
}

/// 统计行首前导空白字符（空格/制表符）的显示列宽。
pub(crate) fn leading_space_width(segment: &str) -> usize {
    let mut width = 0usize;
    for ch in segment.chars() {
        if ch == ' ' || ch == '\t' {
            width = width.saturating_add(char_width(ch));
        } else {
            break;
        }
    }
    width
}

/// 计算逻辑行首行的有效缩进列数（用于展开折叠块后续行及带芯片缩进行软折对齐）：
/// - 若 `allow_list` 且首行为 Markdown 列表项，取前导空白 + 列表标记宽度（如 `"  - "` -> 4）；
/// - 否则取行首前导空白显示宽度（如 `"    "` -> 4）；
/// - 窄窗降级：若缩进超过 `row_width / 2` 或剩余宽不足 `MIN_CONT_WIDTH`，降级为 `0`。
pub(crate) fn line_base_indent(segment: &str, row_width: usize, allow_list: bool) -> u16 {
    let raw = if allow_list {
        let meta = list_wrap_meta(segment, row_width, true);
        if meta.marker_end > 0 {
            display_width(&segment[..meta.marker_end])
        } else {
            leading_space_width(segment)
        }
    } else {
        leading_space_width(segment)
    };
    if raw > 0 && raw <= row_width / 2 && raw.saturating_add(MIN_CONT_WIDTH) <= row_width {
        u16::try_from(raw).unwrap_or(0)
    } else {
        0
    }
}

/// 把带有统一左侧缩进 `indent` 的单条逻辑行按 `row_width` 软折为若干连续切片：
/// - 首片与所有软折续片统一携带 `hang = indent`；
/// - 每片可用列宽为 `row_width.saturating_sub(indent).max(1)`；
/// - 空行产出单片 `start == end, hang = indent`；
/// - 所有切片字节区间严格连续，不丢字节。
pub(crate) fn wrap_indented_segment(
    line_start: usize,
    segment: &str,
    row_width: usize,
    indent: u16,
) -> Vec<WrappedSlice> {
    if segment.is_empty() {
        return vec![WrappedSlice {
            start: line_start,
            end: line_start,
            hang: indent,
        }];
    }
    let avail = row_width.saturating_sub(usize::from(indent)).max(1);
    let mut slices = Vec::new();
    let mut pos = 0usize;
    while pos < segment.len() {
        let mut col = 0usize;
        let mut end = pos;
        for (rel, ch) in segment[pos..].char_indices() {
            let cell = char_width(ch);
            if col > 0 && col + cell > avail {
                break;
            }
            col += cell;
            end = pos + rel + ch.len_utf8();
        }
        if end == pos
            && let Some(ch) = segment[pos..].chars().next()
        {
            end = pos + ch.len_utf8();
        }
        slices.push(WrappedSlice {
            start: line_start + pos,
            end: line_start + end,
            hang: indent,
        });
        pos = end;
    }
    slices
}

/// 计算向原始缓冲区 `raw_buffer` 的 `insert_at` 处粘贴多行纯文本时，后续行应补齐的首行缩进空格数：
/// - 若 `insert_at` 位于代码围栏内，返回 `0`（代码块内不改写粘贴缩进）；
/// - 构造全折叠投影后，取 `insert_at` 所在显示行行首至 `insert_at` 的前缀（避免折叠标签遮蔽空格产生幽灵缩进）：
///   - 若为 Markdown 列表项（如 `"  - "`、`"  1. "`、`"  - [ ] "`），取前导空白 + 列表标记宽度；
///   - 否则取行首前导空白宽度；
/// - 钳制到 `insert_at` 所在显示列，避免在缩进中间粘贴时过度右移。
pub(crate) fn paste_continuation_indent(raw_buffer: &str, insert_at: usize) -> usize {
    let offset = insert_at.min(raw_buffer.len());
    if !raw_buffer.is_char_boundary(offset)
        || super::list::in_fence(&crate::app::paste::mask_pasted_text(raw_buffer), offset)
    {
        return 0;
    }
    let proj = crate::app::paste::Projection::new(
        raw_buffer,
        &crate::app::paste::ExpandedPastes::default(),
    );
    let disp_offset = proj.raw_to_display(offset);
    let disp = proj.text();
    let line_start = disp[..disp_offset].rfind('\n').map_or(0, |idx| idx + 1);
    let prefix = &disp[line_start..disp_offset];
    let cursor_col = display_width(prefix);
    let raw_indent = if let Some(item) = parse_list_item(prefix) {
        display_width(&prefix[..item.marker_end])
    } else {
        leading_space_width(prefix)
    };
    raw_indent.min(cursor_col)
}

/// 为粘贴的多行纯文本（先做 `sanitize` 归一化换行）给第 2 行起的非空行补齐 `indent` 个空格。
/// 单行文本或 `indent == 0` 时原样返回。
pub(crate) fn indent_pasted_lines(text: &str, indent: usize) -> String {
    let sanitized = super::text::sanitize(text);
    if indent == 0 || !sanitized.contains('\n') {
        return sanitized;
    }
    let pad = " ".repeat(indent);
    let mut out = String::with_capacity(sanitized.len() + indent * 4);
    for (idx, line) in sanitized.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
            if !line.is_empty() {
                out.push_str(&pad);
            }
        }
        out.push_str(line);
    }
    out
}

/// 把单条逻辑行按 `row_width` 软折为若干连续切片。
///
/// - 续行自动应用 `meta.hang` 悬挂缩进并相应扣减可用宽；
/// - `word_wrap` 为真时，若硬折点落在一个连续 ASCII 非空白片段中间且片段起点位于
///   当前行允许回退的边界之后，则把断点前移到该片段起点；
/// - 绝不吞空格或丢字节，所有切片连续覆盖 `line_start..line_start + segment.len()`。
pub(crate) fn wrap_segment(
    line_start: usize,
    segment: &str,
    row_width: usize,
    meta: ListWrapMeta,
    word_wrap: bool,
) -> Vec<WrappedSlice> {
    if segment.is_empty() {
        return vec![WrappedSlice {
            start: line_start,
            end: line_start,
            hang: 0,
        }];
    }
    let first_width = row_width.max(1);
    let cont_width = row_width.saturating_sub(usize::from(meta.hang)).max(1);
    let mut slices = Vec::new();
    let mut pos = 0usize;
    let mut first = true;
    while pos < segment.len() {
        let avail = if first { first_width } else { cont_width };
        let mut col = 0usize;
        let mut end = pos;
        for (rel, ch) in segment[pos..].char_indices() {
            let cell = char_width(ch);
            if col > 0 && col + cell > avail {
                break;
            }
            col += cell;
            end = pos + rel + ch.len_utf8();
        }
        if end == pos
            && let Some(ch) = segment[pos..].chars().next()
        {
            end = pos + ch.len_utf8();
        }
        if word_wrap && end < segment.len() {
            let min_break = if first { pos.max(meta.marker_end) } else { pos };
            if let Some(adjusted) = backtrack_ascii_word(segment, pos, end, min_break) {
                end = adjusted;
            }
        }
        slices.push(WrappedSlice {
            start: line_start + pos,
            end: line_start + end,
            hang: if first { 0 } else { meta.hang },
        });
        pos = end;
        first = false;
    }
    slices
}

/// 连续 ASCII 非空白字符：属于同一英文词/标识符/路径片段，优先整体移到下一行。
fn is_ascii_word_glue(ch: char) -> bool {
    ch.is_ascii() && !ch.is_ascii_whitespace()
}

/// 当硬折点 `end` 落在连续 ASCII 非空白片段中间时，尝试回退到该片段起点。
fn backtrack_ascii_word(segment: &str, pos: usize, end: usize, min_break: usize) -> Option<usize> {
    let prev = segment[pos..end].chars().next_back()?;
    let next = segment[end..].chars().next()?;
    if !is_ascii_word_glue(prev) || !is_ascii_word_glue(next) {
        return None;
    }
    let mut run_start = end;
    for (rel, ch) in segment[pos..end].char_indices().rev() {
        if is_ascii_word_glue(ch) {
            run_start = pos + rel;
        } else {
            break;
        }
    }
    (run_start > min_break).then_some(run_start)
}

#[cfg(test)]
mod tests;
