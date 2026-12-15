//! lx 输入框粘贴单元测试：净化、撤销步、面板互斥与参照面板状态机。

mod paste_folded;

use std::path::PathBuf;

use super::*;
use crate::app::paste::PasteCandidateKind;

/// 一个存在的目录候选（引用可无损表达）。
fn folder(path: &str) -> PasteCandidate {
    PasteCandidate::external(PathBuf::from(path), PasteCandidateKind::Folder)
}

#[test]
fn insert_str_sanitizes_line_endings_tabs_and_controls() {
    let mut lx = Lx::new();
    lx.insert_str("a\r\nb\tc\x07d");
    assert_eq!(lx.input, "a\nb  cd");
    assert_eq!(lx.cursor, lx.input.len(), "光标落在插入文本末尾");
}

#[test]
fn insert_str_is_a_single_undo_step() {
    let mut lx = Lx::new();
    lx.insert_str("hello\nworld");
    lx.undo();
    assert_eq!(lx.input, "", "整段粘贴一步撤销");
    lx.redo();
    assert_eq!(lx.input, "hello\nworld");
}

#[test]
fn insert_str_inserts_at_cursor() {
    let mut lx = Lx::new();
    lx.insert_str("ab");
    lx.move_left();
    lx.insert_str("X");
    assert_eq!(lx.input, "aXb");
    assert_eq!(lx.cursor, 2);
}

#[test]
fn insert_str_empty_after_sanitize_keeps_no_undo_step() {
    let mut lx = Lx::new();
    lx.insert_str("\x07\x07");
    assert_eq!(lx.input, "");
    lx.undo();
    assert_eq!(lx.input, "", "没有产生撤销步");
}

#[test]
fn insert_str_suppresses_markdown_block_panel() {
    let mut lx = Lx::new();
    lx.insert_str("##");
    assert!(lx.panel.is_none(), "粘贴不弹 md 块面板");
    // 触发标记确实存在，只是被粘贴压制；下一次编辑才刷新。
    lx.refresh_panel();
    assert!(lx.panel.is_some(), "行尾 ## 本是块触发标记");
}

#[test]
fn paste_open_inserts_padded_path_placeholder_and_opens_panel() {
    let mut lx = Lx::new();
    lx.insert_char('x');
    assert!(lx.paste_open(vec![folder("/tmp/dir")]));
    assert_eq!(lx.input, "x /tmp/dir ", "占位路径带前后空格");
    assert_eq!(lx.cursor, lx.input.len());
    let panel = lx.paste_panel().expect("panel");
    assert!(panel.reference_enabled());
    assert_eq!(panel.active_action(), Some(PasteAction::Reference));
    assert!(lx.panel.is_none(), "粘贴面板与 md 块面板互斥");
}

#[test]
fn paste_open_empty_candidates_is_noop() {
    let mut lx = Lx::new();
    assert!(!lx.paste_open(Vec::new()));
    assert_eq!(lx.input, "");
    assert!(lx.paste_panel().is_none());
}

#[test]
fn paste_move_cycles_to_path_action() {
    let mut lx = Lx::new();
    lx.paste_open(vec![folder("/tmp/dir")]);
    assert!(lx.paste_move(1));
    assert_eq!(
        lx.paste_panel().and_then(PastePanel::active_action),
        Some(PasteAction::Path)
    );
}

#[test]
fn paste_confirm_reference_rewrites_in_same_undo_step() {
    let mut lx = Lx::new();
    lx.paste_open(vec![folder("/tmp/dir")]);
    assert!(lx.paste_confirm(PasteAction::Reference));
    assert_eq!(lx.input, "@[refer-folder](/tmp/dir) ");
    assert!(lx.paste_panel().is_none());
    lx.undo();
    assert_eq!(lx.input, "", "占位插入与引用改写同属一步撤销");
}

#[test]
fn paste_confirm_path_keeps_placeholder_text() {
    let mut lx = Lx::new();
    lx.paste_open(vec![folder("/tmp/dir")]);
    assert!(lx.paste_confirm(PasteAction::Path));
    assert_eq!(lx.input, "/tmp/dir ");
    assert!(lx.paste_panel().is_none());
}

#[test]
fn paste_cancel_rolls_back_without_residual_undo_step() {
    let mut lx = Lx::new();
    lx.insert_char('a');
    lx.paste_open(vec![folder("/tmp/dir")]);
    assert!(lx.paste_cancel());
    assert_eq!(lx.input, "a", "取消回滚占位插入");
    assert!(lx.paste_panel().is_none());
    lx.undo();
    assert_eq!(lx.input, "", "回滚不残留粘贴撤销步");
}

