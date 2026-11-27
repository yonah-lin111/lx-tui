//! Hybrid 外部 Agent 状态机、入口放行、`@` External Tab、TaskPage、停止面板与清理效应单测。

use std::path::PathBuf;

use super::super::hybrid::{
    apply_external_run_update, apply_external_runs_loaded, refresh_external_cards,
    stop_selected_external_agent,
};
use super::super::stop as stop_panel;
use super::*;
use crate::app::actions::LxInput;
use crate::app::markdown::{ReferKind, parse_references};
use crate::app::prompt::{MentionTab, Prompt};
use crate::app::state::lx::mention::filtered_external_candidates;
use crate::app::state::{
    ExternalAgentMentionEntry, ExternalAgentRunView, ExternalMentionCandidate,
    HybridToolDetailView, LxEntry, RequestState, SlashPanel, StopAction, StopAvailability,
    StopPanel, TaskPage, TaskTab, ToolCallView, ToolDetailView,
};
use crate::app::update::pane::{
    apply_lx_input, cycle_task_tab, select_lx_mention, set_lx_entry, switch_lx_mention_tab,
};
use crate::app::update::workspace::close_pane;
use crate::chat::hybrid::{
    AcpModelOption, ExternalAgentCatalogEntry, ExternalAgentStatus, ExternalTranscriptItem,
    HYBRID_TOOL_NAME, HybridOutcome,
};
use crate::chat::prepare::{AiWebPrepareError, prepare_ai_web_message, prepare_user_message};
use crate::detect::AgentState;

fn external_run(
    agent_id: &str,
    provider: &str,
    title: &str,
    status: ExternalAgentStatus,
    started_at_ms: i64,
) -> ExternalAgentRunView {
    ExternalAgentRunView {
        agent_id: agent_id.into(),
        provider: provider.into(),
        acp_session_id: format!("acp-{agent_id}"),
        title: title.into(),
        cwd: "/tmp/work".into(),
        model: None,
        status,
        started_at_ms,
        completed_at_ms: (!status.is_active()).then_some(started_at_ms + 1_000),
        live_activity: None,
        last_report: None,
        error_message: None,
        chat: crate::app::state::external_chat(
            agent_id,
            &[ExternalTranscriptItem::User { text: title.into() }],
            status,
        ),
        available_models: Vec::new(),
        waiting_interaction: None,
    }
}

fn catalog_entry(id: &str, display_name: &str, installed: bool) -> ExternalAgentCatalogEntry {
    ExternalAgentCatalogEntry {
        id: id.into(),
        display_name: display_name.into(),
        description: format!("{display_name} ACP agent"),
        installed,
        command: installed.then(|| id.into()),
        binary_path: installed.then(|| PathBuf::from(format!("/usr/local/bin/{id}"))),
        default_model: None,
        has_configured_default: false,
        available_models: Vec::new(),
        model_variants: std::collections::BTreeMap::new(),
    }
}

fn hybrid_state(draft: &str) -> (AppState, PaneId) {
    let mut state = ready_state(draft);
    let pane = focus_pane(&state);
    state.pane_mut_anywhere(pane).unwrap().lx.entry = LxEntry::Hybrid;
    (state, pane)
}

#[test]
fn hybrid_entry_enables_send_thinking_steer_btw_recap_and_rewind() {
    let (mut state, pane) = hybrid_state("hello hybrid");
    assert!(LxEntry::Hybrid.uses_local_chat());
    assert!(LxEntry::Hybrid.is_hybrid());
    assert!(!LxEntry::Native.is_hybrid());

    // 1. 发送与思考档位切换
    if let Some(model) = state
        .models
        .settings
        .providers
        .get_mut("p")
        .and_then(|p| p.models.get_mut("m"))
    {
        model
            .variants
            .insert("low".into(), serde_json::json!({"reasoningEffort": "low"}));
    }
    assert!(cycle_thinking_variant(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .chat
            .effective_selection(&state.models)
            .and_then(|s| s.variant),
        Some("low".to_string())
    );
    assert!(try_send(&mut state, pane));
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, crate::app::effects::Effect::BeginChatTurn { .. }))
    );

    // 2. 流中 steer 与 /btw
    on_turn_committed(
        &mut state,
        pane,
        1,
        &TurnCommitted {
            session_id: "sess-hybrid".into(),
            user_message_id: "u-1".into(),
            assistant_message_id: "a-1".into(),
            turn_index: 0,
            user_sequence: 0,
            assistant_sequence: 1,
            created_at_ms: 1_000,
            revision: 0,
            attachments: Vec::new(),
        },
    );
    state.pane_mut_anywhere(pane).unwrap().lx.input = "steer input".into();
    assert!(super::super::steer::try_submit(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .chat
            .pending_steers
            .len(),
        1
    );

    assert!(super::super::btw::open_btw_tab(&mut state, pane));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .task
            .as_ref()
            .map(|p| p.tab),
        Some(TaskTab::Btw)
    );
    assert!(close_task_page(&mut state, pane));

    // 3. 终态后 recap 与 rewind
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target.lx.chat.request = RequestState::Idle;
        target.lx.chat.messages[1].status = "complete".into();
        target.lx.chat.messages[1]
            .steps
            .push(AssistantStepView::Part {
                position: 0,
                part: ChatPartView {
                    kind: crate::chat::events::PartKind::Text,
                    content: "assistant response".into(),
                    provider_metadata_json: None,
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: None,
                },
            });
        target.lx.input.clear();
        for turn in [0, 1, 2] {
            target.lx.recap.on_turn_completed(turn);
        }
    }
    assert!(super::super::recap::recap_command(&mut state, pane));
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, crate::app::effects::Effect::GenerateRecap { .. }))
    );
    let _ = super::super::recap::cancel_pending_recap(&mut state, pane);

    assert!(super::super::rewind::select_latest(&mut state, pane).is_some());
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .rewind
            .selected
            .is_some()
    );
}

