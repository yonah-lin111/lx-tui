use std::path::PathBuf;

use crate::db::Database;
use crate::db::workspace_layout::{
    PersistedAgent, PersistedAgentSlot, PersistedPane, PersistedTab, PersistedTileLayout,
    PersistedTileNode, PersistedWorkspaceLayout,
};

#[test]
fn save_and_load_workspace_layout_roundtrip_and_overwrite() {
    let db = Database::open_in_memory().expect("in-memory db");
    let ws = PathBuf::from("/tmp/layout-crud-ws");
    db.trust_workspace(&ws, "ws").expect("trust");

    assert_eq!(
        db.load_workspace_layout(&ws).expect("empty load"),
        None,
        "未保存过时返回 None"
    );

    let layout = PersistedWorkspaceLayout {
        active_tab: 1,
        tabs: vec![
            PersistedTab {
                position: 0,
                name: Some("Editor".to_string()),
                layout: PersistedTileLayout {
                    root: PersistedTileNode::Split {
                        horizontal: true,
                        ratio: 0.4,
                        first: Box::new(PersistedTileNode::Pane(0)),
                        second: Box::new(PersistedTileNode::Pane(1)),
                    },
                    focus: 1,
                    collapsed: Some(0),
                },
                panes: vec![
                    PersistedPane {
                        pane_ordinal: 0,
                        view: "lx".to_string(),
                        kind: "terminal".to_string(),
                        lx_entry: "native".to_string(),
                        ai_web_site: "deepseek".to_string(),
                    },
                    PersistedPane {
                        pane_ordinal: 1,
                        view: "terminal".to_string(),
                        kind: "terminal".to_string(),
                        lx_entry: "native".to_string(),
                        ai_web_site: "deepseek".to_string(),
                    },
                ],
            },
            PersistedTab {
                position: 1,
                name: None,
                layout: PersistedTileLayout {
                    root: PersistedTileNode::Pane(0),
                    focus: 0,
                    collapsed: None,
                },
                panes: vec![PersistedPane {
                    pane_ordinal: 0,
                    view: "lx".to_string(),
                    kind: "terminal".to_string(),
                    lx_entry: "ai_web".to_string(),
                    ai_web_site: "gemini".to_string(),
                }],
            },
        ],
        agents: vec![
            PersistedAgent {
                tab_position: 0,
                pane_ordinal: 0,
                slot: PersistedAgentSlot::Lx,
                lx_entry: Some("native".to_string()),
                ai_web_site: Some("deepseek".to_string()),
                lx_session_id: Some("sess-native-1".to_string()),
                lx_session_title: Some("Refactor DB".to_string()),
                model_provider: Some("openai".to_string()),
                model_id: Some("gpt-5".to_string()),
                model_variant: None,
                terminal_agent_kind: None,
                terminal_command: None,
                terminal_agent_exited: false,
                title: Some("DB Task".to_string()),
                prompt_item_id: Some(3),
                prompt_page_id: Some(7),
            },
            PersistedAgent {
                tab_position: 0,
                pane_ordinal: 1,
                slot: PersistedAgentSlot::Terminal,
                lx_entry: None,
                ai_web_site: None,
                lx_session_id: None,
                lx_session_title: None,
                model_provider: None,
                model_id: None,
                model_variant: None,
                terminal_agent_kind: Some("claude".to_string()),
                terminal_command: Some("claude".to_string()),
                terminal_agent_exited: false,
                title: Some("Claude".to_string()),
                prompt_item_id: None,
                prompt_page_id: None,
            },
            PersistedAgent {
                tab_position: 1,
                pane_ordinal: 0,
                slot: PersistedAgentSlot::Lx,
                lx_entry: Some("ai_web".to_string()),
                ai_web_site: Some("gemini".to_string()),
                lx_session_id: Some("ai-web-gm-xyz".to_string()),
                lx_session_title: None,
                model_provider: None,
                model_id: None,
                model_variant: None,
                terminal_agent_kind: None,
                terminal_command: None,
                terminal_agent_exited: false,
                title: None,
                prompt_item_id: None,
                prompt_page_id: None,
            },
        ],
    };

    db.save_workspace_layout(&ws, &layout).expect("save");
    let loaded = db
        .load_workspace_layout(&ws)
        .expect("load")
        .expect("present");
    assert_eq!(loaded, layout);

    // 覆盖写回较小的单标签布局：旧标签与旧 Agent 必须彻底清除。
    let shrunk = PersistedWorkspaceLayout {
        active_tab: 0,
        tabs: vec![PersistedTab {
            position: 0,
            name: None,
            layout: PersistedTileLayout {
                root: PersistedTileNode::Pane(0),
                focus: 0,
                collapsed: None,
            },
            panes: vec![PersistedPane {
                pane_ordinal: 0,
                view: "lx".to_string(),
                kind: "terminal".to_string(),
                lx_entry: "native".to_string(),
                ai_web_site: "deepseek".to_string(),
            }],
        }],
        agents: Vec::new(),
    };
    db.save_workspace_layout(&ws, &shrunk).expect("overwrite");
    let loaded_shrunk = db
        .load_workspace_layout(&ws)
        .expect("load shrunk")
        .expect("present");
    assert_eq!(loaded_shrunk, shrunk);
}
