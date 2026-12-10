//! Hybrid 外部 ACP Agent 异步启动与会话恢复（`spawn` / `resume`）。
//!
//! 子进程启动、`initialize`、`session/new` 与 `session/load` 均在后台 tokio 任务执行，
//! 就绪后通过 `SpawnReady` / `ResumeReady` 回到事件循环注册句柄、落库并回复调用方。

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::{mpsc, oneshot, watch};

use crate::app::state::{AppState, RequestKey};
use crate::chat::agent_loop::HostError;
use crate::chat::hybrid::{
    AcpClient, AcpEvent, ERR_ACP_PROTOCOL, ERR_BUSY, ERR_LIMIT_REACHED, ERR_NOT_FOUND,
    ERR_UNAVAILABLE, ExternalAgentStatus, ExternalTranscriptItem, HybridOutcome,
    MAX_CONCURRENT_EXTERNAL_AGENTS,
};
use crate::db::chat::ExternalRunRecord;
use crate::db::service::Persistence;
use crate::db::{new_external_id, now_ms};
use crate::event::AppEvent;

use super::super::ChatStreams;
use super::lifecycle::{
    active_running_count, launch_prompt_turn, resolve_live_handle_id, resolve_provider_launch,
    resolve_spawn_cwd, spawn_stream_forwarder,
};
use super::{
    ExternalRunHandle, HybridAcpEvent, PreparedAcpClient, ResumeReadyPayload, SpawnReadyPayload,
    resolve_base_cwd, resolve_db_workspace,
};

/// 异步启动外部 ACP 实例与 `session/new`，就绪后投递 [`HybridAcpEvent::SpawnReady`]。
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn(
    state: &AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    call_id: &str,
    provider: String,
    title: String,
    task: String,
    model: Option<String>,
    cwd: Option<String>,
    reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
) {
    let Some(app_sender) = streams.event_sender.clone() else {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_UNAVAILABLE.to_string(),
        }));
        return;
    };
    if persistence.database().is_none() {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_UNAVAILABLE.to_string(),
        }));
        return;
    }
    let Some(workspace) = resolve_db_workspace(state, streams, &key) else {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_UNAVAILABLE.to_string(),
        }));
        return;
    };
    let Some(base_cwd) = resolve_base_cwd(state, streams, &key) else {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_UNAVAILABLE.to_string(),
        }));
        return;
    };

    if active_running_count(streams, &key.session) >= MAX_CONCURRENT_EXTERNAL_AGENTS {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_LIMIT_REACHED.to_string(),
        }));
        return;
    }

    let (spec, program) = match resolve_provider_launch(streams, &provider) {
        Ok(found) => found,
        Err(code) => {
            let _ = reply.send(Err(HostError::Failed { code }));
            return;
        }
    };

    let resolved_cwd = match resolve_spawn_cwd(&base_cwd, cwd.as_deref()) {
        Ok(dir) => dir,
        Err(err) => {
            let _ = reply.send(Err(HostError::Failed { code: err }));
            return;
        }
    };

    let model = model.or_else(|| {
        let key = spec.id.to_ascii_lowercase();
        streams
            .hybrid
            .configured_defaults
            .as_ref()
            .and_then(|map| map.get(&key).cloned())
            .or_else(|| {
                crate::config::hybrid::load_hybrid()
                    .ok()
                    .and_then(|cfg| cfg.default_model(&key).map(str::to_string))
            })
    });

    let agent_id = new_external_id("ext");
    let created_at_ms = now_ms();
    let cwd_str = resolved_cwd.to_string_lossy().into_owned();
    streams
        .hybrid
        .pending_spawns
        .insert(agent_id.clone(), (key.pane, key.session.clone()));

    tracing::info!(
        target: "lx::hybrid",
        pane = key.pane.raw(),
        session = %key.session,
        call_id = %call_id,
        agent_id = %agent_id,
        provider = spec.id,
        cwd = %cwd_str,
        "spawning external ACP agent"
    );

    let canonical_provider = spec.id.to_string();
    let acp_args = spec.acp_args;
    let model_for_bg = model.clone();
    let parent_session = key.session;
    let pane = key.pane;
    let pool = streams.hybrid.client_pool.clone();
    let provider_for_bg = canonical_provider.clone();

    tokio::spawn(async move {
        let outcome = prepare_new_acp_session(
            &pool,
            &provider_for_bg,
            program,
            acp_args,
            &resolved_cwd,
            model_for_bg.as_deref(),
        )
        .await;
        let _ = app_sender.send(AppEvent::HybridAcp(HybridAcpEvent::SpawnReady(Box::new(
            SpawnReadyPayload {
                pane,
                parent_session,
                workspace,
                agent_id,
                provider: canonical_provider,
                title,
                task,
                cwd: cwd_str,
                model,
                created_at_ms,
                outcome,
                reply,
            },
        ))));
    });
}