#[test]
fn mention_external_tab_visibility_is_scoped_to_hybrid_only() {
    let (mut state, pane) = hybrid_state("");
    apply_lx_input(&mut state, LxInput::Char('@'));
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.mention_tabs(),
        &MentionTab::HYBRID_ALL
    );
    assert_eq!(MentionTab::HYBRID_ALL.len(), 6);
    assert_eq!(MentionTab::ALL.len(), 5);
    assert_eq!(MentionTab::PROMPT_ALL.len(), 4);

    // Hybrid 允许切换到 External
    assert!(
        state
            .pane_mut_anywhere(pane)
            .unwrap()
            .lx
            .mention_set_tab(MentionTab::External)
    );
    assert!(
        state
            .pane_mut_anywhere(pane)
            .unwrap()
            .lx
            .mention_set_tab(MentionTab::Files)
    );
    assert!(switch_lx_mention_tab(&mut state, pane, 5));

    // Native 仅有 5 个 Tab，隐藏 External
    set_lx_entry(&mut state, pane, LxEntry::Native);
    let native_lx = &mut state.pane_mut_anywhere(pane).unwrap().lx;
    assert_eq!(native_lx.mention_tabs(), &MentionTab::ALL);
    native_lx.insert_char('@');
    assert!(!native_lx.mention_set_tab(MentionTab::External));

    // AiWeb 仅 1 个 Tab（Files）
    set_lx_entry(&mut state, pane, LxEntry::AiWeb);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.mention_tabs(),
        &[MentionTab::Files]
    );

    // 右侧 Prompt 编辑器仅 4 个 Tab 且拒绝 External
    let mut prompt = Prompt::new(PaneId::alloc());
    prompt.insert_char('@');
    assert!(!prompt.mention_set_tab(MentionTab::External));
    assert_eq!(prompt.mention_tab(), MentionTab::Files);
}

#[test]
fn mention_external_candidate_sorting_insertion_and_atomic_backspace() {
    let catalog = vec![
        catalog_entry("missing-cli", "Missing CLI", false),
        catalog_entry("opencode", "OpenCode", true),
    ];
    let runs = vec![
        ExternalAgentMentionEntry {
            agent_id: "ext_01".into(),
            provider: "opencode".into(),
            title: "old run".into(),
            status: ExternalAgentStatus::Idle,
            model: None,
            available_models: Vec::new(),
        },
        ExternalAgentMentionEntry {
            agent_id: "ext_02".into(),
            provider: "opencode".into(),
            title: "new run".into(),
            status: ExternalAgentStatus::Running,
            model: None,
            available_models: Vec::new(),
        },
        ExternalAgentMentionEntry {
            agent_id: "ext_done".into(),
            provider: "opencode".into(),
            title: "finished".into(),
            status: ExternalAgentStatus::Completed,
            model: None,
            available_models: Vec::new(),
        },
    ];

    let candidates = filtered_external_candidates(&catalog, &runs, "");
    assert_eq!(candidates.len(), 4);
    assert!(matches!(
        &candidates[0],
        ExternalMentionCandidate::ActiveRun(r) if r.agent_id == "ext_02"
    ));
    assert!(matches!(
        &candidates[1],
        ExternalMentionCandidate::ActiveRun(r) if r.agent_id == "ext_01"
    ));
    assert!(matches!(
        &candidates[2],
        ExternalMentionCandidate::Catalog(c) if c.id == "opencode" && c.installed
    ));
    assert!(matches!(
        &candidates[3],
        ExternalMentionCandidate::Catalog(c) if c.id == "missing-cli" && !c.installed
    ));

    // 在 Lx 中打开 `@` External Tab 并确认插入与整块退格删除
    let (mut state, pane) = hybrid_state("");
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target.lx.set_mention_external_catalog(catalog.clone());
        target.lx.external_agents.upsert_run(external_run(
            "ext_01",
            "opencode",
            "inspect auth",
            ExternalAgentStatus::Running,
            100,
        ));
    }
    apply_lx_input(&mut state, LxInput::Char('@'));
    assert!(switch_lx_mention_tab(&mut state, pane, 5));
    // 活跃外部实例按 Enter 直接插入引用（Shift+Enter 才打开模型面板）。
    assert!(select_lx_mention(&mut state, pane, 0));
    let target = state.pane_anywhere(pane).unwrap();
    assert_eq!(target.lx.input, "@[refer-external](ext_01:opencode) ");
    assert_eq!(target.lx.cursor, target.lx.input.len());

    // 一次 Backspace 原子删除整块 `@[refer-external](...) `
    apply_lx_input(&mut state, LxInput::Backspace);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.input, "");

    // 初次使用目录条目（尚未在 hybrid.json 配置默认模型）：Enter 自动打开二级模型面板，输入模型确认后插入引用。
    apply_lx_input(&mut state, LxInput::Char('@'));
    assert!(switch_lx_mention_tab(&mut state, pane, 5));
    assert!(select_lx_mention(&mut state, pane, 1));
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .mention()
            .external_models_open()
    );
    for ch in "openai/gpt-5".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Enter);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.input,
        "@[refer-external](opencode:openai/gpt-5) "
    );

    // 选中未安装条目：不插入并弹 Warning Toast
    apply_lx_input(&mut state, LxInput::Char('@'));
    assert!(switch_lx_mention_tab(&mut state, pane, 5));
    let before = state.pane_anywhere(pane).unwrap().lx.input.clone();
    assert!(select_lx_mention(&mut state, pane, 2));
    let after = state.pane_anywhere(pane).unwrap();
    assert_eq!(after.lx.input, before);
    let toast = after.lx.toast.as_ref().expect("warning toast");
    assert_eq!(toast.kind, crate::app::toast::ToastKind::Warning);
    assert!(toast.message.contains("Missing CLI"));
}

