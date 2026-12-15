use std::collections::HashSet;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;

use crate::app::overlay::{NewWorkspace, NewWorkspaceTab, Overlay};
use crate::app::state::AppState;
use crate::config::remote::{RemoteHostConfig, RemoteSettings};
use crate::ui::{self, text, widgets};

use super::{
    NEW_WORKSPACE_BUTTONS, NewWorkspaceButton, new_workspace_button_at,
    new_workspace_remote_row_at, new_workspace_remote_scrollbar, new_workspace_shell,
    new_workspace_tab_at, new_workspace_tab_rects,
};

const SCREEN: Rect = Rect::new(0, 0, 80, 26);

fn draw_overlay(state: &AppState) -> (Vec<String>, Option<(u16, u16)>) {
    let mut terminal = Terminal::new(TestBackend::new(SCREEN.width, SCREEN.height)).expect("term");
    let mut cursor = None;
    terminal
        .draw(|frame| {
            cursor = ui::overlay::render(frame, SCREEN, state);
        })
        .expect("draw");
    let buf = terminal.backend().buffer();
    let lines = (0..SCREEN.height)
        .map(|y| {
            (0..SCREEN.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect();
    (lines, cursor)
}

fn sample_settings(count: usize) -> RemoteSettings {
    RemoteSettings {
        hosts: (0..count)
            .map(|i| RemoteHostConfig {
                id: format!("h{}", i + 1),
                name: String::new(),
                os: None,
                ip: format!("10.0.0.{}", i + 10),
                username: "deploy".into(),
                password: "pw".into(),
                host_key_fingerprint: None,
                ..Default::default()
            })
            .collect(),
    }
}

#[test]
fn new_workspace_local_renders_tabs_input_buttons_and_cursor() {
    let mut state = AppState::demo();
    state.overlay = Some(Overlay::NewWorkspace(NewWorkspace::local_with_input(
        "/test/path",
    )));
    let (lines, cursor) = draw_overlay(&state);
    assert!(cursor.is_some(), "local input must place cursor");
    let joined = lines.join("\n");
    assert!(joined.contains(text::NEW_WORKSPACE_TITLE), "{joined}");
    assert!(joined.contains(text::NEW_WORKSPACE_TAB_LOCAL), "{joined}");
    assert!(joined.contains(text::NEW_WORKSPACE_TAB_REMOTE), "{joined}");
    assert!(joined.contains("/test/path"), "{joined}");
    assert!(joined.contains(text::BUTTON_CREATE), "{joined}");
    assert!(joined.contains(text::BUTTON_CLEAR), "{joined}");
    assert!(joined.contains(text::BUTTON_CANCEL), "{joined}");
}

#[test]
fn new_workspace_local_renders_placeholder_when_empty() {
    let mut state = AppState::demo();
    state.overlay = Some(Overlay::NewWorkspace(NewWorkspace::local_only()));
    let (lines, _) = draw_overlay(&state);
    let joined = lines.join("\n");
    assert!(joined.contains(text::NEW_WORKSPACE_PLACEHOLDER), "{joined}");
}

#[test]
fn new_workspace_tabs_and_buttons_hit_their_cells() {
    let mut dialog = NewWorkspace::new(&sample_settings(2), &HashSet::new());
    let shell = new_workspace_shell(SCREEN, &dialog).expect("local fits");
    let (local_rect, remote_rect) = new_workspace_tab_rects(&shell).expect("tabs");
    assert_eq!(
        new_workspace_tab_at(&shell, local_rect.x, local_rect.y),
        Some(NewWorkspaceTab::Local)
    );
    assert_eq!(
        new_workspace_tab_at(&shell, remote_rect.x, remote_rect.y),
        Some(NewWorkspaceTab::Remote)
    );

    let button_row = shell.inner.height.saturating_sub(1);
    let buttons = widgets::modal::button_row(
        shell.inner,
        &NEW_WORKSPACE_BUTTONS,
        crate::ui::overlay::BUTTON_GAP,
        button_row,
    );
    assert_eq!(
        new_workspace_button_at(&shell, &dialog, false, buttons[0].x, buttons[0].y),
        Some(NewWorkspaceButton::Create)
    );
    assert_eq!(
        new_workspace_button_at(&shell, &dialog, false, buttons[1].x, buttons[1].y),
        Some(NewWorkspaceButton::Clear)
    );
    assert_eq!(
        new_workspace_button_at(&shell, &dialog, false, buttons[2].x, buttons[2].y),
        Some(NewWorkspaceButton::Cancel)
    );

    // Remote Tab 选中已打开主机时按钮切换为 open，且支持双行命中与滚动条排除。
    let opened = HashSet::from(["h1".to_string()]);
    dialog = NewWorkspace::new(&sample_settings(8), &opened);
    dialog.switch_tab(NewWorkspaceTab::Remote);

    let mut state = AppState::demo();
    state.overlay = Some(Overlay::NewWorkspace(dialog));
    let (lines, cursor) = draw_overlay(&state);
    assert!(cursor.is_some(), "remote search must place cursor");
    let joined = lines.join("\n");
    assert!(joined.contains(text::REMOTE_CONNECT_SECTION), "{joined}");
    assert!(joined.contains(text::REMOTE_OPENED_TAG), "{joined}");
    assert!(joined.contains(text::BUTTON_OPEN), "{joined}");
    assert!(
        joined.contains("▐"),
        "overflow list must draw scrollbar: {joined}"
    );

    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_ref() else {
        panic!("dialog");
    };
    let remote_shell = new_workspace_shell(SCREEN, dialog).expect("remote fits");
    let bar = new_workspace_remote_scrollbar(&remote_shell, dialog).expect("scrollbar");
    assert_eq!(
        new_workspace_remote_row_at(&remote_shell, dialog, bar.track.x, bar.track.y),
        None,
        "滚动条列不命中主机行"
    );
    assert_eq!(
        new_workspace_remote_row_at(&remote_shell, dialog, remote_shell.inner.x, bar.track.y),
        Some(0)
    );
    assert_eq!(
        new_workspace_remote_row_at(&remote_shell, dialog, remote_shell.inner.x, bar.track.y + 1),
        Some(0),
        "同一主机的第 2 行也应命中同一下标"
    );
    assert_eq!(
        new_workspace_remote_row_at(&remote_shell, dialog, remote_shell.inner.x, bar.track.y + 2),
        Some(1)
    );
}

#[test]
fn new_workspace_remote_prefers_custom_name_and_hides_at_ip() {
    use crate::config::remote::RemoteOs;

    let settings = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: "win-1".into(),
            name: "win-box".into(),
            os: Some(RemoteOs::Windows),
            ip: "192.168.210.61".into(),
            username: "Lenovo".into(),
            password: "pw".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    let mut dialog = NewWorkspace::new(&settings, &HashSet::new());
    dialog.switch_tab(NewWorkspaceTab::Remote);

    let mut state = AppState::demo();
    state.overlay = Some(Overlay::NewWorkspace(dialog));
    let (lines, _) = draw_overlay(&state);
    let joined = lines.join("\n");
    assert!(joined.contains("win-box"), "{joined}");
    assert!(
        joined.contains("Windows · SSH · password · port 22"),
        "{joined}"
    );
    assert!(!joined.contains("Lenovo@192.168.210.61"), "{joined}");
    assert!(!joined.contains("@192.168.210.61"), "{joined}");
}

#[test]
fn new_workspace_remote_renders_key_auth_subtitle_and_filters_by_key() {
    use crate::config::remote::{RemoteAuthType, RemoteOs};

    let settings = RemoteSettings {
        hosts: vec![
            RemoteHostConfig {
                id: "k1".into(),
                name: "prod-key".into(),
                os: Some(RemoteOs::Linux),
                ip: "10.0.1.10".into(),
                username: "ubuntu".into(),
                auth_type: RemoteAuthType::Publickey,
                private_key_path: "~/.ssh/id_ed25519".into(),
                ..Default::default()
            },
            RemoteHostConfig {
                id: "p1".into(),
                name: "prod-pw".into(),
                os: Some(RemoteOs::Linux),
                ip: "10.0.1.11".into(),
                username: "ubuntu".into(),
                password: "pw".into(),
                ..Default::default()
            },
        ],
    };
    let mut dialog = NewWorkspace::new(&settings, &HashSet::new());
    dialog.switch_tab(NewWorkspaceTab::Remote);
    dialog.remote_query.insert_str("key");

    let mut state = AppState::demo();
    state.overlay = Some(Overlay::NewWorkspace(dialog));
    let (lines, _) = draw_overlay(&state);
    let joined = lines.join("\n");
    assert!(joined.contains("prod-key"), "{joined}");
    assert!(joined.contains("Linux · SSH · key · port 22"), "{joined}");
    assert!(!joined.contains("prod-pw"), "{joined}");
}

#[test]
fn new_workspace_remote_shell_height_has_no_extra_blank_row() {
    for (count, expected_height, expected_visible) in
        [(0, 11, 1), (1, 11, 1), (2, 13, 2), (5, 19, 5), (8, 19, 5)]
    {
        let mut dialog = NewWorkspace::new(&sample_settings(count), &HashSet::new());
        dialog.switch_tab(NewWorkspaceTab::Remote);
        let shell = new_workspace_shell(SCREEN, &dialog).expect("remote fits");
        assert_eq!(shell.area.height, expected_height, "count={count}");
        let rows = super::new_workspace_remote_rows_rect(&shell).expect("rows rect");
        assert_eq!(
            usize::from(rows.height),
            expected_visible * 2,
            "list rect height must be exact multiple of 2 without extra blank row (count={count})"
        );
        assert_eq!(
            super::new_workspace_remote_max_rows(&shell),
            expected_visible,
            "count={count}"
        );
    }
}
