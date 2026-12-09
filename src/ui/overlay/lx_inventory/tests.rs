use std::path::PathBuf;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;

use super::*;
use crate::app::overlay::{LxInventoryItem, LxInventoryKind, LxInventoryOverlay};
use crate::tiling::PaneId;

#[test]
fn renders_title_with_pane_badge_items_and_english_footer() {
    let screen = Rect::new(0, 0, 100, 30);
    let overlay = LxInventoryOverlay::new(
        LxInventoryKind::Mcp,
        PaneId::alloc(),
        Some("[T1 P2]".into()),
        vec![
            LxInventoryItem {
                name: "context7".into(),
                scope: String::new(),
                status: Some(text::LX_MCP_STATUS_CONNECTED.into()),
                is_error: false,
                detail: "3 tools".into(),
                reveal_path: Some(PathBuf::from("/tmp/mcp.json")),
            },
            LxInventoryItem {
                name: "broken".into(),
                scope: String::new(),
                status: Some(text::LX_MCP_STATUS_FAILED.into()),
                is_error: true,
                detail: "-".into(),
                reveal_path: Some(PathBuf::from("/tmp/project.json")),
            },
        ],
    );
    let backend = TestBackend::new(screen.width, screen.height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| render_lx_inventory(frame, screen, &overlay))
        .expect("draw");
    let buf = terminal.backend().buffer();
    let lines: Vec<String> = (0..screen.height)
        .map(|y| (0..screen.width).map(|x| buf[(x, y)].symbol()).collect())
        .collect();
    let joined = lines.join("\n");
    assert!(joined.contains("MCP Servers [T1 P2]"), "{joined}");
    assert!(joined.contains("context7  3 tools"), "{joined}");
    assert!(joined.contains("[Connected]"), "{joined}");
    assert!(joined.contains("broken    -"), "{joined}");
    assert!(joined.contains("[Failed]"), "{joined}");
    assert!(!joined.contains("mcp.json"), "MCP modal must hide path");
    assert!(
        joined.contains(text::lx_inventory_footer(LxInventoryKind::Mcp)),
        "{joined}"
    );

    // 验证绿色 [Connected] 与红色 [Failed]。
    let conn_y = lines
        .iter()
        .position(|line| line.contains("[Connected]"))
        .expect("connected row") as u16;
    let conn_x = lines[usize::from(conn_y)]
        .split("[Connected]")
        .next()
        .expect("prefix")
        .chars()
        .count() as u16
        + 1;
    assert_eq!(
        buf[(conn_x, conn_y)].fg,
        style::chat_tool_verb().fg.unwrap()
    );

    let fail_y = lines
        .iter()
        .position(|line| line.contains("[Failed]"))
        .expect("failed row") as u16;
    let fail_x = lines[usize::from(fail_y)]
        .split("[Failed]")
        .next()
        .expect("prefix")
        .chars()
        .count() as u16
        + 1;
    assert_eq!(buf[(fail_x, fail_y)].fg, style::agent_fail().fg.unwrap());
}

#[test]
fn row_at_maps_both_lines_of_each_item_and_excludes_scrollbar_track() {
    let screen = Rect::new(0, 0, 100, 30);
    let items: Vec<LxInventoryItem> = (0..12)
        .map(|i| LxInventoryItem {
            name: format!("skill-{i}"),
            scope: "user".into(),
            status: Some("ready".into()),
            is_error: false,
            detail: format!("/tmp/skills/s{i}/SKILL.md"),
            reveal_path: Some(PathBuf::from(format!("/tmp/skills/s{i}/SKILL.md"))),
        })
        .collect();
    let overlay = LxInventoryOverlay::new(LxInventoryKind::Skills, PaneId::alloc(), None, items);
    let shell = lx_inventory_shell(screen, overlay.kind, overlay.items.len()).expect("shell");
    let rows_rect = lx_inventory_rows_rect(&shell).expect("rows");
    let bar = lx_inventory_scrollbar(&shell, &overlay).expect("overflow scrollbar");

    // 同一条目第 1 行与第 2 行均命中相同下标。
    assert_eq!(row_at(screen, &overlay, rows_rect.x, rows_rect.y), Some(0));
    assert_eq!(
        row_at(screen, &overlay, rows_rect.x + 5, rows_rect.y + 1),
        Some(0)
    );
    assert_eq!(
        row_at(screen, &overlay, rows_rect.x, rows_rect.y + 2),
        Some(1)
    );
    // 滚动条列不命中列表行。
    assert_eq!(row_at(screen, &overlay, bar.track.x, rows_rect.y), None);
}
