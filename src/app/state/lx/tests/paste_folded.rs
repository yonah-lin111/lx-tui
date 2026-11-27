use super::*;
use crate::app::paste::{
    FoldedKind, TextPasteAction, encode_pasted_text, encode_report, folded_tokens,
};

#[test]
fn lx_text_paste_panel_respects_chat_mode_fences_and_plain_mode() {
    // Plain mode (ask editor) rejects text paste panel.
    let mut plain = Lx::plain();
    assert!(!plain.begin_text_paste("1\n2\n3".into(), "1\n2\n3".into()));
    assert!(plain.text_paste_panel().is_none());

    // Shell mode rejects text paste panel.
    let mut shell = Lx::new();
    shell.insert_char('!');
    assert!(shell.shell_mode());
    assert!(!shell.begin_text_paste("1\n2\n3".into(), "1\n2\n3".into()));

    // Inside code fence rejects text paste panel.
    let mut fenced = Lx::new();
    fenced.insert_str("```rust\n");
    assert!(!fenced.begin_text_paste("1\n2\n3".into(), "1\n2\n3".into()));

    // Normal Chat mode opens panel, cancel leaves buffer untouched, confirm Collapse inserts token.
    let mut lx = Lx::new();
    lx.insert_str("check");
    assert!(lx.begin_text_paste("a\nb\nc".into(), "a\nb\nc".into()));
    assert_eq!(lx.input, "check");
    assert!(lx.text_paste_cancel());
    assert_eq!(lx.input, "check");

    assert!(lx.begin_text_paste("a\nb\nc".into(), "a\nb\nc".into()));
    assert!(lx.text_paste_confirm(TextPasteAction::text()));
    let tok = encode_pasted_text("a\nb\nc");
    assert_eq!(lx.input, format!("check {tok} "));
    assert_eq!(lx.expanded_input(), "check a\nb\nc ");

    lx.undo();
    assert_eq!(lx.input, "check");
    lx.redo();
    assert_eq!(lx.input, format!("check {tok} "));
}

#[test]
fn report_chip_inserts_at_top_with_blank_line_and_keeps_draft() {
    let mut lx = Lx::new();
    lx.insert_str("先看登录流程");
    let cursor_before = lx.cursor;
    assert!(lx.insert_report_chip(
        FoldedKind::SubagentReport,
        "agent-1",
        "[Subagent report] Curie\nbody"
    ));
    let token = encode_report(
        FoldedKind::SubagentReport,
        "agent-1",
        "[Subagent report] Curie\nbody",
    );
    assert_eq!(lx.input, format!("{token}\n\n先看登录流程"));
    assert_eq!(lx.cursor, cursor_before + token.len() + 2);
    let parsed = folded_tokens(&lx.input);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].kind, FoldedKind::SubagentReport);
    assert_eq!(parsed[0].source.as_deref(), Some("agent-1"));
    assert_eq!(
        lx.expanded_input(),
        "[Subagent report] Curie\nbody\n\n先看登录流程"
    );

    // 一次撤销即恢复原草稿。
    lx.undo();
    assert_eq!(lx.input, "先看登录流程");
}

/// Shell 模式下报告正文不能进入输入框：Enter 会把整段报告当命令执行。
#[test]
fn report_chip_is_rejected_in_shell_mode() {
    let mut lx = Lx::new();
    lx.insert_char('!');
    assert!(lx.shell_mode());
    assert!(!lx.insert_report_chip(FoldedKind::SubagentReport, "agent-1", "body"));
    assert!(lx.input.is_empty(), "只留下 shell 前缀，不写报告");
}

/// 切会话：报告芯片属于原会话，必须从草稿中剥除且不留在撤销栈。
#[test]
fn strip_report_chips_removes_all_report_tokens_and_keeps_draft() {
    let mut lx = Lx::new();
    lx.insert_str("keep me");
    assert!(lx.insert_report_chip(FoldedKind::SubagentReport, "agent-1", "one"));
    assert!(lx.insert_report_chip(FoldedKind::BtwReport, "thread-1", "two"));
    assert!(lx.strip_report_chips());
    assert_eq!(lx.input, "keep me");
    assert!(folded_tokens(&lx.input).is_empty());
    assert!(lx.undo.is_empty(), "旧会话报告不得通过撤销回来");
}

