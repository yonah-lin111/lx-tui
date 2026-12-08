//! E1 状态机单元测试：300ms/600ms 防闪烁、`/hooks` 两级面板、`HookReview` 弹窗与 Toast 归属。

use std::path::PathBuf;

use super::*;
use crate::app::actions::{LxInput, OverlayKey};
use crate::app::effects::Effect;
use crate::app::overlay::Overlay;
use crate::app::state::{
    AppState, CardTarget, HooksCatalogSnapshot, HooksPanelStage, LiveHookPhase, SlashCommand,
    SlashPanel,
};
use crate::chat::hooks::{
    HookExecutionMode, HookHandlerType, HookOutputEntry, HookOutputEntryKind, HookRunStatus,
    HookRunSummary, HookScope,
};
use crate::config::hooks::{
    HookEventName, HookFailurePolicy, HookListEntry, HookSource, HookTrustStatus,
};
use crate::db::chat::HookEventRecord;

fn sample_summary(
    run_id: &str,
    event: HookEventName,
    status: HookRunStatus,
    status_message: Option<&str>,
    entries: Vec<HookOutputEntry>,
) -> HookRunSummary {
    HookRunSummary {
        run_id: run_id.to_string(),
        event_name: event,
        handler_type: HookHandlerType::Command,
        execution_mode: HookExecutionMode::Sync,
        scope: HookScope::for_event(event),
        source: HookSource::Repo,
        source_label: "repo".to_string(),
        display_order: 0,
        status,
        status_message: status_message.map(str::to_string),
        duration_ms: 12,
        entries,
        target_summary: None,
        trigger_detail: None,
        tool_call_id: None,
    }
}

fn sample_list_entry(
    key: &str,
    event: HookEventName,
    source: HookSource,
    trust_status: HookTrustStatus,
    enabled: bool,
) -> HookListEntry {
    HookListEntry {
        key: key.to_string(),
        event_name: event,
        matcher: Some("Bash".to_string()),
        source,
        source_path: PathBuf::from("/tmp/repo/.lx/hooks.json"),
        handler_type: "command".to_string(),
        summary: "echo check".to_string(),
        is_async: false,
        timeout_sec: 10,
        on_failure: HookFailurePolicy::Continue,
        status_message: None,
        content_hash: "hash-v1".to_string(),
        trust_status,
        enabled,
        runnable: enabled && trust_status == HookTrustStatus::Trusted,
    }
}

