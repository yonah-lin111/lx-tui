use crate::app::markdown::ReferKind;

use super::{TrackedSpan, TrackedSpanKind, TrackedSpans};

fn apply(text: &mut String, spans: &mut TrackedSpans, start: usize, end: usize, insert: &str) {
    text.replace_range(start..end, insert);
    spans.apply_edit(start, end, insert, text);
}

#[test]
fn insert_keeps_sorted_non_overlapping_and_span_at_finds_exact_bytes() {
    let text = "check @C:\\Users\\Lenovo\\Desktop\\eol config and /opt/my app/a.conf ";
    let mut spans = TrackedSpans::default();
    let path_start = text.find("/opt/").unwrap();
    let path_end = text.len() - 1;
    spans.insert(path_start..path_end, TrackedSpanKind::PastedPath, text);
    let mention_start = text.find('@').unwrap();
    let mention_end = text.find(" and ").unwrap();
    spans.insert(
        mention_start..mention_end,
        TrackedSpanKind::FileMention,
        text,
    );

    assert_eq!(spans.as_slice().len(), 2);
    assert_eq!(spans.as_slice()[0].range, mention_start..mention_end);
    assert_eq!(spans.as_slice()[1].range, path_start..path_end);

    // 空格和尾段 `config` 都在高亮区间内
    let space_in_mention = text.find(" config").unwrap();
    assert_eq!(
        spans.span_at(space_in_mention).map(|s| s.kind),
        Some(TrackedSpanKind::FileMention)
    );
    assert_eq!(
        spans.span_at(mention_end - 1).map(|s| s.kind),
        Some(TrackedSpanKind::FileMention)
    );
    assert_eq!(spans.span_at(mention_end), None);
    assert_eq!(
        spans.span_at(path_end - 1).map(|s| s.kind),
        Some(TrackedSpanKind::PastedPath)
    );
}

#[test]
fn edit_before_and_after_span_shifts_accurately() {
    let mut text = "@docs/my file.md ".to_string();
    let mut spans = TrackedSpans::default();
    spans.insert(0..16, TrackedSpanKind::FileMention, &text);

    // 前置插入中文，区间自动后移
    apply(&mut text, &mut spans, 0, 0, "请分析 ");
    let prefix = "请分析 ".len();
    assert_eq!(
        spans.as_slice(),
        &[TrackedSpan {
            range: prefix..prefix + 16,
            kind: TrackedSpanKind::FileMention,
        }]
    );

    // 后置继续输入正文，不影响区间
    let tail = text.len();
    apply(&mut text, &mut spans, tail, tail, "这个文档");
    assert_eq!(spans.as_slice()[0].range, prefix..prefix + 16);
}

#[test]
fn insert_at_right_edge_extends_for_non_whitespace_and_stops_for_space() {
    let mut text = "@C:\\Users\\Lenovo\\Desktop\\eol config".to_string();
    let mut spans = TrackedSpans::default();
    let initial_len = text.len();
    spans.insert(0..initial_len, TrackedSpanKind::FileMention, &text);

    // 在路径末尾补打 `\a.txt`：区间自动延伸
    apply(&mut text, &mut spans, initial_len, initial_len, "\\a.txt");
    assert_eq!(spans.as_slice()[0].range, 0..text.len());

    // 在新末尾追加空格：不吞空格
    let before_space = text.len();
    apply(&mut text, &mut spans, before_space, before_space, " ");
    assert_eq!(spans.as_slice()[0].range, 0..before_space);
}

#[test]
fn internal_edit_preserves_span_until_invariant_broken() {
    let mut text = "@docs/my file.md ".to_string();
    let mut spans = TrackedSpans::default();
    spans.insert(0..16, TrackedSpanKind::FileMention, &text);

    // 内部修改文件名：`my` -> `our`
    apply(&mut text, &mut spans, 6, 8, "our");
    assert_eq!(text, "@docs/our file.md ");
    assert_eq!(spans.as_slice()[0].range, 0..17);

    // 删掉开头的 `@`：不满足 FileMention 语义，自动解除书签
    apply(&mut text, &mut spans, 0, 1, "");
    assert!(spans.is_empty());
}

#[test]
fn newline_inside_span_dissolves_span() {
    let mut text = "/opt/my app/config.yaml ".to_string();
    let mut spans = TrackedSpans::default();
    spans.insert(0..23, TrackedSpanKind::PastedPath, &text);

    apply(&mut text, &mut spans, 11, 11, "\n");
    assert!(spans.is_empty());
}

#[test]
fn reference_span_dissolves_when_closing_paren_removed() {
    let mut text = "@[refer-folder](C:\\\\Users\\\\eol config) ".to_string();
    let mut spans = TrackedSpans::default();
    let end = text.len() - 1;
    spans.insert(0..end, TrackedSpanKind::Reference(ReferKind::Folder), &text);
    assert_eq!(spans.as_slice().len(), 1);

    // 删掉右括号，破坏引用闭合
    apply(&mut text, &mut spans, end - 1, end, "");
    assert!(spans.is_empty());
}