#[test]
fn task_tabs_and_external_stop_behavior() {
    assert_eq!(
        TaskTab::tabs_for(LxEntry::Hybrid),
        &[
            TaskTab::Processes,
            TaskTab::Agents,
            TaskTab::External,
            TaskTab::Btw
        ]
    );
    assert_eq!(
        TaskTab::tabs_for(LxEntry::Native),
        &[TaskTab::Processes, TaskTab::Agents, TaskTab::Btw]
    );

    let mut page = TaskPage::default();
    assert!(page.cycle_tab_for(LxEntry::Hybrid, 1));
    assert_eq!(page.tab, TaskTab::Agents);
    assert!(page.cycle_tab_for(LxEntry::Hybrid, 1));
    assert_eq!(page.tab, TaskTab::External);
    assert!(page.cycle_tab_for(LxEntry::Hybrid, 1));
    assert_eq!(page.tab, TaskTab::Btw);

    // 在状态中切换并按 `x` 停止选中外部实例
    let (mut state, pane) = hybrid_state("");
    state.pane_mut_anywhere(pane).unwrap().lx.chat.session_id = Some("sess-ext".into());
    apply_external_run_update(
        &mut state,
        pane,
        "sess-ext",
        external_run(
            "ext_99",
            "opencode",
            "fix tests",
            ExternalAgentStatus::Running,
            100,
        ),
    );
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.agent_state(),
        AgentState::Working
    );
    assert!(open_task_page(&mut state, pane));
    assert!(cycle_task_tab(&mut state, pane, 2));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .task
            .as_ref()
            .map(|p| p.tab),
        Some(TaskTab::External)
    );
    state.effects.clear();
    assert!(stop_selected_external_agent(&mut state, pane));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        crate::app::effects::Effect::StopExternalAgents {
            pane: p,
            session_id,
            agent_id: Some(id),
        } if *p == pane && session_id == "sess-ext" && id == "ext_99"
    )));
}

#[test]
fn stop_availability_and_stop_panel_handle_external_agents() {
    let (mut state, pane) = hybrid_state("");
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target.lx.chat.session_id = Some("sess-stop-ext".into());
        target.lx.external_agents.upsert_run(external_run(
            "ext_1",
            "opencode",
            "work",
            ExternalAgentStatus::Running,
            10,
        ));
        target.lx.external_agents.upsert_run(external_run(
            "ext_2",
            "opencode",
            "idle",
            ExternalAgentStatus::Idle,
            20,
        ));
    }
    let availability = StopAvailability::from_lx(&state.pane_anywhere(pane).unwrap().lx);
    assert_eq!(availability.external_agents, 1);
    assert!(availability.any());
    assert!(availability.enabled(StopAction::ExternalAgents));

    // 打开停止面板并选中 ExternalAgents 执行
    state.pane_mut_anywhere(pane).unwrap().lx.slash =
        Some(SlashPanel::Stop(Box::new(StopPanel::new(availability))));
    if let Some(SlashPanel::Stop(panel)) = state.pane_mut_anywhere(pane).unwrap().lx.slash.as_mut()
    {
        panel.window.active = 3;
        assert_eq!(panel.active_action(), StopAction::ExternalAgents);
    }
    state.effects.clear();
    assert!(stop_panel::apply_enter(&mut state, pane));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        crate::app::effects::Effect::StopExternalAgents {
            pane: p,
            session_id,
            agent_id: None,
        } if *p == pane && session_id == "sess-stop-ext"
    )));

    // StopAction::All 也下发 StopExternalAgents
    state.effects.clear();
    state.pane_mut_anywhere(pane).unwrap().lx.slash =
        Some(SlashPanel::Stop(Box::new(StopPanel::new(availability))));
    assert!(stop_panel::apply_enter(&mut state, pane));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        crate::app::effects::Effect::StopExternalAgents {
            pane: p,
            session_id,
            agent_id: None,
        } if *p == pane && session_id == "sess-stop-ext"
    )));
}

#[test]
fn lifecycle_cleanup_and_entry_switch_reset_external_state() {
    // 1. /new 发出 CancelExternalAgents 并清空 external_agents
    let (mut state, pane) = hybrid_state("");
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target.lx.chat.session_id = Some("sess-old".into());
        target.lx.external_agents.upsert_run(external_run(
            "ext_1",
            "opencode",
            "task",
            ExternalAgentStatus::Running,
            10,
        ));
    }
    state.effects.clear();
    assert!(new_session(&mut state, pane));
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .external_agents
            .is_empty()
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        crate::app::effects::Effect::CancelExternalAgents {
            pane: Some(p),
            session_id,
            agent_id: None,
        } if *p == pane && session_id == "sess-old"
    )));

    // 2. close_pane 对非唯一窗格发出 CancelExternalAgents
    let pane_b = state
        .active_tab_mut()
        .split_pane(pane, ratatui::layout::Direction::Vertical)
        .expect("split");
    {
        let b = state.pane_mut_anywhere(pane_b).unwrap();
        b.view = crate::app::state::PaneView::Lx;
        b.lx.entry = LxEntry::Hybrid;
        b.lx.chat.session_id = Some("sess-pane-b".into());
    }
    state.effects.clear();
    close_pane(&mut state, 0, 0, pane_b);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        crate::app::effects::Effect::CancelExternalAgents {
            pane: Some(p),
            session_id,
            agent_id: None,
        } if *p == pane_b && session_id == "sess-pane-b"
    )));

    // 3. 切出 Hybrid 复位 External mention/task tab
    let (mut state, pane) = hybrid_state("");
    apply_lx_input(&mut state, LxInput::Char('@'));
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target.lx.chat.session_id = Some("sess-switch".into());
        assert!(target.lx.mention_set_tab(MentionTab::External));
        let mut page = TaskPage::default();
        page.select_tab(TaskTab::External);
        target.lx.task = Some(page);
    }
    set_lx_entry(&mut state, pane, LxEntry::Native);
    let target = state.pane_anywhere(pane).unwrap();
    assert_eq!(target.lx.mention_tab(), MentionTab::Files);
    assert_eq!(
        target.lx.task.as_ref().map(|p| p.tab),
        Some(TaskTab::Processes)
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        crate::app::effects::Effect::CancelExternalAgents {
            pane: Some(p),
            session_id,
            agent_id: None,
        } if *p == pane && session_id == "sess-switch"
    )));
}

