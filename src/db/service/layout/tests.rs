use std::path::PathBuf;

use crate::app::prompt::PromptPageId;
use crate::app::state::lx::{AiWebSite, LxEntry};
use crate::app::state::{
    AgentPromptRef, AgentTitleOverride, AppState, Direction, PaneKind, PaneView, Tab, Workspace,
};
use crate::config::ai::ModelSelection;
use crate::db::Database;
use crate::db::service::Persistence;
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};

#[test]
fn restore_workspace_layout_restores_tabs_panes_and_terminal_agents() {
    let db = Database::open_in_memory().expect("in-memory db");
    let ws_path = PathBuf::from("/tmp/restore-service-ws");
    db.trust_workspace(&ws_path, "ws").expect("trust");
    let mut persistence = Persistence::with_database(db);

    // 构造 3 个 Tab：Tab0(lx 终端 Agent 分屏 + claude), Tab1(旧 AI Web 会话), Tab2(空白)。
    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path.clone()));
    {
        let ws = &mut state.workspaces[0];
        ws.tabs[0].name = Some("Work".to_string());
        let p0 = ws.tabs[0].layout.focus();
        let p1 = ws.tabs[0]
            .split_pane(p0, Direction::Horizontal)
            .expect("split");

        // lx 现在作为普通终端 Agent 持久化；聊天会话与视图不再进布局快照。
        let pane0 = ws.tabs[0].pane_mut(p0).expect("p0");
        pane0.view = PaneView::Lx;
        pane0.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Working,
            title: None,
        });
        pane0.terminal_agent_command = Some("lx".to_string());
        pane0.lx.entry = LxEntry::Native;
        pane0.lx.chat.session_id = Some("native-sess-1".to_string());
        pane0
            .lx
            .chat
            .set_session_title(Some("Native Title".to_string()));
        pane0.lx.chat.selection = Some(ModelSelection {
            provider: "openai".to_string(),
            model: "gpt-5".to_string(),
            variant: None,
        });
        pane0.terminal_agent_title = Some((
            AgentKind::Lx,
            AgentTitleOverride {
                text: "My Lx Task".to_string(),
                prompt: Some(AgentPromptRef {
                    item_id: 5,
                    page_id: PromptPageId::Saved(8),
                }),
            },
        ));

        let pane1 = ws.tabs[0].pane_mut(p1).expect("p1");
        pane1.view = PaneView::Terminal;
        pane1.kind = PaneKind::Terminal;
        pane1.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Working,
            title: None,
        });
        pane1.terminal_agent_command = Some("claude --resume".to_string());
        pane1.terminal_agent_title = Some((
            AgentKind::Claude,
            AgentTitleOverride::custom("Claude Reviewer"),
        ));

        let mut tab1 = Tab::single_terminal();
        let t1_p0 = tab1.layout.focus();
        let t1_pane = tab1.pane_mut(t1_p0).expect("t1_p0");
        t1_pane.lx.entry = LxEntry::AiWeb;
        t1_pane.lx.ai_web_site = AiWebSite::Grok;
        t1_pane.lx.chat.session_id = Some("ai-web-grok-99".to_string());
        ws.tabs.push(tab1);

        ws.tabs.push(Tab::single_terminal());
        ws.active_tab = 1;
        ws.layout_dirty = true;
    }

    persistence.pump(&mut state);
    assert!(!state.workspaces[0].layout_dirty);

    // 模拟冷重启：全新 AppState（同目录）从库中恢复。
    let mut restarted = AppState::demo();
    restarted.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path.clone()));
    assert!(persistence.restore_workspace_layout(&mut restarted, 0));

    let ws = &restarted.workspaces[0];
    assert_eq!(ws.tabs.len(), 3);
    assert_eq!(ws.active_tab, 1);
    assert_eq!(ws.tabs[0].name.as_deref(), Some("Work"));

    let t0_ids = ws.tabs[0].layout.pane_ids();
    assert_eq!(t0_ids.len(), 2);
    let r_p0 = ws.tabs[0].pane(t0_ids[0]).expect("r_p0");
    assert_eq!(r_p0.view, PaneView::Terminal, "旧 view 字段不再恢复");
    assert_eq!(r_p0.agent.as_ref().map(|a| a.kind), Some(AgentKind::Lx));
    let expected_lx_cmd =
        crate::detect::resolve_builtin_lx_command().unwrap_or_else(|| "lxc".to_string());
    assert_eq!(
        r_p0.terminal_agent_command.as_deref(),
        Some(expected_lx_cmd.as_str()),
        "旧库裸 lx 启动命令恢复时应自动升级为内置 lxc 命令"
    );
    assert_eq!(
        r_p0.pending_launch.as_ref().map(|l| l.command.as_str()),
        Some(expected_lx_cmd.as_str())
    );
    assert!(
        r_p0.restoring_agent.is_some(),
        "lx 终端 Agent 同样设置恢复保护期"
    );
    assert_eq!(
        r_p0.terminal_agent_title
            .as_ref()
            .map(|(kind, o)| (*kind, o.text.as_str())),
        Some((AgentKind::Lx, "My Lx Task"))
    );
    assert_eq!(
        r_p0.terminal_agent_title
            .as_ref()
            .and_then(|(_, o)| o.prompt.map(|p| p.page_id)),
        Some(PromptPageId::Saved(8))
    );
    assert_eq!(r_p0.lx.chat.session_id, None, "lx 聊天会话不再随布局恢复");
    assert!(r_p0.lx.chat.selection.is_none());
    assert!(!r_p0.lx.chat.pending_lazy_load);

    let r_p1 = ws.tabs[0].pane(t0_ids[1]).expect("r_p1");
    assert_eq!(r_p1.view, PaneView::Terminal);
    assert_eq!(r_p1.agent.as_ref().map(|a| a.kind), Some(AgentKind::Claude));
    assert_eq!(
        r_p1.pending_launch.as_ref().map(|l| l.command.as_str()),
        Some("claude --resume")
    );
    assert!(
        r_p1.restoring_agent.is_some(),
        "终端 Agent 必须设置恢复保护期"
    );
    assert_eq!(
        r_p1.terminal_agent_title
            .as_ref()
            .map(|(_, o)| o.text.as_str()),
        Some("Claude Reviewer")
    );

    let t1_ids = ws.tabs[1].layout.pane_ids();
    let r_t1_p0 = ws.tabs[1].pane(t1_ids[0]).expect("t1_p0");
    assert_eq!(r_t1_p0.view, PaneView::Terminal);
    assert!(r_t1_p0.agent.is_none());
    assert_eq!(r_t1_p0.lx.entry, LxEntry::Native, "旧 lx 入口不再恢复");
    assert_eq!(r_t1_p0.lx.ai_web_site, AiWebSite::Deepseek);
    assert_eq!(r_t1_p0.lx.chat.session_id, None);
    assert!(!r_t1_p0.lx.chat.pending_lazy_load);

    // 验证重复同目录工作区副本不会重复恢复/拉起 Agent。
    restarted.workspaces.push(Workspace::single_terminal(
        "ws 2".to_string(),
        Some(ws_path),
    ));
    assert!(!persistence.restore_workspace_layout(&mut restarted, 1));
    assert_eq!(restarted.workspaces[1].tabs.len(), 1);
}

