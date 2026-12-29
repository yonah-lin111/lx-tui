use std::path::PathBuf;

use crate::app::state::{WorkspaceHistoryEntry, WorkspaceMode, WorkspaceRemote};

use super::*;

#[test]
fn active_remote_workspace_renders_diamond_magenta_error_and_hover_fg() {
    let mut state = AppState::demo();
    let remote_ok = Workspace::single_remote(
        "root@10.0.0.1".into(),
        WorkspaceRemote {
            host_id: "h1".into(),
            display_target: "root@10.0.0.1".into(),
            scope_key: PathBuf::from("remote://h1"),
            host_available: true,
        },
    );
    let remote_bad = Workspace::single_remote(
        "ops@10.0.0.2".into(),
        WorkspaceRemote {
            host_id: "h2".into(),
            display_target: "ops@10.0.0.2".into(),
            scope_key: PathBuf::from("remote://h2"),
            host_available: false,
        },
    );
    state.workspaces.push(remote_ok);
    state.workspaces.push(remote_bad);
    state.active_workspace = 1;
    state.workspace_hover = Some(1);

    let buf = render_buffer(&state);
    let lines = render_lines(&state);
    let row_ok_y = lines
        .iter()
        .position(|line| line.contains("root@10.0.0.1"))
        .expect("ok row") as u16;
    let row_bad_y = lines
        .iter()
        .position(|line| line.contains("ops@10.0.0.2"))
        .expect("bad row") as u16;

    assert!(lines[usize::from(row_ok_y)].contains(&format!(
        "{} {} root@10.0.0.1",
        text::AGENT_SELECTED_MARKER,
        text::WORKSPACE_REMOTE_ICON
    )));
    let icon_x = (0..buf.area.width)
        .find(|&x| buf[(x, row_ok_y)].symbol() == text::WORKSPACE_REMOTE_ICON)
        .expect("icon cell");
    assert_eq!(buf[(icon_x, row_ok_y)].fg, Color::Magenta);
    assert_eq!(buf[(icon_x, row_ok_y)].bg, Color::Indexed(240));
    assert!(!buf[(icon_x, row_ok_y)].modifier.contains(Modifier::BOLD));
    // 当前激活的远程工作区名称使用亮洋红加粗，与未激活远程项区分。
    assert_eq!(buf[(icon_x + 2, row_ok_y)].fg, Color::LightMagenta);
    assert!(
        buf[(icon_x + 2, row_ok_y)]
            .modifier
            .contains(Modifier::BOLD)
    );

    let bad_icon_x = (0..buf.area.width)
        .find(|&x| buf[(x, row_bad_y)].symbol() == text::WORKSPACE_REMOTE_ICON)
        .expect("bad icon cell");
    assert_eq!(buf[(bad_icon_x, row_bad_y)].fg, Color::Red);
    assert_eq!(buf[(bad_icon_x + 2, row_bad_y)].fg, Color::Red);
}

#[test]
fn history_remote_workspace_renders_diamond_magenta_and_missing_red() {
    let mut state = AppState::demo();
    state.workspace_history.mode = WorkspaceMode::History;
    state.workspace_history.entries = vec![
        WorkspaceHistoryEntry {
            name: "root@10.0.0.1".into(),
            path: PathBuf::from("remote://h1"),
            exists: true,
            name_is_manual: false,
            position: 0,
            trusted: true,
            git: None,
            remote_host_id: Some("h1".into()),
        },
        WorkspaceHistoryEntry {
            name: "gone@10.0.0.9".into(),
            path: PathBuf::from("remote://h9"),
            exists: false,
            name_is_manual: false,
            position: 1,
            trusted: true,
            git: None,
            remote_host_id: Some("h9".into()),
        },
    ];
    state.workspace_history.hover = Some(0);

    let buf = render_buffer(&state);
    let lines = render_lines(&state);
    let y0 = lines
        .iter()
        .position(|line| line.contains("root@10.0.0.1"))
        .expect("history row 0") as u16;
    let y1 = lines
        .iter()
        .position(|line| line.contains("gone@10.0.0.9"))
        .expect("history row 1") as u16;

    let icon0_x = (0..buf.area.width)
        .find(|&x| buf[(x, y0)].symbol() == text::WORKSPACE_REMOTE_ICON)
        .expect("icon 0");
    assert_eq!(buf[(icon0_x, y0)].fg, Color::Magenta);
    assert_eq!(buf[(icon0_x, y0)].bg, Color::Indexed(240));

    let icon1_x = (0..buf.area.width)
        .find(|&x| buf[(x, y1)].symbol() == text::WORKSPACE_REMOTE_ICON)
        .expect("icon 1");
    assert_eq!(buf[(icon1_x, y1)].fg, Color::Red);
    assert_eq!(buf[(icon1_x + 2, y1)].fg, Color::Red);
}
