//! `/usage` 命令入口边界、流中执行与 `/rewind` 撤回交互测试。

use std::path::PathBuf;

use super::*;
use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::state::lx::{MessageRecapView, MessageUsageCardView};
use crate::app::state::{
    AssistantStepView, ChatMessageView, ChatPartView, LxEntry, PaneView, RequestKey, RequestState,
    RewindAction, RewindScope, RewindTargetKind, SlashCommand, SlashEntry, SlashPanel,
};
use crate::app::update::pane::apply_lx_input;
use crate::chat::events::PartKind;
use crate::db::chat::{
    BtwUsageSummary, ExternalProviderRow, ExternalUsageSummary, SessionUsageSnapshot,
    SubagentUsageSummary, UsageBreakdownRow,
};

fn msg(id: &str, role: &str, sequence: i64, turn_index: i64) -> ChatMessageView {
    ChatMessageView {
        id: id.into(),
        sequence,
        kind: "chat".into(),
        role: role.into(),
        status: "complete".into(),
        turn_index,
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: "hi".into(),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            },
        }],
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
    }
}

fn sample_usage_card(message_id: &str, seq: i64, created_at_ms: i64) -> MessageUsageCardView {
    MessageUsageCardView {
        id: format!("usage-{message_id}"),
        message_id: message_id.to_string(),
        snapshot: SessionUsageSnapshot {
            turns: 2,
            messages: 4,
            total_tool_calls: 3,
            failed_tool_calls: 0,
            total: UsageBreakdownRow {
                label: "total".into(),
                requests: 3,
                input_tokens: 1000,
                fresh_input_tokens: 400,
                cache_read_tokens: 600,
                cache_write_tokens: 0,
                output_tokens: 200,
                total_cost_usd: Some(0.05),
                priced_requests: 3,
                duration_ms: 1500,
            },
            context_tokens: Some(1200),
            context_limit: Some(100_000),
            main: UsageBreakdownRow::with_label("main"),
            subagents: SubagentUsageSummary::default(),
            btw: BtwUsageSummary::default(),
            external: ExternalUsageSummary {
                total_runs: 1,
                completed: 1,
                by_provider: vec![ExternalProviderRow {
                    provider: "claude".into(),
                    total: 1,
                    completed: 1,
                    ..ExternalProviderRow::default()
                }],
                ..ExternalUsageSummary::default()
            },
            by_model: Vec::new(),
            by_scope: Vec::new(),
            top_tools: Vec::new(),
        },
        end_turn: 1,
        end_sequence: seq,
        created_at_ms,
    }
}

fn usage_state() -> (AppState, PaneId) {
    let mut state = ready_state("");
    let pane = focus_pane(&state);
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/ws-usage"));
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.view = PaneView::Lx;
        target.lx.entry = LxEntry::Native;
    }
    (state, pane)
}

#[test]
fn slash_panel_exposes_usage_only_in_native_and_hybrid() {
    let native = SlashPanel::command_entries_for(LxEntry::Native, "usage");
    assert!(
        native
            .iter()
            .any(|e| matches!(e, SlashEntry::Command(SlashCommand::Usage)))
    );
    let hybrid = SlashPanel::command_entries_for(LxEntry::Hybrid, "cost");
    assert!(
        hybrid
            .iter()
            .any(|e| matches!(e, SlashEntry::Command(SlashCommand::Usage)))
    );
    let ai_web = SlashPanel::command_entries_for(LxEntry::AiWeb, "usage");
    assert!(
        !ai_web
            .iter()
            .any(|e| matches!(e, SlashEntry::Command(SlashCommand::Usage)))
    );
    let automation = SlashPanel::command_entries_for(LxEntry::Automation, "usage");
    assert!(
        !automation
            .iter()
            .any(|e| matches!(e, SlashEntry::Command(SlashCommand::Usage)))
    );
}

#[test]
fn usage_command_on_empty_session_shows_in_pane_toast_without_effect() {
    let (mut state, pane) = usage_state();
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some("sess-empty".into());
    }
    state.effects.clear();

    assert!(usage_command(&mut state, pane));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::RequestUsageSnapshot(_)))
    );
    let toast = state
        .pane_anywhere(pane)
        .and_then(|t| t.lx.toast.as_ref())
        .expect("in-pane toast");
    assert_eq!(toast.message, crate::ui::text::LX_USAGE_EMPTY);
    assert!(state.toast.is_none(), "不得占用全局 toast");
}