async fn prepare_new_acp_session(
    pool: &super::pool::AcpClientPool,
    provider: &str,
    program: OsString,
    acp_args: &'static [&'static str],
    cwd: &Path,
    model: Option<&str>,
) -> Result<PreparedAcpClient, String> {
    let (pooled_client, reused) = pool
        .acquire(provider, &program, acp_args, cwd)
        .await
        .map_err(|e| format!("{ERR_ACP_PROTOCOL}: {e}"))?;

    let session_new_result = if reused {
        match tokio::time::timeout(
            std::time::Duration::from_secs(10),
            pooled_client.session_new_with_config(cwd),
        )
        .await
        {
            Ok(res) => res,
            Err(_) => Err("pooled session/new timed out".to_string()),
        }
    } else {
        pooled_client.session_new_with_config(cwd).await
    };

    let (client, acp_session_id, mut model_config, acp_rx) = match session_new_result {
        Ok((sid, cfg)) => {
            let (acp_tx, acp_rx) = mpsc::unbounded_channel();
            if !pooled_client.register_session(&sid, acp_tx) {
                pool.release_lease_and_maybe_shutdown(provider, cwd, pooled_client)
                    .await;
                return Err(format!(
                    "{ERR_ACP_PROTOCOL}: pooled ACP process exited before session registration"
                ));
            }
            (pooled_client, sid, cfg, acp_rx)
        }
        Err(first_err) if reused => {
            // 若该外部 Agent 服务端不支持单进程多会话 `session/new`，自动降级为独立子进程。
            tracing::debug!(
                target: "lx::hybrid",
                provider,
                error = %first_err,
                "pooled session/new failed; falling back to dedicated ACP process"
            );
            pool.release_lease_and_maybe_shutdown(provider, cwd, pooled_client)
                .await;
            let (acp_tx, acp_rx) = mpsc::unbounded_channel();
            let dedicated = Arc::new(
                AcpClient::spawn(program, acp_args, cwd, acp_tx)
                    .await
                    .map_err(|e| format!("{ERR_ACP_PROTOCOL}: {e}"))?,
            );
            let (sid, cfg) = match dedicated.session_new_with_config(cwd).await {
                Ok(result) => result,
                Err(err) => {
                    dedicated.shutdown(None).await;
                    return Err(format!("{ERR_ACP_PROTOCOL}: {err}"));
                }
            };
            (dedicated, sid, cfg, acp_rx)
        }
        Err(err) => {
            pool.release_lease_and_maybe_shutdown(provider, cwd, pooled_client)
                .await;
            return Err(format!("{ERR_ACP_PROTOCOL}: {err}"));
        }
    };
    let mut model_applied = true;
    if let Some(model_name) = model.filter(|m| !m.trim().is_empty()) {
        match client.session_set_model(&acp_session_id, model_name).await {
            Ok(Some(mut config)) => {
                if config.options.is_empty()
                    && let Some(existing) = model_config.as_ref()
                {
                    config.options = existing.options.clone();
                }
                model_config = Some(config);
            }
            Ok(None) => {
                if let Some(cfg) = model_config.as_mut() {
                    cfg.current = None;
                }
            }
            Err(err) => {
                model_applied = false;
                tracing::warn!(
                    target: "lx::hybrid",
                    acp_session_id = %acp_session_id,
                    model = model_name,
                    error = %err,
                    "external ACP session_set_model returned warning"
                );
            }
        }
    }
    Ok(PreparedAcpClient {
        client,
        acp_session_id,
        model_config,
        model_applied,
        event_rx: acp_rx,
    })
}