#[test]
fn lazy_load_of_deleted_native_session_silently_falls_back_to_blank() {
    let db = Database::open_in_memory().expect("in-memory db");
    let ws_path = PathBuf::from("/tmp/lazy-deleted-ws");
    db.trust_workspace(&ws_path, "ws").expect("trust");
    let mut persistence = Persistence::with_database(db);

    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path.clone()));
    let pane_id = state.active_tab().layout.focus();
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.lx.chat.session_id = Some("deleted-session-id".to_string());
        pane.lx.chat.loading_session = true;
    }
    state.workspaces[0].layout_dirty = true;
    persistence.pump(&mut state);

    state
        .effects
        .push(crate::app::effects::Effect::LoadChatSession {
            pane: pane_id,
            session_id: "deleted-session-id".to_string(),
            intent: crate::app::effects::LoadChatIntent::Open,
        });
    persistence.pump(&mut state);

    let pane = state.pane_anywhere(pane_id).expect("pane");
    assert!(!pane.lx.chat.loading_session);
    assert_eq!(pane.lx.chat.session_id, None);
    assert!(
        pane.lx.toast.is_none(),
        "懒加载遇到已删会话时静默退回空白，不弹错"
    );
    assert!(
        !state.workspaces[0].layout_dirty,
        "pump 已将清理后的布局同步落库并复位脏位"
    );
    let persisted = persistence
        .database()
        .expect("db")
        .load_workspace_layout(&ws_path)
        .expect("load")
        .expect("present");
    assert!(persisted.agents.is_empty(), "失效会话记录已从库中清理");
}

