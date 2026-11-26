//! 外部 ACP Agent 模型热切换：`hybrid_agent(action="set_model")` 与模型选择器共用的后台请求。
//!
//! `session/set_config_option` 在后台 tokio 任务执行，结果经 [`HybridAcpEvent::SetModelReady`]
//! 回到事件循环统一更新句柄、落库并投影 UI，事件循环绝不阻塞在 ACP 请求上。

use std::sync::Arc;

use tokio::sync::{mpsc, oneshot};

use crate::app::state::{AppState, RequestKey};
use crate::app::toast::{Toast, ToastKind};
use crate::chat::agent_loop::HostError;
use crate::chat::hybrid::{
    AcpClient, AcpModelConfig, AcpModelOption, ERR_ACP_PROTOCOL, ERR_NOT_ACTIVE, ERR_NOT_FOUND,
    ERR_UNAVAILABLE, ERR_UNKNOWN_MODEL, HybridOutcome,
};
use crate::db::service::Persistence;
use crate::event::AppEvent;
use crate::tiling::PaneId;

use super::super::ChatStreams;
use super::lifecycle::{missing_target_code, resolve_live_handle_id};
use super::{HybridAcpEvent, resolve_db_workspace};

/// 处理 `hybrid_agent(action="set_model")`：校验存活实例与已知模型后异步切换，无即时状态变更。
pub(crate) fn handle_set_model_op(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    target: &str,
    model: &str,
    reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
) -> bool {
    let workspace = resolve_db_workspace(state, streams, key);
    let Some(agent_id) = resolve_live_handle_id(streams, &key.session, target) else {
        let code = missing_target_code(persistence, workspace.as_deref(), &key.session, target);
        let _ = reply.send(Err(HostError::Failed {
            code: code.to_string(),
        }));
        return false;
    };

    let Some((status, pane, parent_session, acp_session_id, client, available)) =
        streams.hybrid.runs.get(&agent_id).map(|handle| {
            (
                handle.status,
                handle.parent_pane,
                handle.parent_session.clone(),
                handle.acp_session_id.clone(),
                Arc::clone(&handle.client),
                handle.available_models.clone(),
            )
        })
    else {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_NOT_FOUND.to_string(),
        }));
        return false;
    };

    if !status.is_active() {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_NOT_ACTIVE.to_string(),
        }));
        return false;
    }

    let requested = model.trim();
    if requested.is_empty() || (!available.is_empty() && !model_matches(&available, requested)) {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_UNKNOWN_MODEL.to_string(),
        }));
        return false;
    }

    let Some(app_sender) = streams.event_sender.clone() else {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_UNAVAILABLE.to_string(),
        }));
        return false;
    };

    spawn_switch(
        app_sender,
        pane,
        parent_session,
        agent_id,
        acp_session_id,
        client,
        requested.to_string(),
        reply,
    );
    false
}

/// 模型选择器入口（`Effect::SetExternalAgentModel`）：校验会话与实例后异步切换模型。
///
/// 只接受存活且属于该窗格会话的实例；未知模型给出 pane-local 英文错误提示。
pub(crate) fn handle_set_external_agent_model(
    state: &mut AppState,
    streams: &mut ChatStreams,
    _persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    agent_id: &str,
    model: &str,
) -> bool {
    let Some(handle) = streams.hybrid.runs.get(agent_id) else {
        return false;
    };
    if handle.parent_session != session_id
        || handle.parent_pane != pane
        || !handle.status.is_active()
    {
        return false;
    }
    let requested = model.trim();
    if requested.is_empty()
        || (!handle.available_models.is_empty()
            && !model_matches(&handle.available_models, requested))
    {
        crate::app::update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Danger,
                format!("Unknown model: {requested}"),
                Some(pane),
                std::time::Instant::now(),
            ),
        );
        return false;
    }

    let Some(app_sender) = streams.event_sender.clone() else {
        return false;
    };
    let parent_session = handle.parent_session.clone();
    let acp_session_id = handle.acp_session_id.clone();
    let client = Arc::clone(&handle.client);
    let (reply, _reply_rx) = oneshot::channel();
    spawn_switch(
        app_sender,
        pane,
        parent_session,
        agent_id.to_string(),
        acp_session_id,
        client,
        requested.to_string(),
        reply,
    );
    false
}

