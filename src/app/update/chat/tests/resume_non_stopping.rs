//! TDD 回归：`/resume` 切换会话不停止当前进行中对话，且允许多个窗格挂载同一运行中会话。

use super::*;
use crate::app::effects::Effect;
use ratatui::layout::Direction;

fn streaming_key(pane: PaneId, session: &str, generation: u64) -> RequestKey {
    RequestKey {
        pane,
        session: session.to_string(),
        generation,
    }
}

fn put_pane_streaming(state: &mut AppState, pane: PaneId, session: &str, generation: u64) {
    let target = state.pane_mut_anywhere(pane).expect("pane");
    target.lx.chat.session_id = Some(session.to_string());
    target.lx.chat.request = RequestState::Streaming {
        key: streaming_key(pane, session, generation),
        assistant_id: format!("asst-{session}-{generation}"),
    };
    target.lx.chat.status.streaming = true;
}

/// 复现缺陷 1：当前窗格正在流式生成时执行 `/resume` 切换另一条会话，
/// 不得发送取消请求，且回投 `on_session_loaded_full` 必须成功切到目标会话。
#[test]
fn resume_while_current_pane_streaming_switches_without_cancelling() {
    let mut state = ready_state("running");
    let pane = focus_pane(&state);
    put_pane_streaming(&mut state, pane, "sess-running", 1);
    state.effects.clear();

    assert!(resume_session(&mut state, pane, "sess-other"));
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::CancelChatStream { .. })),
        "/resume 不得取消正在进行的轮次"
    );
    assert!(
        state.effects.iter().any(|e| matches!(
            e,
            Effect::LoadChatSession {
                pane: p,
                session_id,
                ..
            }
                if *p == pane && session_id == "sess-other"
        )),
        "应发出加载目标会话请求"
    );

    assert!(
        on_session_loaded_full(&mut state, pane, "sess-other", &[], &[], 1, None),
        "本窗格原会话运行中时，切换加载目标会话不得被 is_busy() 阻断"
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.session_id.as_deref(), Some("sess-other"));
    assert!(!target.lx.chat.loading_session);
}

/// 复现缺陷 2：会话 S 正在另一窗格流式运行时，本窗格执行 `/resume` 打开会话 S 不得被 `Session busy` 拒绝。
#[test]
fn resume_session_already_streaming_in_other_pane_is_allowed() {
    let mut state = ready_state("multi");
    let pane_a = focus_pane(&state);
    let pane_b = state
        .active_tab_mut()
        .split_pane(pane_a, Direction::Vertical)
        .expect("split");
    state.pane_mut_anywhere(pane_b).expect("pane_b").view = crate::app::state::PaneView::Lx;
    put_pane_streaming(&mut state, pane_a, "sess-shared", 1);
    state.effects.clear();

    assert!(resume_session(&mut state, pane_b, "sess-shared"));
    assert!(
        state.effects.iter().any(|e| matches!(
            e,
            Effect::LoadChatSession {
                pane: p,
                session_id,
                ..
            }
                if *p == pane_b && session_id == "sess-shared"
        )),
        "另一窗格打开运行中会话必须允许挂载，不得被 Session busy 拒绝"
    );
}

/// `Ctrl+F` 在 `/resume` 列表原地切换收藏：置顶重排、焦点锚定在同一会话、不关闭面板、派发收藏效应。
#[test]
fn ctrl_f_toggles_favorite_in_place_without_closing_resume_panel() {
    let mut state = ready_state("fav");
    let pane = focus_pane(&state);
    assert!(open_history(&mut state, pane));
    assert!(on_history_listed(
        &mut state,
        pane,
        vec![
            crate::app::state::HistoryEntry {
                session_id: "sess-new".into(),
                title: "Newer task".into(),
                status: "active".into(),
                entry_mode: Some("hybrid".into()),
                updated_at_ms: 2_000,
                is_favorite: false,
                favorited_at_ms: None,
                live_status: None,
            },
            crate::app::state::HistoryEntry {
                session_id: "sess-old".into(),
                title: "Older task".into(),
                status: "active".into(),
                entry_mode: Some("native".into()),
                updated_at_ms: 1_000,
                is_favorite: false,
                favorited_at_ms: None,
                live_status: None,
            },
        ],
    ));
    // 初始按 updated_at_ms 倒序：index 0 是 sess-new，index 1 是 sess-old。
    // 将高亮移到 sess-old 后按 Ctrl+F。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        let Some(SlashPanel::History(panel)) = target.lx.slash.as_mut() else {
            panic!("history panel");
        };
        assert_eq!(panel.entries[0].session_id, "sess-new");
        panel.window.active = 1;
    }
    state.effects.clear();

    crate::app::update::apply_lx_input(&mut state, crate::app::actions::LxInput::ToggleFavorite);

    let target = state.pane_anywhere(pane).expect("pane");
    let Some(SlashPanel::History(panel)) = target.lx.slash.as_ref() else {
        panic!("收藏后 /resume 面板必须保持打开");
    };
    assert_eq!(panel.entries[0].session_id, "sess-old", "收藏项应置顶");
    assert!(panel.entries[0].is_favorite);
    assert_eq!(
        panel.active_entry().map(|e| e.session_id.as_str()),
        Some("sess-old"),
        "高亮应跟随同一会话便于撤销"
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::ToggleChatSessionFavorite { pane: p, session_id, target: Some(true) }
            if *p == pane && session_id == "sess-old"
    )));
}

/// 回归：执行 `/clear`（别名 `/new`）时不得中断正在运行的 Agent 输出，仅解绑本窗格并归位 `Idle`，
/// 保证只有 `Esc` 中断才能停止在途对话。
#[test]
fn clear_or_new_while_streaming_detaches_without_cancelling() {
    let mut state = ready_state("running");
    let pane = focus_pane(&state);
    put_pane_streaming(&mut state, pane, "sess-running", 3);
    state.effects.clear();

    assert!(apply_slash_command(
        &mut state,
        pane,
        crate::app::state::SlashCommand::New
    ));
    assert!(
        !state.effects.iter().any(|e| matches!(
            e,
            Effect::CancelChatStream { .. } | Effect::CancelChatCommit { .. }
        )),
        "/clear / /new 不得发出任何取消请求，只有 Esc 中断才能停止 Agent 输出"
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(target.lx.chat.session_id, None);
    assert!(target.lx.chat.messages.is_empty());
    assert!(matches!(target.lx.chat.request, RequestState::Idle));
    assert!(!target.lx.chat.status.streaming);
}
