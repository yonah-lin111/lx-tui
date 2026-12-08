//! `Lx` 输入框类飞书列表编辑单元测试：Backspace、缩进/反缩进、重编号、单步撤销与围栏/模式守卫。

use super::*;
use crate::app::markdown::{TrackedSpan, TrackedSpanKind};
use crate::app::paste::encode_pasted_text;

#[test]
fn lx_backspace_outdents_and_removes_markers_across_bullet_task_and_ordered() {
    let mut lx = Lx::new();
    lx.insert_str("- a\n  - b");
    lx.cursor = lx.input.find('b').expect("b");
    lx.backspace();
    assert_eq!(lx.input, "- a\n- b");
    assert_eq!(lx.cursor, 6);
    lx.backspace();
    assert_eq!(lx.input, "- a\nb");
    assert_eq!(lx.cursor, 4);

    // 有序列表删除标记后重排后续项且单步撤销还原
    let mut ordered = Lx::new();
    ordered.insert_str("1. a\n2. b\n3. c");
    ordered.cursor = ordered.input.find('b').expect("b");
    ordered.backspace();
    assert_eq!(ordered.input, "1. a\nb\n1. c");
    assert_eq!(ordered.cursor, 5);
    ordered.undo();
    assert_eq!(ordered.input, "1. a\n2. b\n3. c");

    // 任务列表 `- [ ] ` 退级与删标记
    let mut task = Lx::new();
    task.insert_str("  - [ ] todo");
    task.cursor = task.input.find("todo").expect("todo");
    task.backspace();
    assert_eq!(task.input, "- [ ] todo");
    task.backspace();
    assert_eq!(task.input, "todo");
    assert_eq!(task.cursor, 0);
}

#[test]
fn lx_indent_and_outdent_list_renumber_ordered_items_and_undo_atomically() {
    let mut lx = Lx::new();
    lx.insert_str("1. a\n2. b\n3. c");
    lx.cursor = 9; // `2. b` 末尾

    assert!(lx.indent_list());
    assert_eq!(lx.input, "1. a\n  1. b\n2. c");
    assert_eq!(lx.cursor, 11);

    // 单步撤销完整还原
    lx.undo();
    assert_eq!(lx.input, "1. a\n2. b\n3. c");
    assert_eq!(lx.cursor, 9);

    lx.redo();
    assert_eq!(lx.input, "1. a\n  1. b\n2. c");
    assert!(lx.outdent_list());
    assert_eq!(lx.input, "1. a\n2. b\n3. c");
    assert_eq!(lx.cursor, 9);

    // 顶层列表反缩进为 no-op
    assert!(!lx.outdent_list());
    assert_eq!(lx.input, "1. a\n2. b\n3. c");
}

#[test]
fn lx_list_ops_skip_plain_shell_fences_and_preserve_folded_and_tracked_spans() {
    // `plain` 模式禁用列表语义
    let mut plain = Lx::plain();
    plain.insert_str("  - a");
    assert!(!plain.indent_list());
    assert!(!plain.outdent_list());
    plain.cursor = 4;
    plain.backspace();
    assert_eq!(plain.input, "  -a");

    // `Shell` 模式禁用列表语义
    let mut shell = Lx::new();
    shell.insert_str("!- a");
    assert!(shell.shell_mode());
    assert!(!shell.indent_list());
    shell.cursor = 2;
    shell.backspace();
    assert_eq!(shell.input, "-a");

    // 围栏代码块内禁用列表语义
    let mut fenced = Lx::new();
    fenced.insert_str("```\n  - a");
    assert!(!fenced.indent_list());
    assert!(!fenced.outdent_list());
    fenced.cursor = 8;
    fenced.backspace();
    assert_eq!(fenced.input, "```\n  -a");

    // 折叠 token 后按 Backspace 仍走整块删除，不触发列表删除
    let tok = encode_pasted_text("line1\nline2");
    let mut folded = Lx::new();
    folded.insert_str(&format!("- {tok}"));
    folded.backspace();
    assert_eq!(folded.input, "- ");

    // 多行重编号保留 TrackedSpan
    let mut with_span = Lx::new();
    with_span.input = "1. a\n2. @src/app.rs \n3. c".into();
    with_span.cursor = 8;
    with_span
        .spans
        .insert(8..19, TrackedSpanKind::FileMention, &with_span.input);
    assert!(with_span.indent_list());
    assert_eq!(with_span.input, "1. a\n  1. @src/app.rs \n2. c");
    assert_eq!(
        with_span.spans.as_slice(),
        &[TrackedSpan {
            range: 10..21,
            kind: TrackedSpanKind::FileMention,
        }]
    );
}