#[test]
fn restore_skips_legacy_lx_agent_slot_and_dirty_workspace_and_delete_evicts_cache() {
    let db = Database::open_in_memory().expect("db");
    let ws_path = PathBuf::from("/tmp/layout-mismatch-ws");
    db.trust_workspace(&ws_path, "ws").expect("trust");
    let mut persistence = Persistence::with_database(db);

    // 旧版本写入的 `Lx` 槽记录（携带过期 view 与 session_id）必须被静默跳过。
    let corrupt = crate::db::workspace_layout::PersistedWorkspaceLayout {
        active_tab: 0,
        tabs: vec![crate::db::workspace_layout::PersistedTab {
            position: 0,
            name: None,
            layout: crate::db::workspace_layout::PersistedTileLayout {
                root: crate::db::workspace_layout::PersistedTileNode::Pane(0),
                focus: 0,
                collapsed: None,
            },
            panes: vec![crate::db::workspace_layout::PersistedPane {
                pane_ordinal: 0,
                view: "lx".to_string(),
                kind: "terminal".to_string(),
                lx_entry: "native".to_string(),
                ai_web_site: "deepseek".to_string(),
            }],
        }],
        agents: vec![crate::db::workspace_layout::PersistedAgent {
            tab_position: 0,
            pane_ordinal: 0,
            slot: crate::db::workspace_layout::PersistedAgentSlot::Lx,
            lx_entry: Some("native".to_string()),
            ai_web_site: Some("deepseek".to_string()),
            lx_session_id: Some("ai-web-ds-bad".to_string()),
            lx_session_title: None,
            model_provider: None,
            model_id: None,
            model_variant: None,
            terminal_agent_kind: None,
            terminal_command: None,
            terminal_agent_exited: false,
            terminal_session_id: None,
            terminal_session_title: None,
            worktree_path: None,
            worktree_branch: None,
            worktree_manual: false,
            title: Some("Bad".to_string()),
            prompt_item_id: None,
            prompt_page_id: None,
        }],
    };
    persistence
        .database()
        .expect("db")
        .save_workspace_layout(&ws_path, &corrupt)
        .expect("save corrupt");

    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path.clone()));
    assert!(persistence.restore_workspace_layout(&mut state, 0));
    let pane_id = state.active_tab().root_pane().expect("pane");
    let pane = state.pane_anywhere(pane_id).expect("pane");
    assert_eq!(pane.view, PaneView::Terminal, "旧 view 字段必须被忽略");
    assert_eq!(
        pane.lx.chat.session_id, None,
        "旧 Lx 槽的 session_id 必须跳过"
    );
    assert!(!pane.lx.chat.pending_lazy_load);

    // 删除历史工作区后缓存被清理，后续重保存同内容快照仍可再次写入 DB。
    state
        .effects
        .push(crate::app::effects::Effect::DeleteWorkspaceHistory {
            path: ws_path.clone(),
        });
    persistence.pump(&mut state);
    assert_eq!(
        persistence
            .database()
            .expect("db")
            .load_workspace_layout(&ws_path)
            .expect("load"),
        None
    );

    // 已被用户标脏的工作区不被 restore_workspace_layout_for_path 覆写。
    persistence
        .database()
        .expect("db")
        .save_workspace_layout(&ws_path, &corrupt)
        .expect("resave");
    state.workspaces[0].layout_dirty = true;
    assert!(!persistence.restore_workspace_layout_for_path(&mut state, &ws_path));
}

