use crate::app::effects::Effect;
use crate::app::state::{AppState, PaneView};
use crate::chat::tools::preview::{GrillMeQuestion, GrillMeRoundPayload, PreviewPayload};
use crate::db::preview::PreviewStatus;

use super::*;

fn sample_payload() -> PreviewPayload {
    PreviewPayload::GrillMe(GrillMeRoundPayload {
        title: "Round 1".to_string(),
        questions: vec![
            GrillMeQuestion {
                id: "Q1".to_string(),
                title: "Persistence".to_string(),
                body: "Use SQLite?".to_string(),
                recommended: "Yes, SQLite".to_string(),
                example: Some("Survives restart".to_string()),
                options: vec!["SQLite".to_string(), "Memory".to_string()],
            },
            GrillMeQuestion {
                id: "Q2".to_string(),
                title: "Focus".to_string(),
                body: "Steal focus?".to_string(),
                recommended: "Badge only".to_string(),
                example: None,
                options: Vec::new(),
            },
        ],
    })
}

fn state_with_pending_preview() -> AppState {
    let mut state = AppState::demo();
    let pane = state.active_pane_mut().expect("active pane");
    pane.view = PaneView::Lx;
    pane.lx.chat.session_id = Some("ses_test".to_string());
    pane.lx
        .preview
        .push_pending("call-1".to_string(), 1, sample_payload());
    state
}

#[test]
fn cannot_submit_with_unanswered_questions_and_locks_read_only_after_submit() {
    let mut state = state_with_pending_preview();

    // 尚未作答时提交必须被拒并停留在首道未答题。
    let err = submit_current_round(&mut state).expect_err("must reject incomplete round");
    assert!(err.contains("Answer all questions"));

    // Q1 采纳推荐，自动跳到 Q2；Q2 输入自定义文本。
    assert!(accept_recommended_current(&mut state));
    assert_eq!(
        state
            .active_pane()
            .unwrap()
            .lx
            .preview
            .active_pending()
            .unwrap()
            .focused_question(),
        Some(1)
    );
    assert!(insert_char(&mut state, 'o'));
    assert!(insert_char(&mut state, 'k'));

    // 提交产出 Effect::SubmitPreview。
    let eff = submit_current_round(&mut state)
        .expect("valid submit")
        .expect("effect");
    let Effect::SubmitPreview {
        call_id,
        submission,
        ..
    } = eff
    else {
        panic!("expected SubmitPreview");
    };
    assert_eq!(call_id, "call-1");
    assert_eq!(submission.answers.len(), 2);
    assert!(submission.answers[0].accepted_recommended);
    assert_eq!(submission.answers[0].answer, "Yes, SQLite");
    assert!(!submission.answers[1].accepted_recommended);
    assert_eq!(submission.answers[1].answer, "ok");
    assert_eq!(submission.notes, None);

    // 模拟事件层落库成功后永久锁定只读。
    let pane = state.active_pane_mut().unwrap();
    pane.lx.preview.rounds[0].lock_submitted(
        submission.answers,
        submission.notes,
        1_700_000_000_000,
    );
    assert_eq!(pane.lx.preview.rounds[0].status, PreviewStatus::Submitted);
    assert!(pane.lx.preview.rounds[0].drafts.is_empty());
    assert!(!pane.lx.preview.has_pending());

    // 硬不变量：锁定后一切编辑/采纳/再次提交均为 No-op。
    assert!(!insert_char(&mut state, 'x'));
    assert!(!apply_edit_key(
        &mut state,
        crate::app::actions::OverlayKey::Backspace
    ));
    assert!(!paste_text(&mut state, "pasted"));
    assert!(!accept_recommended_current(&mut state));
    assert!(!accept_all_recommended(&mut state));
    assert!(submit_current_round(&mut state).unwrap().is_none());

    // 只读查阅允许折叠/展开切换。
    assert!(toggle_round_collapsed(&mut state, 0));
    assert!(!state.active_pane().unwrap().lx.preview.rounds[0].collapsed);
}

