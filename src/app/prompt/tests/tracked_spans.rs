use std::path::PathBuf;

use crate::app::markdown::{ReferKind, TrackedSpan, TrackedSpanKind};
use crate::app::paste::{PasteAction, PasteAnchor, PasteCandidate, PasteCandidateKind};
use crate::app::referenced::ReferencedFolder;

use super::*;

#[test]
fn mention_confirm_registers_spaced_mention_and_backspace_undo_redo_sync_spans() {
    let mut p = mention_prompt(vec![
        file("docs/my file.md"),
        file("CLenovo\\Desktop\\eol config"),
    ]);
    // Insert prefix before `@` first to test non-zero offset too.
    p.set_text("see ");
    p.set_mention_root(Some(PathBuf::from("/tmp/ws")));
    p.insert_char('@');
    let gen_id = p
        .take_mention_scan_request()
        .expect("scan requested")
        .generation();
    assert!(p.apply_mention_entries(
        gen_id,
        vec![
            file("docs/my file.md"),
            file("CLenovo\\Desktop\\eol config"),
        ],
    ));
    assert!(p.mention_confirm());

    let expected_text = "see @CLenovo\\Desktop\\eol config ";
    assert_eq!(p.text(), expected_text);
    assert_eq!(
        p.tracked_spans().as_slice(),
        &[TrackedSpan {
            range: 4..expected_text.len() - 1,
            kind: TrackedSpanKind::FileMention,
        }]
    );

    // Trailing-space Backspace deletes the entire space-containing mention in one step.
    p.backspace();
    assert_eq!(p.text(), "see ");
    assert!(p.tracked_spans().is_empty());

    // Undo restores both text and tracked span.
    p.undo();
    assert_eq!(p.text(), expected_text);
    assert_eq!(
        p.tracked_spans().as_slice(),
        &[TrackedSpan {
            range: 4..expected_text.len() - 1,
            kind: TrackedSpanKind::FileMention,
        }]
    );

    // Redo re-deletes both text and span.
    p.redo();
    assert_eq!(p.text(), "see ");
    assert!(p.tracked_spans().is_empty());
}

#[test]
fn mention_confirm_registers_reference_span_from_secondary_tabs() {
    let mut p = prompt(60, 10);
    p.sync_referenced_folders(&[ReferencedFolder {
        id: 1,
        path: PathBuf::from("/tmp/my (folder)"),
    }]);
    p.insert_char('@');
    assert!(p.mention_set_tab(MentionTab::RefDir));
    assert!(p.mention_confirm());
    assert_eq!(p.text(), "@[refer-folder](/tmp/my \\(folder\\)) ");
    assert_eq!(
        p.tracked_spans().as_slice(),
        &[TrackedSpan {
            range: 0..p.text().len() - 1,
            kind: TrackedSpanKind::Reference(ReferKind::Folder),
        }]
    );
}

#[test]
fn refer_confirm_registers_tracked_span_and_skips_short_ref() {
    let mut p = Prompt::with_features(
        PaneId::from_raw_for_test(1),
        crate::app::prompt::PromptFeatures::DOCS,
    );
    p.resize(60, 10);
    p.insert_str("@[refer-file](/tmp/my folder/report.md) ");
    p.insert_char('\n');
    for ch in "rep".chars() {
        p.insert_char(ch);
    }
    assert!(p.refer_panel().is_some());
    assert!(p.refer_confirm());
    assert_eq!(
        p.text(),
        "@[refer-file](/tmp/my folder/report.md) \n@[refer-file](/tmp/my folder/report.md) "
    );
    let second_start = p.text().find('\n').expect("nl") + 1;
    assert_eq!(
        p.tracked_spans().as_slice(),
        &[TrackedSpan {
            range: second_start..p.text().len() - 1,
            kind: TrackedSpanKind::Reference(ReferKind::File),
        }]
    );

    // `@ref/` short references must NOT be registered in `TrackedSpans`.
    let mut short = Prompt::with_features(
        PaneId::from_raw_for_test(2),
        crate::app::prompt::PromptFeatures::DOCS,
    );
    short.resize(60, 10);
    short.insert_str("@ref/docs/readme.md\n");
    for ch in "read".chars() {
        short.insert_char(ch);
    }
    assert!(short.refer_panel().is_some());
    assert!(short.refer_confirm());
    assert!(short.tracked_spans().is_empty());
}

