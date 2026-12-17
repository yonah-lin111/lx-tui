//! 单元测试；仅测试构建编译。
use super::*;
use crate::app::state::AgentTitleOverride;
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};

#[test]
fn agent_menu_title_desensitizes_exited_pane_and_shows_running_agent_name() {
    let mut state = AppState::demo();
    let pane_id = state.active_tab().layout.focus();
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Idle,
            title: None,
        });
    }
    let menu = Menu {
        anchor: (0, 0),
        target: OverlayTarget::Agent {
            workspace: 0,
            tab: 0,
            pane: pane_id,
            kind: AgentKind::Claude,
            bound: false,
        },
        commands: vec![MenuCommand::CloseAgent],
        selected: 0,
        confirming: false,
        scroll: None,
    };
    assert_eq!(
        menu_title(&state, &menu),
        text::agent_label(AgentKind::Claude)
    );

    // 退出保留态：右键菜单标题脱敏为 `exited`，不暴露旧 Agent 名。
    {
        let pane = state.pane_mut_anywhere(pane_id).expect("pane");
        pane.agent = None;
        pane.terminal_agent_exited = true;
        pane.terminal_agent_title =
            Some((AgentKind::Claude, AgentTitleOverride::custom("Retained")));
    }
    assert_eq!(menu_title(&state, &menu), text::AGENT_EXITED_LABEL);
}
