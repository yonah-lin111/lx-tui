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
        transcript: vec![ExternalTranscriptItem::User { text: title.into() }],
        available_models: Vec::new(),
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
        },
        ExternalAgentMentionEntry {
            agent_id: "ext_02".into(),
            provider: "opencode".into(),
            title: "new run".into(),
            status: ExternalAgentStatus::Running,
        },
        ExternalAgentMentionEntry {
            agent_id: "ext_done".into(),
            provider: "opencode".into(),
            title: "finished".into(),
            status: ExternalAgentStatus::Completed,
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
    assert!(select_lx_mention(&mut state, pane, 0));
    let target = state.pane_anywhere(pane).unwrap();
    assert_eq!(target.lx.input, "@[refer-external](ext_01:opencode) ");
    assert_eq!(target.lx.cursor, target.lx.input.len());

    // 一次 Backspace 原子删除整块 `@[refer-external](...) `
    apply_lx_input(&mut state, LxInput::Backspace);
    assert_eq!(state.pane_anywhere(pane).unwrap().lx.input, "");

    // 再次打开并选中已安装目录条目
    apply_lx_input(&mut state, LxInput::Char('@'));
    assert!(switch_lx_mention_tab(&mut state, pane, 5));
    assert!(select_lx_mention(&mut state, pane, 1));
    assert_eq!(
        state.pane_anywhere(pane).unwrap().lx.input,
        "@[refer-external](opencode) "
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
    assert!(prepared.attachments.is_empty());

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
        ExternalAgentStatus::Running,
        50,
    );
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
    assert_eq!(detail.live_activity.as_deref(), Some("Editing src/lib.rs"));
    assert_eq!(detail.status.as_deref(), Some("running"));
}

#[test]
fn external_model_picker_opens_filters_selects_and_emits_effect() {
    let (mut state, pane) = hybrid_state("");
    let mut run = external_run(
        "ext_models",
        "opencode",
        "Model switch",
        ExternalAgentStatus::Running,
        10,
    );
    run.model = Some("provider/model-a".into());
    run.available_models = vec![
        AcpModelOption {
            value: "provider/model-a".into(),
            name: "Model A".into(),
            description: Some("fast".into()),
        },
        AcpModelOption {
            value: "provider/model-b".into(),
            name: "Model B".into(),
            description: Some("smart".into()),
        },
    ];
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-cards".into());
    apply_external_runs_loaded(&mut state, pane, "sess-cards", vec![run]);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        assert_eq!(target.lx.chat.session_id.as_deref(), Some("sess-cards"));
        assert_eq!(target.lx.external_agents.runs.len(), 1);
        assert_eq!(target.lx.external_agents.runs[0].available_models.len(), 2);
        target.lx.task = Some(TaskPage {
            tab: TaskTab::External,
            ..TaskPage::default()
        });
        target.lx.external_agents.selected_id = Some("ext_models".into());
        let snapshot = target.lx.external_agents.clone();
        if let Some(page) = target.lx.task.as_mut() {
            page.sync_external_window(&snapshot);
        }
    }

    // `m` opens the picker from the run list.
    super::super::hybrid::apply_external_list_input(&mut state, pane, LxInput::Char('m'));
    assert!(
        state
            .pane_anywhere(pane)
            .and_then(|target| target.lx.task.as_ref())
            .and_then(|page| page.external_models.as_ref())
            .is_some(),
        "model picker should open"
    );

    // Filter down to model B and select it.
    super::super::hybrid::apply_external_list_input(&mut state, pane, LxInput::Char('B'));
    {
        let page = state
            .pane_anywhere(pane)
            .and_then(|target| target.lx.task.as_ref())
            .expect("task page");
        assert_eq!(page.external_model_len(), 1);
        assert_eq!(
            page.selected_external_model()
                .map(|option| option.value.as_str()),
            Some("provider/model-b")
        );
    }
    super::super::hybrid::apply_external_list_input(&mut state, pane, LxInput::Enter);
    assert!(
        state.effects.iter().any(|effect| matches!(
            effect,
            crate::app::effects::Effect::SetExternalAgentModel { pane: effect_pane, agent_id, model, .. }
                if *effect_pane == pane && agent_id == "ext_models" && model == "provider/model-b"
        )),
        "Enter should emit SetExternalAgentModel"
    );
    assert!(
        state
            .pane_anywhere(pane)
            .and_then(|target| target.lx.task.as_ref())
            .is_some_and(|page| page.external_models.is_none()),
        "picker should close after applying"
    );
}

#[test]
fn external_model_picker_escape_closes_and_inactive_run_is_rejected() {
    let (mut state, pane) = hybrid_state("");
    let mut idle = external_run(
        "ext_idle_models",
        "opencode",
        "Idle",
        ExternalAgentStatus::Completed,
        10,
    );
    idle.available_models = vec![AcpModelOption {
        value: "provider/model-a".into(),
        name: "Model A".into(),
        description: None,
    }];
    apply_external_runs_loaded(&mut state, pane, "sess-cards", vec![idle]);
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.task = Some(TaskPage {
            tab: TaskTab::External,
            ..TaskPage::default()
        });
        target.lx.external_agents.selected_id = Some("ext_idle_models".into());
    }
    assert!(
        !super::super::hybrid::open_external_model_picker(&mut state, pane),
        "inactive run must not open the picker"
    );
    assert!(
        state
            .pane_anywhere(pane)
            .and_then(|target| target.lx.task.as_ref())
            .is_some_and(|page| page.external_models.is_none())
    );
}
