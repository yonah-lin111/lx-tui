use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;

use crate::app::files::{
    FileEntry, FileEntryKind, FilePreviewState, FilesPath, FilesScope, FilesViewMode, FolderStage,
    PreviewContent,
};
use crate::app::state::{AppState, FocusedContainer, RightTab};
use crate::ui::right_panel;

fn row_text(terminal: &Terminal<TestBackend>, y: u16) -> String {
    let buf = terminal.backend().buffer();
    let w = buf.area.width;
    (0..w).map(|x| buf[(x, y)].symbol()).collect()
}

#[test]
fn tab_rects_include_files_when_wide_enough_and_drop_when_narrow() {
    let wide = Rect::new(0, 0, 56, 12);
    let tabs: Vec<RightTab> = right_panel::tab_rects(wide)
        .into_iter()
        .map(|(t, _)| t)
        .collect();
    assert_eq!(
        tabs,
        vec![
            RightTab::Prompt,
            RightTab::Docs,
            RightTab::Todo,
            RightTab::Web,
            RightTab::Files,
        ]
    );

    let narrow = Rect::new(0, 0, 34, 12);
    let initial = right_panel::tab_bar_layout(narrow, RightTab::Prompt, 0);
    assert!(initial.scroll_left.is_some());
    assert!(initial.scroll_right.is_some());
    assert!(initial.max_scroll > 0);
    assert!(!initial.tabs.iter().any(|(t, _)| *t == RightTab::Files));

    let scrolled = right_panel::tab_bar_layout(narrow, RightTab::Prompt, initial.max_scroll);
    assert!(scrolled.tabs.iter().any(|(t, _)| *t == RightTab::Files));
}

#[test]
fn list_view_renders_breadcrumbs_search_parent_entries_and_truncation() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Files;
    state.set_focus(FocusedContainer::Files);
    state.files_panel.scope = FilesScope::Local;
    state.files_panel.current_dir = Some(FilesPath::Posix("/Users/yonah/repo".into()));
    state.files_panel.stage = FolderStage::Loaded { truncated: true };
    state.files_panel.entries = vec![
        FileEntry {
            name: "src".into(),
            kind: FileEntryKind::Directory,
            size: None,
            modified_secs: None,
            is_hidden: false,
            is_dummy: false,
        },
        FileEntry {
            name: "Cargo.toml".into(),
            kind: FileEntryKind::File,
            size: Some(2048),
            modified_secs: None,
            is_hidden: false,
            is_dummy: false,
        },
    ];
    state.files_panel.recompute_filter();

    let area = Rect::new(0, 0, 56, 12);
    let backend = TestBackend::new(area.width, area.height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut cursor = None;
    terminal
        .draw(|frame| {
            cursor = super::render(frame, area, &state);
        })
        .expect("draw");

    assert!(
        cursor.is_some(),
        "focused list view must return search cursor"
    );
    let crumb_row = row_text(&terminal, 1);
    assert!(crumb_row.contains("repo"));
    let search_row = row_text(&terminal, 3);
    assert!(search_row.contains("Filter files..."));
    let parent_row = row_text(&terminal, 5);
    assert!(parent_row.contains(".."));
    let dir_row = row_text(&terminal, 6);
    assert!(dir_row.contains("src/"));
    let file_row = row_text(&terminal, 7);
    assert!(file_row.contains("Cargo.toml"));
    assert!(file_row.contains("2.0K"));
    let status_row = row_text(&terminal, 10);
    assert!(status_row.contains("truncated (10,000+)"));
}

