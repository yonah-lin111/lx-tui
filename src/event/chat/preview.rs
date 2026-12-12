//! `preview` 工具的事件层接线：非阻塞发布、提交原子锁库与汇报唤醒、取消与启动恢复。

use tokio::sync::oneshot;

use crate::app::state::{AppState, RequestKey};
use crate::chat::agent_loop::HostError;
use crate::chat::tools::preview::{
    PreviewPayload, PreviewPublished, PreviewSubmission, format_wakeup_report,
};
use crate::db::service::Persistence;
use crate::tiling::PaneId;

use super::{ChatStreams, active_assistant_id};

/// 非阻塞发布一次 `preview` 工具请求：落库 `pending` → 写入 `pane.lx.preview` → 立即返回发布回执，
/// 让主 Agent 先干净结束本轮，等待用户提交后的 `<preview-result>` 汇报唤醒。
pub(crate) fn request(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    call_id: String,
    payload: PreviewPayload,
    reply: oneshot::Sender<Result<PreviewPublished, HostError>>,
) -> bool {
    if active_assistant_id(state, &key).is_none()
        || streams
            .cancels
            .get(&key)
            .is_some_and(|cancel| *cancel.borrow())
    {
        let _ = reply.send(Err(HostError::Cancelled));
        return false;
    }
    let Some(pane) = state.pane_mut_anywhere(key.pane) else {
        let _ = reply.send(Err(HostError::Cancelled));
        return false;
    };
    let format_name = payload.format_name().to_string();
    let question_count = match &payload {
        PreviewPayload::GrillMe(r) => r.questions.len(),
    };
    let payload_json = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
    let round_index = if let Some(db) = persistence.database() {
        match db.insert_preview_pending(
            &key.session,
            &call_id,
            &format_name,
            payload.title(),
            &payload_json,
        ) {
            Ok(rec) => rec.round_index,
            Err(err) => {
                tracing::warn!(%err, call_id, "failed to persist pending preview item");
                (pane.lx.preview.rounds.len() as u32).saturating_add(1)
            }
        }
    } else {
        (pane.lx.preview.rounds.len() as u32).saturating_add(1)
    };

    pane.lx.preview.session_id = Some(key.session.clone());
    pane.lx.preview.push_pending(call_id, round_index, payload);
    let _ = reply.send(Ok(PreviewPublished {
        format: format_name,
        round_index,
        question_count,
    }));
    true
}

/// 提交并永久锁定一轮 Preview（本地非 Daemon 模式）：先原子写 DB，再锁定 UI，
/// 并向主会话派发 `<preview-result>` 自动唤醒回合。
pub(crate) fn submit(
    state: &mut AppState,
    _streams: &mut ChatStreams,
    persistence: &Persistence,
    pane_id: PaneId,
    call_id: &str,
    submission: PreviewSubmission,
) -> bool {
    let answers_json = serde_json::to_string(&submission).unwrap_or_else(|_| "{}".to_string());
    let submitted_at_ms = if let Some(db) = persistence.database() {
        match db.lock_preview_submitted(call_id, &answers_json) {
            Ok(ts) => ts,
            Err(err) => {
                tracing::warn!(%err, call_id, "preview submit rejected by database");
                return false;
            }
        }
    } else {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64)
    };

    if let Some(pane) = state.pane_mut_anywhere(pane_id)
        && let Some(round) = pane
            .lx
            .preview
            .rounds
            .iter_mut()
            .find(|r| r.call_id == call_id)
    {
        round.lock_submitted(submission.answers.clone(), submitted_at_ms);
    }

    // 本地模式下通过派发 `<preview-result>` 汇报回合自动唤醒空闲主 Agent。
    let report = format_wakeup_report(&submission);
    let session_id = state
        .pane_anywhere(pane_id)
        .and_then(|p| p.effective_lx_session_id().map(str::to_string));
    if let Some(workspace) = state.chat_session_key_for_pane(pane_id)
        && let Some(sel) = state.models.default_selection()
    {
        let norm = state.models.normalize_selection(sel);
        let generation = state
            .pane_mut_anywhere(pane_id)
            .map(|p| {
                let next = p.lx.chat.generation_counter.saturating_add(1);
                p.lx.chat.generation_counter = next;
                p.lx.chat.request = crate::app::state::RequestState::Committing {
                    generation: next,
                    draft: report.clone(),
                };
                next
            })
            .unwrap_or(1);
        state
            .effects
            .push(crate::app::effects::Effect::BeginChatTurn {
                pane: pane_id,
                generation,
                workspace,
                session_id,
                draft: report,
                attachments: Vec::new(),
                model: crate::db::chat::ModelSnapshot {
                    provider: norm.provider,
                    model: norm.model,
                    variant: norm.variant,
                },
            });
    }
    true
}