#[test]
fn refer_external_passes_local_prepare_and_is_rejected_by_ai_web() {
    let raw = "ask @[refer-external](opencode) to inspect";
    let parsed = parse_references(raw);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].kind, ReferKind::External);
    assert_eq!(parsed[0].path, "opencode");

    let prepared = prepare_user_message(&PathBuf::from("."), raw, &[]).expect("local prepare ok");
    assert_eq!(prepared.attachments.len(), 1);
    assert_eq!(
        prepared.attachments[0].kind,
        crate::db::chat::MessageAttachmentKind::External
    );
    assert_eq!(prepared.attachments[0].label, "opencode");

    let web_err = prepare_ai_web_message(&PathBuf::from("."), "u-1", raw, &[])
        .expect_err("ai web rejects local external reference");
    assert_eq!(web_err, AiWebPrepareError::LocalReferenceUnsupported);
}

#[test]
fn hybrid_tool_detail_view_decodes_and_refreshes_from_runs() {
    let args = r#"{"action":"spawn","agent":"opencode","title":"Audit repo","task":"check tests"}"#;
    let from_args = HybridToolDetailView::from_arguments(args).expect("args detail");
    assert_eq!(from_args.action, "spawn");
    assert_eq!(from_args.provider.as_deref(), Some("opencode"));
    assert_eq!(from_args.title.as_deref(), Some("Audit repo"));

    let outcome = HybridOutcome::Spawned {
        agent_id: "ext_42".into(),
        provider: "opencode".into(),
        title: "Audit repo".into(),
        acp_session_id: "ses_abc".into(),
        cwd: "/tmp/work".into(),
        model: None,
    };
    let val = outcome.to_json();
    let from_val = HybridToolDetailView::from_outcome_value(&val).expect("outcome value");
    assert_eq!(from_val.agent_id.as_deref(), Some("ext_42"));
    assert_eq!(from_val.status.as_deref(), Some("running"));

    let raw_json = val.to_string();
    let mut call = ToolCallView::new("call-1", HYBRID_TOOL_NAME, 0);
    assert!(call.accept_arguments(args.to_string()));
    call.detail = ToolDetailView::from_tool(Some(&raw_json), args).map(Box::new);
    assert!(matches!(
        call.detail.as_deref(),
        Some(ToolDetailView::Hybrid(v)) if v.agent_id.as_deref() == Some("ext_42")
    ));

    // 回填实时活动与终态汇报
    let (mut state, pane) = hybrid_state("");
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target.lx.chat.session_id = Some("sess-cards".into());
        target.lx.chat.messages.push(ChatMessageView {
            id: "m-1".into(),
            sequence: 0,
            kind: "chat".into(),
            role: "assistant".into(),
            status: "complete".into(),
            turn_index: 0,
            shell: None,
            steps: vec![AssistantStepView::Tool { position: 0, call }],
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            duration_ms: None,
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_output_tokens: None,
            decode_ms: None,
            turn_context: None,
        });
    }
    let mut run = external_run(
        "ext_42",
        "opencode",
        "Audit repo",
        ExternalAgentStatus::Idle,
        50,
    );
    run.model = Some("provider/model-a".into());
    run.last_report = Some("Audit complete".into());
    run.live_activity = Some("Editing src/lib.rs".into());
    apply_external_runs_loaded(&mut state, pane, "sess-cards", vec![run]);

    let lx = &mut state.pane_mut_anywhere(pane).unwrap().lx;
    assert!(refresh_external_cards(lx));
    let AssistantStepView::Tool { call, .. } = &lx.chat.messages[0].steps[0] else {
        panic!("expected tool step");
    };
    let Some(ToolDetailView::Hybrid(detail)) = call.detail.as_deref() else {
        panic!("expected hybrid detail");
    };
    assert_eq!(detail.status.as_deref(), Some("idle"));
    assert_eq!(detail.model.as_deref(), Some("provider/model-a"));
    assert_eq!(detail.report.as_deref(), Some("Audit complete"));
    assert_eq!(detail.live_activity, None);
}

#[test]
fn mention_external_active_model_switch_opens_second_level_and_emits_effect() {
    let (mut state, pane) = hybrid_state("");
    let mut run = external_run(
        "ext_models",
        "opencode",
        "model switch",
        ExternalAgentStatus::Idle,
        100,
    );
    run.model = Some("provider/model-a".into());
    run.available_models = vec![
        AcpModelOption {
            value: "provider/model-a".into(),
            name: "Model A".into(),
            description: None,
        },
        AcpModelOption {
            value: "provider/model-b".into(),
            name: "Model B".into(),
            description: None,
        },
    ];
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target.lx.chat.session_id = Some("sess-models".into());
        target.lx.external_agents.upsert_run(run);
    }
    apply_lx_input(&mut state, LxInput::Char('@'));
    assert!(switch_lx_mention_tab(&mut state, pane, 5));
    // 活跃实例通过 Shift+Enter（EnterFolder）打开二级模型切换面板。
    apply_lx_input(&mut state, LxInput::EnterFolder);
    {
        let lx = &state.pane_anywhere(pane).unwrap().lx;
        assert!(lx.mention().external_models_open(), "模型二级面板应打开");
        assert_eq!(lx.input, "@");
    }
    // 过滤到 Model B 并确认：过滤词进入二级面板，不污染主草稿。
    apply_lx_input(&mut state, LxInput::Char('B'));
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.input, "@");
    apply_lx_input(&mut state, LxInput::Enter);
    let target = state.pane_anywhere(pane).unwrap();
    assert_eq!(target.lx.input, "@[refer-external](ext_models:opencode) ");
    assert!(!target.lx.mention().external_models_open());
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::SetExternalAgentModel {
            agent_id,
            model,
            ..
        } if agent_id == "ext_models" && model == "provider/model-b"
    )));
}