#[test]
fn report_chip_replaces_same_source_in_place_and_keeps_other_sources() {
    let mut lx = Lx::new();
    lx.insert_str("draft");
    assert!(lx.insert_report_chip(FoldedKind::SubagentReport, "agent-1", "old"));
    assert!(lx.insert_report_chip(FoldedKind::BtwReport, "thread-1", "btw body"));
    let before = folded_tokens(&lx.input);
    assert_eq!(before.len(), 2);
    assert_eq!(before[0].kind, FoldedKind::BtwReport, "新报告在顶部");

    assert!(lx.insert_report_chip(FoldedKind::SubagentReport, "agent-1", "new body"));
    let after = folded_tokens(&lx.input);
    assert_eq!(after.len(), 2, "同源只保留一个芯片");
    let report = after
        .iter()
        .find(|tok| tok.kind == FoldedKind::SubagentReport)
        .expect("report chip");
    assert_eq!(report.body, "new body");
    assert_eq!(report.source.as_deref(), Some("agent-1"));
    assert!(lx.input.ends_with("\n\ndraft"));
}

#[test]
fn report_chip_expands_for_model_and_can_be_deleted_atomically() {
    let mut lx = Lx::new();
    assert!(lx.insert_report_chip(FoldedKind::BtwReport, "thread-1", "[BTW report] T\nanswer"));
    assert_eq!(lx.expanded_input().trim_end(), "[BTW report] T\nanswer");
    let token = folded_tokens(&lx.input).remove(0);
    lx.cursor = token.range.end;
    lx.backspace();
    assert!(lx.input.trim().is_empty(), "芯片整块删除，仅留分隔空行");
}

#[test]
fn strip_report_chips_removes_web_report_and_header_formats_cleanly() {
    let mut lx = Lx::new();
    assert!(lx.insert_report_chip(
        FoldedKind::WebReport,
        "deepseek:s1",
        "[Web report] DeepSeek\nsummary"
    ));
    assert!(lx.strip_report_chips());
    assert!(lx.input.is_empty());

    assert_eq!(
        crate::chat::agent::web_report_header("DeepSeek", Some("API overview")),
        "[Web report] DeepSeek · API overview"
    );
    assert_eq!(
        crate::chat::agent::web_report_header("Gemini", Some("   ")),
        "[Web report] Gemini"
    );
    assert_eq!(
        crate::chat::agent::web_report_header("Grok", None),
        "[Web report] Grok"
    );
    let style = crate::ui::style::pasted_chip(&FoldedKind::WebReport);
    assert_eq!(style.fg, Some(ratatui::style::Color::LightCyan));
}

#[test]
fn lx_atomic_cursor_and_deletion_and_independent_multiple_expansions() {
    let mut lx = Lx::new();
    lx.resize(40, 8);
    let tok = encode_pasted_text("one\ntwo\nthree");
    lx.insert_str(&format!("X{tok}Y{tok}Z"));
    let parsed = folded_tokens(&lx.input);
    assert_eq!(parsed.len(), 2);

    // Move left across second token and first token.
    assert_eq!(lx.cursor, lx.input.len());
    lx.move_left(); // before 'Z' (= end of tok2)
    assert_eq!(lx.cursor, parsed[1].range.end);
    lx.move_left(); // jumps over tok2 to start of tok2
    assert_eq!(lx.cursor, parsed[1].range.start);
    lx.move_left(); // before 'Y' (= end of tok1)
    assert_eq!(lx.cursor, parsed[0].range.end);
    lx.move_left(); // jumps over tok1 to start of tok1
    assert_eq!(lx.cursor, parsed[0].range.start);

    // Expand only occurrence 1 (second chip).
    assert!(lx.toggle_paste(parsed[1].id, 1));
    assert!(lx.has_expanded_pastes());
    assert_eq!(lx.visual_rows().len(), 3);

    // Clear resets expansion state.
    lx.clear();
    assert!(!lx.has_expanded_pastes());
}

#[test]
fn lx_can_wrap_range_rejects_plain_shell_fence_nested_whitespace_and_oversize() {
    use crate::app::paste::MAX_FOLDED_BYTES;

    let mut plain = Lx::plain();
    plain.insert_str("hello world");
    assert!(!plain.can_wrap_range(0..5));

    let mut shell = Lx::new();
    shell.insert_str("!ls -la");
    assert!(shell.shell_mode());
    assert!(!shell.can_wrap_range(0..shell.input.len()));

    let mut fenced = Lx::new();
    fenced.insert_str("```rust\nlet x = 1;\n```");
    let code_start = fenced.input.find("let x").expect("code");
    assert!(!fenced.can_wrap_range(code_start..code_start + 10));

    let mut ws = Lx::new();
    ws.insert_str("   \n  ");
    assert!(!ws.can_wrap_range(0..ws.input.len()));

    let mut chipped = Lx::new();
    let tok = encode_pasted_text("one\ntwo");
    chipped.insert_str(&format!("a {tok} b"));
    assert!(!chipped.can_wrap_range(0..chipped.input.len()));
    assert!(chipped.can_wrap_range(0..1));

    let mut huge = Lx::new();
    huge.insert_str(&"x".repeat(MAX_FOLDED_BYTES + 1));
    assert!(!huge.can_wrap_range(0..huge.input.len()));
}