#[test]
fn paste_cancel_without_panel_is_false() {
    let mut lx = Lx::new();
    assert!(!lx.paste_cancel());
}

#[test]
fn visual_rows_wrap_at_content_width() {
    let mut lx = Lx::new();
    lx.resize(4, 100);
    lx.insert_str("abcdef");
    let rows = lx.visual_rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(&lx.input[rows[0].start..rows[0].end], "abcd");
    assert_eq!(&lx.input[rows[1].start..rows[1].end], "ef");
}

#[test]
fn default_width_does_not_wrap() {
    let mut lx = Lx::new();
    lx.insert_str("a very long single line that should stay on one row");
    assert_eq!(lx.visual_rows().len(), 1);
}

#[test]
fn move_up_down_cross_wrapped_rows() {
    let mut lx = Lx::new();
    lx.resize(2, 100);
    lx.insert_str("abcd");
    assert_eq!(lx.cursor_visual(), (1, 2));
    lx.move_up();
    assert_eq!(lx.cursor, 1, "上移落到第一折行末字符，避免退回第二折行行首");
    assert_eq!(lx.cursor_visual(), (0, 1));
    lx.move_down();
    assert_eq!(lx.cursor, 3, "下移保持视觉列回到第二折行");
    assert_eq!(lx.cursor_visual(), (1, 1));
}

#[test]
fn home_end_use_visual_rows() {
    let mut lx = Lx::new();
    lx.resize(2, 100);
    lx.insert_str("abcd");
    lx.home();
    assert_eq!(lx.cursor, 2, "当前视觉行行首为第二折行起点");
    lx.end();
    assert_eq!(lx.cursor, 4, "当前视觉行行尾");
}

#[test]
fn cursor_visual_keeps_display_column_across_wrap() {
    let mut lx = Lx::new();
    lx.resize(3, 100);
    lx.insert_str("ab你谁");
    // 宽字符按 2 列计：视觉行为 "ab"(0..2)、"你"(2..5)、"谁"(5..8)。
    let rows = lx.visual_rows();
    assert_eq!(&lx.input[rows[1].start..rows[1].end], "你");
    lx.cursor = rows[1].start;
    assert_eq!(lx.cursor_visual(), (1, 0));
}

#[test]
fn text_selection_range_and_offset_mapping() {
    let mut lx = Lx::new();
    lx.resize(10, 5);
    lx.insert_str("hello");
    assert_eq!(lx.offset_at_cell(0, 2), 2);
    lx.begin_text_selection(0, 1);
    assert_eq!(lx.cursor, 1);
    lx.drag_text_selection(0, 4);
    assert_eq!(lx.text_selection_range(), Some((1, 4)));
    assert_eq!(lx.selected_text().as_deref(), Some("ell"));
    assert!(lx.has_text_selection());
    lx.clear_text_selection();
    assert!(!lx.has_text_selection());
}

#[test]
fn scroll_by_clamps_to_content() {
    let mut lx = Lx::new();
    lx.resize(2, 2);
    lx.insert_str("abcdef");
    // 三视觉行、可视两行：光标在末尾使视口贴底。
    assert_eq!(lx.visual_rows().len(), 3);
    assert_eq!(lx.scroll(), 1);
    assert!(!lx.scroll_by(1), "已在底部，向下不移动");
    assert!(lx.scroll_by(-1));
    assert_eq!(lx.scroll(), 0);
    assert!(!lx.scroll_by(-1), "已在顶部，向上不移动");
}

#[test]
fn resize_clamps_scroll_back_into_view() {
    let mut lx = Lx::new();
    lx.resize(2, 1);
    lx.insert_str("abcd");
    assert_eq!(lx.scroll(), 1, "单行可视为滚动到第二折行");
    lx.resize(2, 10);
    assert_eq!(lx.scroll(), 0, "视口变高后回钳到顶部");
}

// ===== 历史 prompt 切换 =====

/// 三条历史（旧 → 新），末尾为最近使用。
fn entries() -> Vec<crate::app::state::PromptHistoryEntry> {
    vec![
        crate::app::state::PromptHistoryEntry::plain("one"),
        crate::app::state::PromptHistoryEntry::plain("two"),
        crate::app::state::PromptHistoryEntry::plain("three"),
    ]
}

