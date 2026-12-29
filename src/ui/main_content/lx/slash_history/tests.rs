//! 单元测试；仅测试构建编译。
use ratatui::buffer::Buffer;

use super::*;
use crate::app::state::{HistoryEntry, PanelWindow};
use crate::ui::main_content::lx::{PaneCache, render};

fn sample_lx(entries: Vec<HistoryEntry>, current: Option<usize>, active: usize) -> Lx {
    let mut lx = Lx::new();
    let len = entries.len();
    let mut panel = HistoryPanel {
        entries,
        loading: false,
        current,
        now_ms: 10_000 + 5 * 60_000,
        window: PanelWindow::new(active),
        filter: String::new(),
        filtered: (0..len).collect(),
    };
    panel.sort_entries_for_sections();
    panel.refilter("");
    lx.slash = Some(SlashPanel::History(Box::new(panel)));
    lx
}

fn mk_entry(
    id: &str,
    title: &str,
    mode: &str,
    updated_at_ms: i64,
    is_favorite: bool,
    live_status: Option<SessionRunStatus>,
) -> HistoryEntry {
    HistoryEntry {
        session_id: id.into(),
        title: title.into(),
        status: "active".into(),
        entry_mode: Some(mode.into()),
        updated_at_ms,
        is_favorite,
        favorited_at_ms: is_favorite.then_some(updated_at_ms),
        live_status,
    }
}

fn buffer_lines(buf: &Buffer, area: Rect) -> Vec<String> {
    (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect()
}

fn cell_col_of(buf: &Buffer, area: Rect, y: u16, needle: &str) -> Option<u16> {
    let cells: Vec<&str> = (area.x..area.right())
        .map(|x| buf[(x, y)].symbol())
        .collect();
    let needle_chars: Vec<String> = needle.chars().map(|c| c.to_string()).collect();
    (0..=cells.len().saturating_sub(needle_chars.len())).find_map(|i| {
        let matched = cells[i..i + needle_chars.len()]
            .iter()
            .zip(needle_chars.iter())
            .all(|(cell, ch)| *cell == ch.as_str());
        matched.then_some(area.x + i as u16)
    })
}

#[test]
fn status_slot_priority_approval_over_input_over_running_over_current() {
    assert_eq!(
        resolve_status_slot(Some(SessionRunStatus::NeedsApproval), true, 0).0,
        "!"
    );
    assert_eq!(
        resolve_status_slot(Some(SessionRunStatus::NeedsInput), true, 0).0,
        "?"
    );
    assert_eq!(
        resolve_status_slot(Some(SessionRunStatus::Running), true, 3).0,
        text::chat::SESSION_RUNNING_FRAMES[3]
    );
    assert_eq!(resolve_status_slot(None, true, 0).0, text::AGENT_STATUS_DOT);
    assert_eq!(resolve_status_slot(None, false, 0).0, " ");
}

#[test]
fn resume_layout_groups_favorites_and_recent_and_aligns_columns_without_brackets() {
    let area = Rect::new(0, 0, 76, 24);
    let lx = sample_lx(
        vec![
            mk_entry(
                "s-fav",
                "Fix auth token refresh",
                "hybrid",
                10_000,
                true,
                Some(SessionRunStatus::Running),
            ),
            mk_entry(
                "s-fav2",
                "Refactor DB migration",
                "native",
                9_500,
                true,
                None,
            ),
            mk_entry(
                "s-apr",
                "Run deploy checks",
                "native",
                10_000 + 5 * 60_000,
                false,
                Some(SessionRunStatus::NeedsApproval),
            ),
            mk_entry("s-cur", "Current session", "native", 9_000, false, None),
        ],
        Some(3),
        0,
    );
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area);
    let all = lines.join("\n");

    assert!(all.contains("Favorites"), "应展示 Favorites 分组头: {all}");
    assert!(all.contains("Recent"), "应展示 Recent 分组头: {all}");
    assert!(all.contains("*"), "收藏项应带右侧 `*` 标识: {all}");
    assert!(all.contains("⠋"), "运行中项应带 Braille 动画帧: {all}");
    assert!(all.contains("!"), "待审批项应带 ! 标记: {all}");
    assert!(all.contains("5m ago"), "右侧应保留相对时间: {all}");
    assert!(
        !all.contains("Native") && !all.contains("Hybrid"),
        "/resume 不再显示 Native / Hybrid 标签，右侧仅显示收藏与时间: {all}"
    );
    assert!(all.contains("^f fav"), "底栏提示包含 ^f fav: {all}");

    // 校验方案 1 两条收藏行的右侧 `*` 标识严格在同一单元格列纵向对齐，且位于标题右侧。
    let star_cols: Vec<u16> = (area.y..area.bottom())
        .filter_map(|y| cell_col_of(&buf, area, y, "*"))
        .collect();
    assert_eq!(star_cols.len(), 2, "两条收藏行各含一个 `*`: {all}");
    assert_eq!(star_cols[0], star_cols[1], "右侧星标列必须严格纵向对齐");
    let title_col = (area.y..area.bottom())
        .find_map(|y| cell_col_of(&buf, area, y, "Fix auth"))
        .expect("title col");
    assert!(star_cols[0] > title_col, "星标位于标题右侧");
}

