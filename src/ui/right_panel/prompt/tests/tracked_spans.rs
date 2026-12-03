use std::path::PathBuf;

use crate::app::markdown::MentionEntry;
use crate::app::paste::{PasteAction, PasteAnchor, PasteCandidate, PasteCandidateKind};

use super::*;

fn mention_style_fg() -> Color {
    style::markdown_file_mention().fg.unwrap_or(Color::Reset)
}

fn assert_mention_cells(buf: &Buffer, row: u16, start_col: u16, expected_text: &str) {
    let fg = mention_style_fg();
    for (i, ch) in expected_text.chars().enumerate() {
        let col = start_col + i as u16;
        let cell = &buf[(col, row)];
        assert_eq!(cell.symbol(), ch.to_string(), "row={row} col={col}");
        assert_eq!(
            cell.fg, fg,
            "row={row} col={col} (`{ch}`) should have mention fg"
        );
        assert!(
            cell.modifier.contains(Modifier::UNDERLINED),
            "row={row} col={col} (`{ch}`) should be underlined"
        );
    }
}

fn mention_prompt_with(entries: Vec<MentionEntry>, cols: u16, rows: u16) -> Prompt {
    let mut p = Prompt::new(PaneId::from_raw_for_test(1));
    p.resize(cols, rows);
    p.set_mention_root(Some(PathBuf::from("/tmp/ws")));
    p.insert_char('@');
    let generation = p
        .take_mention_scan_request()
        .expect("scan requested")
        .generation();
    assert!(p.apply_mention_entries(generation, entries));
    p
}

#[test]
fn spaced_mention_highlights_from_at_through_tail_including_soft_wrap() {
    // 1. `@CLenovo\Desktop\eol config` on a single line.
    let mut p = mention_prompt_with(
        vec![MentionEntry {
            path: "CLenovo\\Desktop\\eol config".into(),
            is_directory: false,
        }],
        40,
        4,
    );
    assert!(p.mention_confirm());
    assert_eq!(p.text(), "@CLenovo\\Desktop\\eol config ");

    let area = Rect::new(0, 0, 40, 4);
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &p, None);
    assert_mention_cells(&buf, 0, 0, "@CLenovo\\Desktop\\eol config");
    assert_eq!(buf[(27, 0)].symbol(), " ");
    assert_eq!(buf[(27, 0)].fg, Color::Reset);
    assert!(!buf[(27, 0)].modifier.contains(Modifier::UNDERLINED));

    // 2. Soft-wrapped across two visual rows (`width = 21` wraps before `config`).
    p.resize(21, 4);
    let wrap_area = Rect::new(0, 0, 21, 4);
    let mut wrap_buf = Buffer::empty(wrap_area);
    render(wrap_area, &mut wrap_buf, &p, None);
    assert_eq!(p.visual_rows().len(), 2);
    assert_mention_cells(&wrap_buf, 0, 0, "@CLenovo\\Desktop\\eol ");
    assert_mention_cells(&wrap_buf, 1, 0, "config");
    assert_eq!(wrap_buf[(6, 1)].symbol(), " ");
    assert_eq!(wrap_buf[(6, 1)].fg, Color::Reset);

    // 3. `@docs/my file.md` across soft wrap (`width = 9` -> `@docs/my ` / `file.md `).
    let mut docs_p = mention_prompt_with(
        vec![MentionEntry {
            path: "docs/my file.md".into(),
            is_directory: false,
        }],
        9,
        4,
    );
    assert!(docs_p.mention_confirm());
    let docs_area = Rect::new(0, 0, 9, 4);
    let mut docs_buf = Buffer::empty(docs_area);
    render(docs_area, &mut docs_buf, &docs_p, None);
    assert_mention_cells(&docs_buf, 0, 0, "@docs/my ");
    assert_mention_cells(&docs_buf, 1, 0, "file.md");
}