#[test]
fn lx_wrap_range_as_pasted_and_unwrap_paste_at_with_single_undo_and_selection_cell() {
    let mut lx = Lx::new();
    lx.resize(60, 6);
    lx.insert_str("ask   line1\n</pasted-log>\nline2   end");
    lx.begin_text_selection(0, 6);
    lx.drag_text_selection(2, 5);
    let (sel_start, sel_end) = lx.text_selection_range().expect("selection");
    assert!(lx.selection_contains_cell(0, 6, sel_start..sel_end));
    assert!(
        lx.selection_contains_cell(0, 40, sel_start..sel_end),
        "trailing space on selected line in multi-line selection must count as selected"
    );
    assert!(
        lx.selection_contains_cell(1, 40, sel_start..sel_end),
        "trailing space on middle selected line must count as selected"
    );
    assert!(!lx.selection_contains_cell(0, 0, sel_start..sel_end));
    assert!(!lx.selection_contains_cell(2, 40, sel_start..sel_end));

    assert!(lx.wrap_range_as_pasted(sel_start..sel_end, FoldedKind::Log));
    assert!(lx.text_selection_range().is_none());
    let tokens = folded_tokens(&lx.input);
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].kind, FoldedKind::Log);
    assert_eq!(tokens[0].body, "line1\n</pasted-log>\nline2");

    lx.undo();
    assert_eq!(lx.input, "ask   line1\n</pasted-log>\nline2   end");
    lx.redo();

    let wrapped = folded_tokens(&lx.input);
    assert!(lx.toggle_paste(wrapped[0].id, 0));
    assert!(lx.unwrap_paste_at(wrapped[0].range.clone()));
    assert!(!lx.has_expanded_pastes());
    assert_eq!(
        lx.expanded_input(),
        "ask   line1\n</pasted-log>\nline2   end"
    );

    lx.undo();
    assert_eq!(folded_tokens(&lx.input).len(), 1);
}

#[test]
fn lx_wrap_range_preserves_surrounding_spaces_and_trailing_newline() {
    let mut lx = Lx::new();
    lx.insert_str("hello foo bar");
    assert!(lx.wrap_range_as_pasted(5..10, FoldedKind::Text));
    let tok = encode_pasted_text("foo");
    assert_eq!(lx.input, format!("hello {tok} bar"));

    let mut lx2 = Lx::new();
    lx2.insert_str("hello bar\n");
    assert!(lx2.wrap_range_as_pasted(6..10, FoldedKind::Text));
    let tok_bar = encode_pasted_text("bar");
    assert_eq!(lx2.input, format!("hello {tok_bar}\n"));
}

#[test]
fn lx_wrap_range_and_text_paste_before_expanded_identical_chip_shift_occurrence() {
    use crate::app::paste::SegmentKind;

    let mut lx = Lx::new();
    let tok = encode_pasted_text("same\nbody");
    lx.insert_str(&format!("same\nbody {tok}"));
    let original = folded_tokens(&lx.input);
    assert_eq!(original.len(), 1);
    assert!(lx.toggle_paste(original[0].id, 0));

    assert!(lx.wrap_range_as_pasted(0..9, FoldedKind::Text));
    let chips: Vec<(bool, usize)> = lx
        .projection()
        .segments()
        .iter()
        .filter_map(|seg| match seg.kind {
            SegmentKind::Chip {
                expanded,
                occurrence,
                ..
            } => Some((expanded, occurrence)),
            SegmentKind::Plain => None,
        })
        .collect();
    assert_eq!(chips, vec![(false, 0), (true, 1)]);

    lx.cursor = 0;
    assert!(lx.begin_text_paste("same\nbody".into(), "same\nbody".into()));
    assert!(lx.text_paste_confirm(TextPasteAction::text()));
    let chips_after: Vec<(bool, usize)> = lx
        .projection()
        .segments()
        .iter()
        .filter_map(|seg| match seg.kind {
            SegmentKind::Chip {
                expanded,
                occurrence,
                ..
            } => Some((expanded, occurrence)),
            SegmentKind::Plain => None,
        })
        .collect();
    assert_eq!(chips_after, vec![(false, 0), (false, 1), (true, 2)]);
}

