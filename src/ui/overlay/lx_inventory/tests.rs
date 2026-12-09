use std::path::PathBuf;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;

use super::*;
use crate::app::overlay::{LxInventoryItem, LxInventoryKind, LxInventoryOverlay};
use crate::tiling::PaneId;

fn render_lines(screen: Rect, overlay: &LxInventoryOverlay) -> Vec<String> {
    let backend = TestBackend::new(screen.width, screen.height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| render_lx_inventory(frame, screen, overlay))
        .expect("draw");
    let buf = terminal.backend().buffer();
    (0..screen.height)
        .map(|y| (0..screen.width).map(|x| buf[(x, y)].symbol()).collect())
        .collect()
}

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
                scope: "user".into(),
                status: Some("ready (3 tools)".into()),
                is_error: false,
                detail: "~/.lx-t-dev/config/mcp.json".into(),
                reveal_path: Some(PathBuf::from("/tmp/mcp.json")),
            },
            LxInventoryItem {
                name: "broken".into(),
                scope: "project".into(),
                status: Some("error: timeout".into()),
                is_error: true,
                detail: "~/.lx-t-dev/config/mcp/projects/repo.json".into(),
                reveal_path: Some(PathBuf::from("/tmp/project.json")),
            },
        ],
    );
    let lines = render_lines(screen, &overlay);
    let joined = lines.join("\n");
    assert!(joined.contains("MCP Servers [T1 P2]"), "{joined}");
    assert!(joined.contains("context7 [user]"), "{joined}");
    assert!(joined.contains("ready (3 tools)"), "{joined}");
    assert!(
        joined.contains("└─ ~/.lx-t-dev/config/mcp.json"),
        "{joined}"
    );
    assert!(joined.contains("broken [project]"), "{joined}");
    assert!(joined.contains("error: timeout"), "{joined}");
    assert!(
        joined.contains("└─ ~/.lx-t-dev/config/mcp/projects/repo.json"),
        "{joined}"
    );
    assert!(
        joined.contains(text::lx_inventory_footer(LxInventoryKind::Mcp)),
        "{joined}"
    );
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
    let shell = lx_inventory_shell(screen, overlay.items.len()).expect("shell");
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
