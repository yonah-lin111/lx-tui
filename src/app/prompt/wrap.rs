//! 编辑器共享软折行引擎：列表悬挂缩进、围栏识别与 ASCII 词边界软折（纯函数，无 UI 依赖）。
//!
//! 供右侧 `Prompt` 编辑器与 `lx` 输入框共同使用，保证两处视觉折行、坐标映射与项间呼吸空行语义一致。

use super::list::parse_list_item;
use super::text::{char_width, display_width, is_fence};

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
    pub(crate) is_list: bool,
    /// 行首前导空格数（用于区分父项与更深缩进子项）。
    pub(crate) indent: usize,
    /// 是否为无正文的字段头（空项或以 `:` / `：` 结尾，如 `- Reference:`、`- Notes:`）。
    pub(crate) empty_header: bool,
    /// 列表标记结束字节偏移（首行词折断点不得回退到此偏移及之前，避免孤儿标记）。
    pub(crate) marker_end: usize,
    /// 续行悬挂缩进列数（窄窗自动降级为 0）。
    pub(crate) hang: u16,
}

/// 判定两条相邻逻辑行之间是否插入纯视觉呼吸空行：
///
/// - 两条均须为列表项（非空行、非围栏、非展开芯片预览）；
/// - 缩进加深（父项 → 首条子项，如 `- Notes:` 后接 `  - ...`）不插空行，保持父子贴合；
/// - 上一条为无正文的字段头（如 `- Reference:` 后接 `- Location:`）不插空行，保持空模板骨架紧凑；
/// - 其余相邻列表项（无论单行还是多行）统一插入 1 行纯视觉呼吸空行。
pub(crate) fn should_insert_list_spacer(prev: ListWrapMeta, curr: ListWrapMeta) -> bool {
    prev.is_list && curr.is_list && curr.indent <= prev.indent && !prev.empty_header
}

/// 按原始逻辑行扫描围栏代码块归属（`true` 表示围栏起止行或围栏内部行）。
pub(crate) fn fence_lines(masked: &str) -> Vec<bool> {
    let mut in_fence = false;
    masked
        .split('\n')
        .map(|line| {
            if is_fence(line) {
                in_fence = !in_fence;
                true
            } else {
                in_fence
            }
        })
        .collect()
}

/// 计算单条逻辑行的列表悬挂缩进元数据。
///
/// `allow_list` 为假时（围栏代码块、展开芯片预览、模板起止行、纯文本或 Shell 输入模式）
/// 直接返回非列表元数据，不触发悬挂缩进与虚拟项间空行。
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
    let body = segment[item.marker_end..].trim();
    let empty_header = body.is_empty() || body.ends_with(':') || body.ends_with('：');
    ListWrapMeta {
        is_list: true,
        indent: item.indent,
        empty_header,
        marker_end: item.marker_end,
        hang,
    }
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
mod tests {
    use super::*;