#[test]
fn history_up_from_empty_input_takes_newest_entry() {
    let mut lx = Lx::new();
    assert!(lx.pending_history_move(&entries(), -1).is_some());
    lx.apply_history(lx.pending_history_move(&entries(), -1).expect("接管"));
    assert_eq!(lx.input, "three");
    assert_eq!(lx.cursor, 0, "`↑` 恢复后光标在文首，才能继续向上翻");
    assert!(lx.history_browsing());
}

#[test]
fn history_up_walks_back_and_clamps_at_oldest() {
    let mut lx = Lx::new();
    for _ in 0..3 {
        let next = lx.pending_history_move(&entries(), -1).expect("接管");
        lx.apply_history(next);
    }
    assert_eq!(lx.input, "one");
    // 已到最旧一条：继续按 `↑` 不接管，回落光标移动。
    assert_eq!(lx.pending_history_move(&entries(), -1), None);
}

#[test]
fn history_down_walks_forward_and_restores_draft() {
    let mut lx = Lx::new();
    lx.insert_str("my draft");
    lx.cursor = 0;
    // 首次 `↑` 暂存草稿并显示最新一条（光标落文首）。
    let next = lx.pending_history_move(&entries(), -1).expect("接管");
    lx.apply_history(next);
    assert_eq!(lx.input, "three");
    assert_eq!(lx.cursor, 0);
    // `↑` 继续向前翻到上一条。
    let next = lx.pending_history_move(&entries(), -1).expect("接管");
    lx.apply_history(next);
    assert_eq!(lx.input, "two");
    // 光标不在文末时 `↓` 不归历史：先移动到文末（单行钳到行尾）。
    assert_eq!(lx.pending_history_move(&entries(), 1), None);
    lx.move_down();
    assert_eq!(lx.cursor, lx.input.len(), "单行文本按 `↓` 钳到行尾");
    // 光标在文末后 `↓` 接管：前进到更新的一条。
    let next = lx.pending_history_move(&entries(), 1).expect("接管");
    lx.apply_history(next);
    assert_eq!(lx.input, "three");
    // 再 `↓` 越过最新一条：恢复进入浏览前的草稿。
    lx.cursor = lx.input.len();
    let next = lx.pending_history_move(&entries(), 1).expect("接管");
    lx.apply_history(next);
    assert_eq!(lx.input, "my draft");
    assert_eq!(lx.cursor, lx.input.len(), "恢复草稿后光标在末尾");
    assert!(!lx.history_browsing());
}

#[test]
fn history_down_without_browsing_is_not_taken() {
    let lx = Lx::new();
    assert_eq!(lx.pending_history_move(&entries(), 1), None);
}

#[test]
fn history_requires_cursor_at_boundary() {
    let mut lx = Lx::new();
    lx.insert_str("multi\nline");
    // 光标在中间：`↑`/`↓` 都不归历史。
    lx.cursor = 2;
    assert_eq!(lx.pending_history_move(&entries(), -1), None);
    assert_eq!(lx.pending_history_move(&entries(), 1), None);
    // 光标在文首：只有 `↑` 接管。
    lx.cursor = 0;
    assert!(lx.pending_history_move(&entries(), -1).is_some());
    assert_eq!(lx.pending_history_move(&entries(), 1), None);
    // 光标在文末：只有 `↓` 接管（此时不在浏览态，`↓` 仍不接管）。
    lx.cursor = lx.input.len();
    assert_eq!(lx.pending_history_move(&entries(), -1), None);
}

#[test]
fn history_empty_is_never_taken() {
    let lx = Lx::new();
    assert_eq!(lx.pending_history_move(&[], -1), None);
    assert_eq!(lx.pending_history_move(&[], 1), None);
}

#[test]
fn end_history_browse_keeps_text() {
    let mut lx = Lx::new();
    let next = lx.pending_history_move(&entries(), -1).expect("接管");
    lx.apply_history(next);
    assert_eq!(lx.input, "three");
    lx.end_history_browse();
    assert!(!lx.history_browsing());
    assert_eq!(lx.input, "three", "退出浏览不改文本");
}

#[test]
fn history_restore_is_undoable() {
    let mut lx = Lx::new();
    lx.insert_str("my draft");
    lx.cursor = 0;
    let next = lx.pending_history_move(&entries(), -1).expect("接管");
    lx.apply_history(next);
    assert_eq!(lx.input, "three");
    lx.undo();
    assert_eq!(lx.input, "my draft", "恢复历史压了一次撤销快照");
}