/// 后台 `session/set_config_option` 回投：更新句柄模型、落库、投影 UI 并回执结果。
#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_set_model_ready(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    parent_session: &str,
    agent_id: &str,
    requested: &str,
    result: Result<Option<AcpModelConfig>, String>,
    reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
) -> bool {
    let Some(handle) = streams.hybrid.runs.get_mut(agent_id) else {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_NOT_FOUND.to_string(),
        }));
        return false;
    };
    if handle.parent_session != parent_session {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_NOT_FOUND.to_string(),
        }));
        return false;
    }

    let previous_model = handle.model.clone();
    let ui_initiated = reply.is_closed();
    match result {
        Ok(config) => {
            if let Some(config) = config {
                let current = config.current.filter(|value| !value.trim().is_empty());
                handle.model = Some(current.unwrap_or_else(|| requested.to_string()));
                // 空列表视为 agent 未上报，保留既有选项，避免选择器被清空。
                if !config.options.is_empty() {
                    handle.available_models = config.options;
                }
            } else {
                handle.model = Some(requested.to_string());
            }
        }
        Err(err) => {
            if ui_initiated {
                crate::app::update::show_lx_toast(
                    state,
                    pane,
                    Toast::new(
                        ToastKind::Danger,
                        format!("Model switch failed: {err}"),
                        Some(pane),
                        std::time::Instant::now(),
                    ),
                );
            }
            let _ = reply.send(Err(HostError::Failed {
                code: format!("{ERR_ACP_PROTOCOL}: {err}"),
            }));
            return false;
        }
    }

    let model = handle
        .model
        .clone()
        .unwrap_or_else(|| requested.to_string());
    let previous_model = previous_model.filter(|previous| previous != &model);
    let provider = handle.provider.clone();
    let title = handle.title.clone();
    let workspace = handle.workspace.clone();
    let view = handle.to_run_view();

    if let Some(database) = persistence.database()
        && let Err(err) = database.update_external_run_model(&workspace, agent_id, &model)
    {
        tracing::warn!(
            target: "lx::hybrid",
            agent_id = %agent_id,
            error = %err,
            "failed to persist external model switch"
        );
    }

    crate::app::update::apply_external_run_update(state, pane, parent_session, view);
    crate::app::update::request_external_cards_refresh(state, pane);

    let _ = reply.send(Ok(HybridOutcome::ModelChanged {
        agent_id: agent_id.to_string(),
        provider,
        title,
        model,
        previous_model,
    }));
    true
}

/// 请求模型是否在实例可选列表中（精确匹配或剥离 `#effort` 后按基础模型匹配）。
fn model_matches(available: &[AcpModelOption], requested: &str) -> bool {
    let base = crate::chat::hybrid::acp::protocol::split_model_and_effort(requested).0;
    available
        .iter()
        .any(|option| option.value == requested || option.value == base)
}

/// 后台发起模型切换并回投 [`HybridAcpEvent::SetModelReady`]（不阻塞事件循环）。
fn spawn_switch(
    app_sender: mpsc::UnboundedSender<AppEvent>,
    pane: PaneId,
    parent_session: String,
    agent_id: String,
    acp_session_id: String,
    client: Arc<AcpClient>,
    model: String,
    reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
) {
    tokio::spawn(async move {
        let result = client.session_set_model(&acp_session_id, &model).await;
        let _ = app_sender.send(AppEvent::HybridAcp(HybridAcpEvent::SetModelReady {
            pane,
            parent_session,
            agent_id,
            model,
            result,
            reply,
        }));
    });
}
