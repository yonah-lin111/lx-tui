//! 单元测试；仅测试构建编译。

use super::*;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::{Color, Modifier};

const SCREEN: Rect = Rect {
    x: 0,
    y: 0,
    width: 80,
    height: 24,
};

const TITLE: &str = "workspace";

#[test]
fn layout_sizes_to_longest_label_with_minimum_width() {
    let menu = layout(SCREEN, (0, 0), TITLE, &["Rename", "Close"]);
    assert_eq!(menu.area.width, MIN_WIDTH);
    assert_eq!(menu.area.height, 4);
    assert_eq!(menu.item_rects.len(), 2);
    assert_eq!(menu.item_rects[0].y, 1);
    assert_eq!(menu.item_rects[1].y, 2);
    assert_eq!(menu.item_rects[0].width, MIN_WIDTH - 2);

    let wide = layout(SCREEN, (0, 0), TITLE, &["a very long menu entry label"]);
    assert_eq!(wide.area.width, 32);

    // 对齐 herdr 右键菜单：不显示标题行，宽度只由菜单项决定，不被长标题撑宽。
    let long_title = layout(SCREEN, (0, 0), &"t".repeat(40), &["Close"]);
    assert_eq!(long_title.area.width, MIN_WIDTH);
}

#[test]
fn layout_clamps_anchor_to_screen() {
    let menu = layout(SCREEN, (79, 23), TITLE, &["Rename", "Close"]);
    assert_eq!(menu.area.right(), SCREEN.right());
    assert_eq!(menu.area.bottom(), SCREEN.bottom());
    assert_eq!(menu.area.x, SCREEN.width - menu.area.width);
    assert_eq!(menu.area.y, SCREEN.height - menu.area.height);
}

#[test]
fn layout_shrinks_to_small_screen() {
    let screen = Rect::new(0, 0, 10, 3);
    let menu = layout(screen, (9, 2), TITLE, &["Rename", "Close"]);
    assert_eq!(menu.area.width, 10);
    assert_eq!(menu.area.height, 3);
    assert_eq!(menu.item_rects.len(), 1);
    assert_eq!(item_at(&menu, 1, 1), Some(0));
    assert_eq!(item_at(&menu, 1, 2), None);
    assert!(menu.area.bottom() <= screen.bottom());
}

#[test]
fn item_at_hits_rows_inside_border_only() {
    let menu = layout(SCREEN, (10, 5), TITLE, &["Rename", "Close"]);
    assert_eq!(item_at(&menu, 11, 6), Some(0));
    assert_eq!(item_at(&menu, 11, 7), Some(1));
    assert_eq!(item_at(&menu, 10, 6), None);
    assert_eq!(item_at(&menu, 11, 5), None);
    assert_eq!(item_at(&menu, 11, 8), None);
    assert_eq!(item_at(&menu, 100, 6), None);
}

#[test]
fn layout_measures_display_width_for_wide_labels() {
    // 6 个 CJK 字符 = 12 显示列 + 4 内边距 = 16，而非按字符计数的 10。
    let menu = layout(SCREEN, (0, 0), TITLE, &["新建终端标签"]);
    assert_eq!(menu.area.width, 16);
}

#[test]
fn layout_ignores_title_width() {
    let menu = layout(SCREEN, (0, 0), "工作区菜单标题", &["Close"]);
    assert_eq!(menu.area.width, MIN_WIDTH);
}

#[test]
fn render_shows_full_wide_label_without_ellipsis() {
    let label = "新建终端标签页";
    let menu = layout(SCREEN, (0, 0), TITLE, &[label]);
    assert_eq!(menu.area.width, 18);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test backend is infallible");
    if let Err(error) = terminal.draw(|frame| render(frame, &menu, TITLE, &[label], None)) {
        panic!("draw failed: {error}");
    }
    let buffer = terminal.backend().buffer().clone();
    let row: String = (menu.item_rects[0].x..menu.item_rects[0].right())
        .map(|x| buffer[(x, menu.item_rects[0].y)].symbol())
        .collect();
    assert!(!row.contains('…'), "宽度充裕时不应省略: {row:?}");
    // 宽字符的占位格在缓冲中为空格，去掉空格后应还原完整标签。
    let compact: String = row.chars().filter(|ch| *ch != ' ').collect();
    assert_eq!(compact, label);
}

