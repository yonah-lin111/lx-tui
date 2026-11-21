//! OpenClaw 多主机全局运行时状态（逐主机连接诊断、目录快照与任务/定时列表）。

use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

use crate::config::openclaw::{LOCAL_GATEWAY_ID, OpenClawGatewayProfile, OpenClawSettings};
use crate::openclaw::{
    GatewayPolicy, OpenClawAgentInfo, OpenClawConnStatus, OpenClawCronJob, OpenClawCronRunRow,
    OpenClawDisconnectReason, OpenClawMcpServerInfo, OpenClawModelInfo, OpenClawSessionRow,
    OpenClawSkillInfo, OpenClawTaskRow,
};

use super::lx::OpenClawTaskScope;

const NOT_CONFIGURED_STATUS: OpenClawConnStatus =
    OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::NotConfigured);

/// 单台 OpenClaw Gateway 的实时运行态快照。
#[derive(Debug, Clone)]
pub struct OpenClawGatewayRuntime {
    pub status: OpenClawConnStatus,
    pub server_version: Option<String>,
    pub policy: GatewayPolicy,
    pub agents: Vec<OpenClawAgentInfo>,
    pub models: Vec<OpenClawModelInfo>,
    pub skills_by_agent: HashMap<String, Vec<OpenClawSkillInfo>>,
    pub config_mcp_servers: Vec<OpenClawMcpServerInfo>,
    pub catalog_mcp_by_agent: HashMap<String, Vec<OpenClawMcpServerInfo>>,
    pub sessions: Vec<OpenClawSessionRow>,
    pub tasks: Vec<OpenClawTaskRow>,
    pub cron_jobs: Vec<OpenClawCronJob>,
    pub cron_runs: HashMap<String, Vec<OpenClawCronRunRow>>,
    pub unread_sessions: HashMap<String, usize>,
    pub device_id: Option<String>,
}

impl Default for OpenClawGatewayRuntime {
    fn default() -> Self {
        Self {
            status: NOT_CONFIGURED_STATUS,
            server_version: None,
            policy: GatewayPolicy::default(),
            agents: Vec::new(),
            models: Vec::new(),
            skills_by_agent: HashMap::new(),
            config_mcp_servers: Vec::new(),
            catalog_mcp_by_agent: HashMap::new(),
            sessions: Vec::new(),
            tasks: Vec::new(),
            cron_jobs: Vec::new(),
            cron_runs: HashMap::new(),
            unread_sessions: HashMap::new(),
            device_id: None,
        }
    }
}

impl OpenClawGatewayRuntime {
    /// Gateway WS 是否处于已握手就绪状态。
    pub fn is_connected(&self) -> bool {
        matches!(self.status, OpenClawConnStatus::Connected)
    }

    /// 解析该主机的默认 Agent ID：显式指定 > Gateway `is_default` > 列表首项 > `"main"`。
    pub fn default_agent_id(&self, configured_default: &str) -> String {
        let configured = configured_default.trim();
        if !configured.is_empty() {
            return configured.to_string();
        }
        if let Some(agent) = self.agents.iter().find(|agent| agent.is_default) {
            return agent.id.clone();
        }
        if let Some(agent) = self.agents.first() {
            return agent.id.clone();
        }
        "main".to_string()
    }

    /// 该主机当前活跃后台任务数 + 活跃会话运行数。
    pub fn running_count(&self) -> usize {
        let active_tasks = self
            .tasks
            .iter()
            .filter(|task| is_active_task_status(&task.status))
            .count();
        let active_sessions = self
            .sessions
            .iter()
            .filter(|session| session.has_active_run)
            .count();
        active_tasks.saturating_add(active_sessions)
    }

    /// 该主机距离最近一次已启用 Cron 任务的下一次触发时间戳（UTC 毫秒）。
    pub fn next_cron_at_ms(&self, now_ms: i64) -> Option<i64> {
        self.cron_jobs
            .iter()
            .filter(|job| job.enabled)
            .filter_map(|job| job.next_run_at_ms)
            .filter(|&ts| ts >= now_ms)
            .min()
    }

    /// 取指定 Agent 缓存的 OpenClaw Skills 列表；未单独缓存时回退全局 `""` 键。
    pub fn skills_for_agent(&self, agent_id: &str) -> &[OpenClawSkillInfo] {
        if let Some(skills) = self.skills_by_agent.get(agent_id) {
            return skills.as_slice();
        }
        if let Some(skills) = self.skills_by_agent.get("") {
            return skills.as_slice();
        }
        &[]
    }