#[test]
fn mention_external_catalog_model_writes_model_into_reference() {
    let (mut state, pane) = hybrid_state("");
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target
            .lx
            .set_mention_external_catalog(vec![catalog_entry("opencode", "OpenCode", true)]);
        let mut run = external_run(
            "ext_seed",
            "opencode",
            "seed",
            ExternalAgentStatus::Completed,
            10,
        );
        run.available_models = vec![AcpModelOption {
            value: "provider/model-a".into(),
            name: "Model A".into(),
            description: None,
        }];
        target.lx.external_agents.upsert_run(run);
    }
    apply_lx_input(&mut state, LxInput::Char('@'));
    assert!(switch_lx_mention_tab(&mut state, pane, 5));
    // 已结束实例不进入 @ External；唯一候选是目录条目。
    assert!(select_lx_mention(&mut state, pane, 0));
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .mention()
            .external_models_open()
    );
    apply_lx_input(&mut state, LxInput::Enter);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.input,
        "@[refer-external](opencode:provider/model-a) "
    );
    assert!(!state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::SetExternalAgentModel { .. }
    )));
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::SetExternalDefaultModel { provider, model, .. }
            if provider == "opencode" && model == "provider/model-a"
    )));
}

fn model_opt(value: &str) -> AcpModelOption {
    AcpModelOption {
        value: value.into(),
        name: value.into(),
        description: None,
    }
}

fn type_lx(state: &mut AppState, text: &str) {
    for ch in text.chars() {
        apply_lx_input(state, LxInput::Char(ch));
    }
}

fn open_external_picker(catalog: Vec<ExternalAgentCatalogEntry>) -> (AppState, PaneId) {
    let (mut state, pane) = hybrid_state("");
    state
        .pane_mut_anywhere(pane)
        .unwrap()
        .lx
        .set_mention_external_catalog(catalog);
    apply_lx_input(&mut state, LxInput::Char('@'));
    apply_lx_input(&mut state, LxInput::Left);
    apply_lx_input(&mut state, LxInput::Enter);
    (state, pane)
}

#[test]
fn mention_external_catalog_without_active_runs_opens_picker_highlights_default_and_saves_on_home()
{
    let mut entry = catalog_entry("opencode", "OpenCode", true);
    entry.default_model = Some("opencode-go/deepseek-v4.1-flash#medium".into());
    entry.available_models = vec![
        model_opt("openai/gpt-5"),
        model_opt("opencode-go/deepseek-v4.1-flash#medium"),
    ];
    let (mut state, pane) = open_external_picker(vec![entry]);
    // 确认处于首页（无 session_id、无活跃外部实例）且高亮 default_model。
    {
        let lx = &state.pane_anywhere(pane).unwrap().lx;
        assert!(lx.chat.session_id.is_none() && lx.external_agents.runs.is_empty());
        let picker = lx
            .mention()
            .external_model_picker()
            .expect("catalog picker must open without active runs");
        assert_eq!(
            picker.current.as_deref(),
            Some("opencode-go/deepseek-v4.1-flash#medium")
        );
        assert_eq!(
            picker.selected().map(|opt| opt.value.as_str()),
            Some("opencode-go/deepseek-v4.1-flash#medium")
        );
    }

    // 过滤并选择 openai/gpt-5：写回引用、更新内存目录默认模型、派发持久化 Effect。
    type_lx(&mut state, "gpt-5");
    apply_lx_input(&mut state, LxInput::Enter);

    let lx = &state.pane_anywhere(pane).unwrap().lx;
    assert_eq!(lx.input, "@[refer-external](opencode:openai/gpt-5) ");
    assert_eq!(
        lx.mention_external_catalog()[0].default_model.as_deref(),
        Some("openai/gpt-5")
    );
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::SetExternalDefaultModel { provider, model, .. }
            if provider == "opencode" && model == "openai/gpt-5"
    )));
}

#[test]
fn mention_external_model_picker_fuzzy_matches_edits_and_submits_custom_model() {
    let mut entry = catalog_entry("opencode", "OpenCode", true);
    entry.available_models = vec![
        model_opt("openai/gpt-5"),
        model_opt("opencode-go/deepseek-v4.1-flash"),
    ];
    let (mut state, pane) = open_external_picker(vec![entry]);

    // 模糊子序列 `dsv4f` 命中 `opencode-go/deepseek-v4.1-flash`。
    type_lx(&mut state, "dsv4f");
    {
        let picker = state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .mention()
            .external_model_picker()
            .expect("picker open");
        assert_eq!(
            picker.selected().map(|opt| opt.value.as_str()),
            Some("opencode-go/deepseek-v4.1-flash")
        );
    }

    // Ctrl+U 清空输入框后输入自定义模型 ID，再 Ctrl+W 删末尾词段并补全提交。
    apply_lx_input(&mut state, LxInput::DeleteToLineStart);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .mention()
            .external_model_picker()
            .unwrap()
            .filter
            .text(),
        ""
    );
    type_lx(&mut state, "custom/my-model-old");
    apply_lx_input(&mut state, LxInput::DeleteWordBackward);
    type_lx(&mut state, "v2");
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .mention()
            .external_model_picker()
            .unwrap()
            .custom_model(),
        Some("custom/my-model-v2")
    );

    apply_lx_input(&mut state, LxInput::Enter);
    let lx = &state.pane_anywhere(pane).unwrap().lx;
    assert_eq!(lx.input, "@[refer-external](opencode:custom/my-model-v2) ");
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        crate::app::effects::Effect::SetExternalDefaultModel { provider, model, .. }
            if provider == "opencode" && model == "custom/my-model-v2"
    )));
}

#[test]
fn mention_external_catalog_with_empty_probed_models_still_opens_for_custom_input() {
    let (mut state, pane) = open_external_picker(vec![catalog_entry("opencode", "OpenCode", true)]);
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .mention()
            .external_models_open(),
        "empty catalog model list should still open picker for custom model entry"
    );

    type_lx(&mut state, "anthropic/claude-opus-4");
    apply_lx_input(&mut state, LxInput::Enter);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.input,
        "@[refer-external](opencode:anthropic/claude-opus-4) "
    );
}