#[test]
fn history_same_text_does_not_push_undo_step() {
    let mut lx = Lx::new();
    // 输入框内容正好等于历史末尾条目。
    lx.insert_str("three");
    lx.cursor = 0;
    let next = lx.pending_history_move(&entries(), -1).expect("接管");
    lx.apply_history(next);
    assert_eq!(lx.input, "three");
    assert_eq!(lx.cursor, 0);
    // 撤销应回到空输入（历史恢复没有额外产生撤销步）。
    lx.undo();
    assert_eq!(lx.input, "");
}

#[test]
fn leading_fullwidth_bang_enters_shell_and_strips_prefix() {
    let mut lx = Lx::new();
    lx.insert_str("  ！pwd");
    assert_eq!(lx.input_mode(), LxInputMode::Shell);
    assert_eq!(lx.input, "  pwd");
    assert_eq!(lx.cursor, lx.input.len());
    assert_eq!(lx.serialized_input(), "!  pwd");
}

#[test]
fn bang_later_in_text_is_not_shell() {
    let mut lx = Lx::new();
    lx.insert_str("说明\n！pwd");
    assert_eq!(lx.input_mode(), LxInputMode::Chat);
    assert_eq!(lx.input, "说明\n！pwd");
    lx.insert_str("¥100");
    assert_eq!(lx.input_mode(), LxInputMode::Chat);
    assert!(lx.input.contains('¥'));
    assert!(!lx.input.contains('￥'));
}

#[test]
fn shell_body_keeps_fullwidth_bang_and_currency_symbols() {
    let mut lx = Lx::new();
    lx.insert_str("!echo 好！ ¥HOME");
    assert_eq!(lx.input_mode(), LxInputMode::Shell);
    assert_eq!(lx.input, "echo 好！ ¥HOME");
}

#[test]
fn backspace_at_shell_body_start_exits_mode_and_undo_restores_it() {
    let mut lx = Lx::new();
    lx.insert_str("!pwd");
    lx.cursor = 0;
    lx.backspace();
    assert_eq!(lx.input_mode(), LxInputMode::Chat);
    assert_eq!(lx.input, "pwd");
    lx.undo();
    assert_eq!(lx.input_mode(), LxInputMode::Shell);
    assert_eq!(lx.input, "pwd");
}

#[test]
fn clear_exits_empty_shell_mode_and_revision_never_regresses() {
    let mut lx = Lx::new();
    lx.insert_str("!pwd");
    let revision = lx.revision();
    lx.clear();
    assert_eq!(lx.input_mode(), LxInputMode::Chat);
    assert!(lx.revision() > revision);
    let after_clear = lx.revision();
    lx.undo();
    assert!(lx.revision() > after_clear, "undo 也推进修订号");
}

#[test]
fn shell_mode_never_opens_editing_panels() {
    let mut lx = Lx::new();
    lx.insert_str("!echo @src /model #");
    assert!(lx.panel.is_none());
    assert!(lx.slash.is_none());
    assert!(!lx.mention_visible());
    assert!(!lx.mention_open());
}

#[test]
fn history_recall_restores_shell_mode_and_draft() {
    let mut lx = Lx::new();
    lx.insert_str("my draft");
    let next = HistoryMove::Entry {
        index: 0,
        entry: crate::app::state::PromptHistoryEntry::plain("!pwd"),
        cursor_at_start: true,
    };
    lx.apply_history(next);
    assert_eq!(lx.input_mode(), LxInputMode::Shell);
    assert_eq!(lx.input, "pwd");
    // 越过最新一条：恢复进入浏览前的普通草稿。
    lx.apply_history(HistoryMove::Draft);
    assert_eq!(lx.input_mode(), LxInputMode::Chat);
    assert_eq!(lx.input, "my draft");
}

#[test]
fn replace_input_recomputes_shell_mode() {
    let mut lx = Lx::new();
    lx.insert_str("!");
    assert!(lx.shell_mode());
    lx.replace_input("普通提问");
    assert_eq!(lx.input, "普通提问");
    assert!(!lx.shell_mode(), "聊天原文不得留在 Shell 模式");

    lx.replace_input("!pwd");
    assert_eq!(lx.input, "pwd");
    assert!(lx.shell_mode(), "带 ! 前缀的文本恢复 Shell 模式");
}

#[test]
fn exit_shell_is_undoable() {
    let mut lx = Lx::new();
    lx.insert_str("!");
    lx.insert_str("pwd");
    assert!(lx.exit_shell());
    assert!(!lx.shell_mode());
    lx.undo();
    assert!(lx.shell_mode(), "undo 恢复退出前的 Shell 模式");
    assert_eq!(lx.input, "pwd");
}

