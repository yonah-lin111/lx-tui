//! 类飞书列表编辑纯函数单测：Backspace、Tab/Shift+Tab 与连续有序列表重编号。

use super::*;
use crate::app::markdown::{TrackedSpanKind, TrackedSpans};
use crate::app::paste::encode_pasted_text;

fn apply(text: &str, edit: ListEdit) -> (String, usize) {
    let mut out = text.to_string();
    out.replace_range(edit.range, &edit.replacement);
    (out, edit.cursor)
}

#[test]
fn feishu_backspace_covers_bullets_tasks_ordered_and_extra_spaces() {
    // 无序列表 `- `, `* `, `+ `：顶层直接删标记不留空格
    for marker in ['-', '*', '+'] {
        let text = format!("{marker} a\n{marker} b");
        let cursor = format!("{marker} a\n{marker} ").len();
        let edit = feishu_list_backspace(&text, cursor).expect("backspace edit");
        let (out, next_cursor) = apply(&text, edit);
        assert_eq!(out, format!("{marker} a\nb"));
        assert_eq!(next_cursor, format!("{marker} a\n").len());
    }

    // 多余空格先回到 `sep_end`，再删除标记
    let text = "-   abc";
    let edit1 = feishu_list_backspace(text, 4).expect("trim extra spaces");
    let (out1, c1) = apply(text, edit1);
    assert_eq!(out1, "- abc");
    assert_eq!(c1, 2);
    let edit2 = feishu_list_backspace(&out1, c1).expect("remove marker");
    let (out2, c2) = apply(&out1, edit2);
    assert_eq!(out2, "abc");
    assert_eq!(c2, 0);

    // 缩进任务列表：先退级，再删标记
    let task = "- [ ] a\n  - [x] b";
    let edit1 = feishu_list_backspace(task, 16).expect("outdent task");
    let (out1, c1) = apply(task, edit1);
    assert_eq!(out1, "- [ ] a\n- [x] b");
    assert_eq!(c1, 14);
    let edit2 = feishu_list_backspace(&out1, c1).expect("remove task marker");
    let (out2, c2) = apply(&out1, edit2);
    assert_eq!(out2, "- [ ] a\nb");
    assert_eq!(c2, 8);
}

#[test]
fn feishu_backspace_ordered_list_renumbers_following_siblings() {
    // 删掉 `2. ` 标记后，后续 `3. c / 4. d` 断层重新从 `1.` 起算
    let text = "1. a\n2. b\n3. c\n4. d";
    let cursor = "1. a\n2. ".len();
    let edit = feishu_list_backspace(text, cursor).expect("delete ordered marker");
    let (out, next_cursor) = apply(text, edit);
    assert_eq!(out, "1. a\nb\n1. c\n2. d");
    assert_eq!(next_cursor, "1. a\n".len());

    // 删掉首项 `1. ` 标记后，后续 `2. b / 3. c` 变为 `1. b / 2. c`
    let edit = feishu_list_backspace("1. a\n2. b\n3. c", 3).expect("delete first item");
    let (out, next_cursor) = apply("1. a\n2. b\n3. c", edit);
    assert_eq!(out, "a\n1. b\n2. c");
    assert_eq!(next_cursor, 0);
}

#[test]
fn feishu_indent_and_outdent_renumber_contiguous_ordered_block_only() {
    let text = "1. a\n2. b\n3. c\n\n1. other\n2. keep";
    // 在 `2. b` 末尾缩进
    let edit = feishu_list_indent(text, 9).expect("indent ordered item");
    let (indented, c1) = apply(text, edit);
    assert_eq!(indented, "1. a\n  1. b\n2. c\n\n1. other\n2. keep");
    assert_eq!(c1, 11);

    // 反缩进恢复连续编号
    let edit_back = feishu_list_outdent(&indented, c1).expect("outdent ordered item");
    let (restored, c2) = apply(&indented, edit_back);
    assert_eq!(restored, text);
    assert_eq!(c2, 9);

    // 顶层反缩进为 no-op
    assert_eq!(feishu_list_outdent("1. a", 4), None);
    assert_eq!(feishu_list_outdent("- a", 3), None);
}