#[test]
fn mention_external_first_time_picks_model_and_variant_then_enter_reuses_and_shift_enter_reopens() {
    let mut entry = catalog_entry("opencode", "OpenCode", true);
    entry.default_model = Some("google/gemini-4-neon#medium".into());
    entry.has_configured_default = false;
    entry.available_models = vec![model_opt("google/gemini-4-neon")];
    entry.model_variants.insert(
        "google/gemini-4-neon".into(),
        vec!["low".into(), "medium".into(), "high".into()],
    );
    let (mut state, pane) = open_external_picker(vec![entry]);
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .mention()
            .external_models_open()
    );

    // 2. 选中配置了 variants 的模型：按 Enter 进入思考等级选择（默认高亮 medium）。
    apply_lx_input(&mut state, LxInput::Enter);
    {
        let picker = state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .mention()
            .external_model_picker()
            .expect("picker stays open in variants stage");
        assert!(picker.in_variants());
        assert_eq!(picker.selected_variant(), Some("medium"));
    }

    // 按 Esc 退回第一级模型列表，再按 Enter 回到思考等级并选 high 确认。
    apply_lx_input(&mut state, LxInput::Escape);
    assert!(
        !state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .mention()
            .external_model_picker()
            .unwrap()
            .in_variants()
    );
    apply_lx_input(&mut state, LxInput::Enter);
    apply_lx_input(&mut state, LxInput::Down);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .mention()
            .external_model_picker()
            .unwrap()
            .selected_variant(),
        Some("high")
    );
    apply_lx_input(&mut state, LxInput::Enter);

    {
        let lx = &state.pane_anywhere(pane).unwrap().lx;
        assert_eq!(
            lx.input,
            "@[refer-external](opencode:google/gemini-4-neon#high) "
        );
        assert!(lx.mention_external_catalog()[0].has_configured_default);
        assert_eq!(
            lx.mention_external_catalog()[0].default_model.as_deref(),
            Some("google/gemini-4-neon#high")
        );
    }

    // 3. 再次触发 `@External`：直接按 Enter 立即插入已保存的默认模型，不弹模型面板！
    state.pane_mut_anywhere(pane).unwrap().lx.clear();
    apply_lx_input(&mut state, LxInput::Char('@'));
    apply_lx_input(&mut state, LxInput::Left);
    apply_lx_input(&mut state, LxInput::Enter);
    {
        let lx = &state.pane_anywhere(pane).unwrap().lx;
        assert!(!lx.mention().external_models_open());
        assert_eq!(
            lx.input,
            "@[refer-external](opencode:google/gemini-4-neon#high) "
        );
    }

    // 4. 再次触发 `@External` 并按 Shift+Enter（EnterFolder）：主动重新打开模型面板。
    state.pane_mut_anywhere(pane).unwrap().lx.clear();
    apply_lx_input(&mut state, LxInput::Char('@'));
    apply_lx_input(&mut state, LxInput::Left);
    apply_lx_input(&mut state, LxInput::EnterFolder);
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .mention()
            .external_models_open(),
        "Shift+Enter must reopen external model picker"
    );
}

#[test]
fn external_detail_tool_card_folds_from_click_target() {
    let (mut state, pane) = hybrid_state("");
    let mut run = external_run(
        "ext_fold",
        "opencode",
        "fold test",
        ExternalAgentStatus::Idle,
        10,
    );
    run.set_transcript(&[
        ExternalTranscriptItem::User {
            text: "run the tool".into(),
        },
        ExternalTranscriptItem::ToolCall {
            tool_call_id: "tc-fold".into(),
            title: "read src/lib.rs".into(),
            kind: Some("read".into()),
            status: "completed".into(),
            output: Some(
                (0..20)
                    .map(|index| format!("output line {index}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
        },
    ]);
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target.lx.external_agents.upsert_run(run);
        target.lx.external_agents.selected_id = Some("ext_fold".into());
        target.lx.task = Some(TaskPage {
            tab: TaskTab::External,
            external_follow: true,
            external_total_rows: 30,
            external_visible: 10,
            ..TaskPage::default()
        });
    }
    let target = crate::app::state::CardTarget::Tool {
        message_id: "ext:ext_fold:a:0".into(),
        call_id: "tc-fold".into(),
        section: crate::app::state::CardSection::Body,
    };
    assert!(super::super::hybrid::toggle_external_card(
        &mut state, pane, target
    ));
    let target_pane = state.pane_anywhere(pane).unwrap();
    let run = target_pane.lx.external_agents.by_agent("ext_fold").unwrap();
    assert!(run.chat.detail_is_expanded("ext:ext_fold:a:0", "tc-fold"));
    let page = target_pane.lx.task.as_ref().unwrap();
    assert!(!page.external_follow, "fold must pin the viewport");
    assert_eq!(page.external_scroll, 20);
}

#[test]
fn external_list_shortcuts_filter_search_and_ignore_shift_enter() {
    let (mut state, pane) = hybrid_state("");
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target.lx.chat.session_id = Some("sess-keys".into());
        target.lx.external_agents.upsert_run(external_run(
            "ext_keys",
            "opencode",
            "keyboard test",
            ExternalAgentStatus::Idle,
            10,
        ));
        target.lx.external_agents.selected_id = Some("ext_keys".into());
        target.lx.task = Some(TaskPage {
            tab: TaskTab::External,
            ..TaskPage::default()
        });
        let snapshot = target.lx.external_agents.clone();
        target
            .lx
            .task
            .as_mut()
            .unwrap()
            .sync_external_window(&snapshot);
    }
    apply_lx_input(&mut state, LxInput::Tab);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .task
            .as_ref()
            .unwrap()
            .external_filter,
        crate::app::state::AgentFilter::Active
    );
    apply_lx_input(&mut state, LxInput::Char('k'));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .task
            .as_ref()
            .unwrap()
            .external_search
            .text(),
        "k"
    );
    let effects_before = state.effects.len();
    // External 后台不再允许 ⇧↵ 进入编辑态，也不发送追问效应。
    apply_lx_input(&mut state, LxInput::EnterFolder);
    assert_eq!(state.effects.len(), effects_before);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .task
            .as_ref()
            .unwrap()
            .tab,
        TaskTab::External
    );
}