#[test]
fn rich_wrap_list_hanging_indent_rules() {
    let mut lx = Lx::new();
    lx.resize(12, 20);
    lx.insert_str("- hello world!\n- next");
    let rows = lx.visual_rows();
    assert_eq!(rows.len(), 3);
    assert_eq!(&lx.input[rows[0].start..rows[0].end], "- hello ");
    assert_eq!(rows[0].hang, 0);
    assert_eq!(&lx.input[rows[1].start..rows[1].end], "world!");
    assert_eq!(rows[1].hang, 2);
    assert_eq!(&lx.input[rows[2].start..rows[2].end], "- next");
    assert_eq!(rows[2].hang, 0);

    // Explicit blank line between list items stays as a single empty row.
    let mut spaced = Lx::new();
    spaced.resize(12, 20);
    spaced.insert_str("- hello world!\n\n- next");
    let spaced_rows = spaced.visual_rows();
    assert_eq!(spaced_rows.len(), 4);
    assert_eq!((spaced_rows[2].start, spaced_rows[2].end), (15, 15));
    assert_eq!(
        &spaced.input[spaced_rows[3].start..spaced_rows[3].end],
        "- next"
    );

    // Code fence disables list hanging indent and word-aware wrapping.
    let mut fenced = Lx::new();
    fenced.resize(12, 20);
    fenced.insert_str("```\n- hello world!\n- next\n```");
    let fenced_rows = fenced.visual_rows();
    assert!(fenced_rows.iter().all(|row| row.hang == 0));
    assert_eq!(
        &fenced.input[fenced_rows[1].start..fenced_rows[1].end],
        "- hello worl"
    );
    assert_eq!(
        &fenced.input[fenced_rows[2].start..fenced_rows[2].end],
        "d!"
    );
}

#[test]
fn cursor_and_selection_navigation_keep_hang_col() {
    let mut lx = Lx::new();
    lx.resize(12, 20);
    lx.insert_str("- hello world!\n- next");
    assert_eq!(lx.cursor, 21);
    assert_eq!(lx.cursor_visual(), (2, 6));

    // move_up preserves screen col 6 across hang=2.
    lx.move_up();
    assert_eq!(lx.cursor, 12);
    assert_eq!(lx.cursor_visual(), (1, 6));

    lx.move_up();
    assert_eq!(lx.cursor, 6);
    assert_eq!(lx.cursor_visual(), (0, 6));

    lx.move_down();
    assert_eq!(lx.cursor, 12);
    assert_eq!(lx.cursor_visual(), (1, 6));

    lx.move_down();
    assert_eq!(lx.cursor, 21);
    assert_eq!(lx.cursor_visual(), (2, 6));

    // select_up / select_down respect hang.
    lx.cursor = 15;
    assert_eq!(lx.cursor_visual(), (2, 0));
    lx.select_up();
    assert_eq!(lx.cursor, 8);
    assert_eq!(lx.text_selection_range(), Some((8, 15)));
    assert_eq!(lx.cursor_visual(), (1, 2));
    lx.select_up();
    assert_eq!(lx.cursor, 2);
    assert_eq!(lx.text_selection_range(), Some((2, 15)));
    lx.select_down();
    assert_eq!(lx.cursor, 8);
    assert_eq!(lx.text_selection_range(), Some((8, 15)));
    lx.select_down();
    assert_eq!(lx.cursor, 17);
    assert_eq!(lx.text_selection_range(), Some((15, 17)));
}

#[test]
fn cell_mapping_selection_and_paste_hit_respect_hang() {
    let mut lx = Lx::new();
    lx.resize(12, 20);
    lx.insert_str("- hello world!\n- next");
    assert_eq!(lx.offset_at_cell(1, 0), 8);
    assert_eq!(lx.offset_at_cell(1, 2), 8);
    assert_eq!(lx.offset_at_cell(1, 3), 9);
    assert_eq!(lx.offset_at_cell(2, 0), 15);

    lx.select_all();
    let (sel_start, sel_end) = lx.text_selection_range().expect("selection");
    assert!(!lx.selection_contains_cell(1, 0, sel_start..sel_end));
    assert!(!lx.selection_contains_cell(1, 1, sel_start..sel_end));
    assert!(lx.selection_contains_cell(1, 2, sel_start..sel_end));
    assert!(lx.selection_contains_cell(2, 0, sel_start..sel_end));

    let tok = crate::app::paste::encode_pasted_text("one\ntwo");
    let mut chip_lx = Lx::new();
    chip_lx.resize(14, 20);
    chip_lx.insert_str(&format!("- alpha beta {tok}\n- next"));
    let rows = chip_lx.visual_rows();
    assert!(rows[1].hang == 2);
    assert!(chip_lx.paste_hit_at(1, 0).is_none());
    assert!(chip_lx.paste_hit_at(1, 1).is_none());
    assert!(chip_lx.paste_hit_at(1, 2).is_some());
}