#[test]
fn live_hook_anti_flicker_300ms_reveal_and_600ms_quiet_linger() {
    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .session_id = Some("sess-1".into());

    // 1. 快完成（<300ms 静默）：不占历史行，完成后立即消失。
    let fast = sample_summary(
        "r-fast",
        HookEventName::PreToolUse,
        HookRunStatus::Completed,
        Some("Checking fast..."),
        Vec::new(),
    );
    assert!(on_hook_started_at(&mut state, pane, "sess-1", &fast, 1_000));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(!lx.hooks.has_visible_live_runs());
        assert_eq!(
            lx.hooks.active_status_message().as_deref(),
            Some("Checking fast...")
        );
    }
    assert!(on_hook_completed_at(
        &mut state, pane, "sess-1", &fast, 1_150
    ));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(!lx.hooks.has_active_timers());
        assert!(lx.hooks.active_status_message().is_none());
    }

    // 2. 慢执行（>=300ms 露出 -> 350ms 静默完成 -> 保持至 revealed_at + 600ms 再消失）。
    let slow = sample_summary(
        "r-slow",
        HookEventName::Stop,
        HookRunStatus::Completed,
        None,
        Vec::new(),
    );
    assert!(on_hook_started_at(&mut state, pane, "sess-1", &slow, 2_000));
    assert!(!tick_hooks(&mut state, 2_299));
    assert!(tick_hooks(&mut state, 2_300));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(lx.hooks.has_visible_live_runs());
        assert!(matches!(
            lx.hooks.live_runs[0].phase,
            LiveHookPhase::VisibleRunning {
                revealed_at_ms: 2_300
            }
        ));
        assert_eq!(
            lx.hooks.active_status_message().as_deref(),
            Some("Running Stop hook...")
        );
    }

    assert!(on_hook_completed_at(
        &mut state, pane, "sess-1", &slow, 2_350
    ));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(lx.hooks.live_runs.is_empty());
        assert_eq!(lx.hooks.next_deadline_ms(), None);
        assert!(!lx.hooks.has_active_timers());
    }

    // 3. 阻断态：完成即移出 live_runs，并支持持久化卡片与折叠切换。
    let blocked = sample_summary(
        "r-blk",
        HookEventName::PreToolUse,
        HookRunStatus::Blocked,
        None,
        vec![HookOutputEntry {
            kind: HookOutputEntryKind::Feedback,
            text: "blocked command".into(),
        }],
    );
    assert!(on_hook_started_at(
        &mut state, pane, "sess-1", &blocked, 3_000
    ));
    assert!(on_hook_completed_at(
        &mut state, pane, "sess-1", &blocked, 3_050
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .hooks
            .live_runs
            .is_empty()
    );

    let record = HookEventRecord {
        id: "hook-1".into(),
        session_id: "sess-1".into(),
        sequence: 7,
        event_name: "PreToolUse".into(),
        handler_type: "command".into(),
        source: "repo".into(),
        source_label: "repo".into(),
        status: "blocked".into(),
        status_message: None,
        summary_text: "blocked command".into(),
        entries_json: "[]".into(),
        injected_context: None,
        visible: true,
        duration_ms: 50,
        created_at_ms: 3_050,
        message_id: None,
        step_position: None,
        detail_json: None,
    };
    assert!(on_hook_persisted(&mut state, pane, "sess-1", &record));
    assert!(toggle_lx_card(
        &mut state,
        pane,
        CardTarget::HookEvent {
            event_id: "hook-1".into(),
        }
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .hooks
            .expanded
            .contains("hook-1")
    );
}

#[test]
fn hooks_slash_panel_navigates_events_toggles_enabled_trust_and_reloads() {
    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");
    let root = hooks_root_for_pane(&state, pane);

    sync_hooks_catalog_for_root(
        &mut state,
        &root,
        HooksCatalogSnapshot {
            repo_root: Some(root.clone()),
            entries: vec![
                sample_list_entry(
                    "user:pre_tool_use:0:0",
                    HookEventName::PreToolUse,
                    HookSource::User,
                    HookTrustStatus::Trusted,
                    true,
                ),
                sample_list_entry(
                    "repo:/r:pre_tool_use:0:0",
                    HookEventName::PreToolUse,
                    HookSource::Repo,
                    HookTrustStatus::Untrusted,
                    true,
                ),
            ],
            warnings: vec!["1 warning".into()],
            pending_review_count: 1,
            pending_review_fingerprint: Some("fp-1".into()),
        },
    );

    assert!(apply_slash_command(&mut state, pane, SlashCommand::Hooks));
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::RefreshHooksCatalog { .. }))
    );
    state.effects.clear();

    // Events 页：有配置的 PreToolUse 必须排在首位。
    let Some(SlashPanel::Hooks(panel)) = &state.pane_anywhere(pane).expect("pane").lx.slash else {
        panic!("expected SlashPanel::Hooks");
    };
    assert_eq!(panel.stage, HooksPanelStage::Events);
    assert_eq!(panel.event_rows[0].event, HookEventName::PreToolUse);
    assert_eq!(panel.event_rows[0].total, 2);
    assert_eq!(panel.event_rows[0].active, 1);
    assert_eq!(panel.event_rows[0].review_needed, 1);

    // 按 r 重载
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('r'));
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::RefreshHooksCatalog { .. }))
    );
    state.effects.clear();

    // Enter 进入 Handlers(PreToolUse)
    crate::app::update::apply_lx_input(&mut state, LxInput::Enter);
    let Some(SlashPanel::Hooks(panel)) = &state.pane_anywhere(pane).expect("pane").lx.slash else {
        panic!("expected Handlers stage");
    };
    assert_eq!(
        panel.stage,
        HooksPanelStage::Handlers(HookEventName::PreToolUse)
    );

    // 第 0 条是 User Hook：按 t 提示只有 repo hook 需要信任，且 Toast 落在窗格内
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('t'));
    assert!(state.toast.is_none());
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .toast
            .as_ref()
            .is_some_and(|t| t.message == crate::ui::text::LX_HOOK_ONLY_REPO_TRUST)
    );

    // 按 Space 禁用第 0 条 User Hook
    crate::app::update::apply_lx_input(&mut state, LxInput::Char(' '));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::ToggleHookEnabled { key, enabled: false, .. } if key == "user:pre_tool_use:0:0"
    )));
    state.effects.clear();

    // 下移到第 1 条 Repo Hook，按 t 批准信任
    crate::app::update::apply_lx_input(&mut state, LxInput::Down);
    crate::app::update::apply_lx_input(&mut state, LxInput::Char('t'));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::SetHookTrust { key, trusted_hash: Some(h), .. }
            if key == "repo:/r:pre_tool_use:0:0" && h == "hash-v1"
    )));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .hooks
            .pending_review_count,
        0
    );

    // Backspace 返回 Events 页，Esc 关闭面板
    crate::app::update::apply_lx_input(&mut state, LxInput::Backspace);
    assert!(matches!(
        state.pane_anywhere(pane).expect("pane").lx.slash,
        Some(SlashPanel::Hooks(ref p)) if p.stage == HooksPanelStage::Events
    ));
    crate::app::update::apply_lx_input(&mut state, LxInput::Escape);
    assert!(state.pane_anywhere(pane).expect("pane").lx.slash.is_none());
}

