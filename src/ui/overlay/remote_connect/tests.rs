use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::overlay::RemoteConnectDialog;
use crate::config::remote::{RemoteHostConfig, RemoteSettings};
use crate::tiling::PaneId;
use crate::ui::text;

use super::*;

const SCREEN: Rect = Rect {
    x: 0,
    y: 0,
    width: 100,
    height: 30,
};

fn settings(count: usize) -> RemoteSettings {
    RemoteSettings {
        hosts: (0..count)
            .map(|idx| RemoteHostConfig {
                id: format!("remote-{idx}"),
                name: String::new(),
                os: None,
                ip: if idx % 2 == 0 {
                    format!("192.168.1.{}", 10 + idx)
                } else {
                    format!("10.0.0.{}:2222", 10 + idx)
                },
                username: format!("user{idx}"),
                password: "secret".into(),
                host_key_fingerprint: None,
                ..Default::default()
            })
            .collect(),
    }
}

fn draw(
    dialog: &RemoteConnectDialog,
    width: u16,
    height: u16,
) -> (Vec<String>, Buffer, Option<(u16, u16)>) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test backend");
    let mut cursor = None;
    terminal
        .draw(|frame| {
            cursor = render_remote_connect(frame, frame.area(), dialog);
        })
        .expect("draw succeeds");
    let buffer = terminal.backend().buffer().clone();
    let lines = (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect()
        })
        .collect();
    (lines, buffer, cursor)
}

#[test]
fn shell_height_grows_with_rows_and_clamps_like_agent_title() {
    let empty = remote_connect_shell(SCREEN, 0).expect("empty fits");
    assert_eq!(empty.area.width, 56);
    assert_eq!(empty.area.height, 9);

    let two = remote_connect_shell(SCREEN, 2).expect("two fits");
    assert_eq!(two.area.height, 11);
    assert_eq!(remote_connect_max_rows(&two), 2);

    let many = remote_connect_shell(SCREEN, 12).expect("many fits");
    assert_eq!(many.area.height, 17);
    assert_eq!(remote_connect_max_rows(&many), 5);
}

#[test]
fn row_and_scrollbar_hit_testing_work_on_scrolled_list() {
    let mut dialog = RemoteConnectDialog::new(0, 0, PaneId::alloc(), &settings(8), None);
    dialog.selected = 6;
    let shell = remote_connect_shell(SCREEN, dialog.rows.len()).expect("shell fits");
    let bar = remote_connect_scrollbar(&shell, &dialog).expect("scrollbar shown when > 5");
    assert_eq!(remote_connect_visible_start(&dialog, 5), 2);

    // 双行条目两行都命中同一过滤下标。
    let area = remote_connect_rows_rect(&shell).expect("rows area");
    assert_eq!(
        remote_connect_row_at(&shell, &dialog, area.x + 1, area.y),
        Some(2)
    );
    assert_eq!(
        remote_connect_row_at(&shell, &dialog, area.x + 1, area.y + 1),
        Some(2)
    );
    assert_eq!(
        remote_connect_row_at(&shell, &dialog, area.x + 1, area.y + 2),
        Some(3)
    );

    // 滚动条轨道列不命中条目。
    assert_eq!(
        remote_connect_row_at(&shell, &dialog, bar.track.x, bar.track.y),
        None
    );
}

#[test]
fn button_hit_testing_maps_connect_clear_cancel() {
    let shell = remote_connect_shell(SCREEN, 2).expect("shell");
    let button_y = shell.inner.bottom() - 1;
    let rects = widgets::modal::button_row(
        shell.inner,
        &REMOTE_CONNECT_BUTTONS,
        BUTTON_GAP,
        shell.inner.height - 1,
    );
    assert_eq!(
        remote_connect_button_at(&shell, rects[0].x, button_y),
        Some(RemoteConnectButton::Connect)
    );
    assert_eq!(
        remote_connect_button_at(&shell, rects[1].x, button_y),
        Some(RemoteConnectButton::Clear)
    );
    assert_eq!(
        remote_connect_button_at(&shell, rects[2].x, button_y),
        Some(RemoteConnectButton::Cancel)
    );
}

