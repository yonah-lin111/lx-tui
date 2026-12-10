//! `bind_session` 更新逻辑单元测试：点击重开、绑定切换、解绑、OSC 同步与后台匹配回投。

use super::*;
use crate::app::overlay::MenuCommand;
use crate::app::state::AgentTitleOverride;
use crate::app::update::menu::open_agent_menu;
use crate::app::update::pane::{feed_pane, update_pane_agent};

fn snap(kind: AgentKind) -> PaneAgentSnapshot {
    PaneAgentSnapshot {
        kind,
        state: AgentState::Idle,
        title: None,
    }
}

#[test]
fn feed_pane_updates_lx_session_binding_on_osc_777() {
    let mut state = AppState::demo();
    let pane_id = state.active_tab().layout.focus();
    update_pane_agent(&mut state, pane_id, Some(snap(AgentKind::Lx)));
    state.active_workspace_mut().layout_dirty = false;
    feed_pane(
        &mut state,
        pane_id,
        b"\x1b]0;lx-native \xc2\xb7 Fix auth\x07\x1b]777;lx-session;ses_lx_1\x07",
    );
    let pane = state.pane_anywhere(pane_id).expect("pane");
    assert_eq!(pane.bound_session_id(AgentKind::Lx), Some("ses_lx_1"));
    assert_eq!(pane.bound_session_title(AgentKind::Lx), Some("Fix auth"));
    assert!(state.active_workspace().layout_dirty);

    // `/new` 清除 lx 会话。
    feed_pane(&mut state, pane_id, b"\x1b]777;lx-session;none\x07");
    let pane = state.pane_anywhere(pane_id).expect("pane");
    assert_eq!(pane.bound_session(AgentKind::Lx), None);
}

#[test]
fn activate_agent_item_relaunches_exited_session_and_focuses_running() {
    let mut state = AppState::demo();
    let p_id = state.active_tab().layout.focus();
    update_pane_agent(&mut state, p_id, Some(snap(AgentKind::OpenCode)));
    {
        let pane = state.pane_mut_anywhere(p_id).expect("pane");
        pane.terminal_agent_command = Some("opencode2".into());
        pane.set_agent_session(
            AgentKind::OpenCode,
            Some(AgentSessionBinding {
                session_id: "ses_abc".into(),
                title: Some("Auth flow".into()),
                manual: false,
            }),
        );
    }
    // 模拟从持久化恢复出的休眠已退出且绑定会话的条目（普通进程退出回到 shell 会自动清空会话绑定）。
    {
        let pane = state.pane_mut_anywhere(p_id).expect("pane");
        pane.agent = None;
        pane.terminal_agent_exited = true;
    }
    let pane = state.pane_anywhere(p_id).expect("pane");
    assert!(pane.terminal_agent_exited);
    assert_eq!(
        pane.retained_terminal_agent(),
        Some((AgentKind::OpenCode, AgentState::Idle))
    );

    // 左键点击已退出项：直接切到该窗格并下发 resume 命令。
    assert!(activate_agent_item(&mut state, p_id));
    let pane = state.pane_anywhere(p_id).expect("pane");
    assert!(!pane.terminal_agent_exited);
    assert_eq!(
        pane.agent.as_ref().map(|a| a.kind),
        Some(AgentKind::OpenCode)
    );
    assert_eq!(
        pane.pending_launch.as_ref().map(|l| l.command.as_str()),
        Some("opencode2 -s ses_abc")
    );
}

#[test]
fn bind_session_dialog_commits_exited_different_and_same_session_correctly() {
    let mut state = AppState::demo();
    let p_id = state.active_tab().layout.focus();
    update_pane_agent(&mut state, p_id, Some(snap(AgentKind::Claude)));
    {
        let pane = state.pane_mut_anywhere(p_id).expect("pane");
        pane.terminal_agent_command = Some("claude".into());
        pane.set_agent_session(
            AgentKind::Claude,
            Some(AgentSessionBinding {
                session_id: "ses_1".into(),
                title: Some("First".into()),
                manual: false,
            }),
        );
    }

    // 1. 运行中选择同一个 ses_1：不重启、不发 RestartPanePty。
    open_bind_session_dialog(&mut state, 0, 0, p_id, AgentKind::Claude);
    let req_id = match state.overlay.as_ref() {
        Some(Overlay::BindSession(d)) => d.request_id,
        _ => panic!("expected BindSession overlay"),
    };
    assert!(on_agent_sessions_listed(
        &mut state,
        req_id,
        p_id,
        AgentKind::Claude,
        vec![
            AgentSessionSummary {
                id: "ses_1".into(),
                title: Some("First".into()),
                updated_at_ms: 1000,
                viewed_at_ms: None,
            },
            AgentSessionSummary {
                id: "ses_2".into(),
                title: Some("Second".into()),
                updated_at_ms: 2000,
                viewed_at_ms: None,
            },
        ],
    ));
    commit_selected_agent_session(&mut state);
    assert!(state.overlay.is_none());
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::RestartPanePty { .. })),
        "选择同一会话不应重启"
    );

    // 2. 运行中选择不同的 ses_2：原地重启并切入 ses_2。
    state.effects.clear();
    open_bind_session_dialog(&mut state, 0, 0, p_id, AgentKind::Claude);
    let req_id2 = match state.overlay.as_ref() {
        Some(Overlay::BindSession(d)) => d.request_id,
        _ => panic!("expected BindSession overlay"),
    };
    on_agent_sessions_listed(
        &mut state,
        req_id2,
        p_id,
        AgentKind::Claude,
        vec![AgentSessionSummary {
            id: "ses_2".into(),
            title: Some("Second".into()),
            updated_at_ms: 2000,
            viewed_at_ms: None,
        }],
    );
    commit_selected_agent_session(&mut state);
    let pane = state.pane_anywhere(p_id).expect("pane");
    assert_eq!(pane.bound_session_id(AgentKind::Claude), Some("ses_2"));
    assert_eq!(
        pane.pending_launch.as_ref().map(|l| l.command.as_str()),
        Some("claude --resume ses_2")
    );
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::RestartPanePty { pane } if *pane == p_id))
    );
}