/// 异步 `spawn` 就绪回投：落库、登记句柄、转发流、发起首轮 `session/prompt` 并回执工具。
pub(crate) fn handle_spawn_ready(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    payload: SpawnReadyPayload,
) -> bool {
    let still_pending = streams
        .hybrid
        .pending_spawns
        .remove(&payload.agent_id)
        .is_some();

    if !still_pending || payload.reply.is_closed() {
        if let Ok(prepared) = payload.outcome {
            shutdown_prepared_quietly(
                streams.hybrid.client_pool.clone(),
                payload.provider,
                PathBuf::from(payload.cwd),
                prepared,
            );
        }
        let _ = payload.reply.send(Err(HostError::Cancelled));
        return false;
    }

    let prepared = match payload.outcome {
        Ok(prepared) => prepared,
        Err(err) => {
            let _ = payload.reply.send(Err(HostError::Failed { code: err }));
            return false;
        }
    };

    let Some(app_sender) = streams.event_sender.clone() else {
        shutdown_prepared_quietly(
            streams.hybrid.client_pool.clone(),
            payload.provider,
            PathBuf::from(payload.cwd),
            prepared,
        );
        let _ = payload.reply.send(Err(HostError::Failed {
            code: ERR_UNAVAILABLE.to_string(),
        }));
        return false;
    };

    let Some(database) = persistence.database() else {
        shutdown_prepared_quietly(
            streams.hybrid.client_pool.clone(),
            payload.provider,
            PathBuf::from(payload.cwd),
            prepared,
        );
        let _ = payload.reply.send(Err(HostError::Failed {
            code: ERR_UNAVAILABLE.to_string(),
        }));
        return false;
    };

    let transcript = vec![ExternalTranscriptItem::User {
        text: payload.task.clone(),
    }];
    let transcript_json = serde_json::to_string(&transcript).unwrap_or_else(|_| "[]".to_string());
    // 仅在 `session_set_model` 成功（或远端未返回 `current`）时回退使用 `payload.model`；失败则以远端实际运行模型为准。
    let effective_model = prepared
        .model_config
        .as_ref()
        .and_then(|config| config.current.clone())
        .or_else(|| {
            prepared
                .model_applied
                .then(|| payload.model.clone())
                .flatten()
        });
    let available_models = prepared
        .model_config
        .as_ref()
        .map(|config| config.options.clone())
        .unwrap_or_default();
    if let Some(config) = prepared.model_config.as_ref()
        && !config.options.is_empty()
    {
        let explicit_model = payload
            .model
            .as_deref()
            .map(str::trim)
            .is_some_and(|m| !m.is_empty());
        super::record_live_model_options(
            state,
            streams,
            &payload.provider,
            config,
            !explicit_model,
        );
    }
    let record = ExternalRunRecord {
        agent_id: payload.agent_id.clone(),
        workspace_id: String::new(),
        parent_session_id: payload.parent_session.clone(),
        provider: payload.provider.clone(),
        acp_session_id: prepared.acp_session_id.clone(),
        title: payload.title.clone(),
        cwd: payload.cwd.clone(),
        model: effective_model.clone(),
        status: ExternalAgentStatus::Running.as_str().to_string(),
        last_report: None,
        error_message: None,
        transcript_json,
        created_at_ms: payload.created_at_ms,
        updated_at_ms: payload.created_at_ms,
        completed_at_ms: None,
    };
    if let Err(err) = database.upsert_external_run(&payload.workspace, &record) {
        shutdown_prepared_quietly(
            streams.hybrid.client_pool.clone(),
            payload.provider,
            PathBuf::from(payload.cwd),
            prepared,
        );
        let _ = payload.reply.send(Err(HostError::Failed {
            code: format!("database error: {}", err.code()),
        }));
        return false;
    }

    let (done_tx, _) = watch::channel(false);
    let (interaction_paused_tx, _) = watch::channel(false);
    let turn_flush_tx = spawn_stream_forwarder(
        payload.pane,
        payload.parent_session.clone(),
        payload.agent_id.clone(),
        prepared.event_rx,
        app_sender,
    );
    let handle = ExternalRunHandle {
        parent_pane: payload.pane,
        parent_session: payload.parent_session.clone(),
        workspace: payload.workspace,
        agent_id: payload.agent_id.clone(),
        provider: payload.provider.clone(),
        acp_session_id: prepared.acp_session_id.clone(),
        title: payload.title.clone(),
        cwd: payload.cwd.clone(),
        model: effective_model.clone(),
        status: ExternalAgentStatus::Running,
        started_at_ms: payload.created_at_ms,
        completed_at_ms: None,
        turn_id: 1,
        client: Arc::clone(&prepared.client),
        turn_flush_tx: turn_flush_tx.clone(),
        done: done_tx,
        transcript,
        current_turn_text: String::new(),
        live_activity: Some("Running...".to_string()),
        last_report: None,
        error_message: None,
        available_models,
        retry_count: 0,
        session_allowed_kinds: HashSet::new(),
        interrupted_by_user: false,
        waiting_interaction: None,
        interaction_paused: interaction_paused_tx,
        idle_since: None,
        idle_seq: 0,
        pool_cwd: PathBuf::from(&payload.cwd),
        last_active_at_ms: payload.created_at_ms,
        wait_result_delivered: false,
        queued_messages: std::collections::VecDeque::new(),
        pending_steers: std::collections::VecDeque::new(),
        active_tool_calls: HashSet::new(),
        pending_cancel_replacement: None,
    };

    let view = handle.to_run_view();
    launch_prompt_turn(
        1,
        Arc::clone(&handle.client),
        handle.acp_session_id.clone(),
        payload.task,
        turn_flush_tx,
    );

    streams
        .hybrid
        .undelivered_terminal_runs
        .remove(&payload.agent_id);
    streams.hybrid.runs.insert(payload.agent_id.clone(), handle);

    super::stream::broadcast_external_run_update(
        state,
        payload.pane,
        &payload.parent_session,
        view,
    );

    let _ = payload.reply.send(Ok(HybridOutcome::Spawned {
        agent_id: payload.agent_id,
        provider: payload.provider,
        title: payload.title,
        acp_session_id: prepared.acp_session_id,
        cwd: payload.cwd,
        model: effective_model,
    }));
    true
}