    fn slice_texts<'a>(segment: &'a str, slices: &[WrappedSlice]) -> Vec<(&'a str, u16)> {
        slices
            .iter()
            .map(|s| (&segment[s.start..s.end], s.hang))
            .collect()
    }

    #[test]
    fn list_meta_handles_bullet_ordered_task_and_narrow_fallback() {
        assert_eq!(
            list_wrap_meta("  - hello", 20, true),
            ListWrapMeta {
                is_list: true,
                indent: 2,
                empty_header: false,
                marker_end: 4,
                hang: 4,
            }
        );
        assert_eq!(
            list_wrap_meta("10. item", 20, true),
            ListWrapMeta {
                is_list: true,
                indent: 0,
                empty_header: false,
                marker_end: 4,
                hang: 4,
            }
        );
        assert_eq!(
            list_wrap_meta("  - [x] done", 20, true),
            ListWrapMeta {
                is_list: true,
                indent: 2,
                empty_header: false,
                marker_end: 8,
                hang: 8,
            }
        );
        // 窄宽下扣除 hang 后不足 MIN_CONT_WIDTH (4) 时降级为 hang = 0，但仍保留 is_list。
        assert_eq!(
            list_wrap_meta("  - [x] done", 10, true),
            ListWrapMeta {
                is_list: true,
                indent: 2,
                empty_header: false,
                marker_end: 8,
                hang: 0,
            }
        );
        // 禁止列表排版时返回默认空元数据。
        assert_eq!(
            list_wrap_meta("  - hello", 20, false),
            ListWrapMeta::default()
        );
    }

    #[test]
    fn spacer_rule_spaces_single_and_multiline_siblings_while_keeping_headers_and_children_tight() {
        let header_ref = list_wrap_meta("- Reference:", 40, true);
        let header_loc = list_wrap_meta("- Location:", 40, true);
        let header_notes = list_wrap_meta("- Notes：", 40, true);
        let filled_ref = list_wrap_meta("- Reference: @src/main.rs", 40, true);
        let child_short = list_wrap_meta("  - 单行子项", 40, true);
        let child_next = list_wrap_meta("  - 下一条子项", 40, true);
        let parent_body = list_wrap_meta("- 第一阶段", 40, true);

        // 空字段头之间保持紧凑，不插空行。
        assert!(!should_insert_list_spacer(header_ref, header_loc));
        assert!(!should_insert_list_spacer(header_loc, header_notes));
        // 父标题 / 父项紧跟更深缩进首条子项，不插空行。
        assert!(!should_insert_list_spacer(header_notes, child_short));
        assert!(!should_insert_list_spacer(parent_body, child_short));
        // 同级子项无论单行还是多行，统一插空行。
        assert!(should_insert_list_spacer(child_short, child_next));
        // 缩进回退到外层列表项（子项结束 → 下一个字段头），插空行。
        assert!(should_insert_list_spacer(child_next, header_loc));
        // 已填写内容的字段后接下一个字段，插空行。
        assert!(should_insert_list_spacer(filled_ref, header_loc));
    }

    #[test]
    fn wraps_list_with_hanging_indent_and_ascii_word_boundary() {
        let line = "  - 需要委派 explore 工具";
        let meta = list_wrap_meta(line, 16, true);
        let slices = wrap_segment(0, line, 16, meta, true);
        assert_eq!(
            slice_texts(line, &slices),
            vec![("  - 需要委派 ", 0), ("explore 工具", 4)]
        );
        // 所有切片严格连续、零字节丢失。
        assert_eq!(slices[0].end, slices[1].start);
        assert_eq!(slices.last().map(|s| s.end), Some(line.len()));
    }

    #[test]
    fn keeps_cjk_full_width_wrapping_without_backtracking_to_earlier_space() {
        let line = "  - 调整 lx 请求超时逻辑";
        // "  - "(4) + "调整 "(5) + "lx "(3) + "请求"(4) = 16 列，下一字为 "超"（非 ASCII），直接满宽折行。
        let meta = list_wrap_meta(line, 16, true);
        let slices = wrap_segment(0, line, 16, meta, true);
        assert_eq!(
            slice_texts(line, &slices),
            vec![("  - 调整 lx 请求", 0), ("超时逻辑", 4)]
        );
    }

    #[test]
    fn overlong_ascii_token_falls_back_to_character_cut_without_orphan_marker() {
        let line = "  - superlongidentifier";
        let meta = list_wrap_meta(line, 12, true);
        let slices = wrap_segment(0, line, 12, meta, true);
        assert_eq!(
            slice_texts(line, &slices),
            vec![("  - superlon", 0), ("gidentif", 4), ("ier", 4)]
        );
    }

    #[test]
    fn fence_lines_marks_open_body_and_close() {
        let doc = "- before\n```rust\n- inside\n```\n- after";
        assert_eq!(fence_lines(doc), vec![false, true, true, true, false]);
    }
}