#[test]
fn paste_path_after_at_merges_and_highlights_entire_spaced_windows_path() {
    let area = Rect::new(0, 0, 50, 4);
    let mut p = Prompt::new(PaneId::from_raw_for_test(1));
    p.resize(area.width, area.height);
    p.insert_str("see @");
    let win_path = "C:\\Users\\Lenovo\\Desktop\\eol config".to_string();
    assert!(p.paste_path_after_at(PasteAnchor::at_cursor(p.cursor()), &[win_path]));
    assert_eq!(p.text(), "see @C:\\Users\\Lenovo\\Desktop\\eol config ");

    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &p, None);
    for col in 0..4 {
        assert_eq!(buf[(col, 0)].fg, Color::Reset);
        assert!(!buf[(col, 0)].modifier.contains(Modifier::UNDERLINED));
    }
    assert_mention_cells(&buf, 0, 4, "@C:\\Users\\Lenovo\\Desktop\\eol config");
    let after_col = (4 + "@C:\\Users\\Lenovo\\Desktop\\eol config".len()) as u16;
    assert_eq!(buf[(after_col, 0)].symbol(), " ");
    assert_eq!(buf[(after_col, 0)].fg, Color::Reset);
}

#[test]
fn paste_action_path_and_paste_path_like_highlight_entire_pasted_path() {
    let area = Rect::new(0, 0, 50, 4);
    let mut p = Prompt::new(PaneId::from_raw_for_test(1));
    p.resize(area.width, area.height);

    // `PasteAction::Path`
    let req = p.begin_paste_read(PasteAnchor::at_cursor(0));
    let candidates = vec![PasteCandidate::external(
        PathBuf::from("/tmp/my folder/eol config.txt"),
        PasteCandidateKind::File,
    )];
    assert!(p.paste_stage(req, candidates));
    assert!(p.paste_confirm(PasteAction::Path));
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &p, None);
    assert_mention_cells(&buf, 0, 0, "/tmp/my folder/eol config.txt");
    assert_eq!(buf[(29, 0)].fg, Color::Reset);

    // `paste_path_like`
    let mut remote = Prompt::new(PaneId::from_raw_for_test(2));
    remote.resize(area.width, area.height);
    let win = "C:\\Users\\Lenovo\\Desktop\\eol config";
    assert!(remote.paste_path_like(PasteAnchor::at_cursor(0), &[win.to_string()],));
    let mut buf2 = Buffer::empty(area);
    render(area, &mut buf2, &remote, None);
    assert_mention_cells(&buf2, 0, 0, win);
    assert_eq!(buf2[(win.len() as u16, 0)].fg, Color::Reset);
}

#[test]
fn backspace_undo_and_right_edge_edit_update_rendered_highlights() {
    let area = Rect::new(0, 0, 40, 4);
    let mut p = mention_prompt_with(
        vec![MentionEntry {
            path: "docs/my file.md".into(),
            is_directory: false,
        }],
        area.width,
        area.height,
    );
    assert!(p.mention_confirm());
    assert_eq!(p.text(), "@docs/my file.md ");

    // Right-edge non-whitespace extends highlight; whitespace stops it.
    p.move_left();
    p.insert_str(".bak");
    p.move_right();
    p.insert_str("tail");
    assert_eq!(p.text(), "@docs/my file.md.bak tail");

    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &p, None);
    assert_mention_cells(&buf, 0, 0, "@docs/my file.md.bak");
    assert_eq!(buf[(20, 0)].symbol(), " ");
    assert_eq!(buf[(21, 0)].symbol(), "t");
    assert_eq!(buf[(21, 0)].fg, Color::Reset);
    assert!(!buf[(21, 0)].modifier.contains(Modifier::UNDERLINED));

    // Delete `tail` back to the trailing space, then one Backspace deletes the whole span.
    for _ in 0..4 {
        p.backspace();
    }
    assert_eq!(p.text(), "@docs/my file.md.bak ");
    p.backspace();
    assert_eq!(p.text(), "");

    let mut cleared = Buffer::empty(area);
    render(area, &mut cleared, &p, None);
    assert_eq!(
        cleared[(0, 0)].symbol(),
        text::PROMPT_PLACEHOLDER.chars().next().unwrap().to_string()
    );

    // Undo restores both text and highlight across the entire span (contiguous deletes merge into one undo step).
    p.undo();
    assert_eq!(p.text(), "@docs/my file.md.bak tail");
    let mut restored = Buffer::empty(area);
    render(area, &mut restored, &p, None);
    assert_mention_cells(&restored, 0, 0, "@docs/my file.md.bak");
    assert_eq!(restored[(21, 0)].fg, Color::Reset);
}