#[test]
fn plain_and_shell_modes_disable_list_hanging_indent() {
    let mut plain = Lx::plain();
    plain.resize(12, 20);
    plain.insert_str("- hello world!\n- next");
    let plain_rows = plain.visual_rows();
    assert_eq!(plain_rows.len(), 3);
    assert!(plain_rows.iter().all(|row| row.hang == 0));
    assert_eq!(
        &plain.input[plain_rows[0].start..plain_rows[0].end],
        "- hello worl"
    );
    assert_eq!(&plain.input[plain_rows[1].start..plain_rows[1].end], "d!");

    let mut shell = Lx::new();
    shell.resize(12, 20);
    shell.insert_str("!- hello world!\n- next");
    assert!(shell.shell_mode());
    let shell_rows = shell.visual_rows();
    assert_eq!(shell_rows.len(), 3);
    assert!(shell_rows.iter().all(|row| row.hang == 0));
    assert_eq!(
        &shell.input[shell_rows[0].start..shell_rows[0].end],
        "- hello worl"
    );
    assert_eq!(&shell.input[shell_rows[1].start..shell_rows[1].end], "d!");
}

#[test]
fn three_row_word_wrapped_list_navigation_and_selection_do_not_skip_middle_row() {
    let mut lx = Lx::new();
    lx.resize(16, 10);
    lx.insert_str("- alpha beta g_1234567 zeta123456789");
    let rows = lx.visual_rows();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(&lx.input[rows[0].start..rows[0].end], "- alpha beta ");
    assert_eq!(&lx.input[rows[1].start..rows[1].end], "g_1234567 ");
    assert_eq!(rows[1].hang, 2);
    assert_eq!(&lx.input[rows[2].start..rows[2].end], "zeta123456789");
    assert_eq!(rows[2].hang, 2);

    // move_down from Row 0 col 12 lands on Row 1.
    lx.cursor = 12;
    assert_eq!(lx.cursor_visual(), (0, 12));
    lx.move_down();
    assert_eq!(lx.cursor_visual().0, 1);
    assert_eq!(lx.cursor, 22);

    // move_up from Row 2 end lands on Row 1.
    lx.cursor = lx.input.len();
    assert_eq!(lx.cursor_visual(), (2, 15));
    lx.move_up();
    assert_eq!(lx.cursor_visual().0, 1);
    assert_eq!(lx.cursor, 22);

    // select_down from Row 0 col 12 lands on Row 1.
    lx.clear_text_selection();
    lx.cursor = 12;
    lx.select_down();
    assert_eq!(lx.cursor_visual().0, 1);
    assert_eq!(lx.text_selection_range(), Some((12, 22)));

    // select_up from Row 2 end lands on Row 1.
    lx.clear_text_selection();
    lx.cursor = lx.input.len();
    lx.select_up();
    assert_eq!(lx.cursor_visual().0, 1);
    assert_eq!(lx.text_selection_range(), Some((22, lx.input.len())));
}