#[test]
fn home_tab_does_not_switch_primary_entries_and_toggles_web_site_focus() {
    use crate::app::state::AiWebSite;

    let mut state = ready_state("");
    let pane = state.active_tab().layout.focus();
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);

    // Native / Hybrid / Automation 首页按 Tab 不再切换一级 Agent。
    for entry in [LxEntry::Native, LxEntry::Hybrid, LxEntry::Automation] {
        set_lx_entry(&mut state, pane, entry);
        apply_lx_input(&mut state, LxInput::Tab);
        let lx = &state.pane_anywhere(pane).unwrap().lx;
        assert_eq!(lx.entry, entry, "非 Web 首页按 Tab 不得切换一级入口");
        assert!(!lx.ai_web_site_focus);
    }

    // 切到 Web 首页：默认一级态（ai_web_site_focus == false），按 Tab 切到二级站点行。
    set_lx_entry(&mut state, pane, LxEntry::AiWeb);
    assert!(!state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.ai_web_site,
        AiWebSite::Deepseek
    );

    apply_lx_input(&mut state, LxInput::Tab);
    assert!(state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::AiWeb);

    // 二级态下空输入框 ←/→ 循环切换 DeepSeek ↔ Gemini ↔ Grok，且保持二级态。
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.ai_web_site,
        AiWebSite::Gemini
    );
    assert!(state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.ai_web_site,
        AiWebSite::Grok
    );
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.ai_web_site,
        AiWebSite::Deepseek
    );
    apply_lx_input(&mut state, LxInput::Left);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.ai_web_site,
        AiWebSite::Grok
    );

    // 再按 Tab 回到一级态，此时 → 切回一级入口（Native）。
    apply_lx_input(&mut state, LxInput::Tab);
    assert!(!state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);

    // Esc 也能从二级态退回一级态；重复点击一级 Web 也退回一级态。
    set_lx_entry(&mut state, pane, LxEntry::AiWeb);
    apply_lx_input(&mut state, LxInput::Tab);
    assert!(state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);
    apply_lx_input(&mut state, LxInput::Escape);
    assert!(!state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);
    apply_lx_input(&mut state, LxInput::Tab);
    assert!(state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);
    set_lx_entry(&mut state, pane, LxEntry::AiWeb);
    assert!(!state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);

    // 绑定会话离开首页后，Tab 不再切换二级焦点。
    state.pane_mut_anywhere(pane).unwrap().lx.chat.session_id = Some("ai-web-ds-1".into());
    apply_lx_input(&mut state, LxInput::Tab);
    assert!(!state.pane_anywhere(pane).unwrap().lx.ai_web_site_focus);
}

#[test]
fn home_tab_does_not_switch_entry_while_mention_visible_or_request_busy() {
    let mut state = ready_state("");
    let pane = state.active_tab().layout.focus();

    // 1. `@` 无匹配时 mention_visible() 为 true 而 mention_open() 为 false：Tab 不得切模式。
    for ch in "@zz_no_match".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    {
        let lx = &state.pane_anywhere(pane).unwrap().lx;
        assert!(lx.mention_visible());
        assert!(!lx.mention_open());
    }
    apply_lx_input(&mut state, LxInput::Tab);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);

    // 2. Committing 请求在途时，即使仍未绑定 session_id，Tab 也不得切模式。
    state.pane_mut_anywhere(pane).unwrap().lx.clear();
    state.pane_mut_anywhere(pane).unwrap().lx.chat.request = RequestState::Committing {
        generation: 1,
        draft: "hi".into(),
    };
    apply_lx_input(&mut state, LxInput::Tab);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);
}

#[test]
fn home_left_right_cycles_entries_only_when_input_empty_and_on_home() {
    let mut state = ready_state("");
    let pane = state.active_tab().layout.focus();
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);

    // 首页空输入框按 → 正向循环切换 4 个入口。
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Hybrid);
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.entry,
        LxEntry::Automation
    );
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::AiWeb);
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);

    // 首页空输入框按 ← 反向首尾循环切换。
    apply_lx_input(&mut state, LxInput::Left);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::AiWeb);
    apply_lx_input(&mut state, LxInput::Left);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.entry,
        LxEntry::Automation
    );
    apply_lx_input(&mut state, LxInput::Left);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Hybrid);
    apply_lx_input(&mut state, LxInput::Left);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);

    // 输入任意字符后，←/→ 恢复为普通光标移动，不再切换 Agent。
    apply_lx_input(&mut state, LxInput::Char('a'));
    apply_lx_input(&mut state, LxInput::Char('b'));
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.cursor, 2);
    apply_lx_input(&mut state, LxInput::Left);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.cursor, 1);
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.cursor, 2);

    // 清空输入框后，若处于 Shell 模式或已离开首页或请求在途，←/→ 均不得切换。
    state.pane_mut_anywhere(pane).unwrap().lx.clear();
    apply_lx_input(&mut state, LxInput::Char('!'));
    assert!(state.pane_anywhere(pane).unwrap().lx.shell_mode());
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);
    state.pane_mut_anywhere(pane).unwrap().lx.exit_shell();

    state.pane_mut_anywhere(pane).unwrap().lx.chat.request = RequestState::Committing {
        generation: 1,
        draft: "hi".into(),
    };
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);
    state.pane_mut_anywhere(pane).unwrap().lx.chat.request = RequestState::Idle;

    state
        .pane_mut_anywhere(pane)
        .unwrap()
        .lx
        .chat
        .pending_shells
        .push(crate::app::state::PendingShell {
            generation: 1,
            revision: 0,
            command: "sleep 1".into(),
            session: None,
        });
    apply_lx_input(&mut state, LxInput::Right);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);
    state
        .pane_mut_anywhere(pane)
        .unwrap()
        .lx
        .chat
        .pending_shells
        .clear();

    state.pane_mut_anywhere(pane).unwrap().lx.chat.session_id = Some("sess-bound".into());
    apply_lx_input(&mut state, LxInput::Left);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.entry, LxEntry::Native);
}

