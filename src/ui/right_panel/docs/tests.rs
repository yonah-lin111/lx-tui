//! Docs 面板渲染与几何单测：工具栏、树视图、编辑视图、滚动条、底边框 `Global` 且无 `[pin]`。

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;

use crate::app::docs::DocsMode;
use crate::app::state::{AppState, FocusedContainer, RightTab};
use crate::app::update;
use crate::db::{DocFolderRecord, DocRecord};
use crate::ui;
use crate::ui::right_panel::docs::geometry::{
    DocsToolbarButton, docs_text_rect, docs_toolbar_button_rect,
};
use crate::ui::text;

fn render_screen(state: &AppState, width: u16, height: u16) -> ratatui::buffer::Buffer {
    let mut config = ui::test_support::desktop_config();
    config.narrow_width = 50;
    let mut terminal =
        Terminal::new(TestBackend::new(width, height)).expect("test backend is infallible");
    terminal
        .draw(|frame| ui::render(frame, state, &config))
        .expect("draw succeeds");
    terminal.backend().buffer().clone()
}

fn line_text(buf: &ratatui::buffer::Buffer, area: Rect, y: u16) -> String {
    (area.x..area.right())
        .map(|x| buf[(x, y)].symbol())
        .collect()
}

#[test]
fn docs_tree_renders_toolbar_search_empty_and_nodes_with_global_bottom_without_pin() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Docs;
    state.set_focus(FocusedContainer::Docs);
    state.prompt_width = 40;
    let config = ui::test_support::desktop_config();
    let view = ui::layout::compute(
        Rect::new(0, 0, 120, 24),
        &config,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    );

    // 1. 空树渲染 `no docs yet`、工具栏 `[/]` 与 `[+]`、底栏 `Global` 且无 `[pin]`。
    let buf = render_screen(&state, 120, 24);
    let bottom = line_text(&buf, view.right_panel, view.right_panel.bottom() - 1);
    assert!(
        bottom.contains(text::TODO_SCOPE_GLOBAL),
        "bottom={bottom:?}"
    );
    assert!(
        !bottom.contains(text::PROMPT_UNPINNED_LABEL),
        "bottom={bottom:?}"
    );
    assert!(
        !bottom.contains(text::PROMPT_PINNED_LABEL),
        "bottom={bottom:?}"
    );
    assert!(!ui::prompt_pin_at(
        &view,
        &state,
        view.right_panel.right() - 6,
        view.right_panel.bottom() - 1
    ));

    let toolbar_y = view.right_panel.y + 1;
    let toolbar = line_text(&buf, view.right_panel, toolbar_y);
    assert!(
        toolbar.contains(text::PROMPT_MODE_EDIT_LABEL),
        "toolbar={toolbar:?}"
    );
    assert!(
        toolbar.contains(text::DOCS_NEW_BUTTON_LABEL),
        "toolbar={toolbar:?}"
    );

    let body = docs_text_rect(view.right_panel);
    let search_line = line_text(&buf, body, body.y);
    assert!(
        search_line.contains(text::DOCS_TREE_SEARCH_PLACEHOLDER),
        "search={search_line:?}"
    );
    let empty_line = line_text(&buf, body, body.y + 2);
    assert!(
        empty_line.contains(text::DOCS_TREE_EMPTY),
        "empty={empty_line:?}"
    );

    // 2. 注入 2 层文件夹与文档：渲染折叠三角、树形连接符与节点名。
    update::apply_docs_tree(
        &mut state,
        vec![
            DocFolderRecord {
                id: 1,
                parent_id: None,
                name: "FolderA".into(),
            },
            DocFolderRecord {
                id: 2,
                parent_id: Some(1),
                name: "SubB".into(),
            },
        ],
        vec![DocRecord {
            id: 10,
            folder_id: Some(2),
            name: "DeepNote".into(),
            content: "# Title\nBody".into(),
            updated_at: 10,
        }],
    );
    let buf2 = render_screen(&state, 120, 24);
    let r0 = line_text(&buf2, body, body.y + 2);
    let r1 = line_text(&buf2, body, body.y + 3);
    let r2 = line_text(&buf2, body, body.y + 4);
    assert!(r0.contains("FolderA"), "r0={r0:?}");
    assert!(r1.contains("SubB"), "r1={r1:?}");
    assert!(r2.contains("DeepNote"), "r2={r2:?}");
}

#[test]
fn docs_editor_renders_title_toolbar_and_markdown_body() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Docs;
    state.set_focus(FocusedContainer::Docs);
    state.prompt_width = 40;
    update::apply_docs_tree(
        &mut state,
        vec![],
        vec![DocRecord {
            id: 10,
            folder_id: None,
            name: "MyNote".into(),
            content: "# Heading".into(),
            updated_at: 10,
        }],
    );
    let config = ui::test_support::desktop_config();
    let view = ui::layout::compute(
        Rect::new(0, 0, 120, 24),
        &config,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    );
    let body = docs_text_rect(view.right_panel);
    state.docs.resize(body.width, body.height);
    assert!(update::edit_docs_item(&mut state, 10));
    assert_eq!(state.docs_panel.mode, DocsMode::Editor);
    let buf = render_screen(&state, 120, 24);
    let toolbar = line_text(&buf, view.right_panel, view.right_panel.y + 1);
    assert!(
        toolbar.contains(text::PROMPT_MODE_LIST_LABEL),
        "toolbar={toolbar:?}"
    );
    assert!(
        toolbar.contains(text::PROMPT_FOLDERS_LABEL),
        "toolbar={toolbar:?}"
    );
    assert!(
        toolbar.contains(text::PROMPT_SAVE_DOT),
        "toolbar={toolbar:?}"
    );

    let title_row = line_text(&buf, view.right_panel, view.right_panel.y + 2);
    assert!(title_row.contains("MyNote"), "title_row={title_row:?}");

    let content_line = line_text(&buf, body, body.y);
    assert!(
        content_line.contains("# Heading"),
        "content={content_line:?}"
    );

    // 窄屏退让先藏 [refDir] 与 Undo/Redo，仍保留 [≡] 与 ●。
    let narrow = Rect::new(0, 0, 14, 12);
    assert!(docs_toolbar_button_rect(narrow, DocsToolbarButton::Mode, DocsMode::Editor).is_some());
    assert!(docs_toolbar_button_rect(narrow, DocsToolbarButton::Save, DocsMode::Editor).is_some());
    assert!(
        docs_toolbar_button_rect(narrow, DocsToolbarButton::Folders, DocsMode::Editor).is_none()
    );
}