#[test]
fn agent_state_covers_all_working_blocked_and_main_stopped_branches() {
    use crate::app::state::TaskPage;
    use crate::chat::agent::AgentRole;
    use crate::db::chat::SubagentRecord;
    use crate::detect::AgentState;
    use crate::tiling::PaneId;

    let mut lx = Lx::new();
    assert_eq!(lx.agent_state(), AgentState::Idle);

    // 1. 主会话流式运行 + 打开后台管理面板仍为 Working。
    lx.chat.status.streaming = true;
    lx.task = Some(TaskPage::default());
    assert_eq!(lx.agent_state(), AgentState::Working);
    lx.chat.status.streaming = false;
    lx.task = None;
    assert_eq!(lx.agent_state(), AgentState::Idle);

    // 2. RequestState 按会话匹配判定 busy；不同会话的后台流不污染当前会话。
    let pane = PaneId::alloc();
    lx.chat.session_id = Some("ses-active".into());
    lx.chat.request = RequestState::Streaming {
        key: RequestKey {
            pane,
            session: "ses-other".into(),
            generation: 1,
        },
        assistant_id: "a-other".into(),
    };
    assert_eq!(lx.agent_state(), AgentState::Idle);
    lx.chat.request = RequestState::Streaming {
        key: RequestKey {
            pane,
            session: "ses-active".into(),
            generation: 2,
        },
        assistant_id: "a-active".into(),
    };
    assert_eq!(lx.agent_state(), AgentState::Working);
    lx.chat.request = RequestState::Idle;

    // 3. background_tasks > 0 -> Working。
    lx.background_tasks = 2;
    assert_eq!(lx.agent_state(), AgentState::Working);
    lx.background_tasks = 0;

    // 4. btw 正在生成 / 压缩 -> Working。
    lx.btw.ensure_thread("qa-1").pending_recipients = 1;
    assert_eq!(lx.agent_state(), AgentState::Working);
    lx.btw
        .thread_mut("qa-1")
        .expect("thread")
        .pending_recipients = 0;
    assert_eq!(lx.agent_state(), AgentState::Idle);
    lx.btw
        .thread_mut("qa-1")
        .expect("thread")
        .compact
        .start("cmp-btw".into(), 10);
    assert_eq!(lx.agent_state(), AgentState::Working);
    lx.btw.thread_mut("qa-1").expect("thread").compact.finish();
    assert_eq!(lx.agent_state(), AgentState::Idle);

    // 5. detail_rewind.is_executing() -> Working。
    lx.detail_rewind.executing = Some(DetailRewindExecution {
        operation_id: "op-1".into(),
        target: DetailTarget::Btw("th-1".into()),
    });
    assert_eq!(lx.agent_state(), AgentState::Working);
    lx.detail_rewind.clear();
    assert_eq!(lx.agent_state(), AgentState::Idle);

    // 6. 运行中 subagent：main_stopped == false -> Working，main_stopped == true -> Idle。
    lx.agents
        .runs
        .push(SubagentRun::from_record(&SubagentRecord {
            agent_id: "sub-1".into(),
            nickname: None,
            agent_path: "/root/sub".into(),
            child_session_id: "child-1".into(),
            parent_session_id: "ses-active".into(),
            spawn_message_id: None,
            role: AgentRole::Explorer,
            model_provider: "p".into(),
            model_id: "m".into(),
            model_variant: None,
            status: "running".into(),
            title: "scan".into(),
            created_at_ms: 1,
            completed_at_ms: None,
            report_json: None,
            report_delivered: false,
        }));
    assert_eq!(lx.agent_state(), AgentState::Working);
    lx.chat.main_stopped = true;
    assert_eq!(lx.agent_state(), AgentState::Idle);
    lx.chat.main_stopped = false;
    lx.agents.runs[0].status = "completed".into();
    assert_eq!(lx.agent_state(), AgentState::Idle);

    // 7. chat.status.blocked_subagents > 0 -> Blocked，且优先级高于 Working。
    lx.background_tasks = 1;
    lx.chat.status.blocked_subagents = 1;
    assert_eq!(lx.agent_state(), AgentState::Blocked);
}