    /// 合并全局配置 MCP 与指定 Agent 的运行时工具目录 MCP，按名称大小写不敏感去重并排序。
    pub fn mcp_servers_for_agent(&self, agent_id: &str) -> Vec<OpenClawMcpServerInfo> {
        let mut merged: HashMap<String, OpenClawMcpServerInfo> = HashMap::new();
        for server in &self.config_mcp_servers {
            let key = server.name.trim().to_ascii_lowercase();
            if key.is_empty() {
                continue;
            }
            merged.insert(key, server.clone());
        }
        let catalog = self
            .catalog_mcp_by_agent
            .get(agent_id)
            .or_else(|| self.catalog_mcp_by_agent.get(""));
        if let Some(servers) = catalog {
            for server in servers {
                let key = server.name.trim().to_ascii_lowercase();
                if key.is_empty() {
                    continue;
                }
                match merged.get_mut(&key) {
                    Some(existing) => {
                        let cat_detail = server.detail.trim();
                        let existing_detail = existing.detail.trim();
                        let cat_is_richer = !cat_detail.is_empty()
                            && cat_detail != "MCP server"
                            && (existing_detail.is_empty()
                                || existing_detail == "MCP server"
                                || cat_detail != existing_detail);
                        if cat_is_richer {
                            existing.detail = server.detail.clone();
                        }
                        if existing.transport.is_none() && server.transport.is_some() {
                            existing.transport = server.transport.clone();
                        }
                    }
                    None => {
                        merged.insert(key, server.clone());
                    }
                }
            }
        }
        let mut out: Vec<OpenClawMcpServerInfo> = merged.into_values().collect();
        out.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.name.cmp(&b.name))
        });
        out
    }

    /// 连接断开/禁用时清空目录瞬态，避免展示过期的 Agents/Tasks/Cron。
    pub fn clear_catalog_snapshots(&mut self) {
        self.server_version = None;
        self.agents.clear();
        self.models.clear();
        self.skills_by_agent.clear();
        self.config_mcp_servers.clear();
        self.catalog_mcp_by_agent.clear();
        self.sessions.clear();
        self.tasks.clear();
        self.cron_jobs.clear();
        self.cron_runs.clear();
        self.unread_sessions.clear();
    }
}

/// 全窗口共享的多主机 OpenClaw 运行态注册表（由后台 WS 连接池驱动更新，UI 只读）。
#[derive(Debug, Clone)]
pub struct OpenClawRuntimeState {
    pub gateways: BTreeMap<String, OpenClawGatewayRuntime>,
    pub device_id: Option<String>,
    pub used_auto_detect: bool,
    pub next_alert_id: u64,
}

impl Default for OpenClawRuntimeState {
    fn default() -> Self {
        Self {
            gateways: BTreeMap::new(),
            device_id: None,
            used_auto_detect: false,
            next_alert_id: 1,
        }
    }
}

impl OpenClawRuntimeState {
    /// 读取指定主机的只读运行态快照。
    pub fn gateway(&self, id: &str) -> Option<&OpenClawGatewayRuntime> {
        self.gateways.get(id)
    }

    /// 读取指定主机的可变运行态快照。
    pub fn gateway_mut(&mut self, id: &str) -> Option<&mut OpenClawGatewayRuntime> {
        self.gateways.get_mut(id)
    }

    /// 获取或初始化指定主机的运行态快照。
    pub fn ensure_gateway(&mut self, id: &str) -> &mut OpenClawGatewayRuntime {
        let key = if id.trim().is_empty() {
            LOCAL_GATEWAY_ID.to_string()
        } else {
            id.to_string()
        };
        let device_id = self.device_id.clone();
        self.gateways
            .entry(key)
            .or_insert_with(|| OpenClawGatewayRuntime {
                device_id,
                ..OpenClawGatewayRuntime::default()
            })
    }

    /// 移除指定主机的运行态快照。
    pub fn remove_gateway(&mut self, id: &str) -> Option<OpenClawGatewayRuntime> {
        self.gateways.remove(id)
    }