#[test]
fn render_draws_border_title_labels_and_overlay_selection() {
    let menu = layout(SCREEN, (10, 5), TITLE, &["Rename", "Close"]);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test backend is infallible");
    if let Err(error) =
        terminal.draw(|frame| render(frame, &menu, TITLE, &["Rename", "Close"], Some(1)))
    {
        panic!("draw failed: {error}");
    }
    let buffer = terminal.backend().buffer().clone();
    let text_at = |x: u16, y: u16| buffer[(x, y)].symbol().to_string();
    assert_eq!(text_at(menu.area.x, menu.area.y), "┌");
    assert_eq!(text_at(menu.area.right() - 1, menu.area.y), "┐");
    assert_eq!(text_at(menu.area.x, menu.area.bottom() - 1), "└");
    assert_eq!(text_at(menu.area.right() - 1, menu.area.bottom() - 1), "┘");
    assert_eq!(buffer[(menu.area.x, menu.area.y)].bg, Color::Reset);
    assert_eq!(
        buffer[(menu.item_rects[0].x, menu.item_rects[0].y)].bg,
        Color::Reset
    );
    assert_eq!(
        buffer[(menu.item_rects[0].x, menu.item_rects[0].y)].fg,
        Color::Reset
    );
    let row: String = (menu.item_rects[0].x..menu.item_rects[0].right())
        .map(|x| text_at(x, menu.item_rects[0].y))
        .collect();
    assert_eq!(row.trim_end(), " Rename");
    let close: String = (menu.item_rects[1].x..menu.item_rects[1].right())
        .map(|x| text_at(x, menu.item_rects[1].y))
        .collect();
    assert_eq!(close.trim_end(), " Close");
    for x in menu.item_rects[1].x..menu.item_rects[1].right() {
        let cell = &buffer[(x, menu.item_rects[1].y)];
        assert!(!cell.modifier.contains(Modifier::REVERSED), "x={x}");
        assert_eq!(cell.fg, Color::Indexed(255), "x={x}");
        assert_eq!(cell.bg, Color::Indexed(240), "x={x}");
    }
    for x in menu.item_rects[0].x..menu.item_rects[0].right() {
        let cell = &buffer[(x, menu.item_rects[0].y)];
        assert!(!cell.modifier.contains(Modifier::REVERSED), "x={x}");
    }
}

#[test]
fn overflowing_menu_clamps_item_rects_excludes_border_and_scrolls() {
    let labels: Vec<String> = (0..35).map(|i| format!("Item {i:02}")).collect();

    // 1. 35 项在 24 行屏幕内：可见 22 项，底边框行不命中。
    let initial = layout_scrolled(SCREEN, (0, 0), TITLE, &labels, Some(0), None);
    assert_eq!(initial.area.height, 24);
    assert_eq!(initial.scroll, 0);
    assert_eq!(initial.item_rects.len(), 22);
    assert_eq!(item_at(&initial, 1, initial.area.y), None);
    assert_eq!(item_at(&initial, 1, initial.area.y + 1), Some(0));
    assert_eq!(item_at(&initial, 1, initial.area.bottom() - 2), Some(21));
    assert_eq!(item_at(&initial, 1, initial.area.bottom() - 1), None);

    // 2. selected = 30 时自动滚动窗口使该项落入视口底部。
    let auto = layout_scrolled(SCREEN, (0, 0), TITLE, &labels, Some(30), None);
    assert_eq!(auto.scroll, 9);
    assert_eq!(auto.item_rects.len(), 22);
    assert_eq!(item_at(&auto, 1, auto.area.y + 1), Some(9));
    assert_eq!(item_at(&auto, 1, auto.area.bottom() - 2), Some(30));
    assert_eq!(item_at(&auto, 1, auto.area.bottom() - 1), None);

    // 3. 显式滚轮偏移：按偏移渲染对应区间与选中样式。
    let scrolled = layout_scrolled(SCREEN, (0, 0), TITLE, &labels, Some(34), Some(13));
    assert_eq!(scrolled.scroll, 13);
    assert_eq!(item_at(&scrolled, 1, scrolled.area.y + 1), Some(13));
    assert_eq!(item_at(&scrolled, 1, scrolled.area.bottom() - 2), Some(34));
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test backend is infallible");
    terminal
        .draw(|frame| render(frame, &scrolled, TITLE, &labels, Some(34)))
        .expect("draw succeeds");
    let buffer = terminal.backend().buffer();
    let first_row: String = (scrolled.item_rects[0].x..scrolled.item_rects[0].right())
        .map(|x| buffer[(x, scrolled.item_rects[0].y)].symbol())
        .collect();
    let last_rect = scrolled.item_rects[21];
    let last_row: String = (last_rect.x..last_rect.right())
        .map(|x| buffer[(x, last_rect.y)].symbol())
        .collect();
    assert!(first_row.contains("Item 13"), "{first_row:?}");
    assert!(last_row.contains("Item 34"), "{last_row:?}");
    assert_eq!(buffer[(last_rect.x, last_rect.y)].bg, Color::Indexed(240));
}
