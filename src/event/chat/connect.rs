//! `/connect` 异步编排：`connect.json` 写入、OAuth 授权流与运行时模型快照刷新。

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::mpsc;

use crate::app::effects::Effect;
use crate::app::state::AppState;
use crate::app::update;
use crate::config::ai;
use crate::config::ai::connect::{
    self, ConnectSettings, ConnectedPresetRecord, OAuthCredential, connect_path_for_ai_path,
    load_connect, load_connect_or_default, save_connect,
};
use crate::config::ai::oauth::{OAuthStarted, OAuthTaskHandle, start_oauth_flow};
use crate::config::ai::presets::{find_preset, resolve_preset_base_url};
use crate::event::AppEvent;
use crate::tiling::PaneId;

/// `/connect` 后台任务回投事件。
#[derive(Debug)]
pub enum ConnectEvent {
    Connected {
        pane: PaneId,
        provider_id: String,
        connect: Box<ConnectSettings>,
        settings: Box<ai::AiSettings>,
    },
    Disconnected {
        pane: PaneId,
        provider_id: String,
        connect: Box<ConnectSettings>,
        settings: Box<ai::AiSettings>,
    },
    Failed {
        pane: PaneId,
        error: String,
    },
    OAuthPrompt {
        pane: PaneId,
        provider_id: String,
        method_id: String,
        started: OAuthStarted,
    },
    OAuthFailed {
        pane: PaneId,
        provider_id: String,
        attempt_id: String,
        error: String,
    },
    /// 云端目录与已连接供应商模型刷新完成；`pane` 为 None 时是启动静默同步。
    ModelsRefreshed {
        pane: Option<PaneId>,
        count: usize,
        settings: Box<ai::AiSettings>,
        connect: ConnectSettings,
    },
    /// 模型刷新失败；`pane` 为 None 时只记录日志。
    ModelsRefreshFailed {
        pane: Option<PaneId>,
        error: String,
    },
}

/// 进行中的 OAuth 尝试：事件循环与后台任务共享的取消/授权码句柄。
#[derive(Clone, Default)]
pub struct ConnectTasks {
    oauth: Arc<Mutex<HashMap<String, OAuthTaskHandle>>>,
    /// 目录刷新互斥锁：后台定期刷新 `try_lock_owned` 跳过重叠，手动刷新 `lock_owned().await` 严格串行排队。
    catalog_refresh_lock: Arc<tokio::sync::Mutex<()>>,
}

