use std::collections::HashMap;
use std::path::PathBuf;

use super::*;

#[test]
fn allocate_virtual_pane_isolates_distinct_workspaces_without_clobbering_cwd() {
    let mut state = AppState::demo_lx();
    let mut session_panes = HashMap::new();
    let ws_a = PathBuf::from("/tmp/lx-ws-alpha");
    let ws_b = PathBuf::from("/tmp/lx-ws-beta");

    let req_a = StartTurnRequest {
        prompt: "alpha".into(),
        model: None,
        env: crate::daemon::protocol::ClientTurnEnv {
            workspace: ws_a.clone(),
            cwd: ws_a.clone(),
            entry_mode: "hybrid".into(),
            ..Default::default()
        },
        attachments: Vec::new(),
    };
    let req_b = StartTurnRequest {
        prompt: "beta".into(),
        model: None,
        env: crate::daemon::protocol::ClientTurnEnv {
            workspace: ws_b.clone(),
            cwd: ws_b.clone(),
            entry_mode: "hybrid".into(),
            ..Default::default()
        },
        attachments: Vec::new(),
    };

    let pane_a = allocate_virtual_pane(&mut state, &mut session_panes, Some("s-a"), &req_a);
    session_panes.insert("s-a".into(), pane_a);
    let pane_b = allocate_virtual_pane(&mut state, &mut session_panes, Some("s-b"), &req_b);
    session_panes.insert("s-b".into(), pane_b);

    assert_ne!(pane_a, pane_b);
    assert_eq!(
        state.workspace_cwd_for_pane(pane_a).as_deref(),
        Some(ws_a.as_path())
    );
    assert_eq!(
        state.workspace_cwd_for_pane(pane_b).as_deref(),
        Some(ws_b.as_path())
    );

    // 同会话复用自身窗格且不干扰另一工作区。
    let pane_a2 = allocate_virtual_pane(&mut state, &mut session_panes, Some("s-a"), &req_a);
    assert_eq!(pane_a2, pane_a);
    assert_eq!(
        state.workspace_cwd_for_pane(pane_b).as_deref(),
        Some(ws_b.as_path())
    );
}