#[test]
fn paste_stage_path_reference_and_cancel_sync_tracked_spans() {
    let mut p = prompt(60, 10);
    p.insert_str("open");
    let req1 = p.begin_paste_read(PasteAnchor::at_cursor(p.cursor()));
    let cand1 = vec![PasteCandidate::external(
        PathBuf::from("/tmp/my folder/eol config.txt"),
        PasteCandidateKind::File,
    )];
    assert!(p.paste_stage(req1, cand1));
    assert_eq!(p.text(), "open /tmp/my folder/eol config.txt ");
    assert_eq!(
        p.tracked_spans().as_slice(),
        &[TrackedSpan {
            range: 5..p.text().len() - 1,
            kind: TrackedSpanKind::PastedPath,
        }]
    );

    // Confirming Path keeps the PastedPath span; Backspace deletes in one step; Undo restores both.
    assert!(p.paste_confirm(PasteAction::Path));
    p.backspace();
    assert_eq!(p.text(), "open ");
    assert!(p.tracked_spans().is_empty());
    p.undo();
    assert_eq!(p.text(), "open /tmp/my folder/eol config.txt ");
    assert_eq!(p.tracked_spans().as_slice().len(), 1);

    // Confirming Reference replaces PastedPath with Reference(File).
    p.set_text("");
    let req2 = p.begin_paste_read(PasteAnchor::at_cursor(0));
    let cand2 = vec![PasteCandidate::external(
        PathBuf::from("/tmp/my folder/a.txt"),
        PasteCandidateKind::File,
    )];
    assert!(p.paste_stage(req2, cand2));
    assert_eq!(
        p.tracked_spans().as_slice()[0].kind,
        TrackedSpanKind::PastedPath
    );
    assert!(p.paste_confirm(PasteAction::Reference));
    assert_eq!(p.text(), "@[refer-file](/tmp/my folder/a.txt) ");
    assert_eq!(
        p.tracked_spans().as_slice(),
        &[TrackedSpan {
            range: 0..p.text().len() - 1,
            kind: TrackedSpanKind::Reference(ReferKind::File),
        }]
    );

    // Cancelling PastePanel rolls back text and clears staged PastedPath span.
    let req3 = p.begin_paste_read(PasteAnchor::at_cursor(p.cursor()));
    let cand3 = vec![PasteCandidate::external(
        PathBuf::from("/tmp/other path.txt"),
        PasteCandidateKind::File,
    )];
    assert!(p.paste_stage(req3, cand3));
    assert_eq!(p.tracked_spans().as_slice().len(), 2);
    assert!(p.paste_cancel());
    assert_eq!(p.text(), "@[refer-file](/tmp/my folder/a.txt) ");
    assert_eq!(p.tracked_spans().as_slice().len(), 1);
}

#[test]
fn paste_path_like_registers_spaced_paths_and_respects_boundaries() {
    let mut p = prompt(80, 10);
    let paths = vec![
        "C:\\Users\\Lenovo\\Desktop\\eol config".to_string(),
        "/opt/my app/a.conf".to_string(),
    ];
    assert!(p.paste_path_like(PasteAnchor::at_cursor(0), &paths));
    assert_eq!(
        p.text(),
        "C:\\Users\\Lenovo\\Desktop\\eol config /opt/my app/a.conf "
    );
    let spans = p.tracked_spans().as_slice();
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[0].kind, TrackedSpanKind::PastedPath);
    assert_eq!(&p.text()[spans[0].range.clone()], paths[0]);
    assert_eq!(spans[1].kind, TrackedSpanKind::PastedPath);
    assert_eq!(&p.text()[spans[1].range.clone()], paths[1]);

    // Empty paths and protected template lines are rejected.
    assert!(!p.paste_path_like(PasteAnchor::at_cursor(p.cursor()), &[]));
    let mut protected = prompt(80, 10);
    protected.set_text("&&& addTemplate --start\n{title: demo}\n\nbody\n&&& addTemplate --end\n");
    let marker_pos = protected.text().find("{title:").expect("title") + 1;
    assert!(!protected.paste_path_like(PasteAnchor::at_cursor(marker_pos), &paths[..1]));
}

