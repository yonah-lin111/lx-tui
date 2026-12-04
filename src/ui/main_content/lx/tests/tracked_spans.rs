//! `TrackedSpans` 在 `Lx` 编辑器与渲染层集成的回归测试：
//! - 含空格 `@` 提及（单行与软折行跨行）全段高亮
//! - `@` 后粘贴路径合并（`paste_path_after_at`）全段高亮
//! - `PasteAction::Path` 与 `paste_path_like` 裸路径全段高亮
//! - 尾随空格一键整块退格、Undo/Redo 还原高亮、Shell 模式不高亮、代码保护区优先与括号转义

use std::path::PathBuf;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};

use super::*;
use crate::app::markdown::{ReferKind, TrackedSpanKind};
use crate::app::paste::{PasteAction, PasteCandidate, PasteCandidateKind};
use crate::app::state::lx::ExternalMentionCandidate;
use crate::app::state::lx::mention::format_external_insert;
use crate::chat::hybrid::ExternalAgentCatalogEntry;

/// 收集输入区全部视觉行的 `(char, fg, modifier)`，跳过占位 continuation 格。
fn input_cells_by_row(
    buf: &Buffer,
    input_rect: Rect,
    rows: usize,
) -> Vec<Vec<(char, Color, Modifier)>> {
    let content_x = input_rect.x + INPUT_PREFIX;
    let content_w = input_rect
        .width
        .saturating_sub(INPUT_PREFIX)
        .saturating_sub(INPUT_SCROLLBAR);
    (0..rows)
        .map(|r| {
            let y = input_rect.y + 1 + r as u16;
            (0..content_w)
                .map(|dx| {
                    let cell = &buf[(content_x + dx, y)];
                    let ch = cell.symbol().chars().next().unwrap_or(' ');
                    (ch, cell.fg, cell.modifier)
                })
                .collect()
        })
        .collect()
}

fn assert_slice_style(
    row: &[(char, Color, Modifier)],
    col_start: usize,
    expected_text: &str,
    expected_style: ratatui::style::Style,
    label: &str,
) {
    let expected_fg = expected_style.fg.unwrap_or(Color::Reset);
    let expected_underline = expected_style.add_modifier.contains(Modifier::UNDERLINED);
    for (idx, ch) in expected_text.chars().enumerate() {
        let (cell_ch, cell_fg, cell_mod) = row[col_start + idx];
        assert_eq!(cell_ch, ch, "{label}: char mismatch at offset {idx}");
        assert_eq!(
            cell_fg, expected_fg,
            "{label}: fg mismatch at offset {idx} (`{ch}`)"
        );
        assert_eq!(
            cell_mod.contains(Modifier::UNDERLINED),
            expected_underline,
            "{label}: underline mismatch at offset {idx} (`{ch}`)"
        );
    }
}

#[test]
fn mention_with_spaces_highlights_full_span_across_wrapped_rows() {
    let win_path = r"CLenovo\Desktop\eol config";
    let mut lx = mention_lx(vec![MentionEntry {
        path: win_path.into(),
        is_directory: false,
    }]);
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, r"@CLenovo\Desktop\eol config ");
    assert_eq!(lx.tracked_spans().as_slice().len(), 1);
    assert_eq!(
        lx.tracked_spans().as_slice()[0].kind,
        TrackedSpanKind::FileMention
    );

    // 窄宽度迫使 `config ` 软折行到第二视觉行：两行上的路径字符都必须保持黄下划线。
    let area = Rect::new(0, 0, 30, 14);
    let width = area.width - 2 * MARGIN - INPUT_PREFIX - INPUT_SCROLLBAR;
    lx.resize(width, 10);
    lx.insert_str("ok");

    let input_rect = layout(area, &lx).input.expect("input rect");
    let vis_rows = lx.visual_rows();
    assert!(
        vis_rows.len() >= 2,
        "expected wrapped rows, got {vis_rows:?}"
    );

    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let rows = input_cells_by_row(&buf, input_rect, vis_rows.len());

    let proj = lx.projection();
    let mention_style = crate::ui::style::markdown_file_mention();
    let row0_text = &proj.text()[vis_rows[0].start..vis_rows[0].end];
    let row1_text = &proj.text()[vis_rows[1].start..vis_rows[1].end];
    assert!(
        row0_text.starts_with(r"@CLenovo\Desktop\eol"),
        "{row0_text:?}"
    );
    assert!(
        row1_text.contains("config"),
        "expected wrapped second row to contain `config`: row0={row0_text:?}, row1={row1_text:?}"
    );

    assert_slice_style(
        &rows[0],
        0,
        row0_text.trim_end(),
        mention_style,
        "wrapped row 0",
    );
    let config_end_in_row1 = row1_text.find(" ok").expect("trailing ` ok` in row 1");
    assert_slice_style(
        &rows[1],
        0,
        &row1_text[..config_end_in_row1],
        mention_style,
        "wrapped row 1 mention tail",
    );
    // 尾部正文 `" ok"` 不带提及高亮。
    assert_slice_style(
        &rows[1],
        config_end_in_row1,
        " ok",
        crate::ui::style::text(),
        "plain suffix after mention",
    );
}

