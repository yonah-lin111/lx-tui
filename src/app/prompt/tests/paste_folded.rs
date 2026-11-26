use super::*;
use crate::app::paste::{PasteAnchor, TextPasteAction, encode_pasted_text, folded_tokens};

#[test]
fn confirm_collapse_and_full_insert_as_single_undo_steps_and_cancel_leaves_buffer_untouched() {
    let mut p = prompt(40, 10);
    p.insert_str("prefix");
    let rev_before = p.revision();

    // Cancel leaves buffer and undo stack untouched.
    assert!(p.begin_text_paste(
        "line 1\nline 2\nline 3".into(),
        "line 1\nline 2\nline 3".into(),
        PasteAnchor::at_cursor(p.cursor()),
    ));
    assert!(p.text_paste_panel().is_some());
    assert_eq!(p.text(), "prefix");
    assert_eq!(p.revision(), rev_before);
    assert!(p.text_paste_cancel());
    assert!(p.text_paste_panel().is_none());
    assert_eq!(p.text(), "prefix");

    // Confirm Text inserts `<pasted-text>` token with surrounding spaces and is 1 undo step.
    assert!(p.begin_text_paste(
        "line 1\nline 2\nline 3".into(),
        "line 1\nline 2\nline 3".into(),
        PasteAnchor::at_cursor(p.cursor()),
    ));
    assert!(p.text_paste_confirm(TextPasteAction::text()));
    assert!(p.text_paste_panel().is_none());
    let expected_token = encode_pasted_text("line 1\nline 2\nline 3");
    assert_eq!(p.text(), format!("prefix {expected_token} "));

    p.undo();
    assert_eq!(p.text(), "prefix");
    p.redo();
    assert_eq!(p.text(), format!("prefix {expected_token} "));

    // Confirm Raw replaces selection with full_text.
    let anchor = PasteAnchor {
        selection: Some((0, p.text().len())),
        cursor: p.cursor(),
    };
    assert!(p.begin_text_paste("a\nb\nc".into(), "  a\nb\nc  ".into(), anchor,));
    assert!(p.text_paste_confirm(TextPasteAction::Raw));
    assert_eq!(p.text(), "  a\nb\nc  ");
}

#[test]
fn fence_and_protected_lines_reject_text_paste_panel() {
    let mut p = prompt(40, 10);
    p.insert_str("```rust\n");
    assert!(!p.begin_text_paste(
        "1\n2\n3".into(),
        "1\n2\n3".into(),
        PasteAnchor::at_cursor(p.cursor()),
    ));
    assert!(p.text_paste_panel().is_none());

    let mut p2 = prompt(40, 10);
    p2.set_text("+++ supplement --start\n{title: demo}\nbody\n+++ supplement --end");
    // Cursor on `{title: demo}` protected line (offset 25).
    assert!(!p2.begin_text_paste(
        "1\n2\n3".into(),
        "1\n2\n3".into(),
        PasteAnchor::at_cursor(25),
    ));
}

#[test]
fn cursor_movement_and_backspace_delete_treat_folded_token_as_atomic() {
    let mut p = prompt(40, 10);
    let tok = encode_pasted_text("alpha\nbeta\ngamma");
    p.set_text(&format!("A{tok}B"));
    let tok_start = 1;
    let tok_end = 1 + tok.len();

    // Start at end ("A<tok>B|"), move left step by step.
    assert_eq!(p.cursor(), tok_end + 1);
    p.move_left();
    assert_eq!(p.cursor(), tok_end);
    p.move_left();
    assert_eq!(p.cursor(), tok_start, "Left jumps across the entire token");
    p.move_left();
    assert_eq!(p.cursor(), 0);

    // Move right step by step.
    p.move_right();
    assert_eq!(p.cursor(), tok_start);
    p.move_right();
    assert_eq!(p.cursor(), tok_end, "Right jumps across the entire token");

    // Backspace at tok_end deletes the entire token in one step.
    p.backspace();
    assert_eq!(p.text(), "AB");
    assert_eq!(p.cursor(), 1);
    p.undo();
    assert_eq!(p.text(), format!("A{tok}B"));

    // Delete at tok_start deletes the entire token in one step.
    p.set_cursor_offset(tok_start);
    p.delete();
    assert_eq!(p.text(), "AB");
}

