//! 用户消息正文五行折叠与引用树渲染测试。

use super::*;
use crate::db::chat::{MessageAttachmentKind, MessageAttachmentMeta};
use crate::ui::main_content::lx::history::paint::UserRefLine;

fn user_msg_with_text(id: &str, content: &str) -> ChatMessageView {
    ChatMessageView {
        sequence: 0,
        id: id.into(),
        kind: "chat".into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index: 0,
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: content.into(),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            },
        }],
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    }
}

#[test]
fn user_message_5_lines_or_less_not_folded() {
    let msg = user_msg_with_text("u1", "line 1\nline 2\nline 3\nline 4\nline 5");
    let lx = lx_with(vec![msg]);
    let mut cache = cache();
    let snap = cache.snapshot(80, &lx);

    assert_eq!(snap.entries[0].blocks[0].rows, 5);
    assert!(
        !snap
            .cards
            .iter()
            .any(|c| matches!(c.kind, CardKind::UserMessage { .. }))
    );
}

#[test]
fn user_message_6_lines_folded_to_5_plus_more_lines_hint() {
    let msg = user_msg_with_text("u1", "1\n2\n3\n4\n5\n6");
    let lx = lx_with(vec![msg]);
    let mut cache = cache();
    let snap = cache.snapshot(80, &lx);

    // 默认折叠态：5 行正文 + 1 行 more lines
    assert_eq!(snap.entries[0].blocks[0].rows, 6);
    let card = snap
        .cards
        .iter()
        .find(|c| matches!(c.kind, CardKind::UserMessage { .. }))
        .expect("more lines card exists");
    assert_eq!(card.card_start, 5);
    assert_eq!(card.card_rows, 1);
    assert_eq!(
        card.kind,
        CardKind::UserMessage {
            message_id: "u1".into(),
            expanded: false
        }
    );
}

#[test]
fn user_message_expands_to_all_lines_plus_less_lines_hint() {
    let msg = user_msg_with_text("u1", "1\n2\n3\n4\n5\n6\n7");
    let mut lx = lx_with(vec![msg]);
    lx.chat.expanded_user_messages.insert("u1".into());

    let mut cache = cache();
    let snap = cache.snapshot(80, &lx);

    // 展开态：7 行正文 + 1 行 less lines
    assert_eq!(snap.entries[0].blocks[0].rows, 8);
    let card = snap
        .cards
        .iter()
        .find(|c| matches!(c.kind, CardKind::UserMessage { .. }))
        .expect("less lines card exists");
    assert_eq!(card.card_start, 7);
    assert_eq!(card.card_rows, 1);
    assert_eq!(
        card.kind,
        CardKind::UserMessage {
            message_id: "u1".into(),
            expanded: true
        }
    );

    // 切换折叠
    lx.chat.toggle_user_message_expanded("u1");
    let snap_collapsed = cache.snapshot(80, &lx);
    assert_eq!(snap_collapsed.entries[0].blocks[0].rows, 6);
}