#[test]
fn mention_docs_with_spaces_highlights_entire_span() {
    let mut lx = mention_lx(vec![MentionEntry {
        path: "docs/my file.md".into(),
        is_directory: false,
    }]);
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@docs/my file.md ");

    let area = Rect::new(0, 0, 50, 12);
    let input_rect = layout(area, &lx).input.expect("input rect");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let rows = input_cells_by_row(&buf, input_rect, 1);
    assert_slice_style(
        &rows[0],
        0,
        "@docs/my file.md",
        crate::ui::style::markdown_file_mention(),
        "docs/my file.md full mention",
    );
    assert_slice_style(
        &rows[0],
        "@docs/my file.md".len(),
        " ",
        crate::ui::style::text(),
        "trailing space",
    );
}

#[test]
fn paste_path_after_at_merges_and_highlights_windows_path_with_spaces() {
    let mut lx = Lx::new();
    lx.insert_str("see @");
    let win_path = r"C:\Users\Lenovo\Desktop\eol config";
    assert!(lx.paste_path_after_at(&[win_path.into()]));
    assert_eq!(lx.input, format!("see @{win_path} "));
    assert_eq!(lx.cursor, lx.input.len());
    assert_eq!(lx.tracked_spans().as_slice().len(), 1);
    assert_eq!(
        lx.tracked_spans().as_slice()[0].kind,
        TrackedSpanKind::FileMention
    );

    let area = Rect::new(0, 0, 60, 12);
    let input_rect = layout(area, &lx).input.expect("input rect");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let rows = input_cells_by_row(&buf, input_rect, 1);

    assert_slice_style(&rows[0], 0, "see ", crate::ui::style::text(), "prefix");
    assert_slice_style(
        &rows[0],
        4,
        &format!("@{win_path}"),
        crate::ui::style::markdown_file_mention(),
        "merged windows path mention",
    );
    assert_slice_style(
        &rows[0],
        4 + 1 + win_path.len(),
        " ",
        crate::ui::style::text(),
        "trailing space",
    );

    // 多个路径与边界保护检查。
    let mut multi = Lx::new();
    multi.insert_char('@');
    assert!(multi.paste_path_after_at(&[r"C:\a b.txt".into(), "/opt/my app/c.conf".into()]));
    assert_eq!(multi.input, r"@C:\a b.txt @/opt/my app/c.conf ");
    assert_eq!(multi.tracked_spans().as_slice().len(), 2);

    // 无效边界（非 `@` 后、存在选区、Shell 模式）必须拒绝。
    let mut non_boundary = Lx::new();
    non_boundary.insert_str("foo@");
    assert!(!non_boundary.paste_path_after_at(&[win_path.into()]));

    let mut with_sel = Lx::new();
    with_sel.insert_char('@');
    with_sel.select_all();
    assert!(!with_sel.paste_path_after_at(&[win_path.into()]));
}