#[test]
fn usage_command_works_while_streaming_and_queues_snapshot_request() {
    use crate::app::state::PendingTurnAction;

    let (mut state, pane) = usage_state();
    let key = RequestKey {
        pane,
        session: "sess-1".into(),
        generation: 1,
    };
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.entry = LxEntry::Hybrid;
        target.lx.chat.session_id = Some("sess-1".into());
        target.lx.chat.messages = vec![msg("u1", "user", 1, 0), msg("a1", "assistant", 2, 0)];
        target.lx.chat.status.input_tokens = Some(1500);
        target.lx.chat.status.context_limit = Some(200_000);
        target.lx.chat.request = RequestState::Streaming {
            key: key.clone(),
            assistant_id: "a1".into(),
        };
    }
    state.effects.clear();

    // 流中触发 `/usage` 进入待生效队列，不在流中算半成品挂底。
    assert!(usage_command(&mut state, pane));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::RequestUsageSnapshot(_))),
        "流式期间不得提前发 RequestUsageSnapshot"
    );
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.pending_actions, vec![PendingTurnAction::Usage]);
        assert_eq!(
            lx.toast.as_ref().expect("queued toast").message,
            crate::ui::text::LX_USAGE_QUEUED
        );
    }
    // 再次敲 `/usage` 幂等不重复追加。
    assert!(usage_command(&mut state, pane));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.pending_actions, vec![PendingTurnAction::Usage]);
        assert_eq!(
            lx.toast.as_ref().expect("already queued toast").message,
            crate::ui::text::LX_USAGE_ALREADY_QUEUED
        );
    }

    // 轮次结束回 Idle 后自动执行并派发完整 RequestUsageSnapshot。
    crate::app::update::chat::on_stream_finished(
        &mut state,
        &key,
        &crate::chat::events::StopReason::Complete,
        crate::db::chat::Usage {
            input: Some(1200),
            output: Some(300),
            ..Default::default()
        },
        crate::db::chat::Usage::default(),
        Default::default(),
    );
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.status.input_tokens = Some(1500);
        target.lx.chat.status.context_limit = Some(200_000);
    }
    crate::app::update::chat::on_finish_ack(&mut state, &key, true);

    let req = state
        .effects
        .iter()
        .find_map(|e| match e {
            Effect::RequestUsageSnapshot(req) => Some(req.clone()),
            _ => None,
        })
        .expect("RequestUsageSnapshot queued");
    assert_eq!(req.session_id, "sess-1");
    assert_eq!(req.message_id, "a1");
    assert_eq!(req.end_sequence, 2);
    assert_eq!(req.context_tokens, Some(1500));
    assert_eq!(req.context_limit, Some(200_000));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .pending_actions
            .is_empty()
    );
}

#[test]
fn rewind_picks_newer_card_between_recap_and_usage_on_same_message_and_deletes_usage() {
    let (mut state, pane) = usage_state();
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some("sess-1".into());
        target.lx.chat.revision = 4;
        target.lx.chat.messages = vec![msg("u1", "user", 1, 0), msg("a1", "assistant", 2, 0)];
        target.lx.recap.entries.insert(
            "a1".into(),
            MessageRecapView {
                id: "recap-1".into(),
                summary: "sum".into(),
                next_action: "".into(),
                model_label: "M".into(),
                end_turn: 0,
                end_sequence: 2,
                created_at_ms: 1000,
            },
        );
        target
            .lx
            .usage_cards
            .entries
            .insert("a1".into(), sample_usage_card("a1", 2, 2000));
    }
    state.effects.clear();

    assert!(open_rewind_from_command(&mut state, pane));
    let selected = state
        .pane_anywhere(pane)
        .and_then(|t| t.lx.rewind.selected.as_ref())
        .expect("selected");
    assert_eq!(selected.kind, RewindTargetKind::Usage);
    assert_eq!(selected.user_message_id, "a1");

    let panel = state
        .pane_anywhere(pane)
        .and_then(|t| match t.lx.slash.as_ref() {
            Some(SlashPanel::Rewind(p)) => Some(p.clone()),
            _ => None,
        })
        .expect("rewind panel");
    assert_eq!(panel.scope(), RewindScope::Usage);
    assert_eq!(
        panel.actions,
        vec![RewindAction::DeleteUsage, RewindAction::Cancel]
    );

    apply_lx_input(&mut state, LxInput::Enter);
    let deleted = state
        .effects
        .iter()
        .find_map(|e| match e {
            Effect::DeleteUsageCard(req) => Some(req.clone()),
            _ => None,
        })
        .expect("DeleteUsageCard queued");
    assert_eq!(deleted.session_id, "sess-1");
    assert_eq!(deleted.message_id, "a1");
    assert_eq!(deleted.expected_revision, 4);
}

#[test]
fn usage_command_preserves_multiline_draft_and_skips_legacy_report_rows() {
    let (mut state, pane) = usage_state();
    let mut legacy_report = msg("r-legacy", "user", 3, 9);
    legacy_report
        .reports
        .push(crate::app::state::SubagentReportView {
            agent_id: "sub-legacy".into(),
            nickname: None,
            title: "legacy".into(),
            role: crate::chat::agent::AgentRole::Explorer,
            status: "completed".into(),
            files_changed: 0,
            changed_paths: Vec::new(),
            duration_ms: None,
            body: "legacy body".into(),
            output_truncated: false,
            delivered_at_ms: 1,
        });
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some("sess-1".into());
        target.lx.chat.messages = vec![
            msg("u1", "user", 1, 0),
            msg("a1", "assistant", 2, 0),
            legacy_report,
        ];
        target.lx.replace_input("keep this draft line\n");
    }
    state.effects.clear();

    assert!(usage_command(&mut state, pane));
    assert_eq!(
        state.pane_anywhere(pane).map(|t| t.lx.input.as_str()),
        Some("keep this draft line\n"),
        "usage_command 不得清空保留的多行草稿"
    );
    let req = state
        .effects
        .iter()
        .find_map(|e| match e {
            Effect::RequestUsageSnapshot(req) => Some(req.clone()),
            _ => None,
        })
        .expect("RequestUsageSnapshot queued");
    assert_eq!(req.message_id, "a1", "必须跳过不进时间线的旧版报告行");
}

#[test]
fn usage_command_blocks_when_session_is_loading() {
    let (mut state, pane) = usage_state();
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = Some("sess-loading".into());
        target.lx.chat.loading_session = true;
    }
    state.effects.clear();

    assert!(usage_command(&mut state, pane));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::RequestUsageSnapshot(_)))
    );
    let toast = state
        .pane_anywhere(pane)
        .and_then(|t| t.lx.toast.as_ref())
        .expect("loading warning toast");
    assert_eq!(toast.kind, crate::app::toast::ToastKind::Warning);
    assert_eq!(toast.message, crate::ui::text::LX_CHAT_SESSION_BUSY);
}