#[test]
fn unbind_agent_session_keeps_running_process_and_removes_titleless_exited_item() {
    let mut state = AppState::demo();
    let p_id = state.active_tab().layout.focus();
    update_pane_agent(&mut state, p_id, Some(snap(AgentKind::Codex)));
    {
        let pane = state.pane_mut_anywhere(p_id).expect("pane");
        pane.set_agent_session(
            AgentKind::Codex,
            Some(AgentSessionBinding {
                session_id: "codex-1".into(),
                title: Some("Build feature".into()),
                manual: true,
            }),
        );
    }

    // 1. 已绑定 session 时，右键菜单互斥展示 Unbind session（不重复出现 Bind session）。
    open_agent_menu(&mut state, 0, (0, 0));
    if let Some(Overlay::Menu(menu)) = state.overlay.as_ref() {
        assert!(!menu.commands.contains(&MenuCommand::BindAgentSession));
        assert!(menu.commands.contains(&MenuCommand::UnbindAgentSession));
    } else {
        panic!("expected agent menu");
    }
    state.overlay = None;

    // 2. 运行中解绑：不杀进程，只清绑定。
    unbind_agent_session(&mut state, 0, 0, p_id, AgentKind::Codex);
    let pane = state.pane_anywhere(p_id).expect("pane");
    assert!(pane.agent.is_some());
    assert_eq!(pane.bound_session(AgentKind::Codex), None);

    // 3. 重新绑定后退出：进程退出回到 shell 直接清空会话绑定并移除无手动标题/worktree 的条目。
    assert!(sync_pane_agent_session(
        &mut state,
        p_id,
        AgentKind::Codex,
        "codex-2".into(),
        Some("New title".into())
    ));
    update_pane_agent(&mut state, p_id, None);
    let exited_pane = state.pane_anywhere(p_id).expect("pane");
    assert!(!exited_pane.terminal_agent_exited);
    assert_eq!(exited_pane.bound_session(AgentKind::Codex), None);

    // 3b. 持久化恢复出的已退出仅绑 session 条目，手动 Unbind session 后从侧栏移除。
    {
        let pane = state.pane_mut_anywhere(p_id).expect("pane");
        pane.agent = Some(snap(AgentKind::Codex));
        pane.set_agent_session(
            AgentKind::Codex,
            Some(AgentSessionBinding {
                session_id: "codex-restored".into(),
                title: Some("Restored title".into()),
                manual: false,
            }),
        );
        pane.agent = None;
        pane.terminal_agent_exited = true;
    }
    unbind_agent_session(&mut state, 0, 0, p_id, AgentKind::Codex);
    assert!(
        !state
            .pane_anywhere(p_id)
            .expect("pane")
            .terminal_agent_exited
    );

    // 4. 有自定义标题时退出保留手动标题并清空会话绑定；解绑不移除已退出项。
    update_pane_agent(&mut state, p_id, Some(snap(AgentKind::Codex)));
    {
        let pane = state.pane_mut_anywhere(p_id).expect("pane");
        pane.set_agent_title_override(
            AgentKind::Codex,
            Some(AgentTitleOverride::custom("Keep me")),
        );
        pane.set_agent_session(
            AgentKind::Codex,
            Some(AgentSessionBinding {
                session_id: "codex-3".into(),
                title: Some("Ses 3".into()),
                manual: false,
            }),
        );
    }
    update_pane_agent(&mut state, p_id, None);
    assert_eq!(
        state
            .pane_anywhere(p_id)
            .expect("pane")
            .bound_session(AgentKind::Codex),
        None
    );
    unbind_agent_session(&mut state, 0, 0, p_id, AgentKind::Codex);
    assert!(
        state
            .pane_anywhere(p_id)
            .expect("pane")
            .terminal_agent_exited
    );
}