#[test]
fn code_protection_overrides_tracked_spans_while_heading_and_quote_keep_mention_highlight() {
    let area = Rect::new(0, 0, 40, 5);

    // Heading & Quote keep TrackedSpan highlight.
    let mut heading = mention_prompt_with(
        vec![MentionEntry {
            path: "docs/my file.md".into(),
            is_directory: false,
        }],
        area.width,
        area.height,
    );
    assert!(heading.mention_confirm());
    heading.move_line_start();
    heading.insert_str("# ");
    let mut h_buf = Buffer::empty(area);
    render(area, &mut h_buf, &heading, None);
    assert_mention_cells(&h_buf, 0, 2, "@docs/my file.md");

    // Quote keeps TrackedSpan highlight.
    let mut quoted = mention_prompt_with(
        vec![MentionEntry {
            path: "docs/my file.md".into(),
            is_directory: false,
        }],
        area.width,
        area.height,
    );
    assert!(quoted.mention_confirm());
    quoted.move_line_start();
    quoted.insert_str("> ");
    let mut q_buf = Buffer::empty(area);
    render(area, &mut q_buf, &quoted, None);
    assert_mention_cells(&q_buf, 0, 2, "@docs/my file.md");

    // Fenced code block overrides TrackedSpan highlight.
    let mut fenced = mention_prompt_with(
        vec![MentionEntry {
            path: "docs/my file.md".into(),
            is_directory: false,
        }],
        area.width,
        area.height,
    );
    assert!(fenced.mention_confirm());
    fenced.move_line_start();
    fenced.insert_str("```\n");
    fenced.move_line_end();
    fenced.insert_str("\n```");
    let mut f_buf = Buffer::empty(area);
    render(area, &mut f_buf, &fenced, None);
    assert_eq!(f_buf[(0, 1)].symbol(), "@");
    assert_eq!(f_buf[(0, 1)].fg, Color::Reset);
    assert!(!f_buf[(0, 1)].modifier.contains(Modifier::UNDERLINED));
    assert_eq!(f_buf[(15, 1)].fg, Color::Reset);

    // Inline code overrides TrackedSpan highlight.
    let mut inline = mention_prompt_with(
        vec![MentionEntry {
            path: "docs/my file.md".into(),
            is_directory: false,
        }],
        area.width,
        area.height,
    );
    assert!(inline.mention_confirm());
    inline.move_line_start();
    inline.insert_char('`');
    inline.move_left();
    inline.move_end();
    // Move before trailing space and close inline backtick.
    inline.move_left();
    inline.insert_char('`');
    let mut i_buf = Buffer::empty(area);
    render(area, &mut i_buf, &inline, None);
    assert_eq!(i_buf[(1, 0)].symbol(), "@");
    assert_eq!(i_buf[(1, 0)].fg, Color::LightRed);
    assert!(!i_buf[(1, 0)].modifier.contains(Modifier::UNDERLINED));
    assert_eq!(i_buf[(16, 0)].symbol(), "d");
    assert_eq!(i_buf[(16, 0)].fg, Color::LightRed);
}

#[test]
fn docs_editor_renders_tracked_spans() {
    let area = Rect::new(0, 0, 45, 4);
    let mut docs = Prompt::new_docs(PaneId::from_raw_for_test(9));
    docs.resize(area.width, area.height);
    docs.insert_char('@');
    assert!(docs.paste_path_after_at(
        PasteAnchor::at_cursor(docs.cursor()),
        &["C:\\Users\\Lenovo\\Desktop\\eol config".to_string()],
    ));
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &docs, None);
    assert_mention_cells(&buf, 0, 0, "@C:\\Users\\Lenovo\\Desktop\\eol config");
}