#[test]
fn agent_state_tracks_web_report_detail_compact_hooks_external_and_remote_streams() {
    use crate::chat::agent::AgentRole;
    use crate::chat::hooks::{
        HookExecutionMode, HookHandlerType, HookRunStatus, HookRunSummary, HookScope,
    };
    use crate::chat::hybrid::ExternalAgentStatus;
    use crate::config::hooks::{HookEventName, HookSource};
    use crate::db::chat::SubagentRecord;
    use crate::detect::AgentState;
    use crate::tiling::PaneId;

    let mut lx = Lx::new();
    let pane = PaneId::alloc();
    assert_eq!(lx.agent_state(), AgentState::Idle);

    // 1. AI Web `/report` 生成中 -> Working。
    lx.web_report = Some(WebReportRunning {
        operation_id: "wr-1".into(),
        source_session_id: Some("ai-web-ds-1".into()),
        source_workspace: 0,
        site: AiWebSite::Deepseek,
        target_entry: LxEntry::Native,
        started_at_ms: 100,
        elapsed_ms: Some(0),
    });
    assert_eq!(lx.agent_state(), AgentState::Working);
    lx.web_report = None;
    assert_eq!(lx.agent_state(), AgentState::Idle);

    // 2. 空闲子 Agent 详情页手动 `/compact` -> Working（`any_detail_compacting()`）。
    let mut sub = SubagentRun::from_record(&SubagentRecord {
        agent_id: "sub-cmp".into(),
        nickname: None,
        agent_path: "/root/sub-cmp".into(),
        child_session_id: "child-cmp".into(),
        parent_session_id: "ses-parent".into(),
        spawn_message_id: None,
        role: AgentRole::Explorer,
        model_provider: "p".into(),
        model_id: "m".into(),
        model_variant: None,
        status: "completed".into(),
        title: "done".into(),
        created_at_ms: 1,
        completed_at_ms: Some(2),
        report_json: None,
        report_delivered: true,
    });
    sub.compact.start("cmp-sub".into(), 50);
    lx.agents.runs.push(sub);
    assert_eq!(lx.agent_state(), AgentState::Working);
    lx.agents.runs[0].compact.finish();
    assert_eq!(lx.agent_state(), AgentState::Idle);

    // 3. 同步 Hook：`PendingReveal` (< 300ms) 仍为 Idle；跨过 300ms 显露后变为 Working，完成后回 Idle。
    let hook_summary = HookRunSummary {
        run_id: "hk-1".into(),
        event_name: HookEventName::PreToolUse,
        handler_type: HookHandlerType::Command,
        execution_mode: HookExecutionMode::Sync,
        scope: HookScope::Turn,
        source: HookSource::Repo,
        source_label: "repo".into(),
        display_order: 1,
        status: HookRunStatus::Completed,
        status_message: None,
        duration_ms: 0,
        entries: Vec::new(),
        target_summary: None,
        trigger_detail: None,
        tool_call_id: None,
    };
    assert!(lx.hooks.start_run(&hook_summary, 0));
    assert!(!lx.hooks.has_visible_live_runs());
    assert_eq!(lx.agent_state(), AgentState::Idle);
    assert!(lx.hooks.tick(HOOK_REVEAL_DELAY_MS));
    assert!(lx.hooks.has_visible_live_runs());
    assert_eq!(lx.agent_state(), AgentState::Working);
    assert!(lx.hooks.complete_run(&hook_summary, 400));
    assert_eq!(lx.agent_state(), AgentState::Idle);

    // 4. 外部 ACP Agent 运行中 -> Working，回到 Idle 后 -> Idle。
    lx.external_agents.runs.push(ExternalAgentRunView {
        agent_id: "ext-1".into(),
        provider: "claude".into(),
        acp_session_id: "acp-1".into(),
        title: "ext".into(),
        cwd: "/tmp/ws".into(),
        model: None,
        status: ExternalAgentStatus::Running,
        started_at_ms: 10,
        last_active_at_ms: None,
        completed_at_ms: None,
        live_activity: None,
        last_report: None,
        error_message: None,
        chat: external_chat("ext-1", &[], ExternalAgentStatus::Running),
        available_models: Vec::new(),
        waiting_interaction: None,
        wait_pending_delivery: true,
    });
    assert_eq!(lx.agent_state(), AgentState::Working);
    lx.external_agents.runs[0].status = ExternalAgentStatus::Idle;
    assert_eq!(lx.agent_state(), AgentState::Idle);

    // 5. AiWeb 流式对话 -> Working，结束后回 Idle。
    lx.entry = LxEntry::AiWeb;
    lx.chat.session_id = Some("ai-web-ds-42".into());
    lx.chat.request = RequestState::Streaming {
        key: RequestKey {
            pane,
            session: "ai-web-ds-42".into(),
            generation: 1,
        },
        assistant_id: "ai-web-ds-42-a-1".into(),
    };
    lx.sync_ai_web_status();
    assert_eq!(lx.agent_state(), AgentState::Working);
    lx.chat.request = RequestState::Idle;
    lx.sync_ai_web_status();
    assert_eq!(lx.agent_state(), AgentState::Idle);

    // 6. Automation (OpenClaw) 提交/流式/状态流期间 -> Working，终态回 Idle。
    lx.entry = LxEntry::Automation;
    lx.chat.session_id = Some("openclaw:local:agent:main:main".into());
    lx.chat.request = RequestState::Committing {
        generation: 2,
        draft: "run check".into(),
        record_history: true,
    };
    assert_eq!(lx.agent_state(), AgentState::Working);
    lx.chat.request = RequestState::Streaming {
        key: RequestKey {
            pane,
            session: "openclaw:local:agent:main:main".into(),
            generation: 2,
        },
        assistant_id: "oc-a-2".into(),
    };
    lx.chat.status.streaming = true;
    assert_eq!(lx.agent_state(), AgentState::Working);
    lx.chat.request = RequestState::Idle;
    assert_eq!(lx.agent_state(), AgentState::Working);
    lx.chat.status.streaming = false;
    assert_eq!(lx.agent_state(), AgentState::Idle);
}