#[test]
fn user_message_renders_reference_tree_without_user_background() {
    let mut msg = user_msg_with_text("u1", "Check these files:");
    msg.attachments = vec![
        MessageAttachmentMeta {
            id: "att-1".into(),
            position: 0,
            kind: MessageAttachmentKind::File,
            label: "src/main.rs".into(),
            marker_start: None,
            marker_end: None,
            source_path: Some("src/main.rs".into()),
            mime: None,
            width: None,
            height: None,
        },
        MessageAttachmentMeta {
            id: "att-2".into(),
            position: 1,
            kind: MessageAttachmentKind::Folder,
            label: "src/ui/".into(),
            marker_start: None,
            marker_end: None,
            source_path: Some("src/ui".into()),
            mime: None,
            width: None,
            height: None,
        },
        MessageAttachmentMeta {
            id: "att-3".into(),
            position: 2,
            kind: MessageAttachmentKind::Image,
            label: "error.png".into(),
            marker_start: None,
            marker_end: None,
            source_path: Some("error.png".into()),
            mime: Some("image/png".into()),
            width: Some(100),
            height: Some(50),
        },
    ];

    let lx = lx_with(vec![msg]);
    let mut cache = cache();
    let snap = cache.snapshot(60, &lx);

    // 1 行正文 + 3 行引用 = 4 行
    assert_eq!(snap.entries[0].blocks[0].rows, 4);
    // 引用行不产生 CardRegion
    assert!(snap.cards.is_empty());

    let area = Rect::new(0, 0, 60, 6);
    let mut grid = Grid::new(area);
    let _ = render(&mut grid, area, &lx, 0, &mut cache);

    // 行 0 是正文：铺设 chat_user_bg
    let cell_line0 = grid.cell(0, 0);
    assert_eq!(cell_line0.style.bg, style::chat_user_bg().bg);

    let body_fg = style::md_read_body().fg;

    // 行 1 是非末项引用：`  ├─ @File: src/main.rs`（仅 `@File` 高亮，连接符 chat_notice_connector，`: src/main.rs` Crisp Slate 正文色）
    let cell_conn1 = grid.cell(2, 1);
    assert_eq!(cell_conn1.ch, '├');
    assert_eq!(cell_conn1.style, style::chat_notice_connector());
    assert_eq!(cell_conn1.style.bg, None); // 无用户背景！
    assert_eq!(grid.cell(5, 1).ch, '@');
    assert_eq!(grid.cell(5, 1).style.fg, Some(Color::LightGreen));
    assert_eq!(grid.cell(10, 1).ch, ':');
    assert_eq!(grid.cell(10, 1).style.fg, body_fg);
    let label1_cell = grid.cell(12, 1);
    assert_eq!(label1_cell.ch, 's');
    assert_eq!(label1_cell.style.fg, body_fg);

    // 行 2 是文件夹引用：`  ├─ @Folder: src/ui/`（仅 `@Folder` 高亮橙色，内容 Crisp Slate 正文色）
    assert_eq!(grid.cell(2, 2).ch, '├');
    assert_eq!(grid.cell(5, 2).ch, '@');
    assert_eq!(grid.cell(5, 2).style.fg, Some(Color::Indexed(208)));
    assert_eq!(grid.cell(12, 2).ch, ':');
    assert_eq!(grid.cell(12, 2).style.fg, body_fg);
    let label2_cell = grid.cell(14, 2);
    assert_eq!(label2_cell.ch, 's');
    assert_eq!(label2_cell.style.fg, body_fg);

    // 行 3 是末项粘贴图片引用：`  └─ Image: error.png`（仅 `Image` 高亮亮品红，连接符 chat_notice_connector，内容 Crisp Slate 正文色）
    let cell_conn3 = grid.cell(2, 3);
    assert_eq!(cell_conn3.ch, '└');
    assert_eq!(cell_conn3.style, style::chat_notice_connector());
    assert_eq!(cell_conn3.style.bg, None); // 无用户背景！
    assert_eq!(grid.cell(5, 3).ch, 'I');
    assert_eq!(grid.cell(5, 3).style.fg, Some(Color::LightMagenta));
    assert_eq!(grid.cell(10, 3).ch, ':');
    assert_eq!(grid.cell(10, 3).style.fg, body_fg);
    let label3_cell = grid.cell(12, 3);
    assert_eq!(label3_cell.ch, 'e');
    assert_eq!(label3_cell.style.fg, body_fg);
}

#[test]
fn user_message_dedupes_repeated_reference_tree_rows() {
    let raw = "@Cargo.toml 这个说什么\n\n@Cargo.toml 有什么功能";
    let mut msg = user_msg_with_text("u1", raw);
    msg.attachments = vec![
        MessageAttachmentMeta {
            id: "att-1".into(),
            position: 0,
            kind: MessageAttachmentKind::File,
            label: "Cargo.toml".into(),
            marker_start: Some(0),
            marker_end: Some(12),
            source_path: Some("Cargo.toml".into()),
            mime: None,
            width: None,
            height: None,
        },
        MessageAttachmentMeta {
            id: "att-2".into(),
            position: 1,
            kind: MessageAttachmentKind::File,
            label: "Cargo.toml".into(),
            marker_start: Some(29),
            marker_end: Some(41),
            source_path: Some("Cargo.toml".into()),
            mime: None,
            width: None,
            height: None,
        },
    ];

    let lx = lx_with(vec![msg]);
    let mut cache = cache();
    let snap = cache.snapshot(60, &lx);

    // 历史消息里已存的重复行在展示时收敛：正文 3 行（含空行）+ 附件 1 行。
    assert_eq!(snap.entries[0].blocks[0].rows, 4);
}

