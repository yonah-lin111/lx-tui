//! E2 渲染与命中单元测试：Hook 卡片排版/折叠/命中一致、运行中呼吸态、`chat_bar`、`/hooks` 面板与 `HookReview` 弹窗。

use std::path::PathBuf;

use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::slash_panels::buffer_lines;
use super::*;
use crate::app::overlay::{HookReviewButton, HookReviewDialog, HookReviewItem, Overlay};
use crate::app::state::{
    AppState, CardTarget, HookEventView, HooksPanel, LiveHookPhase, LiveHookRun,
};
use crate::chat::hooks::{HookHandlerType, HookRunStatus};
use crate::config::hooks::{
    HookEventName, HookFailurePolicy, HookListEntry, HookSource, HookTrustStatus,
};
use crate::tiling::PaneId;

fn sample_event(id: &str, status: HookRunStatus, summary_text: &str) -> HookEventView {
    HookEventView {
        id: id.into(),
        sequence: 0,
        event_name: HookEventName::PreToolUse,
        event_label: "PreToolUse".into(),
        handler_type: HookHandlerType::Command,
        source: HookSource::Repo,
        source_label: "repo".into(),
        status,
        status_message: None,
        summary_text: summary_text.into(),
        entries: Vec::new(),
        visible: true,
        duration_ms: 42,
        created_at_ms: 1_000,
    }
}

#[test]
fn hook_event_card_renders_folds_and_hits_consistently() {
    let area = Rect::new(0, 0, 80, 20);
    let mut lx = Lx::new();
    let long_body = "line 1\n\nline 2\n\nline 3\n\nline 4\n\nline 5";
    lx.hooks
        .events
        .push(sample_event("hk-1", HookRunStatus::Blocked, long_body));

    // 折叠态渲染
    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, false, None, &mut cache);
    let lines = buffer_lines(&buf, area);
    let joined = lines.join("\n");
    assert!(joined.contains("Blocked by hook · PreToolUse"), "{joined}");
    assert!(joined.contains("source: repo · command · 42ms"), "{joined}");
    assert!(joined.contains("more lines"), "折叠提示应存在：{joined}");

    // 标题行（y=0）与元信息行（y=1）不得命中；正文行（y=2）必须命中 CardTarget::HookEvent
    let source = super::history::HistorySource::from(&lx);
    assert!(
        history_hit::card_target_at_source(area, 0, source, area.x + 2, area.y, &mut cache)
            .is_none(),
        "标题行不可点击"
    );
    assert!(
        history_hit::card_target_at_source(area, 0, source, area.x + 4, area.y + 1, &mut cache)
            .is_none(),
        "元信息行不可点击"
    );
    let hit =
        history_hit::card_target_at_source(area, 0, source, area.x + 6, area.y + 2, &mut cache);
    assert_eq!(
        hit,
        Some(CardTarget::HookEvent {
            event_id: "hk-1".into(),
        })
    );

    // 展开后更多行可见且无 `more lines` 提示
    lx.hooks.expanded.insert("hk-1".into());
    let mut expanded_buf = Buffer::empty(area);
    render(area, &mut expanded_buf, &lx, false, None, &mut cache);
    let expanded_text = buffer_lines(&expanded_buf, area).join("\n");
    assert!(expanded_text.contains("line 5"), "{expanded_text}");
    assert!(!expanded_text.contains("more lines"), "{expanded_text}");
}

#[test]
fn live_hook_running_card_and_chat_bar_status_render() {
    let area = Rect::new(0, 0, 60, 14);
    let mut lx = Lx::new();
    lx.hooks.live_runs.push(LiveHookRun {
        run_id: "run-1".into(),
        event_name: HookEventName::Stop,
        handler_type: HookHandlerType::Command,
        source_label: "user".into(),
        status_message: Some("Running cargo clippy check...".into()),
        started_at_ms: 1_000,
        phase: LiveHookPhase::VisibleRunning {
            revealed_at_ms: 1_300,
        },
    });

    let mut cache = PaneCache::default();
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, false, None, &mut cache);
    let text = buffer_lines(&buf, area).join("\n");
    assert!(text.contains("Hook running · Stop"), "{text}");
    assert!(text.contains("Running cargo clippy check..."), "{text}");

    // 窄宽下 chat_bar 仍可安全截断而不 panic
    let narrow = Rect::new(0, 0, 28, 10);
    let mut narrow_buf = Buffer::empty(narrow);
    render(narrow, &mut narrow_buf, &lx, false, None, &mut cache);
}

