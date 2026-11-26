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
            marker_end: 4,
            hang: 4,
        }
    );
    assert_eq!(
        list_wrap_meta("10. item", 20, true),
        ListWrapMeta {
            marker_end: 4,
            hang: 4,
        }
    );
    assert_eq!(
        list_wrap_meta("  - [x] done", 20, true),
        ListWrapMeta {
            marker_end: 8,
            hang: 8,
        }
    );
    // 窄宽下扣除 hang 后不足 MIN_CONT_WIDTH (4) 时降级为 hang = 0。
    assert_eq!(
        list_wrap_meta("  - [x] done", 10, true),
        ListWrapMeta {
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
fn fence_lines_marks_open_body_and_close_for_backticks_tildes_and_longer_fences() {
    let doc = "- before\n```rust\n- inside\n```\n- after";
    assert_eq!(fence_lines(doc), vec![false, true, true, true, false]);

    let tilde = "plain\n~~~\n- in tilde\n~~~\nout";
    assert_eq!(fence_lines(tilde), vec![false, true, true, true, false]);

    // 4-backtick outer fence must NOT be closed by 3-backtick or ~~~ inner lines.
    let four = "out\n````md\n```\n~~~\nstill in\n````\nafter";
    assert_eq!(
        fence_lines(four),
        vec![false, true, true, true, true, true, false]
    );
}

#[test]
fn range_touches_fence_detects_cross_boundary_and_tilde_and_respects_trailing_newline() {
    let doc = "hello\n```rust\nlet x = 1;\n```\nworld\n~~~\nlet y = 2;\n~~~";
    // "hello\n" ends right at the fence line start: must NOT touch the fence.
    assert!(!range_touches_fence(doc, 0..5));
    assert!(!range_touches_fence(doc, 0..6));
    // Crossing from "hello" into "```rust" touches the fence.
    assert!(range_touches_fence(doc, 0..8));
    // Inside backtick fence.
    let x_start = doc.find("let x").expect("x");
    assert!(range_touches_fence(doc, x_start..x_start + 10));
    // Plain "world" between fences.
    let w_start = doc.find("world").expect("world");
    assert!(!range_touches_fence(doc, w_start..w_start + 5));
    // Inside tilde fence.
    let y_start = doc.find("let y").expect("y");
    assert!(range_touches_fence(doc, y_start..y_start + 10));
}

#[test]
fn trimmed_subrange_strips_outer_whitespace_and_rejects_empty_or_whitespace() {
    let text = "hello foo bar\n";
    assert_eq!(trimmed_subrange(text, 5..10), Some(6..9));
    assert_eq!(trimmed_subrange(text, 10..14), Some(10..13));
    assert_eq!(trimmed_subrange(text, 5..6), None);
    assert_eq!(trimmed_subrange("   \n  ", 0..6), None);
}

#[test]
fn line_base_indent_and_wrap_indented_segment_align_and_degrade_on_narrow_width() {
    // 列表项优先取前导空格 + 列表标记宽。
    assert_eq!(line_base_indent("  - hello", 20, true), 4);
    assert_eq!(line_base_indent("  - [x] task", 24, true), 8);
    // 非列表缩进行取前导空格宽。
    assert_eq!(line_base_indent("    code", 20, true), 4);
    assert_eq!(line_base_indent("prefix code", 20, true), 0);
    // 窄窗（超过可用宽度的 1/2）自动降级为 0。
    assert_eq!(line_base_indent("    code", 7, true), 0);
    assert_eq!(line_base_indent("  - hello", 7, true), 0);

    // 统一缩进软换行：首片与所有续片均带相同 hang，空行也保留 hang。
    let slices = wrap_indented_segment(10, "abcdefghij", 10, 4);
    assert_eq!(
        slices,
        vec![
            WrappedSlice {
                start: 10,
                end: 16,
                hang: 4,
            },
            WrappedSlice {
                start: 16,
                end: 20,
                hang: 4,
            },
        ]
    );
    let empty = wrap_indented_segment(20, "", 10, 4);
    assert_eq!(
        empty,
        vec![WrappedSlice {
            start: 20,
            end: 20,
            hang: 4,
        }]
    );
}

#[test]
fn paste_continuation_indent_and_indent_pasted_lines_respect_list_spaces_and_fences() {
    let list_buf = "- text\n  - ";
    assert_eq!(paste_continuation_indent(list_buf, list_buf.len()), 4);
    assert_eq!(
        indent_pasted_lines("11111111\n  22222", 4),
        "11111111\n      22222"
    );
    // 空行不补尾随空格。
    assert_eq!(indent_pasted_lines("a\n\nb", 4), "a\n\n    b");
    // 纯空格缩进行取前导空格宽。
    let space_buf = "    ";
    assert_eq!(paste_continuation_indent(space_buf, space_buf.len()), 4);
    // 代码围栏内不改写缩进。
    let fenced_buf = "```rust\n  - ";
    assert_eq!(paste_continuation_indent(fenced_buf, fenced_buf.len()), 0);
}

#[test]
fn paste_continuation_indent_ignores_folded_chip_xml_and_preserves_list_indent() {
    use crate::app::paste::{FoldedKind, encode_pasted_kind, encode_pasted_text};

    // 单行折叠芯片后粘贴：不把折叠标签长度算作幽灵前导空格。
    let single_chip = format!("{} ", encode_pasted_text("hello"));
    assert_eq!(
        paste_continuation_indent(&single_chip, single_chip.len()),
        0
    );

    // 多行折叠芯片后粘贴：不命中芯片内部换行后的缩进或闭合标签长度。
    let multi_chip = format!("{} ", encode_pasted_text("    line1\n        line2"));
    assert_eq!(paste_continuation_indent(&multi_chip, multi_chip.len()), 0);

    // 列表项内的折叠芯片后粘贴：仅按 `"  - "` 的 4 列列表缩进对齐，不吞入遮蔽空格（原 bug 会算出 45）。
    let list_chip = format!(
        "  - {} ",
        encode_pasted_kind(FoldedKind::Code, "fn main() {\n    println!(\"hi\");\n}")
    );
    assert_eq!(paste_continuation_indent(&list_chip, list_chip.len()), 4);
}