#[test]
fn lx_can_wrap_range_rejects_fence_crossing_and_tilde_fences() {
    let mut lx = Lx::new();
    lx.insert_str("hello\n```rust\nlet x = 1;\n```\n~~~\nlet y = 2;\n~~~");
    let cross_end = lx.input.find("let x = 1;").expect("x") + 10;
    assert!(!lx.can_wrap_range(0..cross_end));

    let y_start = lx.input.find("let y = 2;").expect("y");
    assert!(!lx.can_wrap_range(y_start..y_start + 10));

    assert!(lx.can_wrap_range(0..5));
    assert!(lx.can_wrap_range(0..6));
}

#[test]
fn lx_selection_contains_cell_ignores_trailing_blank_on_soft_wrapped_row() {
    let mut lx = Lx::new();
    lx.resize(10, 5);
    lx.insert_str("alpha1234 beta");
    let rows = lx.visual_rows();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(&lx.input[rows[0].start..rows[0].end], "alpha1234 ");
    assert_eq!(&lx.input[rows[1].start..rows[1].end], "beta");

    // Only "beta" (10..14) is selected; trailing blank on soft-wrapped row 0 must NOT be hit.
    assert!(!lx.selection_contains_cell(0, 15, 10..14));
    assert!(lx.selection_contains_cell(1, 0, 10..14));
}

#[test]
fn lx_expanded_folded_chip_aligns_continuation_lines_and_soft_wraps() {
    let mut lx = Lx::new();
    lx.resize(16, 8);
    let tok =
        crate::app::paste::encode_pasted_kind(FoldedKind::Code, "first\nsecond_line_wraps\nthird");
    lx.insert_str(&format!("  - {tok}"));
    let hit = lx.paste_hit_at(0, 5).expect("collapsed chip");
    assert!(lx.toggle_paste(hit.id, hit.occurrence));

    let rows = lx.visual_rows();
    // Row 0: "  - first" (hang 0)
    // Row 1: "second_line_" (hang 4, avail 12)
    // Row 2: "wraps" (hang 4)
    // Row 3: "third" (hang 4)
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert_eq!(rows[0].hang, 0);
    assert_eq!(rows[1].hang, 4);
    assert_eq!(rows[2].hang, 4);
    assert_eq!(rows[3].hang, 4);

    // 点击缩进留白（col 2）不命中芯片，点击缩进后正文（col 4）命中芯片。
    assert!(lx.paste_hit_at(1, 2).is_none());
    assert!(lx.paste_hit_at(1, 4).is_some());

    // 缩进留白处（col < visual.hang）即使 after=true 也必须钳制到 visual.start，不能多选首字符。
    assert_eq!(lx.display_offset_at_cell(1, 1, false), rows[1].start);
    assert_eq!(lx.display_offset_at_cell(1, 1, true), rows[1].start);
    assert_eq!(lx.display_offset_at_cell(1, 4, true), rows[1].start + 1);
}

#[test]
fn lx_expanded_two_chips_on_same_indented_list_line_and_plain_paste_open() {
    let mut lx = Lx::new();
    lx.resize(30, 8);
    let c1 = crate::app::paste::encode_pasted_kind(FoldedKind::Code, "a1\na2");
    let c2 = crate::app::paste::encode_pasted_kind(FoldedKind::Log, "b1\nb2");
    lx.insert_str(&format!("  - {c1} {c2}"));
    let toks = folded_tokens(&lx.input);
    assert_eq!(toks.len(), 2);
    assert!(lx.toggle_paste(toks[0].id, 0));
    assert!(lx.toggle_paste(toks[1].id, 0));

    let rows = lx.visual_rows();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(rows[0].hang, 0);
    assert_eq!(rows[1].hang, 4);
    assert_eq!(rows[2].hang, 4);
    assert_eq!(&lx.projection().text()[rows[2].start..rows[2].end], "b2");

    // 正文以 `\n` 开头的展开芯片同样保持列表续行缩进。
    let mut lx_nl = Lx::new();
    lx_nl.resize(30, 8);
    lx_nl.insert_str("  - <pasted-text lines=\"2\">\nsecond</pasted-text>");
    let nl_tok = folded_tokens(&lx_nl.input).remove(0);
    assert!(lx_nl.toggle_paste(nl_tok.id, 0));
    let nl_rows = lx_nl.visual_rows();
    assert_eq!(nl_rows.len(), 2, "{nl_rows:?}");
    assert_eq!(nl_rows[0].hang, 0);
    assert_eq!(nl_rows[1].hang, 4);

    // plain 模式拒绝打开路径粘贴参照面板。
    let mut plain = Lx::plain();
    let candidate = crate::app::paste::PasteCandidate::external(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")),
        crate::app::paste::PasteCandidateKind::Folder,
    );
    assert!(!plain.paste_open(vec![candidate]));
    assert!(plain.paste_panel().is_none());
    assert!(plain.input.is_empty());
}