#[test]
fn hook_review_overlay_dedups_per_fingerprint_confirms_trust_and_routes_toast_to_source_pane() {
    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");
    let root = hooks_root_for_pane(&state, pane);

    sync_hooks_catalog_for_root(
        &mut state,
        &root,
        HooksCatalogSnapshot {
            repo_root: Some(root.clone()),
            entries: vec![sample_list_entry(
                "repo:/r:stop:0:0",
                HookEventName::Stop,
                HookSource::Repo,
                HookTrustStatus::Untrusted,
                true,
            )],
            warnings: Vec::new(),
            pending_review_count: 1,
            pending_review_fingerprint: Some("fp-a".into()),
        },
    );

    // 首次进入聚焦 lx 窗格自动弹出
    assert!(maybe_open_hook_review_for_focused_pane(&mut state));
    assert!(matches!(state.overlay, Some(Overlay::HookReview(_))));

    // 第一次按 t 进入二次确认，不立即关闭
    crate::app::update::apply_overlay_key(&mut state, OverlayKey::Char('t'));
    assert!(matches!(
        state.overlay,
        Some(Overlay::HookReview(ref d)) if d.confirming_trust_all
    ));

    // Esc 先取消二次确认，再 Esc 关闭并提示跳过（关闭全部浮层后 Toast 落回源 lx 窗格）
    crate::app::update::apply_overlay_key(&mut state, OverlayKey::Esc);
    assert!(matches!(
        state.overlay,
        Some(Overlay::HookReview(ref d)) if !d.confirming_trust_all
    ));
    crate::app::update::apply_overlay_key(&mut state, OverlayKey::Esc);
    assert!(state.overlay.is_none());
    assert!(state.toast.is_none(), "弹窗关闭后 Toast 必须落入源 lx 窗格");
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .toast
            .as_ref()
            .is_some_and(|t| t.message == crate::ui::text::LX_HOOK_SKIPPED_UNTRUSTED_TOAST)
    );

    // 同一指纹会话内不再重复弹出
    assert!(!maybe_open_hook_review_for_focused_pane(&mut state));

    // 指纹变化（Modified）后再次弹出，并测试两步 TrustAll
    sync_hooks_catalog_for_root(
        &mut state,
        &root,
        HooksCatalogSnapshot {
            repo_root: Some(root.clone()),
            entries: vec![sample_list_entry(
                "repo:/r:stop:0:0",
                HookEventName::Stop,
                HookSource::Repo,
                HookTrustStatus::Modified,
                true,
            )],
            warnings: Vec::new(),
            pending_review_count: 1,
            pending_review_fingerprint: Some("fp-b".into()),
        },
    );
    assert!(maybe_open_hook_review_for_focused_pane(&mut state));
    crate::app::update::apply_overlay_key(&mut state, OverlayKey::Char('t'));
    crate::app::update::apply_overlay_key(&mut state, OverlayKey::Char('t'));
    assert!(state.overlay.is_none());
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::TrustAllRepoHooks { items, .. } if items == &vec![("repo:/r:stop:0:0".into(), "hash-v1".into())]
    )));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .toast
            .as_ref()
            .is_some_and(|t| t.message == crate::ui::text::LX_HOOK_TRUSTED_ALL_TOAST)
    );
}