#[test]
fn resume_layout_degrades_gracefully_at_narrow_widths() {
    let lx = sample_lx(
        vec![mk_entry(
            "s1",
            "VeryLongSessionTitleHere",
            "hybrid",
            10_000,
            true,
            None,
        )],
        None,
        0,
    );
    // 30 列：保留右侧星标列与时间列，不显示模式标签。
    let mid = Rect::new(0, 0, 30, 18);
    let mut mid_buf = Buffer::empty(mid);
    let _ = render(
        mid,
        &mut mid_buf,
        &lx,
        false,
        None,
        &mut PaneCache::default(),
    );
    let mid_lines = buffer_lines(&mid_buf, mid);
    let mid_row = mid_lines
        .iter()
        .find(|l| l.contains("Very"))
        .expect("mid row");
    assert!(
        !mid_row.contains("Hybrid") && !mid_row.contains("Native"),
        "30 列条目行不得出现模式标签: {mid_row}"
    );
    assert!(mid_row.contains("5m ago"), "30 列应保留时间列: {mid_row}");
    assert!(mid_row.contains("*"), "30 列应保留右侧 `*` 标识: {mid_row}");

    // 22 列：隐藏时间列，保留标题（及可选星标）。
    let narrow = Rect::new(0, 0, 22, 18);
    let mut narrow_buf = Buffer::empty(narrow);
    let _ = render(
        narrow,
        &mut narrow_buf,
        &lx,
        false,
        None,
        &mut PaneCache::default(),
    );
    let narrow_lines = buffer_lines(&narrow_buf, narrow);
    let narrow_row = narrow_lines
        .iter()
        .find(|l| l.contains("Very"))
        .expect("narrow row");
    assert!(!narrow_row.contains("Hybrid") && !narrow_row.contains("Native"));
    assert!(!narrow_row.contains("5m ago"), "22 列隐藏时间列");
    assert!(narrow_row.contains("Very"), "22 列必须保留标题前缀");
}

#[test]
fn star_column_hit_test_separates_favorite_toggle_from_row_select() {
    let area = Rect::new(0, 0, 76, 24);
    let lx = sample_lx(
        vec![mk_entry("s1", "Alpha", "native", 10_000, true, None)],
        None,
        0,
    );
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area);
    let alpha_y = lines
        .iter()
        .position(|l| l.contains("Alpha"))
        .expect("Alpha row") as u16;
    let alpha_x = cell_col_of(&buf, area, alpha_y, "Alpha").expect("Alpha col");
    let star_x = cell_col_of(&buf, area, alpha_y, "*").expect("Star col");
    assert!(star_x > alpha_x, "方案 1 星标列位于标题右侧");
    // 点击右侧星标列触发 ToggleFavorite。
    assert_eq!(
        history_hit_at(area, &lx, star_x, alpha_y),
        Some(HistoryHit::ToggleFavorite(0))
    );
    // 点击标题区域触发 SelectSession。
    assert_eq!(
        history_hit_at(area, &lx, alpha_x, alpha_y),
        Some(HistoryHit::SelectSession(0))
    );
}
