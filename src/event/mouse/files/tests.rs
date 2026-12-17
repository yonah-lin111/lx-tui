//! 单元测试；仅测试构建编译。
use super::*;
use crate::app::files::{FileEntry, FileEntryKind, FilesPath, FolderStage};
use crate::app::state::RightTab;
use crossterm::event::{KeyModifiers, MouseButton};

#[test]
fn single_click_parent_row_navigates_up_immediately() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Files;
    state.files_panel.current_dir = Some(FilesPath::Posix("/Users/yonah/repo".into()));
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

    let panel = Rect::new(0, 0, 56, 14);
    let mouse = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 4,
        row: 5, // inner.y(1) + 4 = list_area.y(5) -> row 0 (`..`)
        modifiers: KeyModifiers::NONE,
    };
    let mut dirty = false;
    handle_files_mouse_down_left(&mouse, &mut state, panel, &mut dirty);
    assert!(dirty);
    assert_eq!(
        state.files_panel.current_dir,
        Some(FilesPath::Posix("/Users/yonah".into()))
    );
}

#[test]
fn search_drag_selects_text_and_scrollbar_drag_scrolls_list() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Files;
    state.files_panel.current_dir = Some(FilesPath::Posix("/repo".into()));
    state.files_panel.stage = FolderStage::Loaded { truncated: false };
    state.files_panel.entries = (0..40)
        .map(|idx| FileEntry {
            name: format!("f{idx:02}.txt"),
            kind: FileEntryKind::File,
            size: Some(1),
            modified_secs: None,
            is_hidden: false,
            is_dummy: false,
        })
        .collect();
    state.files_panel.filter.insert_str("abcdef");
    state.files_panel.recompute_filter();

    let panel = Rect::new(0, 0, 56, 12);
    let layout = geometry::compute_list_layout(panel, false, false, 0).expect("layout");
    let row = layout.search_row.expect("search row");
    let input_x = row.x + 3;

    let mut dirty = false;
    handle_files_mouse_down_left(
        &MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: input_x + 1,
            row: row.y,
            modifiers: KeyModifiers::NONE,
        },
        &mut state,
        panel,
        &mut dirty,
    );
    assert!(state.files_panel.search_drag);
    assert!(dirty);

    dirty = false;
    assert!(handle_files_drag(
        &MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: input_x + 4,
            row: row.y,
            modifiers: KeyModifiers::NONE,
        },
        &mut state,
        panel,
        &mut dirty,
    ));
    assert_eq!(state.files_panel.filter.selection(), Some((1, 4)));
    assert!(dirty);

    // 滚动条 thumb 拖拽：从顶部拖到底部应滚动列表。
    state.files_panel.search_drag = false;
    state.files_panel.filter.clear();
    state.files_panel.recompute_filter();
    state.files_panel.scroll_drag = Some(0);
    dirty = false;
    assert!(handle_files_drag(
        &MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: layout.list_area.x + 1,
            row: layout.list_area.bottom().saturating_sub(1),
            modifiers: KeyModifiers::NONE,
        },
        &mut state,
        panel,
        &mut dirty,
    ));
    assert!(state.files_panel.scroll > 0);
    assert!(dirty);
}