#[test]
fn user_ref_line_dedupes_text_refs_but_keeps_draft_and_distinct_images() {
    let atts = vec![
        MessageAttachmentMeta {
            id: "a1".into(),
            position: 0,
            kind: MessageAttachmentKind::File,
            label: "src.rs".into(),
            marker_start: Some(0),
            marker_end: Some(7),
            source_path: Some("src.rs".into()),
            mime: None,
            width: None,
            height: None,
        },
        // 同一目标的另一种写法：展示层收敛。
        MessageAttachmentMeta {
            id: "a2".into(),
            position: 1,
            kind: MessageAttachmentKind::File,
            label: "src.rs".into(),
            marker_start: Some(20),
            marker_end: Some(36),
            source_path: Some("src.rs".into()),
            mime: None,
            width: None,
            height: None,
        },
        // 草稿图片：即使归档路径与文本引用相同，也必须独立成行。
        MessageAttachmentMeta {
            id: "a3".into(),
            position: 2,
            kind: MessageAttachmentKind::Image,
            label: "shot.png".into(),
            marker_start: None,
            marker_end: None,
            source_path: Some("managed/hash-shot.png".into()),
            mime: Some("image/png".into()),
            width: Some(1),
            height: Some(1),
        },
        MessageAttachmentMeta {
            id: "a4".into(),
            position: 3,
            kind: MessageAttachmentKind::Image,
            label: "shot.png".into(),
            marker_start: Some(40),
            marker_end: Some(49),
            source_path: Some("managed/hash-shot.png".into()),
            mime: Some("image/png".into()),
            width: Some(1),
            height: Some(1),
        },
        // 不同原图但内容与文件名相同：归档路径会被折叠，展示仍按 label 区分。
        MessageAttachmentMeta {
            id: "a5".into(),
            position: 4,
            kind: MessageAttachmentKind::Image,
            label: "other/shot.png".into(),
            marker_start: Some(60),
            marker_end: Some(76),
            source_path: Some("managed/hash-shot.png".into()),
            mime: Some("image/png".into()),
            width: Some(1),
            height: Some(1),
        },
    ];

    let lines = UserRefLine::from_attachments(&atts);
    let labels: Vec<&str> = lines.iter().map(|line| line.label.as_str()).collect();
    assert_eq!(
        labels,
        vec!["src.rs", "shot.png", "shot.png", "other/shot.png"]
    );
}

#[test]
fn user_ref_line_renders_legacy_token_label_as_path() {
    let atts = vec![MessageAttachmentMeta {
        id: "a1".into(),
        position: 0,
        kind: MessageAttachmentKind::File,
        label: "@[ref-content]/lx/refer.rs".into(),
        marker_start: Some(0),
        marker_end: Some(30),
        source_path: Some("lx/refer.rs".into()),
        mime: None,
        width: None,
        height: None,
    }];
    let lines = UserRefLine::from_attachments(&atts);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].label, "lx/refer.rs", "不向用户暴露旧内部标记");
}

#[test]
fn user_message_folded_paste_chip_renders_and_toggles_independently() {
    let tok =
        crate::app::paste::encode_pasted_text("alpha\nbeta\ngamma\ndelta\nepsilon\nzeta\neta");
    let paste_id = crate::app::paste::folded_tokens(&tok)[0].id;
    let msg = user_msg_with_text("u-paste", &tok);
    let mut lx = lx_with(vec![msg]);
    let mut cache = cache();

    // 1. Collapsed state: 1 row (`[Pasted 7 lines: alpha]`), registers `CardKind::UserPaste`.
    let snap = cache.snapshot(60, &lx);
    assert_eq!(snap.entries[0].blocks[0].rows, 1);
    let card = snap
        .cards
        .iter()
        .find(|c| matches!(c.kind, CardKind::UserPaste { .. }))
        .expect("UserPaste card region");
    assert_eq!(
        card.kind,
        CardKind::UserPaste {
            message_id: "u-paste".into(),
            paste_id,
            occurrence: 0,
            expanded: false,
        }
    );

    let area = Rect::new(0, 0, 60, 10);
    let mut grid = Grid::new(area);
    let _ = render(&mut grid, area, &lx, 0, &mut cache);
    // Column 2 (after `> `) starts `[Pasted 7 lines: alpha]` with Yellow BOLD on Indexed(236).
    let chip_cell = grid.cell(2, 0);
    assert_eq!(chip_cell.ch, '[');
    assert_eq!(chip_cell.style.fg, Some(Color::Yellow));
    assert_eq!(chip_cell.style.bg, Some(Color::Indexed(236)));
    assert!(
        chip_cell
            .style
            .add_modifier
            .contains(ratatui::style::Modifier::BOLD)
    );

    // 2. Toggle paste chip to expanded: shows all 7 lines (not cut off by 5-line rule).
    assert!(lx.chat.toggle_user_paste("u-paste", paste_id, 0));
    let snap_exp = cache.snapshot(60, &lx);
    assert_eq!(snap_exp.entries[0].blocks[0].rows, 7);
    let card_exp = snap_exp
        .cards
        .iter()
        .find(|c| matches!(c.kind, CardKind::UserPaste { .. }))
        .expect("expanded UserPaste card region");
    assert_eq!(card_exp.card_rows, 7);
    assert_eq!(
        card_exp.kind,
        CardKind::UserPaste {
            message_id: "u-paste".into(),
            paste_id,
            occurrence: 0,
            expanded: true,
        }
    );

    let mut grid_exp = Grid::new(area);
    let _ = render(&mut grid_exp, area, &lx, 0, &mut cache);
    // Column 2 (right after `> `) starts 'a' of "alpha" on Indexed(236) background.
    assert_eq!(grid_exp.cell(2, 0).ch, 'a');
    assert_eq!(grid_exp.cell(2, 0).style.bg, Some(Color::Indexed(236)));

    // 3. Toggle again collapses back to 1 row.
    assert!(!lx.chat.toggle_user_paste("u-paste", paste_id, 0));
    let snap_col = cache.snapshot(60, &lx);
    assert_eq!(snap_col.entries[0].blocks[0].rows, 1);
}