/// 恢复外部实例：内存中活跃时幂等返回；否则从 DB 载入并通过 `session/load` 重建连接。
pub(crate) fn resume(
    state: &AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    target: &str,
    reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
) {
    if let Some(agent_id) = resolve_live_handle_id(streams, &key.session, target) {
        let idle_seq = streams.hybrid.alloc_seq();
        if let Some(handle) = streams.hybrid.runs.get_mut(&agent_id)
            && handle.status.is_active()
        {
            if handle.status == ExternalAgentStatus::Idle {
                handle.idle_since = Some(std::time::Instant::now());
                handle.idle_seq = idle_seq;
            }
            streams.hybrid.undelivered_terminal_runs.remove(&agent_id);
            let _ = reply.send(Ok(HybridOutcome::Resumed {
                agent_id: handle.agent_id.clone(),
                provider: handle.provider.clone(),
                acp_session_id: handle.acp_session_id.clone(),
                title: handle.title.clone(),
                cwd: handle.cwd.clone(),
                model: handle.model.clone(),
                status: handle.status.as_str().to_string(),
            }));
            return;
        }
    }

    let Some(app_sender) = streams.event_sender.clone() else {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_UNAVAILABLE.to_string(),
        }));
        return;
    };
    let Some(database) = persistence.database() else {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_UNAVAILABLE.to_string(),
        }));
        return;
    };
    let Some(workspace) = resolve_db_workspace(state, streams, &key) else {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_UNAVAILABLE.to_string(),
        }));
        return;
    };

    let record = match database.get_external_run(&workspace, &key.session, target) {
        Ok(Some(rec)) => rec,
        Ok(None) => {
            let _ = reply.send(Err(HostError::Failed {
                code: ERR_NOT_FOUND.to_string(),
            }));
            return;
        }
        Err(err) => {
            let _ = reply.send(Err(HostError::Failed {
                code: format!("database error: {}", err.code()),
            }));
            return;
        }
    };

    let (spec, program) = match resolve_provider_launch(streams, &record.provider) {
        Ok(found) => found,
        Err(code) => {
            let _ = reply.send(Err(HostError::Failed { code }));
            return;
        }
    };
    if !spec.supports_load_session {
        let _ = reply.send(Err(HostError::Failed {
            code: format!(
                "external agent provider `{}` does not support session/load",
                spec.id
            ),
        }));
        return;
    }

    let cwd_path = if Path::new(&record.cwd).is_dir() {
        PathBuf::from(&record.cwd)
    } else if let Some(base) = resolve_base_cwd(state, streams, &key)
        && base.is_dir()
    {
        base
    } else {
        let _ = reply.send(Err(HostError::Failed {
            code: format!("working directory does not exist: {}", record.cwd),
        }));
        return;
    };

    if streams
        .hybrid
        .pending_resumes
        .contains_key(&record.agent_id)
    {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_BUSY.to_string(),
        }));
        return;
    }

    let acp_args = spec.acp_args;
    let acp_session_id = record.acp_session_id.clone();
    let model = record.model.clone();
    let parent_session = key.session;
    let pane = key.pane;
    streams
        .hybrid
        .pending_resumes
        .insert(record.agent_id.clone(), (pane, parent_session.clone()));

    let provider_id = spec.id;
    let pool = streams.hybrid.client_pool.clone();
    tokio::spawn(async move {
        let outcome = prepare_resumed_acp_session(
            &pool,
            provider_id,
            program,
            acp_args,
            &cwd_path,
            &acp_session_id,
            model.as_deref(),
        )
        .await;
        let _ = app_sender.send(AppEvent::HybridAcp(HybridAcpEvent::ResumeReady(Box::new(
            ResumeReadyPayload {
                pane,
                parent_session,
                workspace,
                record,
                pool_cwd: cwd_path,
                outcome,
                reply,
            },
        ))));
    });
}