#[test]
fn retained_exited_terminal_agent_persists_without_auto_relaunch() {
    let db = Database::open_in_memory().expect("db");
    let ws_path = PathBuf::from("/tmp/lx-tui-layout-exited-agent");
    db.trust_workspace(&ws_path, "ws").expect("trust");
    let mut persistence = Persistence::with_database(db);

    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path.clone()));
    let p_id = state.workspaces[0].tabs[0].root_pane().expect("pane");
    let wt_dir =
        std::env::temp_dir().join(format!("lx-tui-layout-exited-wt-{}", crate::db::now_ms()));
    std::fs::create_dir_all(&wt_dir).expect("wt dir");
    {
        let pane = state.pane_mut_anywhere(p_id).expect("pane");
        pane.kind = PaneKind::Terminal;
        pane.view = PaneView::Terminal;
        pane.terminal_agent_command = Some("claude --model opus".to_string());
        pane.terminal_agent_worktree = Some((
            AgentKind::Claude,
            crate::app::state::AgentWorktreeBinding {
                path: wt_dir.clone(),
                branch: Some("feat/exited-wt".to_string()),
                manual: true,
            },
        ));
        pane.terminal_agent_exited = true;
        pane.agent = None;
    }
    state.workspaces[0].layout_dirty = true;
    // 退出保留项落库时不得再合成伪启动命令。
    let persisted_exited = state.workspaces[0].to_persisted_layout();
    assert_eq!(persisted_exited.agents.len(), 1);
    assert!(persisted_exited.agents[0].terminal_agent_exited);
    assert_eq!(persisted_exited.agents[0].terminal_command, None);
    persistence.pump(&mut state);

    let mut restarted = AppState::demo();
    restarted.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path.clone()));
    assert!(persistence.restore_workspace_layout(&mut restarted, 0));
    let rp_id = restarted.workspaces[0].tabs[0].root_pane().expect("pane");
    let rp = restarted.pane_anywhere(rp_id).expect("pane");
    assert!(rp.terminal_agent_exited);
    assert!(rp.agent.is_none());
    assert!(
        rp.pending_launch.is_none(),
        "已退出保留态重启后不得自动拉起"
    );
    assert!(rp.restoring_agent.is_none());
    assert_eq!(rp.terminal_agent_command.as_deref(), None);
    assert_eq!(rp.terminal_agent_title, None);
    assert!(rp.terminal_agent_worktree.is_some());
    assert_eq!(restarted.agent_entries().len(), 1);
    assert_eq!(restarted.agent_entries()[0].state, AgentState::Idle);
    let _ = std::fs::remove_dir_all(&wt_dir);

    // A workspace containing only an exited retained agent is not treated as an empty blank pane.
    assert!(!persistence.restore_workspace_layout_for_path(&mut restarted, &ws_path));

    // Corrupted DB row: terminal_agent_exited = 1 without title must not auto-launch on restore.
    let broken_path = PathBuf::from("/tmp/lx-tui-layout-broken-exited-agent");
    let mut state_broken = AppState::demo();
    state_broken.workspaces[0] =
        Workspace::single_terminal("broken".to_string(), Some(broken_path.clone()));
    let mut corrupted = state_broken.workspaces[0].to_persisted_layout();
    corrupted
        .agents
        .push(crate::db::workspace_layout::PersistedAgent {
            tab_position: 0,
            pane_ordinal: 0,
            slot: crate::db::workspace_layout::PersistedAgentSlot::Terminal,
            lx_entry: None,
            ai_web_site: None,
            lx_session_id: None,
            lx_session_title: None,
            model_provider: None,
            model_id: None,
            model_variant: None,
            terminal_agent_kind: Some("claude".to_string()),
            terminal_command: Some("claude".to_string()),
            terminal_agent_exited: true,
            terminal_session_id: None,
            terminal_session_title: None,
            worktree_path: None,
            worktree_branch: None,
            worktree_manual: false,
            title: None,
            prompt_item_id: None,
            prompt_page_id: None,
        });
    persistence
        .with_db(|db| {
            db.trust_workspace(&broken_path, "broken")?;
            db.save_workspace_layout(&broken_path, &corrupted)
        })
        .expect("save corrupted");
    let mut restored_broken = AppState::demo();
    restored_broken.workspaces[0] =
        Workspace::single_terminal("broken".to_string(), Some(broken_path));
    assert!(persistence.restore_workspace_layout(&mut restored_broken, 0));
    let rp2_id = restored_broken.workspaces[0].tabs[0]
        .root_pane()
        .expect("pane");
    let rp2 = restored_broken.pane_anywhere(rp2_id).expect("pane");
    assert!(rp2.agent.is_none());
    assert!(rp2.pending_launch.is_none());
    assert!(!rp2.terminal_agent_exited);
    assert!(rp2.terminal_agent_command.is_none());
}

#[test]
fn standalone_lx_shutdown_never_overwrites_workspace_layout() {
    let db = Database::open_in_memory().expect("in-memory db");
    let ws_path = PathBuf::from("/tmp/standalone-layout-ws");
    db.trust_workspace(&ws_path, "ws").expect("trust");
    let mut persistence = Persistence::with_database(db);

    // 先为真实工作区保存 2 个 Tab。
    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path.clone()));
    crate::app::update::create_tab(&mut state);
    persistence.shutdown(&mut state);
    let saved = persistence
        .database()
        .expect("db")
        .load_workspace_layout(&ws_path)
        .expect("load")
        .expect("saved");
    assert_eq!(saved.tabs.len(), 2);

    // 独立 lx 窗口在同一 cwd 退出：占位单窗格快照不得覆盖真实布局。
    let mut standalone = AppState::standalone_lx();
    standalone.workspaces[0].cwd = Some(ws_path.clone());
    persistence.shutdown(&mut standalone);
    let after = persistence
        .database()
        .expect("db")
        .load_workspace_layout(&ws_path)
        .expect("load")
        .expect("saved");
    assert_eq!(after.tabs.len(), 2, "standalone 退出不得写回单窗格布局");
    assert_eq!(after.agents.len(), saved.agents.len());
}

