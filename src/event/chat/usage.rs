//! `/usage` 快照生成效应执行：本地 DB 聚合落库并同步同会话窗格。

use crate::app::effects::Effect;
use crate::app::state::AppState;
use crate::app::toast::{Toast, ToastKind};
use crate::app::update;
use crate::db::chat::UsageCardCommit;
use crate::db::service::Persistence;
use crate::ui::text;

/// 取走并执行全部 `RequestUsageSnapshot` 效应；返回是否发生变化。
pub fn apply_usage_effects(state: &mut AppState, persistence: &Persistence) -> bool {
    let mut requests = Vec::new();
    let mut remaining = Vec::with_capacity(state.effects.len());
    for effect in std::mem::take(&mut state.effects) {
        if let Effect::RequestUsageSnapshot(req) = effect {
            requests.push(req);
        } else {
            remaining.push(effect);
        }
    }
    state.effects = remaining;
    if requests.is_empty() {
        return false;
    }
    let mut changed = false;
    for req in requests {
        let commit = UsageCardCommit {
            session_id: req.session_id.clone(),
            message_id: req.message_id.clone(),
            end_turn: req.end_turn,
            end_sequence: req.end_sequence,
            context_tokens: req.context_tokens,
            context_limit: req.context_limit,
        };
        match persistence.commit_usage_card(&req.workspace, &commit) {
            Ok(card) => {
                changed |= update::apply_usage_card(state, &req.session_id, &card);
                if let Some(breakdown) = persistence
                    .database()
                    .and_then(|db| db.session_family_cost_breakdown(&req.session_id).ok())
                {
                    changed |= update::set_session_cost_breakdown_for_session(
                        state,
                        &req.session_id,
                        breakdown,
                    );
                } else {
                    changed |= update::set_session_cost_usd_for_session(
                        state,
                        &req.session_id,
                        card.snapshot.total.total_cost_usd.unwrap_or(0.0),
                    );
                }
            }
            Err(error) => {
                tracing::warn!(%error, session = %req.session_id, "usage snapshot commit failed");
                update::show_lx_toast(
                    state,
                    req.pane,
                    Toast::new(
                        ToastKind::Danger,
                        text::chat::LX_USAGE_COMMIT_FAILED,
                        Some(req.pane),
                        std::time::Instant::now(),
                    ),
                );
                changed = true;
            }
        }
    }
    changed
}
