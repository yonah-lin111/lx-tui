//! OpenClaw Gateway 多主机连接池桥接：按激活策略启停与设备令牌持久化。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc;

use crate::app::state::{AppState, LxEntry, PaneView};
use crate::config::openclaw::{
    OpenClawDeviceIdentity, OpenClawGatewayProfile, OpenClawSettings, load_openclaw, save_openclaw,
};
use crate::openclaw::{
    GatewayOpenClawEvent, GatewayPolicy, OpenClawClient, OpenClawCommand, OpenClawConnStatus,
    OpenClawDisconnectReason, OpenClawEvent,
};

use crate::event::AppEvent;

mod dispatch;
mod summary;

pub use dispatch::is_openclaw_effect;
pub use summary::build_runtime_summary;
pub(crate) use summary::{apply_auto_detect, open_openclaw_settings_browser};

#[derive(Debug)]
struct ManagedGatewayClient {
    client: OpenClawClient,
    last_effective: OpenClawGatewayProfile,
    last_effective_enabled: bool,
    last_raw_enabled: bool,
}

#[derive(Debug)]
struct BridgeActivation {
    clients: HashMap<String, ManagedGatewayClient>,
    device_identity: Option<Arc<OpenClawDeviceIdentity>>,
    last_settings: OpenClawSettings,
    last_global_enabled: bool,
    last_active_gateways: HashSet<String>,
    first_sync: bool,
}

/// OpenClaw Gateway 多主机后台客户端桥接句柄。
#[derive(Debug, Clone)]
pub struct OpenClawBridge {
    inner: Arc<Mutex<BridgeActivation>>,
    event_tx: mpsc::UnboundedSender<AppEvent>,
}

/// 收集当前因 `Automation` 窗格打开而需激活的主机 ID：
/// 未打开任何 `Automation` 窗格时返回空集（配合 `background_connect = false` 实现零连接）；
/// 一旦存在任意 `Automation` 窗格，自动激活全部已启用主机以支持多主机 `/agent`、`/resume`、`/tasks`。
pub(crate) fn active_automation_gateways(state: &AppState) -> HashSet<String> {
    let mut active = HashSet::new();
    let mut has_automation = false;
    let default_gw = state.openclaw.default_gateway_id(&state.openclaw_config);
    for pane_id in state.all_pane_ids() {
        let Some(pane) = state.pane_anywhere(pane_id) else {
            continue;
        };
        if pane.view == PaneView::Lx && pane.lx.entry == LxEntry::Automation {
            has_automation = true;
            let gw = pane.lx.openclaw.selected_gateway.trim();
            if gw.is_empty() {
                active.insert(default_gw.clone());
            } else {
                active.insert(gw.to_string());
            }
            if let Some(pending) = pane
                .lx
                .openclaw
                .pending_load_gateway_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                active.insert(pending.to_string());
            }
        }
    }
    if has_automation {
        for profile in state.openclaw_config.effective_gateways() {
            if profile.enabled {
                active.insert(profile.id);
            }
        }
    }
    active
}