#[test]
fn preview_view_renders_code_lines_and_binary_notice() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Files;
    state.set_focus(FocusedContainer::Files);
    state.files_panel.view_mode = FilesViewMode::Preview;
    state.files_panel.preview = Some(FilePreviewState {
        path: FilesPath::Posix("/repo/main.rs".into()),
        file_name: "main.rs".into(),
        size: Some(65_536),
        content: PreviewContent::Text {
            lines: vec!["fn main() {}".into()],
            lang: Some("rust".into()),
            truncated: true,
        },
        scroll: 0,
    });

    let area = Rect::new(0, 0, 56, 10);
    let backend = TestBackend::new(area.width, area.height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| {
            assert!(super::render(frame, area, &state).is_none());
        })
        .expect("draw");

    assert!(row_text(&terminal, 1).contains("main.rs"));
    assert!(row_text(&terminal, 3).contains("fn main() {}"));
    assert!(row_text(&terminal, 8).contains("Preview truncated at 64 KiB"));

    // 切换为二进制提示
    if let Some(prev) = state.files_panel.preview.as_mut() {
        prev.content = PreviewContent::Binary { size: Some(1024) };
    }
    terminal
        .draw(|frame| {
            super::render(frame, area, &state);
        })
        .expect("draw binary");
    assert!(row_text(&terminal, 3).contains("Binary file"));
}

#[test]
fn favorites_drawer_handles_drawer_layout_at_minimum_height() {
    // inner.height = 10 -> body_h = 6（收藏抽屉可展开的最小高度）：此前 clamp(2, 1) 会 panic。
    let layout = super::geometry::compute_list_layout(Rect::new(0, 0, 40, 12), false, true, 0)
        .expect("layout at minimum drawer height");
    assert_eq!(layout.list_area.height, 3);
    assert_eq!(layout.favorites_area.expect("favorites visible").height, 1);
}

#[test]
fn favorites_drawer_renders_below_list_and_hover_uses_prompt_selection_style() {
    use crate::app::files::FilesSubFocus;
    use crate::config::files_favorites::FilesFavoriteRecord;
    use crate::ui::style;

    let mut state = AppState::demo();
    state.right_tab = RightTab::Files;
    state.set_focus(FocusedContainer::Files);
    state.files_panel.scope = FilesScope::Local;
    state.files_panel.current_dir = Some(FilesPath::Posix("/repo".into()));
    state.files_panel.stage = FolderStage::Loaded { truncated: false };
    state.files_panel.entries = vec![FileEntry {
        name: "src".into(),
        kind: FileEntryKind::Directory,
        size: None,
        modified_secs: None,
        is_hidden: false,
        is_dummy: false,
    }];
    state.files_panel.recompute_filter();
    state.files_panel.hover = Some(1);
    state.files_panel.favorites_open = true;
    state.files_panel.sub_focus = FilesSubFocus::Favorites;
    state.files_panel.favorites.push(FilesFavoriteRecord {
        scope_key: "local".into(),
        path: "/repo/src".into(),
        name: "src".into(),
        is_dir: true,
    });

    let area = Rect::new(0, 0, 56, 16);
    let backend = TestBackend::new(area.width, area.height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| {
            super::render(frame, area, &state);
        })
        .expect("draw");

    // 悬停行必须使用与 Prompt 列表一致的 style::selection() 背景色
    let hover_bg = terminal.backend().buffer()[(2, 6)].bg;
    assert_eq!(hover_bg, style::selection().bg.unwrap_or(hover_bg));

    let all_rows: String = (0..area.height)
        .map(|y| row_text(&terminal, y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all_rows.contains("[fav]"));
    assert!(all_rows.contains("[R]"));
    assert!(all_rows.contains("favorites"));
    assert!(all_rows.contains("/repo/src"));
    // 面包屑不得出现双斜杠 `//repo`
    let top_row = row_text(&terminal, 1);
    assert!(
        !top_row.contains("//"),
        "breadcrumb must not double-slash: {top_row}"
    );
    // `items` 状态行必须位于 `favorites` 分割线的上一行
    let items_y = (0..area.height)
        .find(|&y| row_text(&terminal, y).contains("items"))
        .expect("items row");
    let fav_y = (0..area.height)
        .find(|&y| row_text(&terminal, y).contains("favorites"))
        .expect("favorites divider");
    assert_eq!(
        items_y + 1,
        fav_y,
        "items row must sit directly above favorites divider"
    );
}