#[test]
fn terminal_agent_session_binding_persists_resumes_running_and_retains_exited() {
    let db = Database::open_in_memory().expect("db");
    let ws_path = PathBuf::from("/tmp/lx-tui-layout-session-binding");
    db.trust_workspace(&ws_path, "ws").expect("trust");
    let mut persistence = Persistence::with_database(db);

    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path.clone()));
    crate::app::update::create_tab(&mut state);
    let p_running = state.workspaces[0].tabs[0]
        .root_pane()
        .expect("running pane");
    let p_exited = state.workspaces[0].tabs[1]
        .root_pane()
        .expect("exited pane");

    {
        let pane = state.pane_mut_anywhere(p_running).expect("pane");
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::OpenCode,
            state: AgentState::Idle,
            title: None,
        });
        pane.terminal_agent_command = Some("opencode -s ses_stale".to_string());
        pane.set_agent_session(
            AgentKind::OpenCode,
            Some(crate::app::state::AgentSessionBinding {
                session_id: "ses_live_123".to_string(),
                title: Some("Refactor layout".to_string()),
                manual: true,
            }),
        );
    }
    {
        let pane = state.pane_mut_anywhere(p_exited).expect("pane");
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Idle,
            title: None,
        });
        pane.terminal_agent_command = Some("lx".to_string());
        pane.set_agent_session(
            AgentKind::Lx,
            Some(crate::app::state::AgentSessionBinding {
                session_id: "ses_lx_dormant".to_string(),
                title: Some("Auth debug".to_string()),
                manual: false,
            }),
        );
        pane.agent = None;
        pane.terminal_agent_exited = true;
    }

    state.workspaces[0].layout_dirty = true;
    persistence.pump(&mut state);

    let mut restarted = AppState::demo();
    restarted.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path.clone()));
    assert!(persistence.restore_workspace_layout(&mut restarted, 0));

    // 1. 运行中的条目重启后带最新 session_id 恢复，且基础命令不被叠加。
    let r_running_id = restarted.workspaces[0].tabs[0].root_pane().expect("p0");
    let r_running = restarted.pane_anywhere(r_running_id).expect("pane0");
    assert_eq!(
        r_running.terminal_agent_command.as_deref(),
        Some("opencode")
    );
    assert_eq!(
        r_running
            .pending_launch
            .as_ref()
            .map(|l| l.command.as_str()),
        Some("opencode -s ses_live_123")
    );
    assert_eq!(
        r_running.bound_session_id(AgentKind::OpenCode),
        Some("ses_live_123")
    );
    assert_eq!(
        r_running.bound_session_title(AgentKind::OpenCode),
        Some("Refactor layout")
    );

    // 2. 旧库残留的已退出且仅绑定 session_id（无标题/worktree）的条目，恢复时自动清理旧会话与命令且不保留退出态。
    let r_exited_id = restarted.workspaces[0].tabs[1].root_pane().expect("p1");
    let r_exited = restarted.pane_anywhere(r_exited_id).expect("pane1");
    assert!(!r_exited.terminal_agent_exited);
    assert!(r_exited.agent.is_none());
    assert!(r_exited.pending_launch.is_none());
    assert_eq!(r_exited.terminal_agent_command, None);
    assert_eq!(r_exited.bound_session_id(AgentKind::Lx), None);
    assert_eq!(r_exited.retained_terminal_agent(), None);

    // 3. 旧库残留的已退出条目同时带标题和 session_id：恢复时清掉 session_id 与命令、保留标题与 exited 态，
    //    且左键点击不会隐式拉起旧 Agent。
    let legacy_path = PathBuf::from("/tmp/lx-tui-layout-legacy-exited-with-session");
    let mut legacy_state = AppState::demo();
    legacy_state.workspaces[0] =
        Workspace::single_terminal("legacy".to_string(), Some(legacy_path.clone()));
    let mut legacy_layout = legacy_state.workspaces[0].to_persisted_layout();
    legacy_layout
        .agents
        .push(crate::db::workspace_layout::PersistedAgent {
            tab_position: 0,
            pane_ordinal: 0,
            slot: crate::db::workspace_layout::PersistedAgentSlot::Terminal,
            lx_entry: None,
            ai_web_site: None,
            lx_session_id: None,
            lx_session_title: None,
            model_provider: None,
            model_id: None,
            model_variant: None,
            terminal_agent_kind: Some("claude".to_string()),
            terminal_command: Some("claude".to_string()),
            terminal_agent_exited: true,
            terminal_session_id: Some("ses_legacy_claude".to_string()),
            terminal_session_title: Some("Old session".to_string()),
            worktree_path: None,
            worktree_branch: None,
            worktree_manual: false,
            title: Some("Keep Manual Title".to_string()),
            prompt_item_id: None,
            prompt_page_id: None,
        });
    persistence
        .with_db(|db| {
            db.trust_workspace(&legacy_path, "legacy")?;
            db.save_workspace_layout(&legacy_path, &legacy_layout)
        })
        .expect("save legacy");
    let mut restored_legacy = AppState::demo();
    restored_legacy.workspaces[0] =
        Workspace::single_terminal("legacy".to_string(), Some(legacy_path));
    assert!(persistence.restore_workspace_layout(&mut restored_legacy, 0));
    let rl_id = restored_legacy.workspaces[0].tabs[0]
        .root_pane()
        .expect("pane");
    let rl = restored_legacy.pane_anywhere(rl_id).expect("pane");
    assert!(!rl.terminal_agent_exited);
    assert!(rl.agent.is_none());
    assert_eq!(rl.terminal_agent_session, None);
    assert_eq!(rl.terminal_agent_command, None);
    assert_eq!(rl.agent_display_title(AgentKind::Claude), None);
    // 左键点击仅聚焦，不隐式重启旧 Agent。
    assert!(crate::app::update::activate_agent_item(
        &mut restored_legacy,
        rl_id
    ));
    let rl_after = restored_legacy.pane_anywhere(rl_id).expect("pane");
    assert!(rl_after.pending_launch.is_none());
    assert!(rl_after.agent.is_none());
}