#[test]
fn toggle_tool_hooks_and_set_hook_events_retain_or_prune_tool_hooks_keys() {
    use crate::app::state::{AssistantStepView, ChatMessageView, ToolCallView};

    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");

    let record = HookEventRecord {
        id: "hk-tool-1".into(),
        session_id: "s1".into(),
        sequence: 1,
        event_name: "PreToolUse".into(),
        handler_type: "command".into(),
        source: "repo".into(),
        source_label: "repo".into(),
        status: "completed".into(),
        status_message: None,
        summary_text: "checked".into(),
        entries_json: "[]".into(),
        injected_context: None,
        visible: true,
        duration_ms: 5,
        created_at_ms: 1_000,
        message_id: Some("m1".into()),
        step_position: Some(1),
        detail_json: Some(
            serde_json::to_string(&crate::db::chat::HookEventDetail {
                tool_call_id: Some("call-1".into()),
                ..Default::default()
            })
            .expect("detail json"),
        ),
    };

    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.chat.messages.push(ChatMessageView {
            sequence: 0,
            id: "m1".into(),
            kind: "chat".into(),
            role: "assistant".into(),
            status: "complete".into(),
            turn_index: 1,
            shell: None,
            steps: vec![AssistantStepView::Tool {
                position: 0,
                call: ToolCallView::new("call-1", "read", 0),
            }],
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            turn_output_tokens: None,
            decode_ms: None,
            duration_ms: None,
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_context: None,
        });
    }

    assert!(set_hook_events(
        &mut state,
        pane,
        std::slice::from_ref(&record)
    ));
    assert!(crate::app::update::toggle_lx_card(
        &mut state,
        pane,
        CardTarget::ToolHooks {
            call_id: "call-1".into(),
        }
    ));
    assert!(!crate::app::update::toggle_lx_card(
        &mut state,
        pane,
        CardTarget::ToolHooks {
            call_id: "missing-call".into(),
        }
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .hooks
            .tool_hooks_expanded("call-1")
    );

    // 注入一条失效的 tool_hooks:<other> 键并重新投影：有效键保留，无效键被清理
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .hooks
        .toggle_tool_hooks("stale-call");
    set_hook_events(&mut state, pane, &[record]);
    let hooks_state = &state.pane_anywhere(pane).expect("pane").lx.hooks;
    assert!(hooks_state.tool_hooks_expanded("call-1"));
    assert!(!hooks_state.tool_hooks_expanded("stale-call"));
}
