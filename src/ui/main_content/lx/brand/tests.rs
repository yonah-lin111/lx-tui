use ratatui::layout::Rect;

use super::*;
use crate::app::overlay::LxInventoryKind;
use crate::app::state::lx::{StartupCount, StartupCounts};

fn sample_counts() -> StartupCounts {
    StartupCounts {
        agents_md: 1,
        mcp: StartupCount {
            total: 4,
            ready: 3,
            errors: 1,
            loading: false,
        },
        skills: StartupCount {
            total: 2,
            ready: 2,
            errors: 0,
            loading: false,
        },
    }
}

#[test]
fn layout_inventory_wide_aligns_hits_with_rendered_segments_and_skips_separators() {
    let rect = Rect::new(10, 5, 60, 1);
    let counts = sample_counts();
    let (placed, hits) = layout_inventory(rect, counts);

    let rendered: String = placed.iter().map(|(_, s, _)| s.as_str()).collect();
    assert_eq!(rendered, "1 AGENTS.md · 3 mcp 1 error · 2 skills");
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[0].kind, LxInventoryKind::AgentsMd);
    assert_eq!(hits[1].kind, LxInventoryKind::Mcp);
    assert_eq!(hits[2].kind, LxInventoryKind::Skills);

    // 验证命中区间与渲染位置逐列一致，且 ` · ` 分隔符不在命中矩形内。
    let start_x = placed[0].0;
    assert_eq!(hits[0].rect, Rect::new(start_x, 5, 11, 1));
    let sep1_x = start_x + 11;
    assert!(!hits.iter().any(|h| h.rect.contains((sep1_x + 1, 5).into())));
    assert_eq!(hits[1].rect, Rect::new(start_x + 14, 5, 13, 1));
    let sep2_x = start_x + 27;
    assert!(!hits.iter().any(|h| h.rect.contains((sep2_x + 1, 5).into())));
    assert_eq!(hits[2].rect, Rect::new(start_x + 30, 5, 8, 1));

    let mut grid = Grid::new(Rect::new(0, 0, 80, 10));
    draw_inventory(&mut grid, rect, counts);
    for hit in &hits {
        assert_eq!(hit.rect.y, 5);
        assert!(hit.rect.x >= rect.x && hit.rect.right() <= rect.right());
    }
    let row_str: String = (rect.x..rect.right())
        .map(|col| grid.cell(col, 5).ch)
        .collect();
    assert!(row_str.contains("1 AGENTS.md · 3 mcp 1 error · 2 skills"));
}

#[test]
fn layout_inventory_narrow_drops_agents_md_and_truncates_remaining_segments() {
    // 25 列宽容不下 "1 AGENTS.md · 3 mcp 1 error · 2 skills"（38 列），
    // 应先省略 AGENTS.md，仅保留 "3 mcp 1 error · 2 skills"（24 列）。
    let rect = Rect::new(4, 3, 25, 1);
    let (placed, hits) = layout_inventory(rect, sample_counts());
    let rendered: String = placed.iter().map(|(_, s, _)| s.as_str()).collect();
    assert_eq!(rendered, "3 mcp 1 error · 2 skills");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].kind, LxInventoryKind::Mcp);
    assert_eq!(hits[1].kind, LxInventoryKind::Skills);

    // 极窄 10 列：从左起按可用列宽截断，命中矩形随之钳位在 rect 之内且无 AgentsMd。
    let ultra_narrow = Rect::new(2, 7, 10, 1);
    let (placed_narrow, hits_narrow) = layout_inventory(ultra_narrow, sample_counts());
    let rendered_narrow: String = placed_narrow.iter().map(|(_, s, _)| s.as_str()).collect();
    assert_eq!(rendered_narrow, "3 mcp 1 e…");
    assert_eq!(hits_narrow.len(), 1);
    assert_eq!(hits_narrow[0].kind, LxInventoryKind::Mcp);
    assert_eq!(hits_narrow[0].rect, Rect::new(2, 7, 10, 1));
}