#[test]
fn deletion_range_triggers_only_after_trailing_whitespace() {
    let text = "see @C:\\Users\\Lenovo\\Desktop\\eol config ";
    let mut spans = TrackedSpans::default();
    let start = text.find('@').unwrap();
    let end = text.len() - 1;
    spans.insert(start..end, TrackedSpanKind::FileMention, text);

    // 光标在尾随空格之后：整块删除（含空格）
    assert_eq!(
        spans.deletion_range(text, text.len()),
        Some(start..text.len())
    );
    // 光标紧贴路径末尾（无空格）：走普通单字符退格
    assert_eq!(spans.deletion_range(text, end), None);
    // 光标在路径中间空格之后：不误触整块删除
    let mid_space_after = text.find("config").unwrap();
    assert_eq!(spans.deletion_range(text, mid_space_after), None);
}

#[test]
fn register_helpers_handle_mentions_short_refs_and_multi_spaced_paths() {
    let text = "@docs/my file.md @ref/a/b C:\\Users\\eol config /opt/my app/a.conf ";
    let mut spans = TrackedSpans::default();

    spans.register_inserted_mention(0, "@docs/my file.md ", text);
    let short_start = text.find("@ref/").unwrap();
    spans.register_inserted_mention(short_start, "@ref/a/b ", text);

    let paste_start = text.find("C:\\Users").unwrap();
    let parts = vec![
        "C:\\Users\\eol config".to_string(),
        "/opt/my app/a.conf".to_string(),
    ];
    spans.register_pasted_segments(
        paste_start,
        "C:\\Users\\eol config /opt/my app/a.conf ",
        &parts,
        TrackedSpanKind::PastedPath,
        text,
    );

    // `@ref/a/b` 不应被误登记为 FileMention
    assert_eq!(spans.span_at(short_start), None);
    assert_eq!(spans.as_slice().len(), 3);
    assert_eq!(
        spans.as_slice()[0],
        TrackedSpan {
            range: 0..16,
            kind: TrackedSpanKind::FileMention,
        }
    );
    assert_eq!(
        &text[spans.as_slice()[1].range.clone()],
        "C:\\Users\\eol config"
    );
    assert_eq!(
        &text[spans.as_slice()[2].range.clone()],
        "/opt/my app/a.conf"
    );
}

#[test]
fn at_mention_paste_boundary_validates_left_context_and_fence() {
    assert_eq!(super::at_mention_paste_boundary("@", 1), Some(0));
    assert_eq!(super::at_mention_paste_boundary("see @", 5), Some(4));
    assert_eq!(super::at_mention_paste_boundary("[@", 2), Some(1));
    assert_eq!(super::at_mention_paste_boundary("foo@", 4), None);
    assert_eq!(super::at_mention_paste_boundary("@abc", 4), None);
    assert_eq!(super::at_mention_paste_boundary("```\n@", 5), None);
    // 折叠粘贴芯片内部的未闭合围栏不应阻断后续 `@` 合并粘贴
    let chip = "<pasted-text lines=\"2\">```\ncode</pasted-text> @";
    assert_eq!(
        super::at_mention_paste_boundary(chip, chip.len()),
        Some(chip.len() - 1)
    );
}

#[test]
fn reference_span_does_not_extend_or_dissolve_on_right_edge_punctuation() {
    let mut text = "# @[refer-file](/tmp/a.md) ".to_string();
    let mut spans = TrackedSpans::default();
    let start = text.find('@').unwrap();
    let end = text.len() - 1;
    spans.insert(
        start..end,
        TrackedSpanKind::Reference(ReferKind::File),
        &text,
    );

    // 在 `)` 紧邻右边界插入标点 `.`：引用区间保持 `start..end` 不被破坏
    apply(&mut text, &mut spans, end, end, ".");
    assert_eq!(text, "# @[refer-file](/tmp/a.md). ");
    assert_eq!(
        spans.as_slice(),
        &[TrackedSpan {
            range: start..end,
            kind: TrackedSpanKind::Reference(ReferKind::File),
        }]
    );
}

#[test]
fn file_mention_dissolves_when_reduced_to_at_plus_space() {
    let mut text = "@a b".to_string();
    let mut spans = TrackedSpans::default();
    spans.insert(0..4, TrackedSpanKind::FileMention, &text);
    // 删掉 `a` 和 `b` 仅剩 `"@ "`：首字符后紧跟空白，不再是有效 FileMention
    apply(&mut text, &mut spans, 1, 2, "");
    apply(&mut text, &mut spans, 2, 3, "");
    assert_eq!(text, "@ ");
    assert!(spans.is_empty());
}