impl OpenClawBridge {
    fn spawn_gateway_client(
        gateway_id: String,
        profile: OpenClawGatewayProfile,
        identity: Option<Arc<OpenClawDeviceIdentity>>,
        inner: Arc<Mutex<BridgeActivation>>,
        event_tx: mpsc::UnboundedSender<AppEvent>,
    ) -> OpenClawClient {
        let (gw_tx, mut gw_rx) = mpsc::unbounded_channel::<GatewayOpenClawEvent>();
        let client = match identity {
            Some(id) => OpenClawClient::spawn_gateway(gateway_id.clone(), profile, id, gw_tx),
            None => {
                let fallback_settings = OpenClawSettings {
                    enabled: profile.enabled,
                    default_gateway: gateway_id.clone(),
                    gateways: vec![profile],
                    ..OpenClawSettings::default()
                }
                .normalize();
                let (raw_tx, mut raw_rx) = mpsc::unbounded_channel();
                let gw_tx_clone = gw_tx.clone();
                let gid = gateway_id.clone();
                tokio::spawn(async move {
                    while let Some(ev) = raw_rx.recv().await {
                        if gw_tx_clone
                            .send(GatewayOpenClawEvent {
                                gateway_id: gid.clone(),
                                event: ev,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                });
                OpenClawClient::spawn(fallback_settings, raw_tx)
            }
        };

        tokio::spawn(async move {
            while let Some(ev) = gw_rx.recv().await {
                if let OpenClawEvent::DeviceTokenIssued { ref device_token } = ev.event {
                    sync_cached_device_token(&inner, &ev.gateway_id, device_token);
                }
                if event_tx.send(AppEvent::OpenClaw(ev)).is_err() {
                    break;
                }
            }
        });
        client
    }

    /// 携带当前工作区/单窗口激活主机集合启动多主机连接池桥接。
    pub fn spawn_with_activation(
        initial: OpenClawSettings,
        active_gateways: HashSet<String>,
        event_tx: mpsc::UnboundedSender<AppEvent>,
    ) -> Self {
        let device_identity = crate::openclaw::client::default_runtime_device_identity()
            .or_else(|| OpenClawDeviceIdentity::generate().ok().map(Arc::new));
        let mut bridge = Self {
            inner: Arc::new(Mutex::new(BridgeActivation {
                clients: HashMap::new(),
                device_identity,
                last_settings: initial.clone(),
                last_global_enabled: initial.enabled,
                last_active_gateways: active_gateways.clone(),
                first_sync: true,
            })),
            event_tx,
        };
        bridge.sync_activation(&initial, &active_gateways);
        bridge
    }

    /// 返回本机持久化 Ed25519 设备身份指纹（`device_id`）。
    pub fn device_id(&self) -> Option<String> {
        let inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        inner
            .device_identity
            .as_ref()
            .map(|id| id.device_id.clone())
    }

    /// 按 `config.enabled && profile.enabled && (background_connect || active_gateways.contains(&profile.id))`
    /// 对多主机连接池执行增量对账；未变化的主机为 O(1) 空操作。
    pub fn sync_activation(
        &mut self,
        settings: &OpenClawSettings,
        active_gateways: &HashSet<String>,
    ) {
        self.apply_activation(settings, active_gateways);
    }

    /// 热更新 OpenClaw 多主机配置并按当前激活策略决定重连、新建或停机释放。
    pub fn reconfigure(&self, settings: OpenClawSettings) {
        let active_gateways = {
            let inner = match self.inner.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            inner.last_active_gateways.clone()
        };
        self.apply_activation(&settings, &active_gateways);
    }

    fn apply_activation(&self, settings: &OpenClawSettings, active_gateways: &HashSet<String>) {
        let profiles = settings.effective_gateways();
        let mut inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let first_sync = inner.first_sync;
        inner.first_sync = false;
        let prev_global_enabled = inner.last_global_enabled;
        let prev_profiles = inner.last_settings.effective_gateways();
        inner.last_settings = settings.clone();
        inner.last_global_enabled = settings.enabled;
        inner.last_active_gateways = active_gateways.clone();

        // 1. 移除配置中已删除的主机客户端。
        let configured_ids: HashSet<&str> = profiles.iter().map(|p| p.id.as_str()).collect();
        let removed_ids: Vec<String> = inner
            .clients
            .keys()
            .filter(|id| !configured_ids.contains(id.as_str()))
            .cloned()
            .collect();
        for id in removed_ids {
            if let Some(managed) = inner.clients.remove(&id) {
                managed.client.send(OpenClawCommand::Shutdown);
            }
        }

        // 2. 逐台对账启用/激活状态。
        let identity = inner.device_identity.clone();
        for profile in profiles {
            let raw_enabled = settings.enabled && profile.enabled;
            let should_connect = raw_enabled
                && (settings.background_connect || active_gateways.contains(&profile.id));
            let effective_profile = OpenClawGatewayProfile {
                enabled: should_connect,
                ..profile.clone()
            };
            let effective_settings = OpenClawSettings {
                enabled: should_connect,
                default_gateway: profile.id.clone(),
                gateways: vec![effective_profile.clone()],
                ..settings.clone()
            };
            let prev_raw_enabled = prev_global_enabled
                && prev_profiles
                    .iter()
                    .find(|p| p.id == profile.id)
                    .is_some_and(|p| p.enabled);
            let raw_enabled_changed = !first_sync && prev_raw_enabled != raw_enabled;

            if let Some(managed) = inner.clients.get_mut(&profile.id) {
                if managed.last_effective == effective_profile
                    && managed.last_effective_enabled == should_connect
                {
                    managed.last_raw_enabled = raw_enabled;
                    continue;
                }
                managed.last_effective = effective_profile;
                managed.last_effective_enabled = should_connect;
                managed.last_raw_enabled = raw_enabled;
                managed
                    .client
                    .send(OpenClawCommand::Reconfigure(effective_settings));
            } else if should_connect {
                let client = Self::spawn_gateway_client(
                    profile.id.clone(),
                    effective_profile.clone(),
                    identity.clone(),
                    Arc::clone(&self.inner),
                    self.event_tx.clone(),
                );
                inner.clients.insert(
                    profile.id.clone(),
                    ManagedGatewayClient {
                        client,
                        last_effective: effective_profile,
                        last_effective_enabled: true,
                        last_raw_enabled: raw_enabled,
                    },
                );
            } else if !raw_enabled && (first_sync || raw_enabled_changed) {
                let _ = self.event_tx.send(AppEvent::OpenClaw(GatewayOpenClawEvent {
                    gateway_id: profile.id.clone(),
                    event: OpenClawEvent::ConnectionChanged {
                        status: OpenClawConnStatus::Disconnected(
                            OpenClawDisconnectReason::Disabled,
                        ),
                        server_version: None,
                        policy: GatewayPolicy::default(),
                    },
                }));
            }
        }
    }

    fn client_for(&self, gateway_id: &str) -> Option<OpenClawClient> {
        let inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        inner
            .clients
            .get(gateway_id)
            .map(|managed| managed.client.clone())
    }

    fn send_command(&self, gateway_id: &str, command: OpenClawCommand) -> bool {
        let Some(client) = self.client_for(gateway_id) else {
            return false;
        };
        client.send(command)
    }

    #[cfg(test)]
    pub(crate) fn is_client_spawned(&self) -> bool {
        let inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        !inner.clients.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn is_client_spawned_for(&self, gateway_id: &str) -> bool {
        let inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        inner.clients.contains_key(gateway_id)
    }

    #[cfg(test)]
    pub(crate) fn is_effective_enabled(&self) -> bool {
        let inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        inner.clients.values().any(|m| m.last_effective_enabled)
    }

    #[cfg(test)]
    pub(crate) fn is_effective_enabled_for(&self, gateway_id: &str) -> bool {
        let inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        inner
            .clients
            .get(gateway_id)
            .is_some_and(|m| m.last_effective_enabled)
    }

    /// 停止全部后台 Gateway WS 客户端，返回关闭的客户端数量。
    pub fn shutdown(&self) -> usize {
        let clients: Vec<OpenClawClient> = {
            let inner = match self.inner.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            inner
                .clients
                .values()
                .map(|managed| managed.client.clone())
                .collect()
        };
        let count = clients.len();
        for client in clients {
            client.send(OpenClawCommand::Shutdown);
        }
        count
    }
}

fn sync_cached_device_token(
    inner: &Arc<Mutex<BridgeActivation>>,
    gateway_id: &str,
    device_token: &str,
) {
    let mut guard = match inner.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(managed) = guard.clients.get_mut(gateway_id) {
        managed.last_effective.device_token = device_token.to_string();
    }
    if let Some(gw) = guard.last_settings.gateway_mut(gateway_id) {
        gw.device_token = device_token.to_string();
    }
}

fn persist_device_token_to_disk(gateway_id: &str, device_token: &str) {
    #[cfg(test)]
    if crate::platform::test_home_override().is_none() {
        return;
    }
    let _guard = crate::config::openclaw::openclaw_config_io_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let trimmed = device_token.trim();
    let Ok(loaded) = load_openclaw() else {
        tracing::warn!(
            gateway_id,
            "failed to load openclaw.json before persisting device_token"
        );
        return;
    };
    let mut next = loaded.normalize();
    let Some(profile) = next.gateway_mut(gateway_id) else {
        return;
    };
    if profile.device_token == trimmed {
        return;
    }
    // 空令牌表示远端已判定旧 `device_token` 失效：同步清空磁盘，避免每次重连重复撞墙。
    profile.device_token = trimmed.to_string();
    if let Err(error) = save_openclaw(&next) {
        tracing::warn!(%error, gateway_id, "persisting openclaw device_token failed");
    }
}

#[cfg(test)]
mod tests;
