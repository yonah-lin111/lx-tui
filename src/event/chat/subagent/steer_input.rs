//! 子 agent 运行中 `send_input(delivery="steer")` 投递入口。

use crate::app::state::{AppState, RequestKey};
use crate::chat::agent::{NOT_FOUND_CODE, SubagentInputItem, SubagentOutcome};
use crate::db::service::Persistence;
use crate::event::chat::ChatStreams;

use super::STATUS_RUNNING;
use super::runner::send_input;
use super::tree::{load_subagent_tree, resolve_tree_target};

/// `send_input(delivery="steer")`：目标子 agent 正在运行且输入为纯文本时，直接压入
/// `run.chat.pending_steers`，由子 `agent_loop` 在下一个工具批/step 边界通过 `deliver_child`
/// 零损耗注入当前轮；目标空闲或含图片时回落为正常 `send_input`。
pub(super) fn steer_input(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    call_id: Option<&str>,
    target: &str,
    items: &[SubagentInputItem],
) -> Result<SubagentOutcome, String> {
    let parent_session = key.session.clone();
    let workspace = streams
        .db_workspaces
        .get(key)
        .cloned()
        .or_else(|| super::workspace_for_pane(state, key.pane))
        .ok_or_else(|| "subagent workspace unavailable".to_string())?;
    let database = persistence
        .database()
        .ok_or_else(|| "subagent persistence unavailable".to_string())?;
    let tree = load_subagent_tree(database, &workspace, &parent_session);
    let record = resolve_tree_target(&tree, target)
        .cloned()
        .ok_or_else(|| NOT_FOUND_CODE.to_string())?;
    let canonical = record.agent_id.as_str();
    let is_running = streams
        .subagents
        .values()
        .any(|h| h.agent_id == canonical && h.status == STATUS_RUNNING && !h.closed_without_report);
    let all_text = items
        .iter()
        .all(|item| matches!(item, SubagentInputItem::Text { .. }));
    if is_running && all_text {
        let joined = crate::chat::agent::joined_input_text(items);
        let model = crate::db::chat::ModelSnapshot {
            provider: record.model_provider.clone(),
            model: record.model_id.clone(),
            variant: record.model_variant.clone(),
        };
        if let Some(pane) = state.pane_mut_anywhere(key.pane)
            && let Some(run) = pane.lx.agents.by_agent_mut(canonical)
        {
            if run.chat.pending_steers.len()
                >= crate::app::state::lx::chat::steer::MAX_PENDING_STEERS
            {
                return Err("subagent steer queue is full".to_string());
            }
            run.chat
                .pending_steers
                .push(crate::app::state::lx::chat::steer::PendingSteer {
                    text: joined,
                    attachments: Vec::new(),
                    model_images: Vec::new(),
                    model,
                });
            if let Some(handle) = streams.subagents.get_mut(&record.child_session_id) {
                handle.pending_parent_steers = handle.pending_parent_steers.saturating_add(1);
            }
            let pending_count = run.chat.pending_steers.len();
            return Ok(SubagentOutcome::InputAccepted {
                submission_id: crate::db::new_external_id("steer"),
                agent_id: canonical.to_string(),
                status: "steered".to_string(),
                queued_count: pending_count,
                interrupt: false,
                trigger_turn: true,
            });
        }
    }
    send_input(
        state,
        streams,
        persistence,
        key,
        call_id,
        target,
        items,
        false,
        true,
        true,
    )
}