/// 按 `call_id` 取消待答 Preview（用户点击 Cancel）。
pub(crate) fn cancel_by_call(
    state: &mut AppState,
    _streams: &mut ChatStreams,
    persistence: &Persistence,
    pane_id: PaneId,
    call_id: &str,
) -> bool {
    if let Some(db) = persistence.database() {
        let _ = db.mark_preview_cancelled(call_id);
    }
    if let Some(pane) = state.pane_mut_anywhere(pane_id)
        && let Some(round) = pane
            .lx
            .preview
            .rounds
            .iter_mut()
            .find(|r| r.call_id == call_id)
    {
        round.mark_cancelled();
        return true;
    }
    false
}

/// 非阻塞模式下流结束/取消不再自动撤销用户仍在右侧作答的 Preview 轮次。
pub(crate) fn cancel_for_key(
    _state: &mut AppState,
    _streams: &mut ChatStreams,
    _persistence: &Persistence,
    _key: &RequestKey,
) -> bool {
    false
}

/// 从数据库加载指定 `lx` 会话的 Preview 历史记录到 `pane.lx.preview`。
pub(crate) fn load_session(
    state: &mut AppState,
    persistence: &Persistence,
    pane_id: PaneId,
    session_id: &str,
) -> bool {
    let Some(db) = persistence.database() else {
        return false;
    };
    let Ok(records) = db.list_preview_items(session_id) else {
        return false;
    };
    let Some(pane) = state.pane_mut_anywhere(pane_id) else {
        return false;
    };
    pane.lx
        .preview
        .replace_from_records(session_id.to_string(), &records);
    true
}

/// 启动恢复：非阻塞模式下 `pending` 轮次可在重启后继续作答并唤醒会话，不再强制转取消。
pub(crate) fn recover_startup(_persistence: &Persistence) {}

#[cfg(test)]
mod tests {
    use tokio::sync::oneshot;

    use crate::app::state::{AppState, PaneView, RequestKey};
    use crate::chat::tools::preview::{
        FORMAT_GRILL_ME, GrillMeAnswer, GrillMeQuestion, GrillMeRoundPayload, PreviewPayload,
        PreviewSubmission,
    };
    use crate::db::preview::PreviewStatus;
    use crate::db::service::Persistence;
    use crate::event::chat::ChatStreams;

    use super::*;

    fn sample_payload() -> PreviewPayload {
        PreviewPayload::GrillMe(GrillMeRoundPayload {
            title: "Round 1".to_string(),
            questions: vec![GrillMeQuestion {
                id: "Q1".to_string(),
                title: "Persist".to_string(),
                body: "SQLite?".to_string(),
                recommended: "Yes".to_string(),
                example: None,
                options: Vec::new(),
            }],
        })
    }

    #[test]
    fn preview_request_returns_immediately_non_blocking_and_submit_locks_round() {
        let mut state = AppState::demo();
        let pane_id = state.active_tab().layout.focus();
        let key = RequestKey {
            pane: pane_id,
            session: "ses_1".to_string(),
            generation: 1,
        };
        {
            let pane = state.active_pane_mut().unwrap();
            pane.view = PaneView::Lx;
            pane.lx.chat.session_id = Some("ses_1".to_string());
            pane.lx.chat.request = crate::app::state::RequestState::Streaming {
                key: key.clone(),
                assistant_id: "asst_1".to_string(),
            };
        }
        let mut streams = ChatStreams::default();
        let persistence = Persistence::without_database();
        let (tx, mut rx) = oneshot::channel();

        assert!(request(
            &mut state,
            &mut streams,
            &persistence,
            key,
            "call-p1".to_string(),
            sample_payload(),
            tx,
        ));
        // 非阻塞：请求立刻收到 PreviewPublished 回执，主 Agent 无需阻塞等待。
        let published = rx.try_recv().expect("must return immediately").expect("ok");
        assert_eq!(published.round_index, 1);
        assert_eq!(published.question_count, 1);
        assert!(state.active_pane().unwrap().lx.preview.has_pending());

        let sub = PreviewSubmission {
            format: FORMAT_GRILL_ME.to_string(),
            round_index: 1,
            answers: vec![GrillMeAnswer {
                id: "Q1".to_string(),
                accepted_recommended: true,
                answer: "Yes".to_string(),
            }],
        };
        assert!(submit(
            &mut state,
            &mut streams,
            &persistence,
            pane_id,
            "call-p1",
            sub,
        ));
        assert_eq!(
            state.active_pane().unwrap().lx.preview.rounds[0].status,
            PreviewStatus::Submitted
        );
    }
}
