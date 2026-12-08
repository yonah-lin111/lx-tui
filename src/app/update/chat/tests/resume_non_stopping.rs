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
#[ignore = "TDD red: unlocked in Task 4.3"]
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
            Effect::LoadChatSession { pane: p, session_id }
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
#[ignore = "TDD red: unlocked in Task 4.3"]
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
            Effect::LoadChatSession { pane: p, session_id }
                if *p == pane_b && session_id == "sess-shared"
        )),
        "另一窗格打开运行中会话必须允许挂载，不得被 Session busy 拒绝"
    );
}
