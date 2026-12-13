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
            .focused_question,
        1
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

    // 模拟事件层落库成功后永久锁定只读。
    let pane = state.active_pane_mut().unwrap();
    pane.lx.preview.rounds[0].lock_submitted(submission.answers, 1_700_000_000_000);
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
        state.active_pane().unwrap().lx.preview.rounds[0].focused_question,
        0
    );
    // 鼠标点击 Q2 聚焦并手动滚动
    assert!(focus_question(&mut state, 1));
    assert_eq!(
        state.active_pane().unwrap().lx.preview.rounds[0].focused_question,
        1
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
        p.lx.preview.rounds[0].lock_submitted(Vec::new(), 100);
        assert!(p.lx.preview.rounds[0].collapsed);
    }
    assert!(open_round_in_panel(&mut state, pane, Some(1), None));
    assert!(!state.prompt_collapsed);
    assert_eq!(state.right_tab, crate::app::state::RightTab::Preview);
    assert!(!state.active_pane().unwrap().lx.preview.rounds[0].collapsed);
}