#[test]
fn click_option_slot_and_scroll_update_state_without_tab_jump() {
    let mut state = state_with_pending_preview();
    // 鼠标点击 Q1 预设项 1 ("SQLite")
    assert!(select_option_slot(&mut state, 0, 1));
    assert_eq!(
        state.active_pane().unwrap().lx.preview.rounds[0].drafts[0].chosen_option,
        Some(1)
    );
    assert_eq!(
        state.active_pane().unwrap().lx.preview.rounds[0].focused_question(),
        Some(0)
    );
    // 鼠标点击 Q2 聚焦并手动滚动
    assert!(focus_question(&mut state, 1));
    assert_eq!(
        state.active_pane().unwrap().lx.preview.rounds[0].focused_question(),
        Some(1)
    );
    assert!(scroll_preview(&mut state, 3, 5));
    assert_eq!(state.active_pane().unwrap().lx.preview.scroll, 3);
    // 底部过滚被严格钳制在 max_scroll，单次上滚立刻生效
    assert!(scroll_preview(&mut state, 100, 5));
    assert_eq!(state.active_pane().unwrap().lx.preview.scroll, 5);
    assert!(!scroll_preview(&mut state, 3, 5));
    assert!(scroll_preview(&mut state, -3, 5));
    assert_eq!(state.active_pane().unwrap().lx.preview.scroll, 2);

    // 多行回车与输入框编辑快捷键
    assert!(insert_char(&mut state, 'a'));
    assert!(insert_newline(&mut state));
    assert!(insert_char(&mut state, 'b'));
    assert_eq!(
        state.active_pane().unwrap().lx.preview.rounds[0].drafts[1]
            .input
            .text(),
        "a\nb"
    );
    assert!(apply_edit_key(
        &mut state,
        crate::app::actions::OverlayKey::Backspace
    ));
    assert_eq!(
        state.active_pane().unwrap().lx.preview.rounds[0].drafts[1]
            .input
            .text(),
        "a\n"
    );
}

#[test]
fn open_round_in_panel_uncollapses_right_panel_switches_tab_and_expands_target_round() {
    let mut state = state_with_pending_preview();
    let pane = state.active_tab().layout.focus();
    state.prompt_collapsed = true;
    state.right_tab = crate::app::state::RightTab::Prompt;
    {
        let p = state.active_pane_mut().unwrap();
        p.lx.preview.rounds[0].lock_submitted(Vec::new(), None, 100);
        assert!(p.lx.preview.rounds[0].collapsed);
    }
    assert!(open_round_in_panel(&mut state, pane, Some(1), None));
    assert!(!state.prompt_collapsed);
    assert_eq!(state.right_tab, crate::app::state::RightTab::Preview);
    assert_eq!(
        state.active_pane().unwrap().lx.preview.active_tab,
        PreviewTab::Grill
    );
    assert!(!state.active_pane().unwrap().lx.preview.rounds[0].collapsed);
}

#[test]
fn supplemental_notes_supports_multiline_edit_submit_lock_and_rewind_restore() {
    let mut state = state_with_pending_preview();
    assert_eq!(
        state.active_pane().unwrap().lx.preview.active_tab,
        PreviewTab::Grill
    );
    assert!(!select_preview_tab(&mut state, PreviewTab::Grill));

    // 聚焦底部补充说明并输入多行文本（换行、粘贴、退格）
    assert!(focus_notes(&mut state));
    assert!(state.active_pane().unwrap().lx.preview.rounds[0].is_notes_focused());
    assert!(insert_char(&mut state, 'A'));
    assert!(insert_newline(&mut state));
    assert!(paste_text(&mut state, "line2\r\nline3!"));
    assert!(apply_edit_key(
        &mut state,
        crate::app::actions::OverlayKey::Backspace
    ));
    assert_eq!(
        state.active_pane().unwrap().lx.preview.rounds[0]
            .notes_input
            .text(),
        "A\nline2\nline3"
    );

    // 题目未答完时，即使填写了补充说明也必须拒绝提交，并将焦点拉回首道未答题
    let err = submit_current_round(&mut state).expect_err("must reject unanswered");
    assert!(err.contains("Answer all questions"));
    assert_eq!(
        state.active_pane().unwrap().lx.preview.rounds[0].focused_question(),
        Some(0)
    );

    // 全部采纳推荐后提交：notes 必须随 PreviewSubmission 发出
    assert!(accept_all_recommended(&mut state));
    let eff = submit_current_round(&mut state)
        .expect("valid submit")
        .expect("effect");
    let Effect::SubmitPreview { submission, .. } = eff else {
        panic!("expected SubmitPreview");
    };
    assert_eq!(submission.notes.as_deref(), Some("A\nline2\nline3"));

    // 锁定后清空草稿并保留 submitted_notes 供只读展示
    let answers_json = serde_json::to_string(&submission).expect("serialize submission");
    let payload_json = serde_json::to_string(&sample_payload()).expect("serialize payload");
    {
        let p = state.active_pane_mut().unwrap();
        p.lx.preview.rounds[0].lock_submitted(
            submission.answers.clone(),
            submission.notes.clone(),
            1_700_000_000_000,
        );
        assert!(p.lx.preview.rounds[0].notes_input.text().is_empty());
        assert_eq!(
            p.lx.preview.rounds[0].submitted_notes.as_deref(),
            Some("A\nline2\nline3")
        );
    }

    // 模拟 `/rewind` 解锁回 Pending：`from_record` 必须将上次提交的 notes 回填到 notes_input
    let rec = crate::db::preview::PreviewItemRecord {
        id: 1,
        session_id: "ses_test".to_string(),
        call_id: "call-1".to_string(),
        format: crate::chat::tools::preview::FORMAT_GRILL_ME.to_string(),
        round_index: 1,
        title: "Round 1".to_string(),
        payload_json,
        answers_json: Some(answers_json),
        status: PreviewStatus::Pending,
        created_at_ms: 100,
        submitted_at_ms: None,
    };
    let restored =
        crate::app::state::lx::preview::PreviewRoundState::from_record(&rec).expect("restored");
    assert_eq!(restored.notes_input.text(), "A\nline2\nline3");
    assert_eq!(restored.submitted_notes.as_deref(), Some("A\nline2\nline3"));
}