async fn prepare_resumed_acp_session(
    pool: &super::pool::AcpClientPool,
    provider: &str,
    program: OsString,
    acp_args: &'static [&'static str],
    cwd: &Path,
    acp_session_id: &str,
    model: Option<&str>,
) -> Result<PreparedAcpClient, String> {
    let (pooled_client, reused) = pool
        .acquire(provider, &program, acp_args, cwd)
        .await
        .map_err(|e| format!("{ERR_ACP_PROTOCOL}: {e}"))?;
    if !pooled_client.capabilities().load_session {
        pool.release_lease_and_maybe_shutdown(provider, cwd, pooled_client)
            .await;
        return Err(format!(
            "{ERR_ACP_PROTOCOL}: external agent `{provider}` server does not advertise loadSession capability"
        ));
    }
    let (acp_tx, acp_rx) = mpsc::unbounded_channel();
    if !pooled_client.register_session(acp_session_id, acp_tx) {
        pool.release_lease_and_maybe_shutdown(provider, cwd, pooled_client)
            .await;
        return Err(format!(
            "{ERR_ACP_PROTOCOL}: pooled ACP process exited before session/load"
        ));
    }
    let load_result = if reused {
        match tokio::time::timeout(
            std::time::Duration::from_secs(10),
            pooled_client.session_load_with_config(acp_session_id, cwd),
        )
        .await
        {
            Ok(res) => res,
            Err(_) => Err("pooled session/load timed out".to_string()),
        }
    } else {
        pooled_client
            .session_load_with_config(acp_session_id, cwd)
            .await
    };
    let (client, mut model_config, mut acp_rx) = match load_result {
        Ok(config) => (pooled_client, config, acp_rx),
        Err(_first_err) if reused => {
            pooled_client.unregister_session(acp_session_id);
            pool.release_lease_and_maybe_shutdown(provider, cwd, pooled_client)
                .await;
            let (ded_tx, ded_rx) = mpsc::unbounded_channel();
            let dedicated = Arc::new(
                AcpClient::spawn(program, acp_args, cwd, ded_tx)
                    .await
                    .map_err(|e| format!("{ERR_ACP_PROTOCOL}: {e}"))?,
            );
            if !dedicated.capabilities().load_session {
                dedicated.shutdown(None).await;
                return Err(format!(
                    "{ERR_ACP_PROTOCOL}: external agent `{provider}` server does not advertise loadSession capability"
                ));
            }
            let config = match dedicated
                .session_load_with_config(acp_session_id, cwd)
                .await
            {
                Ok(config) => config,
                Err(err) => {
                    dedicated.shutdown(None).await;
                    return Err(format!("{ERR_ACP_PROTOCOL}: {err}"));
                }
            };
            (dedicated, config, ded_rx)
        }
        Err(err) => {
            pooled_client.unregister_session(acp_session_id);
            pool.release_lease_and_maybe_shutdown(provider, cwd, pooled_client)
                .await;
            return Err(format!("{ERR_ACP_PROTOCOL}: {err}"));
        }
    };
    let mut model_applied = true;
    if let Some(model_name) = model.filter(|m| !m.trim().is_empty()) {
        match client.session_set_model(acp_session_id, model_name).await {
            Ok(Some(mut config)) => {
                if config.options.is_empty()
                    && let Some(existing) = model_config.as_ref()
                {
                    config.options = existing.options.clone();
                }
                model_config = Some(config);
            }
            Ok(None) => {
                if let Some(cfg) = model_config.as_mut() {
                    cfg.current = None;
                }
            }
            Err(err) => {
                model_applied = false;
                tracing::warn!(
                    target: "lx::hybrid",
                    acp_session_id = %acp_session_id,
                    model = model_name,
                    error = %err,
                    "external ACP session_set_model returned warning"
                );
            }
        }
    }
    // 丢弃 `session/load` 阶段可能重放的历史回放通知，避免与 DB 已持久化 transcript 重复。
    while let Ok(ev) = acp_rx.try_recv() {
        if matches!(ev, AcpEvent::ProcessExited { .. }) {
            pool.release_session(provider, cwd, client, Some(acp_session_id))
                .await;
            return Err(format!(
                "{ERR_ACP_PROTOCOL}: external agent exited during session/load"
            ));
        }
    }
    Ok(PreparedAcpClient {
        client,
        acp_session_id: acp_session_id.to_string(),
        model_config,
        model_applied,
        event_rx: acp_rx,
    })
}

