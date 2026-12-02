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
    assert!(title_row.contains("/MyNote"), "title_row={title_row:?}");

    // 3 层嵌套路径显示 `/a/b/c/xxx` 并在窄屏保留文件名。
    update::apply_docs_tree(
        &mut state,
        vec![
            DocFolderRecord {
                id: 1,
                parent_id: None,
                name: "a".into(),
            },
            DocFolderRecord {
                id: 2,
                parent_id: Some(1),
                name: "b".into(),
            },
            DocFolderRecord {
                id: 3,
                parent_id: Some(2),
                name: "c".into(),
            },
        ],
        vec![DocRecord {
            id: 10,
            folder_id: Some(3),
            name: "xxx".into(),
            content: "# Heading".into(),
            updated_at: 10,
        }],
    );
    let nested_buf = render_screen(&state, 120, 24);
    let nested_title = line_text(&nested_buf, view.right_panel, view.right_panel.y + 2);
    assert!(
        nested_title.contains("/a/b/c/xxx"),
        "nested_title={nested_title:?}"
    );
    assert_eq!(text::truncate_left_to_width("/a/b/c/xxx", 7), "…/c/xxx");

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

#[test]
fn docs_tree_divider_joins_right_outer_border_and_search_drag_clamps() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Docs;
    state.set_focus(FocusedContainer::Docs);
    state.prompt_width = 40;
    state.docs_panel.search.insert_str("alpha");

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
    let buf = render_screen(&state, 120, 24);
    let body = docs_text_rect(view.right_panel);
    let divider_y = body.y + 1;

    // P1-13: 左外框画 `├`，正文与滚动条槽全画 `─`，真正右外框画 `┤`。
    assert_eq!(
        buf[(view.right_panel.x, divider_y)].symbol(),
        text::DIVIDER_LEFT_JOIN
    );
    assert_eq!(buf[(body.right(), divider_y)].symbol(), text::DIVIDER_MID);
    assert_eq!(
        buf[(view.right_panel.right() - 1, divider_y)].symbol(),
        text::DIVIDER_RIGHT_JOIN
    );

    // P2-3: 搜索框拖拽左越界钳到 0、右越界钳到文本末尾。
    assert_eq!(
        crate::ui::right_panel::docs::tree::search_char_at_clamped(body, &state.docs_panel, 0),
        Some(0)
    );
    assert_eq!(
        crate::ui::right_panel::docs::tree::search_char_at_clamped(
            body,
            &state.docs_panel,
            body.right() + 10,
        ),
        Some(5)
    );
}

#[test]
fn docs_editor_hides_cursor_on_zero_text_area_and_save_dot_aligns_with_prompt() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Docs;
    state.set_focus(FocusedContainer::Docs);
    update::apply_docs_tree(
        &mut state,
        vec![],
        vec![DocRecord {
            id: 10,
            folder_id: None,
            name: "Note".into(),
            content: "abc".into(),
            updated_at: 10,
        }],
    );
    assert!(update::edit_docs_item(&mut state, 10));

    // P2-5: 极矮或极窄面板（text_area 零高/零宽）下不得返回落在边框/分割线上的硬件光标。
    for tiny in [Rect::new(0, 0, 12, 2), Rect::new(0, 0, 2, 10)] {
        let text_area = docs_text_rect(tiny);
        assert!(text_area.width == 0 || text_area.height == 0);
        let mut terminal = Terminal::new(TestBackend::new(tiny.width, tiny.height))
            .expect("test backend is infallible");
        let mut cursor = None;
        terminal
            .draw(|frame| {
                cursor = crate::ui::right_panel::docs::render_body(frame, tiny, &state);
            })
            .expect("draw succeeds");
        assert_eq!(cursor, None);
    }

    // P3-8: Docs Save 状态点列位与 Prompt Save 一致（bar.right() - 1）。
    let panel = Rect::new(0, 0, 40, 20);
    let docs_save = docs_toolbar_button_rect(panel, DocsToolbarButton::Save, DocsMode::Editor)
        .expect("docs save");
    let prompt_save = crate::ui::right_panel::prompt::geometry::prompt_toolbar_button_rect(
        panel,
        crate::ui::right_panel::prompt::geometry::PromptToolbarButton::Save,
        crate::app::prompt::PromptMode::Editor,
        None,
    )
    .expect("prompt save");
    assert_eq!(docs_save, prompt_save);
}

#[test]
fn docs_hides_ref_dir_button_when_active_workspace_is_remote() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Docs;
    update::apply_docs_tree(
        &mut state,
        vec![],
        vec![DocRecord {
            id: 10,
            folder_id: None,
            name: "Note".into(),
            content: "abc".into(),
            updated_at: 10,
        }],
    );
    assert!(update::edit_docs_item(&mut state, 10));
    state
        .workspaces
        .push(crate::app::state::Workspace::single_remote(
            "win-box".into(),
            crate::app::state::WorkspaceRemote {
                host_id: "h1".into(),
                display_target: "root@10.0.0.1".into(),
                scope_key: std::path::PathBuf::from("remote://h1"),
                host_available: true,
            },
        ));
    let panel = Rect::new(0, 0, 50, 20);
    let folders_rect =
        docs_toolbar_button_rect(panel, DocsToolbarButton::Folders, DocsMode::Editor)
            .expect("folders rect");
    let cx = folders_rect.x + 1;
    let cy = folders_rect.y;

    // 本地工作区：命中 [refDir] 按钮。
    state.active_workspace = 0;
    assert_eq!(
        crate::ui::right_panel::docs::frame::docs_toolbar_button_at(panel, &state, cx, cy),
        Some(DocsToolbarButton::Folders)
    );

    // 远程工作区：隐藏 [refDir]，不再命中按钮。
    state.active_workspace = 1;
    assert_eq!(
        crate::ui::right_panel::docs::frame::docs_toolbar_button_at(panel, &state, cx, cy),
        None
    );
}
