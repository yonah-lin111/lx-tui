//! 单元测试；仅测试构建编译。
use super::*;
use crate::app::state::WorkspaceGit;
use crate::app::state::pane::{AgentSessionBinding, PendingAgentLaunch};
use crate::detect::{AgentState, PaneAgentSnapshot};
use crate::git::WorktreeEntry;
use std::path::Path;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lx-tui-event-agent-wt-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::canonicalize(&dir).unwrap_or(dir)
}

fn setup_git_state(root: &Path, wt_path: &Path) -> (AppState, PaneId) {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    state.workspaces[0].cwd = Some(root.to_path_buf());
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: root.to_path_buf(),
        checkout_path: root.to_path_buf(),
        is_linked: false,
        branch: Some("main".into()),
        main_branch: Some("main".into()),
    });
    state.repo_worktrees.insert(
        root.to_path_buf(),
        vec![
            WorktreeEntry {
                path: root.to_path_buf(),
                branch: Some("main".into()),
                is_bare: false,
            },
            WorktreeEntry {
                path: wt_path.to_path_buf(),
                branch: Some("feat-wt".into()),
                is_bare: false,
            },
        ],
    );
    (state, pane)
}

#[test]
fn apply_cwd_updates_separates_session_cwd_and_rejects_stale_pid_or_session() {
    let root = temp_dir("stale");
    let wt = root.join("wt-b");
    std::fs::create_dir_all(&wt).expect("mkdir");
    let (mut state, pane) = setup_git_state(&root, &wt);
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Working,
            title: None,
        });
        target.terminal_agent_pid = Some(100);
        target.terminal_agent_cwd = Some(wt.clone());
        target.set_agent_session(
            AgentKind::Codex,
            Some(AgentSessionBinding {
                session_id: "sess-1".into(),
                title: None,
                manual: false,
            }),
        );
    }

    // PID 或 session_id 不一致时忽略过时回投。
    assert!(!apply_cwd_updates(
        &mut state,
        vec![
            SessionCwdUpdate {
                pane,
                kind: AgentKind::Codex,
                cwd: root.clone(),
                expected_pid: Some(99),
                expected_session_id: Some("sess-1".into()),
            },
            SessionCwdUpdate {
                pane,
                kind: AgentKind::Codex,
                cwd: root.clone(),
                expected_pid: Some(100),
                expected_session_id: Some("sess-old".into()),
            },
        ],
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .terminal_session_cwd
            .is_none()
    );

    // 合法回投仅写入 terminal_session_cwd，不覆写前台 terminal_agent_cwd。
    let _ = apply_cwd_updates(
        &mut state,
        vec![SessionCwdUpdate {
            pane,
            kind: AgentKind::Codex,
            cwd: root.clone(),
            expected_pid: Some(100),
            expected_session_id: Some("sess-1".into()),
        }],
    );
    let p = state.pane_anywhere(pane).unwrap();
    assert_eq!(p.terminal_agent_cwd.as_deref(), Some(wt.as_path()));
    assert_eq!(p.terminal_session_cwd.as_deref(), Some(root.as_path()));

    // pending_launch 期间收集与回投均跳过。
    state.pane_mut_anywhere(pane).unwrap().pending_launch = Some(PendingAgentLaunch {
        command: "codex".into(),
        at: Instant::now() + Duration::from_secs(1),
    });
    assert!(collect_session_cwd_targets(&state).is_empty());
    assert!(!apply_cwd_updates(
        &mut state,
        vec![SessionCwdUpdate {
            pane,
            kind: AgentKind::Codex,
            cwd: wt.clone(),
            expected_pid: Some(100),
            expected_session_id: Some("sess-1".into()),
        }],
    ));
    let _ = std::fs::remove_dir_all(&root);
}
