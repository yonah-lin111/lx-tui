//! 用户消息正文编辑器同款 token 着色测试：保留原文/符号、叠回气泡底色、不改变折叠与芯片。

use ratatui::style::Modifier;

use super::*;
use crate::app::state::LxCompact;
use crate::ui::markdown::TokenKind;
use crate::ui::right_panel::prompt::token_style;

fn user_msg(id: &str, content: &str) -> ChatMessageView {
    let mut message = message("user", "complete", vec![text_part(content)]);
    message.id = id.into();
    message
}

fn render_main(lx: &Lx, width: u16) -> (Rect, Buffer) {
    let area = Rect::new(0, 0, width, 6);
    let mut buf = Buffer::empty(area);
    crate::ui::main_content::lx::render_history_for_test(area, &mut buf, lx, 0);
    (area, buf)
}

fn assert_cell_bg(buf: &Buffer, x: u16, bg: Option<Color>) {
    assert_eq!(
        buf.cell((x, 0)).expect("cell").style().bg,
        bg,
        "x={x} 背景色必须保持气泡底色"
    );
}

fn token_fg(kind: TokenKind) -> Color {
    token_style(kind)
        .fg
        .or_else(|| style::md_read_body().fg)
        .unwrap_or(Color::Reset)
}

#[test]
fn user_message_highlights_markdown_and_mentions_preserving_raw_text() {
    let raw = "pre **bold** `code` @src/main.rs @[refer-file](a.rs) @ref/a/b post";
    let lx = lx_with(vec![user_msg("u-highlight", raw)]);
    let (area, buf) = render_main(&lx, 120);

    assert_eq!(
        row_text(&buf, area, 0),
        format!("> {raw}"),
        "原文与标记原样保留"
    );
    let bg = style::chat_user_bg().bg;
    let bg_style = style::chat_user_bg();

    // 普通文本保持 Crisp Slate 正文前景 + 气泡底色。
    assert_eq!(
        Some(buf.cell((2, 0)).expect("plain").fg),
        style::md_read_body().fg
    );
    assert_cell_bg(&buf, 2, bg);

    let col = |needle: &str| -> u16 {
        2 + u16::try_from(raw[..raw.find(needle).expect("needle")].chars().count()).expect("col")
    };

    let marker_col = col("**bold**");
    assert_eq!(buf.cell((marker_col, 0)).expect("marker").symbol(), "*");
    assert_eq!(
        buf.cell((marker_col, 0)).expect("marker").fg,
        token_fg(TokenKind::Marker),
        "Markdown 标记使用编辑器 token 色"
    );
    assert_cell_bg(&buf, marker_col, bg);

    let bold_col = col("bold");
    let bold = buf.cell((bold_col, 0)).expect("strong");
    assert_eq!(bold.symbol(), "b");
    assert_eq!(bold.fg, token_fg(TokenKind::Strong));
    assert!(bold.modifier.contains(Modifier::BOLD));
    assert_cell_bg(&buf, bold_col, bg);

    let code_col = col("code");
    assert_eq!(
        buf.cell((code_col, 0)).expect("inline code").fg,
        token_fg(TokenKind::InlineCode)
    );
    assert_cell_bg(&buf, code_col, bg);

    let file_col = col("@src/main.rs");
    assert_eq!(
        buf.cell((file_col, 0)).expect("file mention").fg,
        token_fg(TokenKind::FileMention)
    );
    assert_cell_bg(&buf, file_col, bg);

    let refer_col = col("@[refer-file](a.rs)");
    assert_eq!(
        buf.cell((refer_col, 0)).expect("refer file").fg,
        token_fg(TokenKind::ReferFile)
    );
    assert_cell_bg(&buf, refer_col, bg);

    let short_ref_col = col("@ref/a/b");
    let short_ref = buf.cell((short_ref_col, 0)).expect("short ref");
    assert_eq!(short_ref.fg, token_fg(TokenKind::ShortRef));
    assert_cell_bg(&buf, short_ref_col, bg);

    // 整行内容末列仍铺满气泡底色（最右一列是滚动条预留列，保持透明）。
    assert_cell_bg(&buf, area.right() - 2, bg);
    assert_ne!(
        buf.cell((area.right() - 1, 0))
            .expect("scrollbar")
            .style()
            .bg,
        bg
    );
    // 叠加底色与直接 patch 口径一致。
    assert_eq!(
        token_style(TokenKind::Strong).patch(bg_style).bg,
        bg_style.bg
    );
}

#[test]
fn user_message_highlight_keeps_plain_cells_regression() {
    let lx = lx_with(vec![user_msg("u-plain", "hello plain")]);
    let (area, buf) = render_main(&lx, 40);
    assert_eq!(row_text(&buf, area, 0), "> hello plain");
    let cell = buf.cell((2, 0)).expect("plain");
    assert_eq!(Some(cell.fg), style::md_read_body().fg);
    assert_cell_bg(&buf, 2, style::chat_user_bg().bg);
    assert_eq!(cell.style().bg, style::chat_user_bg().bg);
}