#[test]
fn user_message_inline_paste_chips_record_exact_column_ranges_for_multiple_chips_on_same_row() {
    let tok1 = crate::app::paste::encode_pasted_kind(crate::app::paste::FoldedKind::Text, "one");
    let tok2 = crate::app::paste::encode_pasted_kind(
        crate::app::paste::FoldedKind::Code,
        "fn a()\nfn b()",
    );
    let id1 = crate::app::paste::folded_tokens(&tok1)[0].id;
    let id2 = crate::app::paste::folded_tokens(&tok2)[0].id;
    // "请看：" is 6 display columns; after USER_INDENT (2), tok1 starts at col 8.
    // tok1 label is `[Pasted text 1 line]` (20 cols) -> cols 8..28.
    // Space at col 28 -> tok2 label `[Pasted code 2 lines]` (21 cols) -> cols 29..50.
    let msg = user_msg_with_text("u-multi", &format!("请看：{tok1} {tok2} 结束"));
    let lx = lx_with(vec![msg]);
    let mut cache = cache();
    let snap = cache.snapshot(60, &lx);

    let paste_cards: Vec<_> = snap
        .cards
        .iter()
        .filter(|c| matches!(c.kind, CardKind::UserPaste { .. }))
        .collect();
    assert_eq!(paste_cards.len(), 2);
    assert_eq!(
        paste_cards[0].card_cols,
        crate::ui::main_content::lx::history::CardCols::Chip { first: 8, last: 28 }
    );
    assert_eq!(
        paste_cards[1].card_cols,
        crate::ui::main_content::lx::history::CardCols::Chip {
            first: 29,
            last: 50
        }
    );
    assert_eq!(
        paste_cards[0].kind,
        CardKind::UserPaste {
            message_id: "u-multi".into(),
            paste_id: id1,
            occurrence: 0,
            expanded: false,
        }
    );
    assert_eq!(
        paste_cards[1].kind,
        CardKind::UserPaste {
            message_id: "u-multi".into(),
            paste_id: id2,
            occurrence: 0,
            expanded: false,
        }
    );
}

#[test]
fn user_message_keeps_at_references_in_body_text_and_renders_attachment_tree_below() {
    let raw = "Please check @src/ui/main_content/lx/ and @[refer-file](src/main.rs) now";
    let mut msg = user_msg_with_text("u-at", raw);
    let first_start = raw.find("@src/ui/main_content/lx/").expect("first @");
    let first_end = first_start + "@src/ui/main_content/lx/ ".len();
    let second_start = raw.find("@[refer-file](src/main.rs)").expect("second @");
    let second_end = second_start + "@[refer-file](src/main.rs) ".len();
    msg.attachments = vec![
        MessageAttachmentMeta {
            id: "att-1".into(),
            position: 0,
            kind: MessageAttachmentKind::Folder,
            label: "src/ui/main_content/lx/".into(),
            marker_start: Some(first_start),
            marker_end: Some(first_end),
            source_path: Some("src/ui/main_content/lx".into()),
            mime: None,
            width: None,
            height: None,
        },
        MessageAttachmentMeta {
            id: "att-2".into(),
            position: 1,
            kind: MessageAttachmentKind::File,
            label: "src/main.rs".into(),
            marker_start: Some(second_start),
            marker_end: Some(second_end),
            source_path: Some("src/main.rs".into()),
            mime: None,
            width: None,
            height: None,
        },
    ];

    let lx = lx_with(vec![msg]);
    let mut cache = cache();
    let area = Rect::new(0, 0, 80, 6);
    let snap = cache.snapshot(80, &lx);

    // 1 line of full user text + 2 attachment tree lines = 3 rows
    assert_eq!(snap.entries[0].blocks[0].rows, 3);

    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);
    let row0 = row_text(&buf, area, 0);
    let row1 = row_text(&buf, area, 1);
    let row2 = row_text(&buf, area, 2);

    assert_eq!(row0, format!("> {raw}"));
    assert_eq!(row1, "  ├─ @Folder: src/ui/main_content/lx/");
    assert_eq!(row2, "  └─ @File: src/main.rs");
}