    /// 根据最新配置清理已删除主机，并将已禁用主机标记为 `Disabled`。
    pub fn prune_unconfigured_gateways(&mut self, config: &OpenClawSettings) {
        let profiles = config.effective_gateways();
        self.gateways
            .retain(|id, _| profiles.iter().any(|p| p.id == *id));
        for profile in profiles {
            if (!config.enabled || !profile.enabled)
                && let Some(gw) = self.gateways.get_mut(&profile.id)
            {
                gw.status = OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::Disabled);
                gw.clear_catalog_snapshots();
            }
        }
    }

    /// 查询指定主机的连接状态（未注册时回退 `NotConfigured`）。
    pub fn status_for(&self, gateway_id: &str) -> &OpenClawConnStatus {
        self.gateway(gateway_id)
            .map_or(&NOT_CONFIGURED_STATUS, |gw| &gw.status)
    }

    /// 指定主机是否处于已连接状态。
    pub fn is_connected_for(&self, gateway_id: &str) -> bool {
        self.gateway(gateway_id)
            .is_some_and(OpenClawGatewayRuntime::is_connected)
    }

    /// 任一已配置主机是否处于已连接状态。
    pub fn any_connected(&self) -> bool {
        self.gateways
            .values()
            .any(OpenClawGatewayRuntime::is_connected)
    }

    /// 是否存在任一已连接主机。
    pub fn is_connected(&self) -> bool {
        self.any_connected()
    }

    /// 解析默认主机 ID。
    pub fn default_gateway_id(&self, config: &OpenClawSettings) -> String {
        let profiles = config.effective_gateways();
        let candidate = config.default_gateway.trim();
        if !candidate.is_empty() && profiles.iter().any(|p| p.id == candidate) {
            return candidate.to_string();
        }
        profiles
            .first()
            .map(|p| p.id.clone())
            .unwrap_or_else(|| LOCAL_GATEWAY_ID.to_string())
    }

    /// 查询主机可读展示名（配置未找到时回退 `gateway_id`）。
    pub fn gateway_name_for(&self, gateway_id: &str, config: &OpenClawSettings) -> String {
        config
            .effective_gateways()
            .into_iter()
            .find(|g| g.id == gateway_id)
            .map(|g| g.name)
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| {
                if gateway_id == LOCAL_GATEWAY_ID {
                    "Local".to_string()
                } else {
                    gateway_id.to_string()
                }
            })
    }

    /// 解析指定主机的默认 Agent ID。
    pub fn default_agent_id_for(&self, gateway_id: &str, config: &OpenClawSettings) -> String {
        let profiles = config.effective_gateways();
        let configured = profiles
            .iter()
            .find(|g| g.id == gateway_id)
            .map(|g| g.default_agent.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                (gateway_id == config.default_gateway && !config.default_agent.trim().is_empty())
                    .then(|| config.default_agent.trim().to_string())
            })
            .unwrap_or_default();
        if !configured.is_empty() {
            return configured;
        }
        if let Some(gw) = self.gateway(gateway_id) {
            return gw.default_agent_id(&configured);
        }
        "main".to_string()
    }

    /// 解析默认主机的默认 Agent ID。
    pub fn default_agent_id(&self, config: &OpenClawSettings) -> String {
        let gw = self.default_gateway_id(config);
        self.default_agent_id_for(&gw, config)
    }

    /// 跨全部已连接主机的活跃后台任务数 + 活跃会话运行数。
    pub fn total_running_count(&self) -> usize {
        self.gateways
            .values()
            .filter(|gw| gw.is_connected())
            .map(OpenClawGatewayRuntime::running_count)
            .sum()
    }

    /// 跨全部已连接主机的最近一次已启用 Cron 触发时间戳（UTC 毫秒）。
    pub fn next_cron_at_ms_across_all(&self, now_ms: i64) -> Option<i64> {
        self.gateways
            .values()
            .filter(|gw| gw.is_connected())
            .filter_map(|gw| gw.next_cron_at_ms(now_ms))
            .min()
    }

    /// 获取指定主机的附件/负载策略（缺失时返回默认策略）。
    pub fn policy_for(&self, gateway_id: &str) -> GatewayPolicy {
        self.gateway(gateway_id)
            .map(|gw| gw.policy.clone())
            .unwrap_or_default()
    }

    /// 获取指定主机与 Agent 的技能列表。
    pub fn skills_for_agent(&self, gateway_id: &str, agent_id: &str) -> &[OpenClawSkillInfo] {
        self.gateway(gateway_id)
            .map_or(&[], |gw| gw.skills_for_agent(agent_id))
    }

    /// 获取指定主机与 Agent 的合并 MCP 服务目录。
    pub fn mcp_servers_for_agent(
        &self,
        gateway_id: &str,
        agent_id: &str,
    ) -> Vec<OpenClawMcpServerInfo> {
        self.gateway(gateway_id)
            .map_or_else(Vec::new, |gw| gw.mcp_servers_for_agent(agent_id))
    }

    /// 返回按「本机优先，其次配置顺序，最后其余运行时主机」排序的主机 ID 列表。
    pub fn ordered_gateway_ids(&self, config: &OpenClawSettings) -> Vec<String> {
        let mut ordered = Vec::new();
        let profiles = config.effective_gateways();
        for profile in profiles
            .iter()
            .filter(|p| p.id == LOCAL_GATEWAY_ID || p.is_loopback())
        {
            if self.gateways.contains_key(&profile.id) && !ordered.contains(&profile.id) {
                ordered.push(profile.id.clone());
            }
        }
        for profile in &profiles {
            if self.gateways.contains_key(&profile.id) && !ordered.contains(&profile.id) {
                ordered.push(profile.id.clone());
            }
        }
        for id in self.gateways.keys() {
            if !ordered.contains(id) {
                ordered.push(id.clone());
            }
        }
        ordered
    }

    /// 当前是否处于多主机或非本机展示上下文。
    pub fn is_multi_host(&self, config: &OpenClawSettings, current_gateway: &str) -> bool {
        let gateways = config.effective_gateways();
        let enabled_count = gateways.iter().filter(|g| g.enabled).count();
        let current_is_local = current_gateway == LOCAL_GATEWAY_ID
            && gateways
                .iter()
                .find(|g| g.id == current_gateway)
                .is_none_or(OpenClawGatewayProfile::is_loopback);
        enabled_count > 1 || self.gateways.len() > 1 || !current_is_local
    }

    /// 按 `/tasks` 作用域收集 `(gateway_id, task)`。
    pub fn scoped_tasks<'a>(
        &'a self,
        config: &'a OpenClawSettings,
        scope: OpenClawTaskScope,
        pane_gateway: &str,
        pane_agent: &str,
    ) -> Vec<(&'a str, &'a OpenClawTaskRow)> {
        if scope == OpenClawTaskScope::CurrentAgent {
            let Some((gw_key, gw)) = self.gateways.get_key_value(pane_gateway) else {
                return Vec::new();
            };
            return gw
                .tasks
                .iter()
                .filter(|task| task.agent_id.as_deref() == Some(pane_agent))
                .map(|task| (gw_key.as_str(), task))
                .collect();
        }
        let mut out = Vec::new();
        for id in self.ordered_gateway_ids(config) {
            if let Some((gw_key, gw)) = self.gateways.get_key_value(&id) {
                out.extend(gw.tasks.iter().map(|task| (gw_key.as_str(), task)));
            }
        }
        out
    }

    /// 按 `/tasks` 作用域收集 `(gateway_id, cron_job)`。
    pub fn scoped_cron_jobs<'a>(
        &'a self,
        config: &'a OpenClawSettings,
        scope: OpenClawTaskScope,
        pane_gateway: &str,
        pane_agent: &str,
    ) -> Vec<(&'a str, &'a OpenClawCronJob)> {
        if scope == OpenClawTaskScope::CurrentAgent {
            let Some((gw_key, gw)) = self.gateways.get_key_value(pane_gateway) else {
                return Vec::new();
            };
            return gw
                .cron_jobs
                .iter()
                .filter(|job| job.agent_id.as_deref() == Some(pane_agent))
                .map(|job| (gw_key.as_str(), job))
                .collect();
        }
        let mut out = Vec::new();
        for id in self.ordered_gateway_ids(config) {
            if let Some((gw_key, gw)) = self.gateways.get_key_value(&id) {
                out.extend(gw.cron_jobs.iter().map(|job| (gw_key.as_str(), job)));
            }
        }
        out
    }

    /// 按 `/tasks` 作用域收集 `(gateway_id, agent)`。
    pub fn scoped_agents<'a>(
        &'a self,
        config: &'a OpenClawSettings,
        scope: OpenClawTaskScope,
        pane_gateway: &str,
        pane_agent: &str,
    ) -> Vec<(&'a str, &'a OpenClawAgentInfo)> {
        if scope == OpenClawTaskScope::CurrentAgent {
            let Some((gw_key, gw)) = self.gateways.get_key_value(pane_gateway) else {
                return Vec::new();
            };
            return gw
                .agents
                .iter()
                .filter(|agent| agent.id == pane_agent)
                .map(|agent| (gw_key.as_str(), agent))
                .collect();
        }
        let mut out = Vec::new();
        for id in self.ordered_gateway_ids(config) {
            if let Some((gw_key, gw)) = self.gateways.get_key_value(&id) {
                out.extend(gw.agents.iter().map(|agent| (gw_key.as_str(), agent)));
            }
        }
        out
    }

    /// 分配下一个提醒横幅 ID。
    pub fn alloc_alert_id(&mut self) -> u64 {
        let id = self.next_alert_id;
        self.next_alert_id = self.next_alert_id.saturating_add(1).max(1);
        id
    }
}

/// 判断后台任务状态是否仍处于活跃执行中。
pub fn is_active_task_status(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "running" | "queued" | "pending" | "active" | "in_progress" | "starting"
    )
}

/// 应用在焦时跨会话/跨模式展示的顶部提醒横幅。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenClawAlert {
    pub id: u64,
    pub title: String,
    pub body: String,
    pub session_key: Option<String>,
    pub agent_id: Option<String>,
    pub created_at: Instant,
    pub expires_at: Instant,
    pub hovered: bool,
}