#[test]
fn expand_and_collapse_do_not_bump_revision_or_dirty_and_reset_on_undo_or_set_text() {
    let mut p = prompt(40, 10);
    let tok = encode_pasted_text("first\nsecond\nthird");
    p.set_text(&tok);
    let parsed = &folded_tokens(p.text())[0];
    let rev = p.revision();
    assert!(p.is_saved());
    assert_eq!(p.visual_rows().len(), 1);

    // Expand: visual rows grow to 3, but revision and is_saved stay unchanged.
    assert!(p.toggle_paste(parsed.id, 0));
    assert_eq!(p.visual_rows().len(), 3);
    assert_eq!(p.revision(), rev);
    assert!(p.is_saved());

    // Single click without drag inside expanded preview collapses it back.
    assert!(p.begin_preview_selection(1, 3, 1));
    assert!(p.finish_preview_selection());
    assert!(!p.has_expanded_pastes());
    assert_eq!(p.visual_rows().len(), 1);

    // Drag inside expanded preview selects decoded slice without collapsing.
    assert!(p.toggle_paste(parsed.id, 0));
    assert!(p.begin_preview_selection(1, 0, 1)); // row 1 ("second"), col 0..2
    assert!(p.drag_preview_selection(1, 2));
    assert!(p.finish_preview_selection());
    assert!(p.has_expanded_pastes());
    let sel = p.preview_selection().expect("preview selection");
    assert_eq!(p.projection().copy_display_range(sel.0..sel.1), "sec");

    // Reloading via set_text resets expanded state.
    p.set_text(&tok);
    assert!(!p.has_expanded_pastes());
    assert!(p.preview_selection().is_none());
}

#[test]
fn token_body_with_template_or_fence_markers_does_not_corrupt_block_scan() {
    let mut p = prompt(60, 12);
    let tok = encode_pasted_text(
        "+++ supplement --end\n+++ supplement --start\n{title: injected}\n```rust\nlet x = 1;",
    );
    p.set_text(&format!(
        "+++ supplement --start\n{{title: real}}\n{tok}\n+++ supplement --end"
    ));

    let spans =
        crate::app::markdown::block_scan(&crate::app::paste::mask_pasted_text(p.text())).spans;
    assert_eq!(
        spans.len(),
        1,
        "Token body markers must not split or open extra blocks"
    );
    assert!(spans[0].closed);

    // Deleting the supplement block removes the entire block cleanly without splitting at the token's internal `--end`.
    assert!(p.delete_supple_block(0));
    assert_eq!(p.text(), "");
}

#[test]
fn selection_before_chip_and_soft_wrapped_chip_copy_and_newline_below_preserve_token() {
    let tok = encode_pasted_text("line 1\nline 2\nline 3");
    let mut p = prompt(40, 10);
    p.set_text(&format!("ab{tok}cd"));

    // Selecting cells (0, 0)..=(0, 1) ("ab") must NOT include the chip at col 2.
    assert_eq!(p.selection_text((0, 0), (0, 1)).as_deref(), Some("ab"));
    assert_eq!(p.selection_bounds((0, 0), (0, 1)), Some((0, 2)));

    // `newline_below` when cursor is at col 1 ('b') on a line containing a multi-line token
    // must insert the newline at the end of the line (after `cd`), never inside the token body.
    p.set_cursor_from_cell(0, 1);
    p.newline_below();
    assert_eq!(p.text(), format!("ab{tok}cd\n"));

    // Narrow prompt (width 10): `[Pasted text 3 lines]` wraps across 3 visual rows;
    // selecting all rows copies the token once, not 3 times.
    let mut narrow = prompt(10, 10);
    narrow.set_text(&tok);
    let last_row = narrow.visual_rows().len().saturating_sub(1) as u16;
    assert_eq!(
        narrow.selection_text((0, 0), (last_row, 9)).as_deref(),
        Some(tok.as_str())
    );
}

