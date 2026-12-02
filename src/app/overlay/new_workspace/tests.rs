use std::collections::HashSet;

use crate::config::remote::{RemoteHostConfig, RemoteSettings};

use super::{NewWorkspace, NewWorkspaceTab};

fn sample_settings() -> RemoteSettings {
    RemoteSettings {
        hosts: vec![
            RemoteHostConfig {
                id: "h1".into(),
                name: String::new(),
                os: None,
                ip: "192.168.1.10".into(),
                username: "root".into(),
                password: "pw".into(),
                host_key_fingerprint: None,
            },
            RemoteHostConfig {
                id: "h2".into(),
                name: String::new(),
                os: None,
                ip: "10.0.0.8:2222".into(),
                username: "deploy".into(),
                password: "pw".into(),
                host_key_fingerprint: None,
            },
        ],
    }
}

#[test]
fn new_workspace_defaults_to_local_and_routes_active_input_by_tab() {
    let opened = HashSet::from(["h2".to_string()]);
    let mut dialog = NewWorkspace::new(&sample_settings(), &opened);
    assert_eq!(dialog.tab, NewWorkspaceTab::Local);
    assert!(!dialog.remote_rows[0].opened);
    assert!(dialog.remote_rows[1].opened);

    dialog.active_input_mut().insert_str("/tmp/proj");
    assert_eq!(dialog.input.text(), "/tmp/proj");
    assert_eq!(dialog.remote_query.text(), "");

    dialog.active_input_mut().select_all();
    assert!(dialog.switch_tab(NewWorkspaceTab::Remote));
    assert!(!dialog.input.has_selection(), "切 Tab 应清理旧选区");
    dialog.active_input_mut().insert_str("2222");
    assert_eq!(dialog.remote_query.text(), "2222");
    assert_eq!(dialog.filtered_remote_indices(), vec![1]);
    assert_eq!(
        dialog.selected_remote_host().map(|r| r.id.as_str()),
        Some("h2")
    );
}

#[test]
fn new_workspace_remote_selection_wraps_scrolls_and_refreshes_hosts() {
    let mut dialog = NewWorkspace::new(&sample_settings(), &HashSet::new());
    assert!(dialog.switch_tab(NewWorkspaceTab::Remote));

    assert!(dialog.move_remote_selection(-1));
    assert_eq!(dialog.remote_selected, 1);
    assert!(dialog.move_remote_selection(1));
    assert_eq!(dialog.remote_selected, 0);

    // 仅 2 条且 visible=2 时无溢出不滚动；visible=1 时可滚。
    assert!(!dialog.scroll_remote_viewport(1, 0, 2));
    assert!(dialog.scroll_remote_viewport(1, 0, 1));
    assert_eq!(dialog.remote_viewport, Some(1));
    assert!(dialog.set_remote_viewport(0, 1));
    assert_eq!(dialog.remote_viewport, Some(0));

    // 搜索词过滤后热刷新仅保留 1 台主机，自动钳制选中与视口。
    let narrowed = RemoteSettings {
        hosts: vec![sample_settings().hosts[0].clone()],
    };
    let opened = HashSet::from(["h1".to_string()]);
    dialog.remote_selected = 1;
    dialog.remote_viewport = Some(1);
    dialog.refresh_remote_hosts(&narrowed, &opened);
    assert_eq!(dialog.remote_selected, 0);
    assert_eq!(dialog.remote_viewport, Some(0));
    assert!(dialog.remote_rows[0].opened);

    assert!(!dialog.clear_remote_query());
    dialog.remote_query.insert_str("root");
    assert!(dialog.clear_remote_query());
    assert_eq!(dialog.remote_query.text(), "");
}