#[test]
fn user_message_renders_at_mention_tags_for_external_mcp_subagent_and_file() {
    let raw = "Use @[refer-external](opencode:gpt-5) with @[refer-mcp](codegraph) and @[refer-subagent](explorer) on @src/main.rs";
    let mut msg = user_msg_with_text("u-tags", raw);
    msg.attachments = vec![
        MessageAttachmentMeta {
            id: "att-1".into(),
            position: 0,
            kind: MessageAttachmentKind::External,
            label: "opencode:gpt-5".into(),
            marker_start: Some(4),
            marker_end: Some(38),
            source_path: None,
            mime: None,
            width: None,
            height: None,
        },
        MessageAttachmentMeta {
            id: "att-2".into(),
            position: 1,
            kind: MessageAttachmentKind::Mcp,
            label: "codegraph".into(),
            marker_start: Some(43),
            marker_end: Some(67),
            source_path: None,
            mime: None,
            width: None,
            height: None,
        },
        MessageAttachmentMeta {
            id: "att-3".into(),
            position: 2,
            kind: MessageAttachmentKind::Subagent,
            label: "explorer".into(),
            marker_start: Some(71),
            marker_end: Some(99),
            source_path: None,
            mime: None,
            width: None,
            height: None,
        },
        MessageAttachmentMeta {
            id: "att-4".into(),
            position: 3,
            kind: MessageAttachmentKind::File,
            label: "src/main.rs".into(),
            marker_start: Some(103),
            marker_end: Some(115),
            source_path: Some("src/main.rs".into()),
            mime: None,
            width: None,
            height: None,
        },
        // 重复的 @MCP 引用应被去重。
        MessageAttachmentMeta {
            id: "att-5".into(),
            position: 4,
            kind: MessageAttachmentKind::Mcp,
            label: "codegraph".into(),
            marker_start: Some(116),
            marker_end: Some(139),
            source_path: None,
            mime: None,
            width: None,
            height: None,
        },
    ];

    let lx = lx_with(vec![msg]);
    let area = Rect::new(0, 0, 130, 8);
    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);

    assert_eq!(row_text(&buf, area, 0), format!("> {raw}"));
    assert_eq!(row_text(&buf, area, 1), "  ├─ @External: opencode:gpt-5");
    assert_eq!(row_text(&buf, area, 2), "  ├─ @MCP: codegraph");
    assert_eq!(row_text(&buf, area, 3), "  ├─ @Subagents: explorer");
    assert_eq!(row_text(&buf, area, 4), "  └─ @File: src/main.rs");

    // 仅 `@<Tab>` 各自高亮分色，树形连接符用 chat_notice_connector()，冒号与后续内容用 Crisp Slate 正文色。
    let body_fg = style::md_read_body().fg.expect("md_read_body fg");
    assert_eq!(buf[(2, 1)].fg, Color::Reset);
    assert_eq!(
        buf[(2, 1)].modifier,
        style::chat_notice_connector().add_modifier
    );
    assert_eq!(buf[(5, 1)].fg, Color::Indexed(141));
    assert_eq!(buf[(14, 1)].symbol(), ":");
    assert_eq!(buf[(14, 1)].fg, body_fg);
    assert_eq!(buf[(16, 1)].fg, body_fg);

    assert_eq!(buf[(5, 2)].fg, Color::Cyan);
    assert_eq!(buf[(9, 2)].symbol(), ":");
    assert_eq!(buf[(9, 2)].fg, body_fg);
    assert_eq!(buf[(11, 2)].fg, body_fg);

    assert_eq!(buf[(5, 3)].fg, Color::LightBlue);
    assert_eq!(buf[(15, 3)].symbol(), ":");
    assert_eq!(buf[(15, 3)].fg, body_fg);
    assert_eq!(buf[(17, 3)].fg, body_fg);

    assert_eq!(buf[(2, 4)].fg, Color::Reset);
    assert_eq!(
        buf[(2, 4)].modifier,
        style::chat_notice_connector().add_modifier
    );
    assert_eq!(buf[(5, 4)].fg, Color::LightGreen);
    assert_eq!(buf[(10, 4)].symbol(), ":");
    assert_eq!(buf[(10, 4)].fg, body_fg);
    assert_eq!(buf[(12, 4)].fg, body_fg);
}