/// 异步 `resume` 就绪回投：注册 `Idle` 句柄、更新 DB/UI 并回执 `HybridOutcome::Resumed`。
pub(crate) fn handle_resume_ready(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    payload: ResumeReadyPayload,
) -> bool {
    let still_pending = streams
        .hybrid
        .pending_resumes
        .remove(&payload.record.agent_id)
        .is_some();

    if !still_pending || payload.reply.is_closed() {
        if let Ok(prepared) = payload.outcome {
            let same_live_session = streams
                .hybrid
                .runs
                .get(&payload.record.agent_id)
                .is_some_and(|existing| {
                    existing.status.is_active()
                        && Arc::ptr_eq(&existing.client, &prepared.client)
                        && existing.acp_session_id == prepared.acp_session_id
                });
            if same_live_session {
                let pool = streams.hybrid.client_pool.clone();
                let provider = payload.record.provider;
                let pool_cwd = payload.pool_cwd;
                tokio::spawn(async move {
                    pool.release_lease_and_maybe_shutdown(&provider, &pool_cwd, prepared.client)
                        .await;
                });
            } else {
                shutdown_prepared_quietly(
                    streams.hybrid.client_pool.clone(),
                    payload.record.provider,
                    payload.pool_cwd,
                    prepared,
                );
            }
        }
        let _ = payload.reply.send(Err(HostError::Cancelled));
        return false;
    }

    let prepared = match payload.outcome {
        Ok(prepared) => prepared,
        Err(err) => {
            let _ = payload.reply.send(Err(HostError::Failed { code: err }));
            return false;
        }
    };

    if let Some(existing) = streams.hybrid.runs.get(&payload.record.agent_id)
        && existing.status.is_active()
    {
        if Arc::ptr_eq(&existing.client, &prepared.client)
            && existing.acp_session_id == prepared.acp_session_id
        {
            let pool = streams.hybrid.client_pool.clone();
            let provider = payload.record.provider;
            let pool_cwd = payload.pool_cwd;
            tokio::spawn(async move {
                pool.release_lease_and_maybe_shutdown(&provider, &pool_cwd, prepared.client)
                    .await;
            });
        } else {
            shutdown_prepared_quietly(
                streams.hybrid.client_pool.clone(),
                payload.record.provider,
                payload.pool_cwd,
                prepared,
            );
        }
        let _ = payload.reply.send(Ok(HybridOutcome::Resumed {
            agent_id: existing.agent_id.clone(),
            provider: existing.provider.clone(),
            acp_session_id: existing.acp_session_id.clone(),
            title: existing.title.clone(),
            cwd: existing.cwd.clone(),
            model: existing.model.clone(),
            status: existing.status.as_str().to_string(),
        }));
        return false;
    }

    let Some(app_sender) = streams.event_sender.clone() else {
        shutdown_prepared_quietly(
            streams.hybrid.client_pool.clone(),
            payload.record.provider,
            payload.pool_cwd,
            prepared,
        );
        let _ = payload.reply.send(Err(HostError::Failed {
            code: ERR_UNAVAILABLE.to_string(),
        }));
        return false;
    };

    let transcript: Vec<ExternalTranscriptItem> =
        serde_json::from_str(&payload.record.transcript_json).unwrap_or_default();
    streams.hybrid.user_stopped.remove(&payload.record.agent_id);
    streams
        .hybrid
        .undelivered_terminal_runs
        .remove(&payload.record.agent_id);
    let (done_tx, _) = watch::channel(true);
    let (interaction_paused_tx, _) = watch::channel(false);
    let turn_flush_tx = spawn_stream_forwarder(
        payload.pane,
        payload.parent_session.clone(),
        payload.record.agent_id.clone(),
        prepared.event_rx,
        app_sender,
    );
    let effective_model = prepared
        .model_config
        .as_ref()
        .and_then(|config| config.current.clone())
        .or_else(|| {
            prepared
                .model_applied
                .then(|| payload.record.model.clone())
                .flatten()
        });
    let available_models = prepared
        .model_config
        .as_ref()
        .map(|config| config.options.clone())
        .unwrap_or_default();
    let idle_seq = streams.hybrid.alloc_seq();
    let handle = ExternalRunHandle {
        parent_pane: payload.pane,
        parent_session: payload.parent_session.clone(),
        workspace: payload.workspace.clone(),
        agent_id: payload.record.agent_id.clone(),
        provider: payload.record.provider.clone(),
        acp_session_id: prepared.acp_session_id.clone(),
        title: payload.record.title.clone(),
        cwd: payload.record.cwd.clone(),
        model: effective_model.clone(),
        status: ExternalAgentStatus::Idle,
        started_at_ms: payload.record.created_at_ms,
        completed_at_ms: None,
        turn_id: 0,
        client: Arc::clone(&prepared.client),
        turn_flush_tx,
        done: done_tx,
        transcript,
        current_turn_text: String::new(),
        live_activity: None,
        last_report: payload.record.last_report.clone(),
        error_message: None,
        available_models,
        retry_count: 0,
        session_allowed_kinds: HashSet::new(),
        interrupted_by_user: false,
        waiting_interaction: None,
        interaction_paused: interaction_paused_tx,
        idle_since: Some(std::time::Instant::now()),
        idle_seq,
        pool_cwd: payload.pool_cwd,
        last_active_at_ms: payload
            .record
            .updated_at_ms
            .max(payload.record.created_at_ms),
        wait_result_delivered: true,
        queued_messages: std::collections::VecDeque::new(),
        pending_steers: std::collections::VecDeque::new(),
        active_tool_calls: HashSet::new(),
        pending_cancel_replacement: None,
    };

    if let Some(database) = persistence.database() {
        if let Err(err) = database.update_external_run_state(
            &payload.workspace,
            &payload.record.agent_id,
            "idle",
            None,
            None,
            None,
            None,
        ) {
            tracing::warn!(target: "lx::hybrid", agent_id = %payload.record.agent_id, error = %err, "failed to persist resumed external run");
        }
        if effective_model != payload.record.model
            && let Some(active_model) = effective_model.as_deref()
            && let Err(err) = database.update_external_run_model(
                &payload.workspace,
                &payload.record.agent_id,
                active_model,
            )
        {
            tracing::warn!(target: "lx::hybrid", agent_id = %payload.record.agent_id, error = %err, "failed to persist resumed external model");
        }
    }

    let view = handle.to_run_view();
    streams
        .hybrid
        .runs
        .insert(payload.record.agent_id.clone(), handle);

    let resumed_id = payload.record.agent_id.clone();
    super::stream::broadcast_external_run_update(
        state,
        payload.pane,
        &payload.parent_session,
        view,
    );
    super::stream::enforce_idle_cap(state, streams, persistence, Some(&resumed_id));

    let _ = payload.reply.send(Ok(HybridOutcome::Resumed {
        agent_id: payload.record.agent_id,
        provider: payload.record.provider,
        acp_session_id: prepared.acp_session_id,
        title: payload.record.title,
        cwd: payload.record.cwd,
        model: effective_model,
        status: ExternalAgentStatus::Idle.as_str().to_string(),
    }));
    true
}

fn shutdown_prepared_quietly(
    pool: super::pool::AcpClientPool,
    provider: String,
    pool_cwd: PathBuf,
    prepared: PreparedAcpClient,
) {
    let client = prepared.client;
    let sid = prepared.acp_session_id;
    tokio::spawn(async move {
        pool.release_session(&provider, &pool_cwd, client, Some(&sid))
            .await;
    });
}
