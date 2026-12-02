use crate::app::actions::OverlayKey;
use crate::app::effects::Effect;
use crate::app::overlay::{NewWorkspaceTab, Overlay};
use crate::app::state::AppState;
use crate::app::state::todo::TodoScope;
use crate::app::update::{
    apply_overlay_key, apply_overlay_paste, clear_new_workspace_input, open_new_workspace_dialog,
    switch_new_workspace_tab, sync_remote_workspaces_with_config,
};
use crate::config::remote::{RemoteHostConfig, RemoteSettings};

fn state_with_remote_hosts() -> AppState {
    let mut state = AppState::demo();
    state.remote_config = RemoteSettings {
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
    };
    state
}

#[test]
fn new_workspace_dialog_switches_tabs_via_tab_and_empty_arrows() {
    let mut state = state_with_remote_hosts();
    open_new_workspace_dialog(&mut state);
    assert!(matches!(
        state.overlay,
        Some(Overlay::NewWorkspace(ref d)) if d.tab == NewWorkspaceTab::Local
    ));

    apply_overlay_key(&mut state, OverlayKey::Tab);
    assert!(matches!(
        state.overlay,
        Some(Overlay::NewWorkspace(ref d)) if d.tab == NewWorkspaceTab::Remote
    ));

    // 输入为空时 ← 切回 Local。
    apply_overlay_key(&mut state, OverlayKey::Left);
    assert!(matches!(
        state.overlay,
        Some(Overlay::NewWorkspace(ref d)) if d.tab == NewWorkspaceTab::Local
    ));

    // 输入非空时 ← / → 仅移动光标，不切 Tab。
    apply_overlay_key(&mut state, OverlayKey::Char('a'));
    apply_overlay_key(&mut state, OverlayKey::Right);
    assert!(matches!(
        state.overlay,
        Some(Overlay::NewWorkspace(ref d)) if d.tab == NewWorkspaceTab::Local
    ));

    assert!(switch_new_workspace_tab(
        &mut state,
        NewWorkspaceTab::Remote
    ));
    assert!(apply_overlay_paste(&mut state, "deploy"));
    let Some(Overlay::NewWorkspace(d)) = state.overlay.as_ref() else {
        panic!("dialog open");
    };
    assert_eq!(d.remote_query.text(), "deploy");
    assert_eq!(d.filtered_remote_indices(), vec![1]);
    assert!(clear_new_workspace_input(&mut state));
    let Some(Overlay::NewWorkspace(d)) = state.overlay.as_ref() else {
        panic!("dialog open");
    };
    assert_eq!(d.remote_query.text(), "");
}

#[test]
fn new_workspace_remote_tab_creates_once_and_switches_on_reselect() {
    let mut state = state_with_remote_hosts();
    open_new_workspace_dialog(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Tab);
    apply_overlay_key(&mut state, OverlayKey::Down); // 高亮 h2 (deploy@10.0.0.8:2222)
    apply_overlay_key(&mut state, OverlayKey::Enter);

    assert!(state.overlay.is_none());
    assert_eq!(state.workspaces.len(), 2);
    assert_eq!(state.active_workspace, 1);
    let ws = &state.workspaces[1];
    assert!(ws.is_remote());
    assert!(ws.is_remote_available());
    assert_eq!(ws.name, "deploy@10.0.0.8:2222");
    assert_eq!(ws.cwd, None);
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace("remote://h2".into())
    );
    assert!(state.effects.iter().any(|eff| matches!(
        eff,
        Effect::RecordWorkspace { path, name }
            if path == std::path::Path::new("remote://h2") && name == "deploy@10.0.0.8:2222"
    )));
    assert!(state.effects.iter().any(|eff| matches!(
        eff,
        Effect::RestoreWorkspaceLayout { path }
            if path == std::path::Path::new("remote://h2")
    )));

    // 切回本地工作区 0，再重选 h2：直接切换激活，不创建第 3 个工作区。
    crate::app::update::switch_workspace(&mut state, 0);
    open_new_workspace_dialog(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Tab);
    apply_overlay_key(&mut state, OverlayKey::Down);
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert_eq!(state.workspaces.len(), 2);
    assert_eq!(state.active_workspace, 1);
}

#[test]
fn sync_remote_workspaces_with_config_updates_target_and_availability() {
    let mut state = state_with_remote_hosts();
    open_new_workspace_dialog(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Tab);
    apply_overlay_key(&mut state, OverlayKey::Enter); // 创建 h1 (root@192.168.1.10)

    state.remote_config = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: "h1".into(),
            name: String::new(),
            os: None,
            ip: "192.168.1.99:2200".into(),
            username: "admin".into(),
            password: "pw".into(),
            host_key_fingerprint: None,
        }],
    };
    assert!(sync_remote_workspaces_with_config(&mut state));
    assert_eq!(state.workspaces[1].name, "admin@192.168.1.99:2200");
    assert!(state.workspaces[1].is_remote_available());

    // 主机被删除 -> 标为不可用，保留历史名。
    state.remote_config = RemoteSettings::default();
    assert!(sync_remote_workspaces_with_config(&mut state));
    assert!(!state.workspaces[1].is_remote_available());
    assert_eq!(state.workspaces[1].name, "admin@192.168.1.99:2200");
}