#[test]
fn user_message_with_only_at_reference_keeps_raw_at_text_instead_of_generic_placeholder() {
    let raw = "@src/main.rs ";
    let mut msg = user_msg_with_text("u-only-at", raw);
    msg.attachments = vec![MessageAttachmentMeta {
        id: "att-1".into(),
        position: 0,
        kind: MessageAttachmentKind::File,
        label: "src/main.rs".into(),
        marker_start: Some(0),
        marker_end: Some(raw.len()),
        source_path: Some("src/main.rs".into()),
        mime: None,
        width: None,
        height: None,
    }];

    let lx = lx_with(vec![msg]);
    let area = Rect::new(0, 0, 60, 4);
    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);

    assert_eq!(row_text(&buf, area, 0), "> @src/main.rs");
    assert_eq!(row_text(&buf, area, 1), "  └─ @File: src/main.rs");
}

#[test]
fn user_message_preserves_first_line_indentation_and_at_references() {
    let raw = "    fn main() {\n        check(@src/main.rs);\n    }";
    let mut msg = user_msg_with_text("u-indent", raw);
    let at_start = raw.find("@src/main.rs").expect("@src/main.rs");
    let at_end = at_start + "@src/main.rs".len();
    msg.attachments = vec![MessageAttachmentMeta {
        id: "att-1".into(),
        position: 0,
        kind: MessageAttachmentKind::File,
        label: "src/main.rs".into(),
        marker_start: Some(at_start),
        marker_end: Some(at_end),
        source_path: Some("src/main.rs".into()),
        mime: None,
        width: None,
        height: None,
    }];

    let lx = lx_with(vec![msg]);
    let area = Rect::new(0, 0, 60, 5);
    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, &lx, 0);

    assert_eq!(row_text(&buf, area, 0), ">     fn main() {");
    assert_eq!(row_text(&buf, area, 1), "          check(@src/main.rs);");
    assert_eq!(row_text(&buf, area, 2), "      }");
    assert_eq!(row_text(&buf, area, 3), "  └─ @File: src/main.rs");
}

#[test]
fn user_message_custom_paste_chip_uses_custom_colors_via_render_with_paste_items() {
    use crate::config::paste::{CustomPasteItem, PasteItemColor};

    let tok = crate::app::paste::encode_pasted_kind(
        crate::app::paste::FoldedKind::Custom("sql".into()),
        "SELECT 1\nFROM users",
    );
    let paste_id = crate::app::paste::folded_tokens(&tok)[0].id;
    let msg = user_msg_with_text("u-custom", &tok);
    let mut lx = lx_with(vec![msg]);
    let custom_items = vec![CustomPasteItem {
        name: "sql".into(),
        color: PasteItemColor::Purple,
    }];
    let area = Rect::new(0, 0, 60, 6);
    let mut cache = cache();

    // 折叠态：Purple -> LightMagenta + Indexed(53)。
    let mut grid = Grid::new(area);
    let _ = render_with_paste_items(&mut grid, area, &lx, 0, &mut cache, &custom_items);
    assert_eq!(grid.cell(2, 0).ch, '[');
    assert_eq!(grid.cell(2, 0).style.fg, Some(Color::LightMagenta));
    assert_eq!(grid.cell(2, 0).style.bg, Some(Color::Indexed(53)));

    // 展开态：正文保持 Purple 背景 Indexed(53)。
    assert!(lx.chat.toggle_user_paste("u-custom", paste_id, 0));
    let mut grid_exp = Grid::new(area);
    let _ = render_with_paste_items(&mut grid_exp, area, &lx, 0, &mut cache, &custom_items);
    assert_eq!(grid_exp.cell(2, 0).ch, 'S');
    assert_eq!(grid_exp.cell(2, 0).style.bg, Some(Color::Indexed(53)));
}