#[test]
fn osc_open_preview_forces_reload_and_sync_only_reloads_without_switching_tab() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    state.right_tab = crate::app::state::RightTab::Prompt;
    state.prompt_collapsed = true;
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Terminal;
        target.terminal_agent_session = Some((
            crate::detect::AgentKind::Lx,
            crate::app::state::AgentSessionBinding {
                session_id: "ses_nested".into(),
                title: None,
                manual: false,
            },
        ));
        target.lx.preview.loaded = true;
    }

    // 1. `__sync__` 仅失效缓存并入队 `Effect::LoadPreview`，不强行切到 Preview Tab。
    crate::app::update::pane::feed_pane(
        &mut state,
        pane,
        b"\x1b]777;lx-open-preview;|__sync__\x07",
    );
    assert!(!state.pane_anywhere(pane).unwrap().lx.preview.loaded);
    assert_eq!(state.right_tab, crate::app::state::RightTab::Prompt);
    assert!(state.prompt_collapsed);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::LoadPreview { pane: p, session_id } if *p == pane && session_id == "ses_nested"
    )));

    // 2. 携带真实轮次号/call_id 时，既入队重载又展开右侧 Preview 面板定位该轮次。
    state.effects.clear();
    state.pane_mut_anywhere(pane).unwrap().lx.preview.loaded = true;
    crate::app::update::pane::feed_pane(
        &mut state,
        pane,
        b"\x1b]777;lx-open-preview;1|call-r1\x07",
    );
    assert!(!state.pane_anywhere(pane).unwrap().lx.preview.loaded);
    assert_eq!(state.right_tab, crate::app::state::RightTab::Preview);
    assert!(!state.prompt_collapsed);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .preview
            .pending_open_call_id
            .as_deref(),
        Some("call-r1")
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::LoadPreview { pane: p, session_id } if *p == pane && session_id == "ses_nested"
    )));
}

#[test]
fn move_cursor_vertical_navigates_multiline_notes_preserving_column() {
    let mut state = state_with_pending_preview();
    assert!(super::focus_notes(&mut state));
    assert!(super::paste_text(&mut state, "abcd\nef\n12345"));
    // 光标在第三行末尾（col 5），上移到第二行末尾（col 2），再上移到第一行 col 2。
    assert!(super::move_cursor_vertical(&mut state, -1));
    {
        let r = state
            .active_pane()
            .unwrap()
            .lx
            .preview
            .active_pending()
            .unwrap();
        assert_eq!(r.notes_input.cursor(), 7); // "abcd\nef" 末尾
    }
    assert!(super::move_cursor_vertical(&mut state, -1));
    {
        let r = state
            .active_pane()
            .unwrap()
            .lx
            .preview
            .active_pending()
            .unwrap();
        assert_eq!(r.notes_input.cursor(), 2); // "ab|cd"
    }
    assert!(super::move_cursor_vertical(&mut state, 1));
    {
        let r = state
            .active_pane()
            .unwrap()
            .lx
            .preview
            .active_pending()
            .unwrap();
        assert_eq!(r.notes_input.cursor(), 7); // "abcd\nef|"
    }
}