#[test]
fn slash_hooks_panel_renders_events_and_handlers_stages() {
    let area = Rect::new(0, 0, 96, 24);
    let entries = vec![HookListEntry {
        key: "repo:/r:pre_tool_use:0:0".into(),
        event_name: HookEventName::PreToolUse,
        matcher: Some("Bash".into()),
        source: HookSource::Repo,
        source_path: PathBuf::from("/tmp/repo/.lx/hooks.json"),
        handler_type: "command".into(),
        summary: "echo guard".into(),
        is_async: false,
        timeout_sec: 15,
        on_failure: HookFailurePolicy::Block,
        status_message: None,
        content_hash: "h1".into(),
        trust_status: HookTrustStatus::Untrusted,
        enabled: true,
        runnable: false,
    }];
    let mut panel = HooksPanel::new(entries, vec!["warn".into()]);
    let mut lx = Lx::new();
    lx.slash = Some(SlashPanel::Hooks(Box::new(panel.clone())));

    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let events_text = buffer_lines(&buf, area).join("\n");
    assert!(events_text.contains(text::LX_HOOK_PANEL_EVENTS_TITLE));
    assert!(events_text.contains("PreToolUse"));
    assert!(events_text.contains("1 review needed"));
    assert!(events_text.contains("1 config warning"));

    assert!(panel.enter_selected_event());
    lx.slash = Some(SlashPanel::Hooks(Box::new(panel)));
    let mut buf2 = Buffer::empty(area);
    render(area, &mut buf2, &lx, false, None, &mut PaneCache::default());
    let handlers_text = buffer_lines(&buf2, area).join("\n");
    assert!(handlers_text.contains("[!] echo guard"), "{handlers_text}");
    assert!(handlers_text.contains("matcher: Bash"), "{handlers_text}");
    assert!(handlers_text.contains("[repo · new]"), "{handlers_text}");
}

#[test]
fn hook_review_overlay_renders_at_min_and_normal_bounds_with_button_hits() {
    let dialog = HookReviewDialog::new(
        PaneId::alloc(),
        PathBuf::from("/tmp/repo"),
        "fp".into(),
        vec![
            HookReviewItem {
                key: "k1".into(),
                event_name: HookEventName::PreToolUse,
                trust_status: HookTrustStatus::Untrusted,
                handler_type: "command".into(),
                summary: "echo first".into(),
                content_hash: "h1".into(),
            },
            HookReviewItem {
                key: "k2".into(),
                event_name: HookEventName::Stop,
                trust_status: HookTrustStatus::Modified,
                handler_type: "prompt".into(),
                summary: "check tests".into(),
                content_hash: "h2".into(),
            },
        ],
    );

    for (w, h) in [(56_u16, 12_u16), (100_u16, 28_u16)] {
        let screen = Rect::new(0, 0, w, h);
        let mut state = AppState::standalone_lx();
        state.overlay = Some(Overlay::HookReview(dialog.clone()));

        let mut terminal = Terminal::new(TestBackend::new(w, h)).expect("backend");
        terminal
            .draw(|frame| {
                let _ = crate::ui::overlay::render(frame, screen, &state);
            })
            .expect("draw");
        let buf = terminal.backend().buffer().clone();
        let all: String = (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(all.contains(text::LX_HOOK_REVIEW_TITLE), "{all}");
        assert!(all.contains("PreToolUse"), "{all}");
        assert!(all.contains("new"), "{all}");

        let layout = crate::ui::overlay::compute_hook_review_layout(screen, &dialog)
            .expect("hook review layout");
        let b0 = layout.buttons[0];
        let b1 = layout.buttons[1];
        let b2 = layout.buttons[2];
        assert_eq!(
            crate::ui::overlay::hook_review_button_at(screen, &dialog, b0.x, b0.y),
            Some(HookReviewButton::ReviewInHooks)
        );
        assert_eq!(
            crate::ui::overlay::hook_review_button_at(screen, &dialog, b1.x, b1.y),
            Some(HookReviewButton::TrustAll)
        );
        assert_eq!(
            crate::ui::overlay::hook_review_button_at(screen, &dialog, b2.x, b2.y),
            Some(HookReviewButton::SkipUntrusted)
        );
    }
}