#[test]
fn paste_path_after_at_merges_and_extends_on_right_edge_edit() {
    let mut p = prompt(80, 10);
    p.set_mention_root(Some(PathBuf::from("/tmp/ws")));
    p.insert_str("see @");
    let gen_id = p.take_mention_scan_request().expect("scan").generation();
    assert!(p.apply_mention_entries(gen_id, vec![file("src/main.rs")]));
    assert!(p.mention().is_some());

    let win_path = "C:\\Users\\Lenovo\\Desktop\\eol config".to_string();
    assert!(p.paste_path_after_at(
        PasteAnchor::at_cursor(p.cursor()),
        std::slice::from_ref(&win_path),
    ));
    assert!(p.mention().is_none(), "粘贴合并后必须关闭并压制 @ 面板");
    assert_eq!(p.text(), "see @C:\\Users\\Lenovo\\Desktop\\eol config ");
    assert_eq!(
        p.tracked_spans().as_slice(),
        &[TrackedSpan {
            range: 4..p.text().len() - 1,
            kind: TrackedSpanKind::FileMention,
        }]
    );

    // Move left before trailing space (right edge of span):
    // non-whitespace extends span, whitespace stops span.
    p.move_left();
    p.insert_str("\\sub.txt");
    assert_eq!(
        p.text(),
        "see @C:\\Users\\Lenovo\\Desktop\\eol config\\sub.txt "
    );
    let end_after_ext = p.cursor();
    assert_eq!(
        p.tracked_spans().as_slice(),
        &[TrackedSpan {
            range: 4..end_after_ext,
            kind: TrackedSpanKind::FileMention,
        }]
    );
    p.insert_str(" more");
    assert_eq!(
        p.tracked_spans().as_slice(),
        &[TrackedSpan {
            range: 4..end_after_ext,
            kind: TrackedSpanKind::FileMention,
        }]
    );

    // Multi-path after `@` merges first and prefixes `@` on subsequent paths.
    let mut multi = prompt(80, 10);
    multi.insert_char('@');
    let multi_paths = vec![win_path, "/opt/my app/a.conf".to_string()];
    assert!(multi.paste_path_after_at(PasteAnchor::at_cursor(multi.cursor()), &multi_paths));
    assert_eq!(
        multi.text(),
        "@C:\\Users\\Lenovo\\Desktop\\eol config @/opt/my app/a.conf "
    );
    let m_spans = multi.tracked_spans().as_slice();
    assert_eq!(m_spans.len(), 2);
    assert_eq!(
        &multi.text()[m_spans[0].range.clone()],
        "@C:\\Users\\Lenovo\\Desktop\\eol config"
    );
    assert_eq!(
        &multi.text()[m_spans[1].range.clone()],
        "@/opt/my app/a.conf"
    );

    // Rejects non-boundary `@`, inside fence, and non-empty selection.
    let mut invalid = prompt(80, 10);
    invalid.insert_str("foo@");
    assert!(
        !invalid.paste_path_after_at(PasteAnchor::at_cursor(invalid.cursor()), &multi_paths[..1],)
    );
    invalid.set_text("```\n@");
    assert!(!invalid.paste_path_after_at(
        PasteAnchor::at_cursor(invalid.text().len()),
        &multi_paths[..1],
    ));
    invalid.set_text("@");
    assert!(!invalid.paste_path_after_at(
        PasteAnchor {
            selection: Some((0, 1)),
            cursor: 1,
        },
        &multi_paths[..1],
    ));
}

#[test]
fn history_roundtrip_and_set_text_sync_tracked_spans() {
    let mut p = prompt(80, 10);
    assert!(p.paste_path_like(
        PasteAnchor::at_cursor(0),
        &["C:\\Users\\Lenovo\\Desktop\\eol config".to_string()],
    ));
    let expected = p.tracked_spans().as_slice().to_vec();
    let history = p.history();

    p.set_text("completely replaced");
    assert!(p.tracked_spans().is_empty());

    p.restore_history(history);
    assert_eq!(p.tracked_spans().as_slice(), expected.as_slice());
    p.undo();
    assert_eq!(p.text(), "");
    assert!(p.tracked_spans().is_empty());
    p.redo();
    assert_eq!(p.tracked_spans().as_slice(), expected.as_slice());
}
