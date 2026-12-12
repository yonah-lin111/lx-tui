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
        subagent_report_json: None,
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
        subagent_report_json: None,
    };

    let pane_a =
        allocate_virtual_pane(&mut state, &mut session_panes, Some("s-a"), &req_a).expect("pane a");
    session_panes.insert("s-a".into(), pane_a);
    let pane_b =
        allocate_virtual_pane(&mut state, &mut session_panes, Some("s-b"), &req_b).expect("pane b");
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
    let pane_a2 = allocate_virtual_pane(&mut state, &mut session_panes, Some("s-a"), &req_a)
        .expect("pane a2");
    assert_eq!(pane_a2, pane_a);
    assert_eq!(
        state.workspace_cwd_for_pane(pane_b).as_deref(),
        Some(ws_b.as_path())
    );
}

#[test]
fn cleanup_idle_virtual_panes_retains_background_work_and_reclaims_across_workspaces() {
    let mut state = AppState::demo_lx();
    let root_pane = state.active_tab().layout.focus();
    let mut session_panes = HashMap::new();
    let ws_other = PathBuf::from("/tmp/lx-ws-other-reclaim");
    let req = StartTurnRequest {
        prompt: "hi".into(),
        model: None,
        env: crate::daemon::protocol::ClientTurnEnv {
            workspace: ws_other.clone(),
            cwd: ws_other.clone(),
            entry_mode: "hybrid".into(),
            ..Default::default()
        },
        attachments: Vec::new(),
        subagent_report_json: None,
    };
    let pane =
        allocate_virtual_pane(&mut state, &mut session_panes, Some("s-bg"), &req).expect("pane");
    session_panes.insert("s-bg".into(), pane);
    let coordinator = SessionCoordinator::new(
        PathBuf::from("/tmp/lx-test-cleanup.db"),
        crate::daemon::bus::EventFeed::with_capacity(32),
    );
    let mut streams = ChatStreams::default();

    // 存在在途 external spawn 时，必须保留虚拟窗格与 session_panes 映射，确保自动唤醒可用。
    streams
        .hybrid
        .pending_spawns
        .insert("ext-1".into(), (pane, "s-bg".into()));
    cleanup_idle_virtual_panes(
        &mut state,
        &streams,
        &coordinator,
        &mut session_panes,
        root_pane,
    );
    assert!(session_panes.contains_key("s-bg"));
    assert!(state.pane_anywhere(pane).is_some());

    // 后台任务全部结束后，跨工作区正确回收虚拟窗格与映射，不再泄漏。
    streams.hybrid.pending_spawns.clear();
    cleanup_idle_virtual_panes(
        &mut state,
        &streams,
        &coordinator,
        &mut session_panes,
        root_pane,
    );
    assert!(!session_panes.contains_key("s-bg"));
    assert!(state.pane_anywhere(pane).is_none());
}

#[test]
fn try_send_with_prebuilt_attachments_allows_empty_prompt_and_preserves_attachments() {
    let mut state = AppState::demo_lx();
    state.active_workspace_mut().cwd = Some(PathBuf::from("/tmp/lx-ws-att"));
    let pane = state.active_tab().layout.focus();
    state.models.settings.enabled_providers = vec!["openai".into()];
    state.models.settings.default_model = Some(crate::config::ai::ModelSelection {
        provider: "openai".into(),
        model: "gpt-4o".into(),
        variant: None,
    });
    state.models.settings.providers.insert(
        "openai".into(),
        crate::config::ai::ProviderConfig {
            id: "openai".into(),
            kind: crate::config::ai::ProviderTransport::OpenaiCompatible,
            name: "OpenAI".into(),
            options: crate::config::ai::ProviderOptions {
                api_key: Some("test-key".into()),
                base_url: "https://api.example.invalid/v1".into(),
            },
            models: [(
                "gpt-4o".into(),
                crate::config::ai::ModelConfig {
                    id: "gpt-4o".into(),
                    name: "GPT-4o".into(),
                    transport: None,
                    limit: None,
                    modalities: None,
                    variants: Default::default(),
                    variant: None,
                    pricing: None,
                    extra: serde_json::Map::new(),
                },
            )]
            .into_iter()
            .collect(),
            extra: serde_json::Map::new(),
        },
    );
    let default_model = state.models.settings.default_model.clone();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.entry = LxEntry::Hybrid;
        target
            .lx
            .set_project_root(Some(PathBuf::from("/tmp/lx-ws-att")));
        target.lx.chat.selection = default_model;
        target.lx.input.clear();
        target.lx.cursor = 0;
    }
    state.effects.clear();

    let att = crate::db::chat::MessageAttachmentInput {
        kind: crate::db::chat::MessageAttachmentKind::File,
        label: "README.md".into(),
        source_path: Some("/tmp/lx-ws-att/README.md".into()),
        marker_start: None,
        marker_end: None,
        mime: None,
        width: None,
        height: None,
    };
    assert!(update::try_send_with_prebuilt_attachments(
        &mut state,
        pane,
        vec![att.clone()],
    ));
    let begin = state
        .effects
        .iter()
        .find_map(|eff| match eff {
            crate::app::effects::Effect::BeginChatTurn {
                draft, attachments, ..
            } => Some((draft.clone(), attachments.clone())),
            _ => None,
        })
        .expect("BeginChatTurn effect");
    assert!(begin.0.is_empty());
    assert_eq!(begin.1.len(), 1);
    assert_eq!(begin.1[0].label, "README.md");
}