#[test]
fn activate_restarts_when_not_in_shell_and_sync_preserves_manual_and_title() {
    let mut state = AppState::demo();
    let p_id = state.active_tab().layout.focus();
    update_pane_agent(&mut state, p_id, Some(snap(AgentKind::OpenCode)));
    {
        let pane = state.pane_mut_anywhere(p_id).expect("pane");
        pane.terminal_agent_command = Some("opencode".into());
        pane.set_agent_session(
            AgentKind::OpenCode,
            Some(AgentSessionBinding {
                session_id: "ses_manual".into(),
                title: Some("Keep Title".into()),
                manual: true,
            }),
        );
    }

    // 同 session_id 传 title: None 时保留原 title 与 manual=true。
    assert!(!sync_pane_agent_session(
        &mut state,
        p_id,
        AgentKind::OpenCode,
        "ses_manual".into(),
        None,
    ));
    let binding = state
        .pane_anywhere(p_id)
        .expect("pane")
        .bound_session(AgentKind::OpenCode)
        .expect("binding");
    assert_eq!(binding.title.as_deref(), Some("Keep Title"));
    assert!(binding.manual);

    // 模拟休眠态已退出绑定会话但前台被非 shell 交互程序占用（terminal_in_shell = false）：点击必须走 RestartPanePty。
    {
        let pane = state.pane_mut_anywhere(p_id).expect("pane");
        pane.agent = None;
        pane.terminal_agent_exited = true;
        pane.terminal_in_shell = false;
    }
    assert!(activate_agent_item(&mut state, p_id));
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::RestartPanePty { pane } if *pane == p_id)),
        "非 shell 占用时必须重建 PTY 而非直接往交互程序注入命令"
    );
}

#[test]
fn feed_pane_refreshes_lx_osc_title_and_unbind_clears_lx_session_id() {
    let mut state = AppState::demo();
    let p_id = state.active_tab().layout.focus();
    update_pane_agent(&mut state, p_id, Some(snap(AgentKind::Lx)));
    feed_pane(
        &mut state,
        p_id,
        b"\x1b]0;lx-native\x07\x1b]777;lx-session;ses_lx_9\x07",
    );
    assert_eq!(
        state
            .pane_anywhere(p_id)
            .expect("pane")
            .bound_session_title(AgentKind::Lx),
        None
    );

    // 后续异步生成标题只刷新 OSC 0，不重发 OSC 777；侧栏标题应同步刷新。
    feed_pane(
        &mut state,
        p_id,
        b"\x1b]0;lx-native \xc2\xb7 Auto Title\x07",
    );
    assert_eq!(
        state
            .pane_anywhere(p_id)
            .expect("pane")
            .bound_session_title(AgentKind::Lx),
        Some("Auto Title")
    );

    // 解绑 Lx 会话必须同时清除 terminal.lx_session_id()，防止后续无参启动复活旧绑定。
    unbind_agent_session(&mut state, 0, 0, p_id, AgentKind::Lx);
    assert_eq!(
        state
            .pane_anywhere(p_id)
            .expect("pane")
            .terminal
            .lx_session_id(),
        None
    );
}

#[test]
fn clear_pane_agent_session_from_sync_clears_session_and_auto_worktree_but_keeps_title() {
    use crate::app::state::{AgentTitleOverride, AgentWorktreeBinding};
    use std::path::PathBuf;

    let mut state = AppState::demo();
    let p_id = state.active_tab().layout.focus();
    update_pane_agent(&mut state, p_id, Some(snap(AgentKind::OpenCode)));
    {
        let pane = state.pane_mut_anywhere(p_id).expect("pane");
        pane.set_agent_session(
            AgentKind::OpenCode,
            Some(AgentSessionBinding {
                session_id: "ses_old".into(),
                title: Some("Old Session Title".into()),
                manual: true,
            }),
        );
        pane.terminal_session_cwd = Some(PathBuf::from("/tmp/wt-auto"));
        pane.terminal_agent_worktree = Some((
            AgentKind::OpenCode,
            AgentWorktreeBinding {
                path: PathBuf::from("/tmp/wt-auto"),
                branch: Some("feat/x".into()),
                manual: false,
            },
        ));
        pane.set_agent_title_override(
            AgentKind::OpenCode,
            Some(AgentTitleOverride::custom("Keep User Title")),
        );
    }

    assert!(clear_pane_agent_session_from_sync(
        &mut state,
        p_id,
        AgentKind::OpenCode,
    ));
    let pane = state.pane_anywhere(p_id).expect("pane");
    assert_eq!(pane.bound_session(AgentKind::OpenCode), None);
    assert_eq!(pane.bound_session_title(AgentKind::OpenCode), None);
    assert_eq!(pane.terminal_session_cwd, None);
    assert_eq!(pane.terminal_agent_worktree, None);
    assert_eq!(
        pane.agent_display_title(AgentKind::OpenCode),
        Some("Keep User Title")
    );
    // 再次调用为 no-op。
    assert!(!clear_pane_agent_session_from_sync(
        &mut state,
        p_id,
        AgentKind::OpenCode,
    ));
}