#[test]
fn feishu_ops_merge_sublists_and_respect_fences_and_mixed_families() {
    // 有序列表中间穿插无序列表：缩进/退级联动重排
    let text = "1. a\n- x\n1. b";
    let edit = feishu_list_indent(text, 7).expect("indent bullet inside ordered");
    let (out, _) = apply(text, edit);
    assert_eq!(out, "1. a\n  - x\n2. b");

    let back = feishu_list_outdent(&out, 9).expect("outdent bullet splits ordered");
    let (split, _) = apply(&out, back);
    assert_eq!(split, "1. a\n- x\n1. b");

    // `)` 分隔符与 `.` 分隔符不串号
    let delims = "1. a\n2) b\n3) c";
    let edit = feishu_list_indent(delims, 8).expect("indent 2) b");
    let (out, _) = apply(delims, edit);
    assert_eq!(out, "1. a\n  1) b\n1) c");

    // 围栏代码块内（``` 与 ~~~）不触发
    assert_eq!(feishu_list_backspace("```\n- a", 6), None);
    assert_eq!(feishu_list_indent("```\n- a", 7), None);
    assert_eq!(feishu_list_outdent("~~~\n  - a", 9), None);
}

#[test]
fn renumber_ordered_list_block_direct_cases_and_cursor_digit_width_shift() {
    let lines = vec![
        "10. a".to_string(),
        "  1. b".to_string(),
        "1. c".to_string(),
    ];
    // 模拟将 `10. a` 之后原本的 `  1. b` 反缩进后为 `1. b`（行 1）
    let after_outdent = vec!["10. a".to_string(), "1. b".to_string(), "1. c".to_string()];
    let (out, cursor) = renumber_ordered_list_block(&after_outdent, 1, 3);
    assert_eq!(out, vec!["10. a", "11. b", "12. c"]);
    assert_eq!(cursor, 4, "数字变宽 1 位，sep_end 后光标同步右移 1 字节");
    let _ = lines;
}

#[test]
fn feishu_list_ops_preserve_folded_tokens_and_tracked_spans() {
    let tok = encode_pasted_text("line1\n```\nline2\n```\n");
    let text = format!("1. {tok}\n2. next");
    let cursor = format!("1. {tok}\n2. ").len();
    let edit = feishu_list_indent(&text, cursor).expect("indent after multiline token");
    let (out, _) = apply(&text, edit);
    assert_eq!(out, format!("1. {tok}\n  1. next"));

    // 光标位于 `- <token> ` 的 token 后空格处，不得误删折叠 token
    let with_space = format!("- {tok} ");
    assert_eq!(feishu_list_backspace(&with_space, with_space.len()), None);

    // 多行重编号通过 apply_edit_with_spans 保留正文中的 TrackedSpan
    let mut buf = "1. @a.rs \n2. @b.rs \n3. @c.rs ".to_string();
    let mut spans = TrackedSpans::default();
    spans.insert(3..8, TrackedSpanKind::FileMention, &buf);
    spans.insert(13..18, TrackedSpanKind::FileMention, &buf);
    spans.insert(23..28, TrackedSpanKind::FileMention, &buf);
    let edit = feishu_list_indent(&buf, 19).expect("indent line 2");
    apply_edit_with_spans(&mut buf, &mut spans, &edit);
    assert_eq!(buf, "1. @a.rs \n  1. @b.rs \n2. @c.rs ");
    let texts: Vec<&str> = spans
        .as_slice()
        .iter()
        .map(|s| &buf[s.range.clone()])
        .collect();
    assert_eq!(texts, vec!["@a.rs", "@b.rs", "@c.rs"]);
}