#[test]
fn can_wrap_range_validates_bounds_protected_fences_chips_whitespace_and_size() {
    use crate::app::paste::{FoldedKind, MAX_FOLDED_BYTES};

    let mut p = prompt(60, 10);
    p.set_text("+++ supplement --start\n{title: demo}\n  hello world  \n```rust\nlet a = 1;\n```\n+++ supplement --end");
    let text = p.text().to_string();

    // Out-of-bounds, empty/reversed, non-char-boundary.
    assert!(!p.can_wrap_range(0..0));
    assert!(!p.can_wrap_range(std::ops::Range { start: 5, end: 2 }));
    assert!(!p.can_wrap_range(0..text.len() + 1));

    // Multi-byte boundary check.
    let mut mb = prompt(60, 10);
    mb.set_text("你好");
    assert!(!mb.can_wrap_range(0..1));
    assert!(mb.can_wrap_range(0..mb.text().len()));

    // Protected line `{title: demo}` is rejected.
    let title_start = text.find("{title:").expect("title");
    assert!(!p.can_wrap_range(title_start..title_start + 13));

    // Inside fenced code block is rejected.
    let code_start = text.find("let a = 1;").expect("code");
    assert!(!p.can_wrap_range(code_start..code_start + 10));

    // Whitespace-only range is rejected.
    let ws_start = text.find("  hello").expect("ws");
    assert!(!p.can_wrap_range(ws_start..ws_start + 2));

    // Valid body slice is allowed.
    let body_start = text.find("hello world").expect("body");
    assert!(p.can_wrap_range(body_start..body_start + "hello world".len()));

    // Overlapping existing folded chip is rejected.
    let mut chipped = prompt(60, 10);
    let tok = encode_pasted_text("one\ntwo");
    chipped.set_text(&format!("pre {tok} post"));
    assert!(!chipped.can_wrap_range(0..chipped.text().len()));
    assert!(chipped.can_wrap_range(0..3));

    // Exceeding MAX_FOLDED_BYTES is rejected.
    let mut huge = prompt(60, 10);
    huge.set_text(&"a".repeat(MAX_FOLDED_BYTES + 1));
    assert!(!huge.can_wrap_range(0..huge.text().len()));
    assert!(!huge.wrap_range_as_pasted(0..huge.text().len(), FoldedKind::Text));
}

#[test]
fn wrap_range_as_pasted_and_unwrap_paste_at_roundtrip_with_single_undo() {
    use crate::app::paste::FoldedKind;

    let mut p = prompt(60, 10);
    p.set_text("prefix   line1\n</pasted-code>\nline3   suffix");
    let start = p.text().find("  line1").expect("start");
    let end = p.text().find("   suffix").expect("end") + 2;

    assert!(p.wrap_range_as_pasted(start..end, FoldedKind::Code));
    let tokens = folded_tokens(p.text());
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].kind, FoldedKind::Code);
    assert_eq!(tokens[0].body, "line1\n</pasted-code>\nline3");
    assert!(p.text().starts_with("prefix   <pasted-code"));
    assert!(p.text().ends_with("   suffix"));

    // Single-step undo restores exact pre-wrap text.
    p.undo();
    assert_eq!(p.text(), "prefix   line1\n</pasted-code>\nline3   suffix");
    p.redo();
    let wrapped_tokens = folded_tokens(p.text());
    assert_eq!(wrapped_tokens.len(), 1);

    // Unwrap restores unescaped original body in one undoable step.
    assert!(p.toggle_paste(wrapped_tokens[0].id, 0));
    assert!(p.has_expanded_pastes());
    assert!(p.unwrap_paste_at(wrapped_tokens[0].range.clone()));
    assert!(!p.has_expanded_pastes());
    assert_eq!(p.text(), "prefix   line1\n</pasted-code>\nline3   suffix");

    p.undo();
    assert_eq!(folded_tokens(p.text()).len(), 1);
}

