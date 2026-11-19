use std::path::PathBuf;

use crate::app::prompt::PromptPageId;
use crate::app::state::lx::{AiWebSite, LxEntry};
use crate::app::state::{
    AgentPromptRef, AgentTitleOverride, Direction, PaneKind, PaneView, Tab, Workspace,
};
use crate::config::ai::ModelSelection;
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};

use super::*;

#[test]
fn extracts_tabs_splits_agents_and_titles_from_workspace() {
    let mut ws = Workspace::single_terminal("proj".to_string(), Some(PathBuf::from("/proj")));

    // Tab 0：左右分屏；左窗格运行 lx（普通终端 Agent，带绑定标题），右窗格运行 claude。
    ws.tabs[0].name = Some("Main".to_string());
    let left_id = ws.tabs[0].layout.focus();
    let right_id = ws.tabs[0]
        .split_pane(left_id, Direction::Horizontal)
        .expect("split");

    {
        let left = ws.tabs[0].pane_mut(left_id).expect("left");
        left.view = PaneView::Lx;
        left.lx.entry = LxEntry::Native;
        left.lx.chat.session_id = Some("sess-1".to_string());
        left.lx.chat.set_session_title(Some("Fix Auth".to_string()));
        left.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Lx,
            state: AgentState::Idle,
            title: None,
        });
        left.lx.chat.selection = Some(ModelSelection {
            provider: "openai".to_string(),
            model: "gpt-5".to_string(),
            variant: Some("high".to_string()),
        });
        left.terminal_agent_title = Some((
            AgentKind::Lx,
            AgentTitleOverride {
                text: "Auth Task".to_string(),
                prompt: Some(AgentPromptRef {
                    item_id: 11,
                    page_id: PromptPageId::Saved(22),
                }),
            },
        ));
    }
    {
        let right = ws.tabs[0].pane_mut(right_id).expect("right");
        right.view = PaneView::Terminal;
        right.kind = PaneKind::Terminal;
        right.lx.entry = LxEntry::AiWeb;
        right.lx.ai_web_site = AiWebSite::Deepseek;
        right.lx.chat.session_id = Some("ai-web-ds-abc".to_string());
        right.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Working,
            title: None,
        });
        right.terminal_agent_command = Some("claude --dangerously-skip-permissions".to_string());
        right.terminal_agent_title = Some((
            AgentKind::Claude,
            AgentTitleOverride::custom("Claude Review"),
        ));
    }

    // Tab 1：空白占位 Tab（不含 Agent）。
    let empty_tab = Tab::single_terminal();
    ws.tabs.push(empty_tab);
    ws.active_tab = 1;

    let snap = ws.to_persisted_layout();
    assert_eq!(snap.active_tab, 1);
    assert_eq!(snap.tabs.len(), 2);
    assert_eq!(snap.tabs[0].name.as_deref(), Some("Main"));
    assert_eq!(snap.tabs[0].panes.len(), 2);
    assert_eq!(snap.tabs[1].name, None);
    assert_eq!(snap.tabs[1].panes.len(), 1);

    assert_eq!(snap.agents.len(), 2);
    assert_eq!(snap.agents[0].slot, PersistedAgentSlot::Terminal);
    assert_eq!(snap.agents[0].tab_position, 0);
    assert_eq!(snap.agents[0].pane_ordinal, 0);
    assert_eq!(
        snap.agents[0].terminal_agent_kind.as_deref(),
        Some("lx"),
        "lx 作为普通终端 Agent 持久化"
    );
    assert_eq!(snap.agents[0].title.as_deref(), Some("Auth Task"));
    assert_eq!(snap.agents[0].prompt_item_id, Some(11));
    assert_eq!(snap.agents[0].prompt_page_id, Some(22));

    assert_eq!(snap.agents[1].slot, PersistedAgentSlot::Terminal);
    assert_eq!(snap.agents[1].pane_ordinal, 1);
    assert_eq!(
        snap.agents[1].terminal_agent_kind.as_deref(),
        Some("claude")
    );
    assert_eq!(
        snap.agents[1].terminal_command.as_deref(),
        Some("claude --dangerously-skip-permissions")
    );
    assert_eq!(snap.agents[1].title.as_deref(), Some("Claude Review"));
}

#[test]
fn skips_temporary_unsynced_ai_web_session_and_temp_prompt_ref() {
    let mut ws = Workspace::single_terminal("proj".to_string(), Some(PathBuf::from("/proj")));
    let pane_id = ws.tabs[0].layout.focus();
    let pane = ws.tabs[0].pane_mut(pane_id).expect("pane");
    pane.lx.entry = LxEntry::AiWeb;
    pane.lx.chat.session_id = Some("ai-web-1-1".to_string());
    pane.agent = Some(PaneAgentSnapshot {
        kind: AgentKind::Codex,
        state: AgentState::Idle,
        title: None,
    });
    pane.terminal_agent_title = Some((
        AgentKind::Codex,
        AgentTitleOverride {
            text: "Temp Draft Title".to_string(),
            prompt: Some(AgentPromptRef {
                item_id: 9,
                page_id: PromptPageId::Temp(3),
            }),
        },
    ));

    let snap = ws.to_persisted_layout();
    assert_eq!(snap.agents.len(), 1);
    assert_eq!(snap.agents[0].slot, PersistedAgentSlot::Terminal);
    assert_eq!(snap.agents[0].title.as_deref(), Some("Temp Draft Title"));
    assert_eq!(snap.agents[0].prompt_item_id, None);
    assert_eq!(snap.agents[0].prompt_page_id, None);
}

#[test]
fn persists_quoted_pending_builtin_lx_launch_command() {
    use crate::app::state::PendingAgentLaunch;

    let mut ws = Workspace::single_terminal("proj".to_string(), Some(PathBuf::from("/proj")));
    let pane_id = ws.tabs[0].layout.focus();
    let pane = ws.tabs[0].pane_mut(pane_id).expect("pane");
    pane.pending_launch = Some(PendingAgentLaunch {
        command: "'/Applications/LX Terminal/lx-tui' chat".to_string(),
        at: std::time::Instant::now(),
    });

    let snap = ws.to_persisted_layout();
    assert_eq!(snap.agents.len(), 1);
    assert_eq!(snap.agents[0].terminal_agent_kind.as_deref(), Some("lx"));
    assert_eq!(
        snap.agents[0].terminal_command.as_deref(),
        Some("'/Applications/LX Terminal/lx-tui' chat")
    );
}