#[test]
fn renders_empty_state_no_match_state_and_connected_badge() {
    // 1. 空配置态
    let empty_dialog = RemoteConnectDialog::new(0, 0, PaneId::alloc(), &settings(0), None);
    let (lines, _, cursor) = draw(&empty_dialog, SCREEN.width, SCREEN.height);
    let body = lines.join("\n");
    assert!(body.contains(text::REMOTE_CONNECT_TITLE), "{body}");
    assert!(body.contains(text::REMOTE_CONNECT_EMPTY), "{body}");
    assert!(body.contains(text::BUTTON_CONNECT), "{body}");
    assert!(cursor.is_some());

    // 2. 已连接标注 + 端口展示
    let connected_dialog =
        RemoteConnectDialog::new(0, 0, PaneId::alloc(), &settings(2), Some("remote-1"));
    let (lines, _, _) = draw(&connected_dialog, SCREEN.width, SCREEN.height);
    let body = lines.join("\n");
    assert!(body.contains("user1@10.0.0.11:2222"), "{body}");
    assert!(body.contains(text::REMOTE_CONNECTED_TAG), "{body}");
    assert!(body.contains("SSH · password · port 2222"), "{body}");

    // 2.5 公钥认证主机次行标注与按 key 过滤
    let mut key_settings = settings(2);
    key_settings.hosts[0].auth_type = crate::config::remote::RemoteAuthType::Publickey;
    key_settings.hosts[0].private_key_path = "~/.ssh/id_ed25519".into();
    let mut key_dialog = RemoteConnectDialog::new(0, 0, PaneId::alloc(), &key_settings, None);
    key_dialog.query.insert_str("key");
    let (lines, _, _) = draw(&key_dialog, SCREEN.width, SCREEN.height);
    let body = lines.join("\n");
    assert!(body.contains("SSH · key · port 22"), "{body}");
    assert!(!body.contains("user1@10.0.0.11:2222"), "{body}");

    // 3. 搜索无匹配态
    let mut no_match = RemoteConnectDialog::new(0, 0, PaneId::alloc(), &settings(2), None);
    no_match.query.insert_str("zzz");
    let (lines, _, _) = draw(&no_match, SCREEN.width, SCREEN.height);
    let body = lines.join("\n");
    assert!(body.contains(text::REMOTE_CONNECT_NO_MATCH), "{body}");
}

#[test]
fn tiny_screen_degrades_without_panic() {
    let dialog = RemoteConnectDialog::new(0, 0, PaneId::alloc(), &settings(3), None);
    let (_lines, _, _) = draw(&dialog, 20, 6);
}

#[test]
fn scrollbar_track_height_clamps_to_rendered_double_rows_on_odd_list_height() {
    let dialog = RemoteConnectDialog::new(0, 0, PaneId::alloc(), &settings(8), None);
    // inner.height = 8 -> list_height = 5 -> visible = 2 -> 实际双行区高 4 行，滚动条轨道应夹在 4。
    let shell = widgets::modal::ModalShell {
        area: Rect::new(0, 0, 56, 12),
        inner: Rect::new(2, 3, 52, 8),
    };
    let bar = remote_connect_scrollbar(&shell, &dialog).expect("scrollbar");
    assert_eq!(remote_connect_max_rows(&shell), 2);
    assert_eq!(bar.track.height, 4);
}

#[test]
fn selected_connected_badge_keeps_accent_foreground_on_selection_bg() {
    let dialog = RemoteConnectDialog::new(0, 0, PaneId::alloc(), &settings(2), Some("remote-0"));
    assert_eq!(dialog.selected, 0);
    let (lines, buffer, _) = draw(&dialog, SCREEN.width, SCREEN.height);
    let row_y = lines
        .iter()
        .position(|line| line.contains(text::REMOTE_CONNECTED_TAG))
        .expect("connected badge rendered");
    let tag_x = (0..buffer.area.width)
        .find(|&x| {
            let candidate: String = (x..buffer.area.width)
                .take(text::REMOTE_CONNECTED_TAG.len())
                .map(|cx| buffer[(cx, row_y as u16)].symbol())
                .collect();
            candidate == text::REMOTE_CONNECTED_TAG
        })
        .expect("badge column");
    let cell = &buffer[(tag_x, row_y as u16)];
    assert_eq!(cell.fg, style::accent().fg.expect("accent fg"));
    assert_eq!(
        cell.bg,
        style::overlay_selection().bg.expect("selection bg")
    );
}