#[test]
fn restore_silently_skips_removed_legacy_agent_kinds() {
    let db = Database::open_in_memory().expect("db");
    let ws_path = PathBuf::from("/tmp/lx-tui-layout-removed-kinds");
    db.trust_workspace(&ws_path, "ws").expect("trust");
    let mut persistence = Persistence::with_database(db);

    let mut base = AppState::demo();
    base.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path.clone()));
    let mut persisted = base.workspaces[0].to_persisted_layout();
    persisted
        .agents
        .push(crate::db::workspace_layout::PersistedAgent {
            tab_position: 0,
            pane_ordinal: 0,
            slot: crate::db::workspace_layout::PersistedAgentSlot::Terminal,
            lx_entry: None,
            ai_web_site: None,
            lx_session_id: None,
            lx_session_title: None,
            model_provider: None,
            model_id: None,
            model_variant: None,
            terminal_agent_kind: Some("gemini".to_string()),
            terminal_command: Some("gemini".to_string()),
            terminal_agent_exited: false,
            terminal_session_id: Some("legacy-ses".to_string()),
            terminal_session_title: Some("Old".to_string()),
            worktree_path: None,
            worktree_branch: None,
            worktree_manual: false,
            title: Some("Old Gemini".to_string()),
            prompt_item_id: None,
            prompt_page_id: None,
        });
    persistence
        .with_db(|db| db.save_workspace_layout(&ws_path, &persisted))
        .expect("save");

    let mut restored = AppState::demo();
    restored.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path));
    assert!(persistence.restore_workspace_layout(&mut restored, 0));
    let pane_id = restored.workspaces[0].tabs[0].root_pane().expect("pane");
    let pane = restored.pane_anywhere(pane_id).expect("pane");
    assert!(pane.agent.is_none());
    assert!(pane.pending_launch.is_none());
    assert!(pane.terminal_agent_session.is_none());
}

