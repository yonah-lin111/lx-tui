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
fn restore_workspace_layout_restores_tabs_panes_agents_and_sets_lazy_load_without_reading_messages()
{
    let db = Database::open_in_memory().expect("in-memory db");
    let ws_path = PathBuf::from("/tmp/restore-service-ws");
    db.trust_workspace(&ws_path, "ws").expect("trust");
    let mut persistence = Persistence::with_database(db);

    // 构造 3 个 Tab：Tab0(lx-native 分屏 + claude), Tab1(lx-web-deepseek), Tab2(空白)。
    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_terminal("ws".to_string(), Some(ws_path.clone()));
    {
        let ws = &mut state.workspaces[0];
        ws.tabs[0].name = Some("Work".to_string());
        let p0 = ws.tabs[0].layout.focus();
        let p1 = ws.tabs[0]
            .split_pane(p0, Direction::Horizontal)
            .expect("split");

        let pane0 = ws.tabs[0].pane_mut(p0).expect("p0");
        pane0.view = PaneView::Lx;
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
        pane0.lx.chat.agent_title_override = Some(AgentTitleOverride {
            text: "My Native Task".to_string(),
            prompt: Some(AgentPromptRef {
                item_id: 5,
                page_id: PromptPageId::Saved(8),
            }),
        });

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
        t1_pane.lx.ai_web_site = AiWebSite::Deepseek;
        t1_pane.lx.chat.session_id = Some("ai-web-ds-99".to_string());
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
    assert_eq!(r_p0.view, PaneView::Lx);
    assert_eq!(r_p0.lx.entry, LxEntry::Native);
    assert_eq!(r_p0.lx.chat.session_id.as_deref(), Some("native-sess-1"));
    assert!(
        r_p0.lx.chat.messages.is_empty(),
        "启动恢复时不得主动加载聊天消息列表"
    );
    assert!(
        r_p0.lx.chat.pending_lazy_load,
        "lx-native 必须挂起懒加载标记"
    );
    assert_eq!(
        r_p0.lx
            .chat
            .agent_title_override
            .as_ref()
            .map(|o| o.text.as_str()),
        Some("My Native Task")
    );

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
    assert_eq!(r_t1_p0.lx.entry, LxEntry::AiWeb);
    assert_eq!(r_t1_p0.lx.ai_web_site, AiWebSite::Deepseek);
    assert_eq!(r_t1_p0.lx.chat.session_id.as_deref(), Some("ai-web-ds-99"));
    assert!(
        !r_t1_p0.lx.chat.pending_lazy_load,
        "AI Web 不走本地 SQLite 懒加载"
    );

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
        pane.lx.chat.agent_title_override = Some(AgentTitleOverride::custom("Stale Title"));
    }
    state.workspaces[0].layout_dirty = true;
    persistence.pump(&mut state);

    state
        .effects
        .push(crate::app::effects::Effect::LoadChatSession {
            pane: pane_id,
            session_id: "deleted-session-id".to_string(),
        });
    persistence.pump(&mut state);

    let pane = state.pane_anywhere(pane_id).expect("pane");
    assert!(!pane.lx.chat.loading_session);
    assert_eq!(pane.lx.chat.session_id, None);
    assert_eq!(pane.lx.chat.agent_title_override, None);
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