#[test]
fn external_task_is_at_bottom_uses_filtered_detail_index() {
    let (mut state, pane) = hybrid_state("");
    let mut empty_run = external_run(
        "ext_empty",
        "opencode",
        "alpha",
        ExternalAgentStatus::Running,
        10,
    );
    empty_run.chat.messages.clear();

    let non_empty_run = external_run(
        "ext_non_empty",
        "opencode",
        "needle-target",
        ExternalAgentStatus::Completed,
        20,
    );
    assert!(!non_empty_run.chat.messages.is_empty());

    let target = state.pane_mut_anywhere(pane).unwrap();
    target.lx.external_agents.upsert_run(empty_run);
    target.lx.external_agents.upsert_run(non_empty_run);
    let mut page = TaskPage {
        tab: TaskTab::External,
        external_follow: false,
        external_search: crate::app::overlay::TextInput::new("needle"),
        ..TaskPage::default()
    };
    page.sync_external_window(&target.lx.external_agents);
    assert_eq!(page.external_window.active, 0, "过滤列表下标为 0");
    assert_eq!(
        page.detail_external_index(&target.lx.external_agents),
        Some(1),
        "真实下标必须映射回 runs[1]"
    );
    assert!(
        !page.is_at_bottom(&target.lx),
        "filtered run[1] 有消息且未跟随底部，不得误用 runs[0] 判为触底"
    );
}

#[test]
fn resize_panes_and_standalone_sync_queued_ask_editors() {
    use crate::app::state::AskState;
    use crate::chat::tools::ask::AskQuestion;
    use ratatui::layout::Rect;

    let mut state = ready_state("");
    let pane = focus_pane(&state);
    let make_ask = |call_id: &str| {
        AskState::new(
            RequestKey {
                pane,
                session: "sess-r".into(),
                generation: 1,
            },
            call_id.into(),
            vec![AskQuestion {
                id: "q".into(),
                header: "Q".into(),
                question: "Type?".into(),
                multi_select: false,
                options: Vec::new(),
            }],
        )
    };
    {
        let target = state.pane_mut_anywhere(pane).unwrap();
        target.lx.push_ask(make_ask("ask-1"));
        target.lx.push_ask(make_ask("ask-2"));
    }

    let rect = Rect::new(0, 0, 50, 20);
    let (expected_w, _) = crate::tiling::lx_ask_editor_size(rect);
    crate::app::update::resize_panes(&mut state, &[(pane, rect)]);
    {
        let target = state.pane_anywhere(pane).unwrap();
        assert_eq!(
            target.lx.ask.as_ref().unwrap().editor().unwrap().width(),
            expected_w
        );
        assert_eq!(target.lx.ask_queue[0].editor().unwrap().width(), expected_w);
    }

    state.standalone_lx = true;
    let standalone_area = Rect::new(0, 0, 42, 18);
    let (expected_standalone_w, _) = crate::tiling::lx_ask_editor_size_inner(standalone_area.width);
    crate::app::update::resize_standalone_lx(&mut state, standalone_area);
    let target = state.pane_anywhere(pane).unwrap();
    assert_eq!(
        target.lx.ask.as_ref().unwrap().editor().unwrap().width(),
        expected_standalone_w
    );
    assert_eq!(
        target.lx.ask_queue[0].editor().unwrap().width(),
        expected_standalone_w
    );
}

#[test]
fn empty_external_model_picker_swallows_keys_without_send_or_leak() {
    let (mut state, pane) = open_external_picker(vec![catalog_entry("opencode", "OpenCode", true)]);
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .mention()
            .external_models_open()
    );
    for cmd in [
        LxInput::Enter,
        LxInput::Tab,
        LxInput::EnterFolder,
        LxInput::Up,
        LxInput::Down,
        LxInput::Newline,
        LxInput::SelectAll,
        LxInput::Undo,
        LxInput::Redo,
        LxInput::Clear,
    ] {
        apply_lx_input(&mut state, cmd);
    }
    let lx = &state.pane_anywhere(pane).unwrap().lx;
    assert!(lx.mention().external_models_open());
    assert!(lx.task.is_none() && lx.chat.request.can_send());
    assert_eq!(lx.input, "@");
}

#[test]
fn external_model_picker_default_variant_and_custom_suffix() {
    let mut entry = catalog_entry("opencode", "OpenCode", true);
    entry.available_models = vec![model_opt("co/ds")];
    entry
        .model_variants
        .insert("co/ds".into(), vec!["default".into(), "high".into()]);
    let (mut state, pane) = open_external_picker(vec![entry]);
    apply_lx_input(&mut state, LxInput::Enter);
    apply_lx_input(&mut state, LxInput::Enter);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.input,
        "@[refer-external](opencode:co/ds) "
    );

    apply_lx_input(&mut state, LxInput::Clear);
    apply_lx_input(&mut state, LxInput::Char('@'));
    apply_lx_input(&mut state, LxInput::Left);
    apply_lx_input(&mut state, LxInput::EnterFolder);
    type_lx(&mut state, "co/ds#high");
    apply_lx_input(&mut state, LxInput::Enter);
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.input,
        "@[refer-external](opencode:co/ds#high) "
    );
}

#[test]
fn external_custom_model_rejects_spaces_and_parens() {
    let (mut state, pane) = open_external_picker(vec![catalog_entry("opencode", "OpenCode", true)]);
    for bad in ["bad model", "bad(model)", "bad)model", "#"] {
        apply_lx_input(&mut state, LxInput::Clear);
        type_lx(&mut state, bad);
        let lx = &state.pane_anywhere(pane).unwrap().lx;
        assert_eq!(
            lx.mention().external_model_picker().unwrap().custom_model(),
            None,
            "{bad}"
        );
        assert_eq!(lx.mention().external_model_len(), 0);
    }
}

#[test]
fn hovering_external_model_picker_preserves_viewport() {
    let mut entry = catalog_entry("opencode", "OpenCode", true);
    entry.available_models = (0..12).map(|i| model_opt(&format!("p/m{i}"))).collect();
    let (mut state, pane) = open_external_picker(vec![entry]);
    let lx = &mut state.pane_mut_anywhere(pane).unwrap().lx;
    assert!(lx.mention_scroll(4, 0) && lx.mention_set_active(6));
    let win = lx.mention().external_model_picker().unwrap().window;
    assert_eq!((win.active, win.anchor, win.viewport), (6, 0, Some(4)));
}
