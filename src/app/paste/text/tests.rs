use super::*;
use crate::app::paste::PasteAnchor;
use crate::app::paste::folded::MAX_FOLDED_BYTES;

#[test]
fn line_threshold_gates_candidate_detection() {
    assert!(text_paste_candidate("", 1).is_none());
    assert!(text_paste_candidate("   \n\t  ", 1).is_none());

    // 默认阈值 5：1~4 行不触发面板，5 行触发。
    assert!(text_paste_candidate("hello", 5).is_none());
    assert!(text_paste_candidate("a\nb\nc\nd", 5).is_none());
    let five_lines = "\n  first\r\nsecond\rthird\nfourth\nfifth  \n";
    let cand = text_paste_candidate(five_lines, 5).expect("5 lines should trigger");
    assert_eq!(cand.content, "first\nsecond\nthird\nfourth\nfifth");
    assert_eq!(
        cand.full_text,
        "\n  first\nsecond\nthird\nfourth\nfifth  \n"
    );
    assert_eq!(cand.line_count, 5);
    assert!(!cand.too_large);

    // 阈值为 1 时，单行非空文本也触发。
    let short = text_paste_candidate("hello", 1).expect("threshold=1 triggers on 1 line");
    assert_eq!(short.content, "hello");
    assert_eq!(short.line_count, 1);
}

#[test]
fn oversize_candidate_disables_fold_actions_and_keeps_raw_active() {
    let huge = "a".repeat(MAX_FOLDED_BYTES + 1);
    let cand = text_paste_candidate(&huge, 1).expect("huge text should still open panel");
    assert!(cand.too_large);

    let custom = vec!["sql".to_string()];
    let mut panel = TextPastePanel::new(
        cand.content,
        cand.full_text,
        PasteAnchor::at_cursor(0),
        &custom,
    );
    assert!(panel.too_large);
    assert!(!panel.collapse_enabled());
    assert!(panel.enabled(&TextPasteAction::Raw));
    assert!(!panel.enabled(&TextPasteAction::text()));
    assert!(!panel.enabled(&TextPasteAction::code()));
    assert!(!panel.enabled(&TextPasteAction::log()));
    assert!(!panel.enabled(&TextPasteAction::Fold(FoldedKind::Custom("sql".into()))));
    assert_eq!(panel.disabled_mask(), vec![false, true, true, true, true]);
    assert_eq!(panel.active(), 0);
    assert_eq!(panel.active_action(), Some(TextPasteAction::Raw));

    // Moving or hovering onto disabled fold items is rejected.
    assert!(!panel.move_active(-1));
    assert!(!panel.move_active(1));
    assert!(!panel.set_active(1));
    assert!(!panel.set_active(4));
    assert_eq!(panel.active(), 0);
}

#[test]
fn normal_panel_defaults_to_raw_and_cycles_across_builtin_and_custom_actions() {
    let content = "1\n2\n3\n4".to_string();
    let custom = vec!["sql".to_string(), "diff".to_string()];
    let mut panel =
        TextPastePanel::new(content.clone(), content, PasteAnchor::at_cursor(4), &custom);
    assert!(!panel.too_large);
    assert_eq!(panel.active(), 0);
    assert_eq!(panel.active_action(), Some(TextPasteAction::Raw));
    assert_eq!(
        panel.disabled_mask(),
        vec![false, false, false, false, false, false]
    );
    assert_eq!(panel.actions[4].label(), "Paste sql");
    assert_eq!(panel.actions[5].label(), "Paste diff");

    assert!(panel.move_active(1));
    assert_eq!(panel.active_action(), Some(TextPasteAction::text()));
    assert!(panel.move_active(1));
    assert_eq!(panel.active_action(), Some(TextPasteAction::code()));
    assert!(panel.move_active(1));
    assert_eq!(panel.active_action(), Some(TextPasteAction::log()));
    assert!(panel.move_active(1));
    assert_eq!(
        panel.active_action(),
        Some(TextPasteAction::Fold(FoldedKind::Custom("sql".into())))
    );
    assert!(panel.move_active(1));
    assert_eq!(
        panel.active_action(),
        Some(TextPasteAction::Fold(FoldedKind::Custom("diff".into())))
    );
    assert!(panel.move_active(1));
    assert_eq!(panel.active(), 0);

    let mut state = TextPasteState::default();
    assert!(state.panel().is_none());
    state.open(panel);
    assert!(state.panel().is_some());
    assert!(state.cancel());
    assert!(!state.cancel());
}
