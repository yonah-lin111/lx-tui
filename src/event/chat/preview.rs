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

/// 提交并永久锁定一轮 Preview（本地非 Daemon 模式）：先校验窗格与空闲状态，再原子写 DB、
/// 锁定 UI，并通过 `begin_report_batch_with_ids` 以 `▲ Preview report` 汇报卡片唤醒主会话。
pub(crate) fn submit(
    state: &mut AppState,
    _streams: &mut ChatStreams,
    persistence: &Persistence,
    pane_id: PaneId,
    call_id: &str,
    submission: PreviewSubmission,
) -> bool {
    let rollback_submitting = |state: &mut AppState| {
        if let Some(pane) = state.pane_mut_anywhere(pane_id)
            && let Some(round) = pane
                .lx
                .preview
                .rounds
                .iter_mut()
                .find(|r| r.call_id == call_id)
        {
            round.submitting = false;
        }
    };
    let Some((is_native_lx, is_busy)) = state.pane_anywhere(pane_id).map(|p| {
        (
            p.view == crate::app::state::PaneView::Lx,
            p.lx.chat.request.is_busy(),
        )
    }) else {
        return false;
    };
    if !is_native_lx {
        rollback_submitting(state);
        crate::app::update::show_toast_at(
            state,
            Some(state.prompt.id()),
            crate::app::toast::Toast::new(
                crate::app::toast::ToastKind::Danger,
                "Daemon unavailable for terminal lx session",
                Some(state.prompt.id()),
                std::time::Instant::now(),
            ),
        );
        return true;
    }
    if is_busy {
        rollback_submitting(state);
        crate::app::update::show_toast_at(
            state,
            Some(state.prompt.id()),
            crate::app::toast::Toast::new(
                crate::app::toast::ToastKind::Warning,
                "Session is busy; wait for current turn to finish",
                Some(state.prompt.id()),
                std::time::Instant::now(),
            ),
        );
        return true;
    }

    let answers_json = serde_json::to_string(&submission).unwrap_or_else(|_| "{}".to_string());
    let submitted_at_ms = if let Some(db) = persistence.database() {
        match db.lock_preview_submitted(call_id, &answers_json) {
            Ok(ts) => ts,
            Err(err) => {
                tracing::warn!(%err, call_id, "preview submit rejected by database");
                let already_locked = matches!(err, crate::db::DbError::PreviewAlreadyLocked);
                rollback_submitting(state);
                if already_locked
                    && let Some(sid) = state
                        .pane_anywhere(pane_id)
                        .and_then(|p| p.effective_lx_session_id())
                        .map(str::to_string)
                {
                    load_session(state, persistence, pane_id, &sid);
                }
                let msg = if already_locked {
                    "Preview round is already closed"
                } else {
                    "Failed to submit preview round"
                };
                crate::app::update::show_toast_at(
                    state,
                    Some(state.prompt.id()),
                    crate::app::toast::Toast::new(
                        crate::app::toast::ToastKind::Danger,
                        msg,
                        Some(state.prompt.id()),
                        std::time::Instant::now(),
                    ),
                );
                return true;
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
        round.lock_submitted(
            submission.answers.clone(),
            submission.notes.clone(),
            submitted_at_ms,
        );
    }

    // 本地模式下构造 `<preview-result>` 唤醒文本与 `▲ Preview report` 卡片，沿用当前会话所选模型。
    let report = format_wakeup_report(&submission);
    let (session_id, pane_selection, round_title, round_questions) = state
        .pane_anywhere(pane_id)
        .map(|p| {
            let sid = p.effective_lx_session_id().map(str::to_string);
            let sel = p.lx.chat.selection.clone();
            let (title, qs) =
                p.lx.preview
                    .rounds
                    .iter()
                    .find(|r| r.call_id == call_id)
                    .map(|r| {
                        let qs = match &r.payload {
                            PreviewPayload::GrillMe(g) => Some(g.questions.clone()),
                        };
                        (r.title.clone(), qs)
                    })
                    .unwrap_or_default();
            (sid, sel, title, qs)
        })
        .unwrap_or_default();
    let Some(workspace) = state.chat_session_key_for_pane(pane_id) else {
        return true;
    };
    let Some(sel) = pane_selection.or_else(|| state.models.default_selection()) else {
        return true;
    };
    let norm = state.models.normalize_selection(sel);
    let model = crate::db::chat::ModelSnapshot {
        provider: norm.provider,
        model: norm.model,
        variant: norm.variant,
    };

    let report_body =
        crate::chat::tools::preview::format_report_for_ui(&submission, round_questions.as_deref());
    let report_view = crate::chat::agent::SubagentReportView::preview_report(
        submission.round_index,
        &round_title,
        submission.answers.len(),
        report_body,
        submitted_at_ms,
    );
    let report_json = crate::chat::agent::reports_to_json(std::slice::from_ref(&report_view));

    if let (Some(db), Some(sid)) = (persistence.database(), session_id.as_deref()) {
        match db.begin_report_batch_with_ids(
            &workspace,
            sid,
            &report,
            &report_json,
            &[],
            &[],
            &model,
        ) {
            Ok(committed) => {
                let _ = db.bind_preview_submit_message(sid, &committed.user_message_id);
                crate::app::update::on_report_batch_committed(
                    state,
                    pane_id,
                    &committed,
                    report,
                    vec![report_view],
                );
                return true;
            }
            Err(err) => {
                tracing::warn!(%err, session = sid, "local preview report batch failed");
            }
        }
    }

    let generation = state
        .pane_mut_anywhere(pane_id)
        .map(|p| {
            let next = p.lx.chat.generation_counter.saturating_add(1);
            p.lx.chat.generation_counter = next;
            p.lx.chat.request = crate::app::state::RequestState::Committing {
                generation: next,
                draft: report.clone(),
                record_history: false,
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
            model,
        });
    true
}

/// 按 `call_id` 取消待答 Preview（用户点击 Cancel）。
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
    let mut cancelled_info: Option<(String, u32, String)> = None;
    let updated = if let Some(pane) = state.pane_mut_anywhere(pane_id)
        && let Some(round) = pane
            .lx
            .preview
            .rounds
            .iter_mut()
            .find(|r| r.call_id == call_id)
    {
        round.mark_cancelled();
        if let Some(sid) = pane.lx.chat.session_id.clone() {
            cancelled_info = Some((
                sid,
                round.round_index,
                round.payload.format_name().to_string(),
            ));
        }
        true
    } else {
        false
    };
    if let Some((sid, round_index, format)) = cancelled_info {
        let _ = super::record_or_queue_user_state_update(
            state,
            streams,
            persistence,
            pane_id,
            &sid,
            super::MidTurnStateUpdate::PreviewCancelled(format!(
                "- round={round_index} format={format} status=cancelled note=\"cancelled; do not wait for submission\""
            )),
        );
    }
    updated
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

/// 同步当前活动 `lx` 窗格的 Preview 历史（启动恢复、`/resume` 切会话、终端 OSC 777 绑定、切窗格后自动按需从 SQLite 回填）。
pub(crate) fn sync_active_pane(state: &mut AppState, persistence: &Persistence) -> bool {
    let pane_id = state.active_tab().layout.focus();
    let Some((is_lx_host, sid, needs_load, needs_clear)) = state.pane_anywhere(pane_id).map(|p| {
        let is_lx = p.is_lx_host();
        let sid = p.effective_lx_session_id().map(str::to_string);
        let needs_load = is_lx
            && sid.as_deref().is_some_and(|s| {
                !p.lx.preview.loaded || p.lx.preview.session_id.as_deref() != Some(s)
            });
        let needs_clear = is_lx
            && sid.is_none()
            && (p.lx.preview.session_id.is_some()
                || !p.lx.preview.rounds.is_empty()
                || p.lx.preview.loaded);
        (is_lx, sid, needs_load, needs_clear)
    }) else {
        return false;
    };
    if !is_lx_host {
        return false;
    }
    if needs_load && let Some(session_id) = sid {
        return load_session(state, persistence, pane_id, &session_id);
    }
    if needs_clear && let Some(pane) = state.pane_mut_anywhere(pane_id) {
        pane.lx.preview.clear();
        return true;
    }
    false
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
            notes: None,
        };
        // 忙态（Streaming）下提交必须拒绝且不锁库（P1-1）。
        assert!(submit(
            &mut state,
            &mut streams,
            &persistence,
            pane_id,
            "call-p1",
            sub.clone(),
        ));
        assert_eq!(
            state.active_pane().unwrap().lx.preview.rounds[0].status,
            PreviewStatus::Pending
        );

        // 模型按非阻塞协议结束本轮（Idle）后，提交成功并永久锁定只读。
        state.active_pane_mut().unwrap().lx.chat.request = crate::app::state::RequestState::Idle;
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

    #[test]
    fn sync_active_pane_rehydrates_preview_rounds_when_reopening_session() {
        let db = crate::db::Database::open_in_memory().expect("in-memory db");
        let ws = std::path::Path::new("/tmp/lx-preview-sync-test");
        db.trust_workspace(ws, "preview-sync-ws")
            .expect("trust workspace");
        let model = crate::db::chat::ModelSnapshot {
            provider: "test".to_string(),
            model: "test-model".to_string(),
            variant: None,
        };
        let sid = db
            .begin_turn(ws, None, "reopen test", &model)
            .expect("begin turn")
            .session_id;
        let payload_json = serde_json::to_string(&sample_payload()).expect("json");
        db.insert_preview_pending(
            &sid,
            "call-reopen",
            FORMAT_GRILL_ME,
            "Round 1",
            &payload_json,
        )
        .expect("insert preview");
        let persistence = Persistence::with_database(db);

        // 模拟重启或重新打开该会话：pane 已绑定 session_id，但内存中 preview 尚未加载。
        let mut state = AppState::demo();
        {
            let pane = state.active_pane_mut().unwrap();
            pane.view = PaneView::Lx;
            pane.lx.chat.session_id = Some(sid.clone());
        }
        assert!(state.active_pane().unwrap().lx.preview.rounds.is_empty());

        // 即使右侧仍在默认 Prompt Tab，sync_active_pane 也必须立即从 SQLite 回填。
        assert!(sync_active_pane(&mut state, &persistence));
        let preview = &state.active_pane().unwrap().lx.preview;
        assert!(preview.loaded);
        assert_eq!(preview.rounds.len(), 1);
        assert!(preview.has_pending());

        // 幂等：再次调用不再重复加载。
        assert!(!sync_active_pane(&mut state, &persistence));

        // 切到未绑定会话的空 lx 窗格时，清空残留 Preview。
        state.active_pane_mut().unwrap().lx.chat.session_id = None;
        assert!(sync_active_pane(&mut state, &persistence));
        assert!(state.active_pane().unwrap().lx.preview.rounds.is_empty());
    }
}