#[test]
fn unwrap_paste_at_shifts_identical_token_occurrences_cleanly() {
    let mut p = prompt(60, 10);
    let tok = encode_pasted_text("same\nbody");
    p.set_text(&format!("{tok} {tok}"));
    let tokens = folded_tokens(p.text());
    assert_eq!(tokens.len(), 2);

    // Expand only the second chip (occurrence 1), then unwrap the first (occurrence 0).
    assert!(p.toggle_paste(tokens[1].id, 1));
    assert!(p.unwrap_paste_at(tokens[0].range.clone()));
    let remaining = folded_tokens(p.text());
    assert_eq!(remaining.len(), 1);
    assert!(
        p.projection().segments().iter().any(|seg| matches!(
            seg.kind,
            crate::app::paste::SegmentKind::Chip { expanded: true, .. }
        )),
        "second chip should stay expanded after shifting occurrence 1 -> 0"
    );
}

#[test]
fn wrap_range_preserves_surrounding_spaces_and_trailing_newline() {
    use crate::app::paste::FoldedKind;

    let mut p = prompt(60, 10);
    p.set_text("hello foo bar");
    // Selection covers " foo " (5..10): both outer spaces must be preserved.
    assert!(p.wrap_range_as_pasted(5..10, FoldedKind::Text));
    let tok = encode_pasted_text("foo");
    assert_eq!(p.text(), format!("hello {tok} bar"));

    // Selection includes trailing newline: trailing newline must not be eaten.
    let mut p2 = prompt(60, 10);
    p2.set_text("hello bar\n");
    assert!(p2.wrap_range_as_pasted(6..10, FoldedKind::Text));
    let tok_bar = encode_pasted_text("bar");
    assert_eq!(p2.text(), format!("hello {tok_bar}\n"));
}

#[test]
fn wrap_range_and_text_paste_before_expanded_identical_chip_shift_occurrence() {
    use crate::app::paste::{FoldedKind, SegmentKind};

    let mut p = prompt(60, 10);
    let tok = encode_pasted_text("same\nbody");
    p.set_text(&format!("same\nbody {tok}"));
    let original = folded_tokens(p.text());
    assert_eq!(original.len(), 1);
    assert!(p.toggle_paste(original[0].id, 0));

    // Fold identical content BEFORE the already-expanded chip.
    assert!(p.wrap_range_as_pasted(0..9, FoldedKind::Text));
    let chips: Vec<(bool, usize)> = p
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

    // Also insert another identical chip at the start via text_paste_confirm.
    assert!(p.begin_text_paste(
        "same\nbody".into(),
        "same\nbody".into(),
        PasteAnchor::at_cursor(0),
    ));
    assert!(p.text_paste_confirm(TextPasteAction::text()));
    let chips_after: Vec<(bool, usize)> = p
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
fn can_wrap_range_rejects_fence_crossing_and_tilde_fences() {
    let mut p = prompt(60, 10);
    p.set_text("hello\n```rust\nlet x = 1;\n```\n~~~\nlet y = 2;\n~~~");
    let text = p.text().to_string();

    // Selection starting outside fence and crossing into opening ```rust fence.
    let cross_end = text.find("let x = 1;").expect("x") + 10;
    assert!(!p.can_wrap_range(0..cross_end));

    // Selection inside ~~~ fence.
    let y_start = text.find("let y = 2;").expect("y");
    assert!(!p.can_wrap_range(y_start..y_start + 10));

    // Plain "hello" before fence is still allowed.
    assert!(p.can_wrap_range(0..5));
    assert!(p.can_wrap_range(0..6));
}