impl ConnectTasks {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, OAuthTaskHandle>> {
        match self.oauth.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

fn is_connect_effect(effect: &Effect) -> bool {
    matches!(
        effect,
        Effect::SavePresetConnection { .. }
            | Effect::DisconnectPreset { .. }
            | Effect::StartPresetOAuth { .. }
            | Effect::CancelPresetOAuth { .. }
            | Effect::SubmitPresetOAuthCode { .. }
            | Effect::RefreshModelsCatalog { .. }
            | Effect::OpenBrowser { .. }
    )
}

/// 取走并执行 `/connect` 效应；返回是否处理了任何效应。
pub fn apply_effects(
    state: &mut AppState,
    tasks: &ConnectTasks,
    sender: &mpsc::UnboundedSender<AppEvent>,
) -> bool {
    let effects: Vec<Effect> = state
        .effects
        .iter()
        .filter(|effect| is_connect_effect(effect))
        .cloned()
        .collect();
    if effects.is_empty() {
        return false;
    }
    state.effects.retain(|effect| !is_connect_effect(effect));
    for effect in effects {
        match effect {
            Effect::SavePresetConnection {
                pane,
                provider_id,
                api_key,
                oauth,
                form_answers,
            } => {
                let sender = sender.clone();
                tokio::spawn(async move {
                    let event =
                        match save_preset_connection(&provider_id, api_key, oauth, form_answers)
                            .await
                        {
                            Ok((connect, settings)) => ConnectEvent::Connected {
                                pane,
                                provider_id,
                                connect: Box::new(connect),
                                settings: Box::new(settings),
                            },
                            Err(error) => ConnectEvent::Failed { pane, error },
                        };
                    let _ = sender.send(AppEvent::Connect(event));
                });
            }
            Effect::DisconnectPreset { pane, provider_id } => {
                let sender = sender.clone();
                tokio::task::spawn_blocking(move || {
                    let event = match disconnect_preset(&provider_id) {
                        Ok((connect, settings)) => ConnectEvent::Disconnected {
                            pane,
                            provider_id,
                            connect: Box::new(connect),
                            settings: Box::new(settings),
                        },
                        Err(error) => ConnectEvent::Failed { pane, error },
                    };
                    let _ = sender.send(AppEvent::Connect(event));
                });
            }
            Effect::StartPresetOAuth {
                pane,
                provider_id,
                method_id,
                form_answers,
            } => {
                start_oauth_task(tasks, sender, pane, provider_id, method_id, form_answers);
            }
            Effect::CancelPresetOAuth { attempt_id } => {
                if let Some(handle) = tasks.lock().remove(&attempt_id) {
                    handle.cancel();
                }
            }
            Effect::RefreshModelsCatalog { pane, provider_id } => {
                // 后台定期刷新与手动刷新严格串行防文件读写竞态：
                // 后台静默刷新（pane == None）在已有刷新进行中时直接跳过；
                // 手动刷新（pane.is_some()）在异步任务内等待在途刷新释放锁后再执行。
                let pre_locked = if pane.is_none() {
                    match Arc::clone(&tasks.catalog_refresh_lock).try_lock_owned() {
                        Ok(guard) => Some(guard),
                        Err(_) => continue,
                    }
                } else {
                    None
                };
                let refresh_lock = Arc::clone(&tasks.catalog_refresh_lock);
                let sender = sender.clone();
                tokio::spawn(async move {
                    let _guard = match pre_locked {
                        Some(guard) => guard,
                        None => refresh_lock.lock_owned().await,
                    };
                    match refresh_models(provider_id.as_deref()).await {
                        Ok((count, changed, settings, connect)) => {
                            if pane.is_none() && !changed {
                                tracing::debug!(
                                    count,
                                    "background model catalog refresh unchanged"
                                );
                                return;
                            }
                            let _ = sender.send(AppEvent::Connect(ConnectEvent::ModelsRefreshed {
                                pane,
                                count,
                                settings: Box::new(settings),
                                connect,
                            }));
                        }
                        Err(error) => {
                            let _ =
                                sender.send(AppEvent::Connect(ConnectEvent::ModelsRefreshFailed {
                                    pane,
                                    error,
                                }));
                        }
                    }
                });
            }
            Effect::SubmitPresetOAuthCode { attempt_id, code } => {
                let error = tasks
                    .lock()
                    .get(&attempt_id)
                    .and_then(|handle| handle.submit_code(code).err());
                if let Some(error) = error {
                    tracing::warn!(%error, "OAuth code submission failed");
                }
            }
            Effect::OpenBrowser { url } => {
                tokio::task::spawn_blocking(move || {
                    if let Err(error) = crate::platform::open_browser(&url) {
                        tracing::warn!(%error, "opening the OAuth authorization page failed");
                    }
                });
            }
            _ => {}
        }
    }
    true
}

/// 回投事件分派给状态层。
pub fn handle_event(state: &mut AppState, event: ConnectEvent) -> bool {
    match event {
        ConnectEvent::Connected {
            pane,
            provider_id,
            connect,
            settings,
        } => update::on_preset_connected(state, pane, &provider_id, *connect, *settings),
        ConnectEvent::Disconnected {
            pane,
            provider_id,
            connect,
            settings,
        } => update::on_preset_disconnected(state, pane, &provider_id, *connect, *settings),
        ConnectEvent::Failed { pane, error } => update::on_connect_failed(state, pane, &error),
        ConnectEvent::OAuthPrompt {
            pane,
            provider_id,
            method_id,
            started,
        } => update::on_preset_oauth_prompt(state, pane, &provider_id, &method_id, started),
        ConnectEvent::OAuthFailed {
            pane,
            provider_id,
            attempt_id,
            error,
        } => update::on_preset_oauth_failed(state, pane, &provider_id, &attempt_id, &error),
        ConnectEvent::ModelsRefreshed {
            pane,
            count,
            settings,
            connect,
        } => update::on_models_refreshed(state, pane, count, *settings, connect),
        ConnectEvent::ModelsRefreshFailed { pane, error } => {
            update::on_models_refresh_failed(state, pane, &error)
        }
    }
}

fn start_oauth_task(
    tasks: &ConnectTasks,
    sender: &mpsc::UnboundedSender<AppEvent>,
    pane: PaneId,
    provider_id: String,
    method_id: String,
    form_answers: BTreeMap<String, String>,
) {
    let tasks = tasks.clone();
    let sender = sender.clone();
    tokio::spawn(async move {
        let (started, mut handle) =
            match start_oauth_flow(&provider_id, &method_id, &form_answers).await {
                Ok(started) => started,
                Err(error) => {
                    let _ = sender.send(AppEvent::Connect(ConnectEvent::OAuthFailed {
                        pane,
                        provider_id,
                        attempt_id: String::new(),
                        error,
                    }));
                    return;
                }
            };
        let attempt_id = started.attempt_id.clone();
        let Some(result) = handle.take_result() else {
            let _ = sender.send(AppEvent::Connect(ConnectEvent::OAuthFailed {
                pane,
                provider_id,
                attempt_id,
                error: "OAuth flow did not provide a result channel".to_string(),
            }));
            return;
        };
        tasks.lock().insert(attempt_id.clone(), handle);
        let _ = sender.send(AppEvent::Connect(ConnectEvent::OAuthPrompt {
            pane,
            provider_id: provider_id.clone(),
            method_id,
            started,
        }));
        let outcome = match result.await {
            Ok(outcome) => outcome,
            Err(_) => Err("OAuth flow ended without a result".to_string()),
        };
        tasks.lock().remove(&attempt_id);
        match outcome {
            Ok(credential) => {
                let event = match save_preset_connection(
                    &provider_id,
                    None,
                    Some(credential),
                    form_answers,
                )
                .await
                {
                    Ok((connect, settings)) => ConnectEvent::Connected {
                        pane,
                        provider_id,
                        connect: Box::new(connect),
                        settings: Box::new(settings),
                    },
                    Err(error) => ConnectEvent::Failed { pane, error },
                };
                let _ = sender.send(AppEvent::Connect(event));
            }
            Err(error) => {
                let _ = sender.send(AppEvent::Connect(ConnectEvent::OAuthFailed {
                    pane,
                    provider_id,
                    attempt_id,
                    error,
                }));
            }
        }
    });
}

async fn save_preset_connection(
    provider_id: &str,
    api_key: Option<String>,
    oauth: Option<OAuthCredential>,
    form_answers: BTreeMap<String, String>,
) -> Result<(ConnectSettings, ai::AiSettings), String> {
    let ai_path = ai::ai_config_path().map_err(|error| error.to_string())?;
    let connect_path = connect_path_for_ai_path(&ai_path);
    let mut settings = load_connect(&connect_path)
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    let mut record = settings
        .providers
        .remove(provider_id)
        .unwrap_or_else(|| ConnectedPresetRecord::new(provider_id));
    record.enabled = true;
    record.form_answers = form_answers;
    if let Some(api_key) = api_key {
        let trimmed = api_key.trim();
        if trimmed.is_empty() {
            return Err("API key cannot be empty".to_string());
        }
        let spec = find_preset(provider_id)
            .ok_or_else(|| format!("unknown preset provider '{provider_id}'"))?;
        let base_url =
            resolve_preset_base_url(spec, &record.form_answers, record.base_url.as_deref());
        if base_url.contains("${") {
            return Err(format!(
                "Provider '{}': base URL is not configured",
                spec.name
            ));
        }
        ai::validate_base_url(&base_url).map_err(|error| error.to_string())?;
        record.api_key = Some(trimmed.to_string());
        record.oauth = None;
    }
    if let Some(oauth) = oauth {
        record.oauth = Some(oauth);
        record.api_key = None;
    }
    settings.providers.insert(provider_id.to_string(), record);
    save_connect(&connect_path, &settings).map_err(|error| error.to_string())?;
    let runtime = connect::load_runtime_ai_or_empty(&ai_path).map_err(|error| error.to_string())?;
    Ok((settings, runtime))
}

/// 发起聊天请求前刷新 OAuth 凭证；无刷新时沿用发送时冻结的 Key。
///
/// 长时运行后 access token 可能已过期，发送时冻结的 `FrozenModel.api_key` 会过期导致
/// 401；调用方在真正发起 HTTP 请求前用返回值覆盖本次请求的 key。
pub(crate) async fn chat_api_key(provider_id: &str, frozen: String) -> String {
    let Some(ai_path) = ai::ai_config_path().ok() else {
        return frozen;
    };
    if !crate::config::ai::oauth::ensure_connect_oauth_fresh(&ai_path).await {
        return frozen;
    }
    connect::load_runtime_ai(&ai_path)
        .ok()
        .flatten()
        .and_then(|settings| settings.providers.get(provider_id)?.options.api_key.clone())
        .filter(|key| !key.is_empty())
        .unwrap_or(frozen)
}

/// 后台刷新云端目录与已连接供应商模型，并重新加载运行时快照。
async fn refresh_models(
    provider_id: Option<&str>,
) -> Result<(usize, bool, ai::AiSettings, ConnectSettings), String> {
    let ai_path = ai::ai_config_path().map_err(|error| error.to_string())?;
    // Token 必须在校验 `/models` 之前刷新：否则过期 OAuth 会让单 provider 探测直接 401，
    // 即使刷新成功也不会重试本次请求。
    crate::config::ai::oauth::ensure_connect_oauth_fresh(&ai_path).await;
    let (count, changed) =
        crate::config::ai::catalog_refresh::refresh_connected_provider_models_with_status(
            &ai_path,
            provider_id,
        )
        .await?;
    let connect_path = connect_path_for_ai_path(&ai_path);
    let connect_settings =
        load_connect_or_default(&connect_path).map_err(|error| error.to_string())?;
    let runtime = connect::load_runtime_ai_or_empty(&ai_path).map_err(|error| error.to_string())?;
    Ok((count, changed, runtime, connect_settings))
}

fn disconnect_preset(provider_id: &str) -> Result<(ConnectSettings, ai::AiSettings), String> {
    let ai_path = ai::ai_config_path().map_err(|error| error.to_string())?;
    crate::config::ai::disconnect_preset_on_disk(&ai_path, provider_id)
        .map_err(|error| error.to_string())?;
    let connect_path = connect_path_for_ai_path(&ai_path);
    let settings = load_connect(&connect_path)
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    let runtime = connect::load_runtime_ai_or_empty(&ai_path).map_err(|error| error.to_string())?;
    Ok((settings, runtime))
}

/// 启动加载模型配置快照：`ai.json` + `connect.json` 合并后的运行时视图。
pub(crate) async fn load_models_snapshot(state: &mut AppState) {
    let path = match ai::ai_config_path() {
        Ok(path) => path,
        Err(error) => {
            tracing::warn!(%error, "ai config path unavailable");
            return;
        }
    };
    crate::config::ai::oauth::ensure_connect_oauth_fresh(&path).await;
    let connect_path = connect_path_for_ai_path(&path);
    match connect::load_connect_or_default(&connect_path) {
        Ok(settings) => state.connect = settings,
        Err(error) => tracing::warn!(%error, "connect config load failed"),
    }
    match connect::load_runtime_ai(&path) {
        Ok(Some(settings)) => state.models.settings = settings,
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "ai config load failed"),
    }
    update::refresh_all_lx_status(state);
}