#[test]
fn paste_action_path_and_paste_path_like_highlight_entire_path() {
    // 1. `PasteAction::Path`：占位路径确认保留纯路径并保持高亮。
    let mut lx = Lx::new();
    lx.insert_str("open");
    assert!(lx.paste_open(vec![PasteCandidate::external(
        PathBuf::from("/tmp/my workspace/eol config"),
        PasteCandidateKind::Folder,
    )]));
    assert!(lx.paste_confirm(PasteAction::Path));
    assert_eq!(lx.input, "open /tmp/my workspace/eol config ");

    let area = Rect::new(0, 0, 60, 12);
    let input_rect = layout(area, &lx).input.expect("input rect");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let rows = input_cells_by_row(&buf, input_rect, 1);
    assert_slice_style(
        &rows[0],
        0,
        "open ",
        crate::ui::style::text(),
        "open prefix",
    );
    assert_slice_style(
        &rows[0],
        5,
        "/tmp/my workspace/eol config",
        crate::ui::style::markdown_file_mention(),
        "PasteAction::Path full span",
    );

    // 2. `PasteAction::Reference` 改写为 `@[refer-folder](...)` 并切换为文件夹引用高亮。
    let mut ref_lx = Lx::new();
    assert!(ref_lx.paste_open(vec![PasteCandidate::external(
        PathBuf::from("/tmp/my (dir)"),
        PasteCandidateKind::Folder,
    )]));
    assert!(ref_lx.paste_confirm(PasteAction::Reference));
    assert_eq!(ref_lx.input, r"@[refer-folder](/tmp/my \(dir\)) ");
    let ref_rect = layout(area, &ref_lx).input.expect("ref input rect");
    let mut ref_buf = Buffer::empty(area);
    let _ = render(
        area,
        &mut ref_buf,
        &ref_lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let ref_rows = input_cells_by_row(&ref_buf, ref_rect, 1);
    assert_slice_style(
        &ref_rows[0],
        0,
        r"@[refer-folder](/tmp/my \(dir\))",
        crate::ui::style::markdown_refer_folder(),
        "PasteAction::Reference escaped folder span",
    );

    // 3. `paste_path_like`：替换选区并高亮跨平台路径。
    let mut like_lx = Lx::new();
    like_lx.insert_str("check OLD");
    like_lx.begin_text_selection(0, 6);
    like_lx.drag_text_selection(0, 9);
    let remote_win = r"C:\Users\Lenovo\Desktop\eol config";
    assert!(like_lx.paste_path_like(&[remote_win.into()]));
    assert_eq!(like_lx.input, format!("check {remote_win} "));

    let like_rect = layout(area, &like_lx).input.expect("like input rect");
    let mut like_buf = Buffer::empty(area);
    let _ = render(
        area,
        &mut like_buf,
        &like_lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let like_rows = input_cells_by_row(&like_buf, like_rect, 1);
    assert_slice_style(
        &like_rows[0],
        0,
        "check ",
        crate::ui::style::text(),
        "check prefix",
    );
    assert_slice_style(
        &like_rows[0],
        6,
        remote_win,
        crate::ui::style::markdown_file_mention(),
        "paste_path_like full path",
    );
}

#[test]
fn trailing_space_backspace_undo_redo_and_shell_mode_behavior() {
    let area = Rect::new(0, 0, 60, 12);
    let mut lx = Lx::new();
    lx.insert_str("see @");
    let win_path = r"C:\Users\Lenovo\Desktop\eol config";
    assert!(lx.paste_path_after_at(&[win_path.into()]));
    let full = format!("see @{win_path} ");
    assert_eq!(lx.input, full);

    // 1. 光标在尾随空格后按 Backspace：一次性整块删掉 `@... `（含中间空格与尾随空格）。
    lx.backspace();
    assert_eq!(
        lx.input, "see ",
        "trailing-space backspace must delete entire span"
    );
    assert!(lx.tracked_spans().is_empty());

    // 2. Undo 恢复原文与高亮区间，渲染必须重新高亮整段路径。
    lx.undo();
    assert_eq!(lx.input, full);
    assert_eq!(lx.tracked_spans().as_slice().len(), 1);
    let input_rect = layout(area, &lx).input.expect("input rect");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let rows = input_cells_by_row(&buf, input_rect, 1);
    assert_slice_style(
        &rows[0],
        4,
        &format!("@{win_path}"),
        crate::ui::style::markdown_file_mention(),
        "undo restores tracked span highlight",
    );

    // 3. Redo 再次整块删除。
    lx.redo();
    assert_eq!(lx.input, "see ");
    assert!(lx.tracked_spans().is_empty());

    // 4. Undo 回来后进入 Shell 模式（行首插入 `!`）：Shell 模式拒绝新粘贴路径且不高亮已有区间；
    //    退格退出 Shell 模式后高亮立即恢复。
    lx.undo();
    lx.doc_start();
    lx.insert_char('!');
    assert!(lx.shell_mode());
    assert!(!lx.paste_path_like(&["/opt/my app/a.conf".into()]));
    assert!(!lx.paste_path_after_at(&["/opt/my app/a.conf".into()]));

    let shell_rect = layout(area, &lx).input.expect("shell input rect");
    let mut shell_buf = Buffer::empty(area);
    let _ = render(
        area,
        &mut shell_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let shell_rows = input_cells_by_row(&shell_buf, shell_rect, 1);
    assert_slice_style(
        &shell_rows[0],
        4,
        &format!("@{win_path}"),
        crate::ui::style::text(),
        "shell mode must not highlight tracked spans",
    );

    // 光标在首部按 Backspace 退出 Shell 模式，高亮立刻恢复。
    lx.backspace();
    assert!(!lx.shell_mode());
    let restored_rect = layout(area, &lx).input.expect("restored rect");
    let mut restored_buf = Buffer::empty(area);
    let _ = render(
        area,
        &mut restored_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let restored_rows = input_cells_by_row(&restored_buf, restored_rect, 1);
    assert_slice_style(
        &restored_rows[0],
        4,
        &format!("@{win_path}"),
        crate::ui::style::markdown_file_mention(),
        "exiting shell mode restores tracked span highlight",
    );
}

#[test]
fn inline_code_overrides_tracked_span_and_external_parens_are_escaped() {
    let area = Rect::new(0, 0, 60, 12);
    let mut lx = Lx::new();
    assert!(lx.paste_path_like(&["/opt/my app/a.conf".into()]));
    // 用反引号包裹已追踪路径：行内代码保护区优先级必须高于追踪区间。
    lx.doc_start();
    lx.insert_char('`');
    lx.cursor = lx.input.len() - 1;
    lx.insert_char('`');
    assert_eq!(lx.input, "`/opt/my app/a.conf` ");

    let input_rect = layout(area, &lx).input.expect("input rect");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let rows = input_cells_by_row(&buf, input_rect, 1);
    assert_slice_style(
        &rows[0],
        1,
        "/opt/my app/a.conf",
        crate::ui::style::markdown_inline_code(),
        "inline code overrides tracked span",
    );

    // `format_external_insert` 对括号与反斜杠进行转义，避免提前闭合 `@[refer-external]`。
    let cand = ExternalMentionCandidate::Catalog(ExternalAgentCatalogEntry {
        id: "open(v2)".into(),
        display_name: "OpenV2".into(),
        description: "Test".into(),
        installed: true,
        cli_installed: true,
        requires_adapter: false,
        command: Some("opencode".into()),
        binary_path: None,
        default_model: Some("org/model(beta)".into()),
        has_configured_default: true,
        available_models: Vec::new(),
        model_variants: std::collections::BTreeMap::new(),
    });
    let inserted = format_external_insert(&cand).expect("external insert");
    assert_eq!(
        inserted,
        r"@[refer-external](open\(v2\):org/model\(beta\)) "
    );
    let parsed = crate::app::markdown::reference_at(&inserted, 0).expect("parsed reference");
    assert_eq!(parsed.kind, ReferKind::External);
    assert_eq!(parsed.path, "open(v2):org/model(beta)");
    assert_eq!(parsed.range.end, inserted.len() - 1);
}

#[test]
fn refer_confirm_and_paste_cancel_keep_tracked_spans_in_sync() {
    let mut lx = mention_lx(vec![MentionEntry {
        path: "docs/readme.md".into(),
        is_directory: false,
    }]);
    assert!(lx.mention_confirm());
    assert_eq!(lx.input, "@docs/readme.md ");
    assert_eq!(lx.tracked_spans().as_slice().len(), 1);

    // 用快捷字母面板再次插入 `@docs/readme.md `（`insert_char` 触发，而非压制面板的 `insert_str`）。
    for ch in "read".chars() {
        lx.insert_char(ch);
    }
    assert!(lx.refer_panel().is_some());
    assert!(lx.refer_confirm());
    assert_eq!(lx.input, "@docs/readme.md @docs/readme.md ");
    assert_eq!(lx.tracked_spans().as_slice().len(), 2);

    // 打开 paste_open 后取消：必须连同新 span 回滚，保留前两条 span。
    assert!(lx.paste_open(vec![PasteCandidate::external(
        PathBuf::from("/tmp/dir"),
        PasteCandidateKind::Folder,
    )]));
    assert_eq!(lx.tracked_spans().as_slice().len(), 3);
    assert!(lx.paste_cancel());
    assert_eq!(lx.input, "@docs/readme.md @docs/readme.md ");
    assert_eq!(lx.tracked_spans().as_slice().len(), 2);

    // clear 与 replace_input 清空 spans。
    lx.clear();
    assert!(lx.tracked_spans().is_empty());
    lx.undo();
    assert_eq!(lx.tracked_spans().as_slice().len(), 2);
    lx.replace_input("fresh");
    assert!(lx.tracked_spans().is_empty());

    // paste_open 必须替换当前选中文字，而非在光标旁残留原选区文本。
    lx.replace_input("see OLD end");
    lx.begin_text_selection(0, 4);
    lx.drag_text_selection(0, 7);
    assert!(lx.paste_open(vec![PasteCandidate::external(
        PathBuf::from("/tmp/my dir"),
        PasteCandidateKind::Folder,
    )]));
    assert_eq!(lx.input, "see /tmp/my dir  end");
    let spans = lx.tracked_spans().as_slice();
    assert_eq!(spans.len(), 1);
    assert_eq!(&lx.input[spans[0].range.clone()], "/tmp/my dir");
}