#[test]
fn user_message_highlight_preserves_surface_backgrounds() {
    let raw = "**bold** plain";
    let surfaces: [(&str, Option<Color>); 5] = [
        ("main", style::chat_user_bg().bg),
        ("steer", style::chat_user_steer_bg().bg),
        ("private", style::chat_user_private_bg().bg),
        ("btw", style::chat_user_btw_bg().bg),
        ("rewind", style::chat_user_target_bg().bg),
    ];

    for (label, expected_bg) in surfaces {
        let mut chat = LxChat::new();
        chat.messages = vec![user_msg("user-1", raw)];
        let surface = match label {
            "steer" => {
                chat.mark_steered_user_message("user-1");
                crate::ui::main_content::lx::history::HistorySurface::Subagent
            }
            "private" => {
                chat.mark_private_user_message("user-1");
                crate::ui::main_content::lx::history::HistorySurface::Subagent
            }
            "btw" => crate::ui::main_content::lx::history::HistorySurface::Btw,
            _ => crate::ui::main_content::lx::history::HistorySurface::Main,
        };
        let compact = LxCompact::default();
        let mut source =
            crate::ui::main_content::lx::history::HistorySource::from_chat(&chat, &compact)
                .with_surface(surface);
        if label == "rewind" {
            source.selected_rewind = Some((crate::app::state::RewindTargetKind::Turn, "user-1"));
        }
        let area = Rect::new(0, 0, 40, 4);
        let mut grid = Grid::new(area);
        let mut cache = cache();
        crate::ui::main_content::lx::history::render_source(&mut grid, area, source, 0, &mut cache);
        assert_eq!(grid.cell(2, 0).style.bg, expected_bg, "{label} 底色");
        assert_eq!(grid.cell(4, 0).style.bg, expected_bg, "{label} token 底色");
        assert_eq!(
            grid.cell(4, 0).style.fg,
            token_style(TokenKind::Strong).fg,
            "{label} token 前景保持语义色"
        );
    }
}

#[test]
fn user_message_highlight_keeps_chip_colors_and_expanded_paste_plain() {
    let tok = crate::app::paste::encode_pasted_kind(
        crate::app::paste::FoldedKind::Text,
        "`code` **bold**",
    );
    let paste_id = crate::app::paste::folded_tokens(&tok)[0].id;
    let raw = format!("**x** {tok} tail");
    let mut lx = lx_with(vec![user_msg("u-chip", &raw)]);
    let area = Rect::new(0, 0, 80, 4);
    let mut grid = Grid::new(area);
    let mut cache = cache();
    render_with_paste_items(&mut grid, area, &lx, 0, &mut cache, &[]);

    // "> **x** " 之后芯片从 col 8 开始（prefix 2 + "**x** " 6）。
    assert_eq!(grid.cell(4, 0).ch, 'x');
    assert_eq!(grid.cell(4, 0).style.fg, token_style(TokenKind::Strong).fg);
    let chip = style::pasted_chip_with(&crate::app::paste::FoldedKind::Text, &[]);
    let chip_col = 2 + "**x** ".len() as u16;
    assert_eq!(grid.cell(chip_col, 0).ch, '[');
    assert_eq!(grid.cell(chip_col, 0).style.fg, chip.fg);
    assert_eq!(grid.cell(chip_col, 0).style.bg, chip.bg);
    // 芯片后的普通文本不继承 token 样式。
    let tail_col = chip_col + 20 + 1;
    assert_eq!(grid.cell(tail_col, 0).ch, 't');
    assert_eq!(grid.cell(tail_col, 0).style.fg, style::md_read_body().fg);
    assert_eq!(grid.cell(tail_col, 0).style.bg, style::chat_user_bg().bg);

    // 展开粘贴正文仍使用粘贴背景，不套 Markdown token 着色。
    assert!(lx.chat.toggle_user_paste("u-chip", paste_id, 0));
    let mut expanded = Grid::new(area);
    render_with_paste_items(&mut expanded, area, &lx, 0, &mut cache, &[]);
    let expanded_style = style::pasted_bg_with(&crate::app::paste::FoldedKind::Text, &[]);
    let first = expanded.cell(chip_col, 0);
    assert_eq!(first.ch, '`');
    assert_eq!(first.style.bg, expanded_style.bg);
    assert_eq!(first.style.fg, expanded_style.fg);
    assert_ne!(first.style.fg, token_style(TokenKind::InlineCode).fg);
}

#[test]
fn user_message_highlight_does_not_change_folding_rows() {
    let lx = lx_with(vec![user_msg(
        "u-fold",
        "**1**\n`2`\n@src/a.rs\n@[refer-file](b.rs)\n@ref/c/d\n**6**",
    )]);
    let mut cache = cache();
    let snap = cache.snapshot(80, &lx);
    assert_eq!(
        snap.entries[0].blocks[0].rows, 6,
        "5 行正文 + 1 行 more lines"
    );
    let card = snap
        .cards
        .iter()
        .find(|card| matches!(card.kind, CardKind::UserMessage { .. }))
        .expect("more lines card");
    assert_eq!(card.card_start, 5);
    assert_eq!(card.card_rows, 1);
}
