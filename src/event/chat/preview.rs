//! `preview` 工具的事件层接线：请求落库与挂起、提交原子锁库与唤醒、取消与启动恢复。

use tokio::sync::oneshot;

use crate::app::state::{AppState, RequestKey};
use crate::chat::agent_loop::HostError;
use crate::chat::tools::preview::{PreviewPayload, PreviewSubmission};
use crate::db::service::Persistence;
use crate::tiling::PaneId;

use super::{ChatStreams, active_assistant_id};

/// 挂起中的 Preview 回执通道（由 `ChatStreams` 唯一持有）。
pub(crate) struct PendingPreview {
    pub call_id: String,
    pub key: RequestKey,
    pub reply: oneshot::Sender<Result<PreviewSubmission, HostError>>,
}

/// 挂起一次 `preview` 工具请求：落库 `pending` → 写入 `pane.lx.preview` → 存回执通道。
pub(crate) fn request(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    call_id: String,
    payload: PreviewPayload,
    reply: oneshot::Sender<Result<PreviewSubmission, HostError>>,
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
    let payload_json = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
    let round_index = if let Some(db) = persistence.database() {
        match db.insert_preview_pending(
            &key.session,
            &call_id,
            payload.format_name(),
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
    pane.lx
        .preview
        .push_pending(call_id.clone(), round_index, payload);
    streams.previews.insert(
        call_id.clone(),
        PendingPreview {
            call_id,
            key,
            reply,
        },
    );
    true
}

/// 提交并永久锁定一轮 Preview：先原子写 DB，再锁定 UI 状态，最后唤醒挂起的 `agent_loop`。
pub(crate) fn submit(
    state: &mut AppState,
    streams: &mut ChatStreams,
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

    if let Some(pending) = streams.previews.remove(call_id) {
        let _ = pending.reply.send(Ok(submission));
    }
    true
}

/// 按 `call_id` 取消挂起中的 Preview（用户点击 Cancel）。
pub(crate) fn cancel_by_call(
    state: &mut AppState,
    streams: &mut ChatStreams,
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
    }
    if let Some(pending) = streams.previews.remove(call_id) {
        let _ = pending.reply.send(Err(HostError::Cancelled));
        return true;
    }
    false
}

/// 按 `RequestKey` 取消该轮所有挂起中的 Preview（流取消 / 关窗格 / 切会话）。
pub(crate) fn cancel_for_key(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
) -> bool {
    let call_ids: Vec<String> = streams
        .previews
        .iter()
        .filter(|(_, p)| p.key == *key)
        .map(|(id, _)| id.clone())
        .collect();
    let mut changed = false;
    for call_id in call_ids {
        changed |= cancel_by_call(state, streams, persistence, key.pane, &call_id);
    }
    changed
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

/// 启动恢复：把异常退出遗留的所有 `pending` Preview 转为 `cancelled` 只读态。
pub(crate) fn recover_startup(persistence: &Persistence) {
    if let Some(db) = persistence.database() {
        match db.recover_stale_preview_items() {
            Ok(count) if count > 0 => {
                tracing::info!(count, "recovered stale pending preview items as cancelled");
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(%err, "failed to recover stale preview items");
            }
        }
    }
}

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
    fn preview_request_submit_wakes_oneshot_and_locks_round() {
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
            sub.clone(),
        ));
        let received = rx.try_recv().expect("oneshot must wake").expect("ok");
        assert_eq!(received, sub);
        assert_eq!(
            state.active_pane().unwrap().lx.preview.rounds[0].status,
            PreviewStatus::Submitted
        );
    }
}