#[test]
fn restore_workspace_layout_restores_existing_worktree_and_drops_missing_dir() {
    let dir = std::env::temp_dir().join(format!(
        "lx-tui-layout-wt-{}-{}",
        std::process::id(),
        crate::db::now_ms()
    ));
    let ws_path = dir.join("repo");
    let wt_alive = dir.join("wt-alive");
    let wt_missing = dir.join("wt-missing");
    std::fs::create_dir_all(&ws_path).expect("ws dir");
    std::fs::create_dir_all(&wt_alive).expect("wt alive");

    let db = crate::db::Database::open_in_memory().expect("db");
    db.trust_workspace(&ws_path, "repo").expect("trust");
    let mut persistence = Persistence::with_database(db);

    let mut base = AppState::demo();
    base.workspaces[0] = Workspace::single_terminal("repo".to_string(), Some(ws_path.clone()));
    base.workspaces[0].tabs.push(Tab::single_terminal());
    let p0 = base.workspaces[0].tabs[0].root_pane().expect("p0");
    let p1 = base.workspaces[0].tabs[1].root_pane().expect("p1");
    if let Some(pane) = base.pane_mut_anywhere(p0) {
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: crate::detect::AgentKind::Claude,
            state: crate::detect::AgentState::Idle,
            title: None,
        });
        pane.terminal_agent_worktree = Some((
            crate::detect::AgentKind::Claude,
            crate::app::state::AgentWorktreeBinding {
                path: wt_alive.clone(),
                branch: Some("feat/alive".to_string()),
                manual: true,
            },
        ));
    }
    if let Some(pane) = base.pane_mut_anywhere(p1) {
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: crate::detect::AgentKind::OpenCode,
            state: crate::detect::AgentState::Idle,
            title: None,
        });
        pane.terminal_agent_worktree = Some((
            crate::detect::AgentKind::OpenCode,
            crate::app::state::AgentWorktreeBinding {
                path: wt_missing,
                branch: Some("feat/missing".to_string()),
                manual: false,
            },
        ));
    }
    let persisted = base.workspaces[0].to_persisted_layout();
    persistence
        .with_db(|db| db.save_workspace_layout(&ws_path, &persisted))
        .expect("save");

    let mut restored = AppState::demo();
    restored.workspaces[0] = Workspace::single_terminal("repo".to_string(), Some(ws_path));
    assert!(persistence.restore_workspace_layout(&mut restored, 0));

    let rp0 = restored.workspaces[0].tabs[0].root_pane().expect("rp0");
    let rp1 = restored.workspaces[0].tabs[1].root_pane().expect("rp1");
    let wt0 = restored
        .pane_anywhere(rp0)
        .and_then(|p| p.bound_worktree(crate::detect::AgentKind::Claude))
        .expect("alive worktree restored");
    assert_eq!(wt0.path, super::canonical_path(&wt_alive));
    assert_eq!(wt0.branch.as_deref(), Some("feat/alive"));
    assert!(wt0.manual);
    assert!(
        restored
            .pane_anywhere(rp1)
            .and_then(|p| p.bound_worktree(crate::detect::AgentKind::OpenCode))
            .is_none(),
        "missing worktree dir must be discarded on restore"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn remote_workspace_layout_persists_tabs_and_splits_without_restoring_agents() {
    use crate::app::state::WorkspaceRemote;

    let db = Database::open_in_memory().expect("in-memory db");
    let remote_key = PathBuf::from("remote://host-layout");
    db.record_workspace_open(&remote_key, "root@10.0.0.5")
        .expect("record remote");
    let mut persistence = Persistence::with_database(db);

    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_remote(
        "root@10.0.0.5".into(),
        WorkspaceRemote {
            host_id: "host-layout".into(),
            display_target: "root@10.0.0.5".into(),
            scope_key: remote_key.clone(),
            host_available: true,
        },
    );
    {
        let ws = &mut state.workspaces[0];
        ws.tabs[0].name = Some("Remote Main".into());
        let p0 = ws.tabs[0].layout.focus();
        let _p1 = ws.tabs[0]
            .split_pane(p0, Direction::Vertical)
            .expect("split");
        if let Some(pane) = ws.tabs[0].pane_mut(p0) {
            // Simulate stale agent metadata that must NOT restore on remote workspaces.
            pane.agent = Some(PaneAgentSnapshot {
                kind: AgentKind::Claude,
                state: AgentState::Working,
                title: None,
            });
            pane.terminal_agent_command = Some("claude".into());
        }
        ws.tabs.push(Tab::single_terminal());
        ws.active_tab = 1;
        ws.layout_dirty = true;
    }

    persistence.pump(&mut state);
    assert!(!state.workspaces[0].layout_dirty);

    let mut restarted = AppState::demo();
    restarted.workspaces[0] = Workspace::single_remote(
        "root@10.0.0.5".into(),
        WorkspaceRemote {
            host_id: "host-layout".into(),
            display_target: "root@10.0.0.5".into(),
            scope_key: remote_key,
            host_available: true,
        },
    );
    assert!(persistence.restore_workspace_layout(&mut restarted, 0));

    let ws = &restarted.workspaces[0];
    assert_eq!(ws.tabs.len(), 2);
    assert_eq!(ws.active_tab, 1);
    assert_eq!(ws.tabs[0].name.as_deref(), Some("Remote Main"));
    let ids = ws.tabs[0].layout.pane_ids();
    assert_eq!(ids.len(), 2);
    let rp0 = ws.tabs[0].pane(ids[0]).expect("rp0");
    assert!(
        rp0.agent.is_none(),
        "remote workspace must skip agent restore"
    );
    assert!(rp0.pending_launch.is_none());
    assert!(rp0.terminal_agent_command.is_none());
}

#[test]
fn restore_workspace_layout_upgrades_bare_lx_and_preserves_custom_lx_command() {
    let db = Database::open_in_memory().expect("db");
    let ws_path = PathBuf::from("/tmp/lx-tui-layout-upgrade-lx-cmd");
    db.trust_workspace(&ws_path, "ws").expect("trust");
    let mut persistence = Persistence::with_database(db);

    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path.clone()));
    crate::app::update::create_tab(&mut state);
    crate::app::update::create_tab(&mut state);
    crate::app::update::create_tab(&mut state);
    crate::app::update::create_tab(&mut state);
    let p0 = state.workspaces[0].tabs[0].root_pane().expect("p0");
    let p1 = state.workspaces[0].tabs[1].root_pane().expect("p1");
    let p2 = state.workspaces[0].tabs[2].root_pane().expect("p2");
    let p3 = state.workspaces[0].tabs[3].root_pane().expect("p3");
    let p4 = state.workspaces[0].tabs[4].root_pane().expect("p4");
    {
        let pane0 = state.pane_mut_anywhere(p0).expect("pane0");
        pane0.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Idle,
            title: None,
        });
        pane0.terminal_agent_command = Some("lx-tui".to_string());
    }
    {
        let pane1 = state.pane_mut_anywhere(p1).expect("pane1");
        pane1.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Idle,
            title: None,
        });
        pane1.terminal_agent_command = Some("/custom/bin/lx chat".to_string());
    }
    {
        let pane2 = state.pane_mut_anywhere(p2).expect("pane2");
        pane2.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Idle,
            title: None,
        });
        pane2.terminal_agent_command = Some("lx chat".to_string());
    }
    {
        let pane3 = state.pane_mut_anywhere(p3).expect("pane3");
        pane3.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Idle,
            title: None,
        });
        pane3.terminal_agent_command = Some("lx-tui agent".to_string());
    }
    {
        let pane4 = state.pane_mut_anywhere(p4).expect("pane4");
        pane4.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Idle,
            title: None,
        });
        pane4.terminal_agent_command = Some("lx --entry web".to_string());
    }
    state.workspaces[0].layout_dirty = true;
    persistence.pump(&mut state);

    let mut restarted = AppState::demo();
    restarted.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path));
    assert!(persistence.restore_workspace_layout(&mut restarted, 0));

    let expected_lx_cmd =
        crate::detect::resolve_builtin_lx_command().unwrap_or_else(|| "lxc".to_string());
    let rp0 = restarted.workspaces[0].tabs[0]
        .pane(restarted.workspaces[0].tabs[0].root_pane().expect("rp0"))
        .expect("pane0");
    assert_eq!(
        rp0.terminal_agent_command.as_deref(),
        Some(expected_lx_cmd.as_str()),
        "裸 lx-tui 应自动升级为当前环境内置 lxc 命令"
    );

    let rp1 = restarted.workspaces[0].tabs[1]
        .pane(restarted.workspaces[0].tabs[1].root_pane().expect("rp1"))
        .expect("pane1");
    assert_eq!(
        rp1.terminal_agent_command.as_deref(),
        Some("/custom/bin/lx chat"),
        "带自定义路径/参数的 lx 命令应保持原样不覆写"
    );

    let rp2 = restarted.workspaces[0].tabs[2]
        .pane(restarted.workspaces[0].tabs[2].root_pane().expect("rp2"))
        .expect("pane2");
    assert_eq!(
        rp2.terminal_agent_command.as_deref(),
        Some(expected_lx_cmd.as_str()),
        "旧库裸 `lx chat` 应自动升级为当前环境内置 lxc 命令"
    );

    let rp3 = restarted.workspaces[0].tabs[3]
        .pane(restarted.workspaces[0].tabs[3].root_pane().expect("rp3"))
        .expect("pane3");
    assert_eq!(
        rp3.terminal_agent_command.as_deref(),
        Some(expected_lx_cmd.as_str()),
        "旧库裸 `lx-tui agent` 应自动升级为当前环境内置 lxc 命令"
    );

    let rp4 = restarted.workspaces[0].tabs[4]
        .pane(restarted.workspaces[0].tabs[4].root_pane().expect("rp4"))
        .expect("pane4");
    assert_eq!(
        rp4.terminal_agent_command.as_deref(),
        Some("lx --entry web"),
        "带额外参数的 `lx --entry web` 应保持原样不覆写"
    );
}
