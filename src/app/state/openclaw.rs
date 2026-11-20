//! OpenClaw 全局运行时状态（连接诊断、目录快照、任务/定时列表与应用内提醒横幅）。

use std::collections::HashMap;
use std::time::Instant;

use crate::config::openclaw::OpenClawSettings;
use crate::openclaw::{
    GatewayPolicy, OpenClawAgentInfo, OpenClawCommandInfo, OpenClawConnStatus, OpenClawCronJob,
    OpenClawCronRunRow, OpenClawDisconnectReason, OpenClawMcpServerInfo, OpenClawModelInfo,
    OpenClawSessionRow, OpenClawSkillInfo, OpenClawTaskRow,
};

/// 全窗口共享的 OpenClaw 运行态快照（由后台 WS 客户端驱动更新，UI 只读）。
#[derive(Debug, Clone)]
pub struct OpenClawRuntimeState {
    pub status: OpenClawConnStatus,
    pub server_version: Option<String>,
    pub policy: GatewayPolicy,
    pub agents: Vec<OpenClawAgentInfo>,
    pub models: Vec<OpenClawModelInfo>,
    pub commands_by_agent: HashMap<String, Vec<OpenClawCommandInfo>>,
    pub skills_by_agent: HashMap<String, Vec<OpenClawSkillInfo>>,
    pub config_mcp_servers: Vec<OpenClawMcpServerInfo>,
    pub catalog_mcp_by_agent: HashMap<String, Vec<OpenClawMcpServerInfo>>,
    pub sessions: Vec<OpenClawSessionRow>,
    pub tasks: Vec<OpenClawTaskRow>,
    pub cron_jobs: Vec<OpenClawCronJob>,
    pub cron_runs: HashMap<String, Vec<OpenClawCronRunRow>>,
    pub unread_sessions: HashMap<String, usize>,
    pub used_auto_detect: bool,
    pub next_alert_id: u64,
}

impl Default for OpenClawRuntimeState {
    fn default() -> Self {
        Self {
            status: OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::NotConfigured),
            server_version: None,
            policy: GatewayPolicy::default(),
            agents: Vec::new(),
            models: Vec::new(),
            commands_by_agent: HashMap::new(),
            skills_by_agent: HashMap::new(),
            config_mcp_servers: Vec::new(),
            catalog_mcp_by_agent: HashMap::new(),
            sessions: Vec::new(),
            tasks: Vec::new(),
            cron_jobs: Vec::new(),
            cron_runs: HashMap::new(),
            unread_sessions: HashMap::new(),
            used_auto_detect: false,
            next_alert_id: 1,
        }
    }
}

impl OpenClawRuntimeState {
    /// Gateway WS 是否处于已握手就绪状态。
    pub fn is_connected(&self) -> bool {
        matches!(self.status, OpenClawConnStatus::Connected)
    }

    /// 解析默认 Agent ID：设置项显式指定 > Gateway `is_default` > 列表首项 > `"main"`。
    pub fn default_agent_id(&self, config: &OpenClawSettings) -> String {
        let configured = config.default_agent.trim();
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

    /// 当前活跃后台任务数 + 活跃会话运行数（供底栏心跳指示器显示）。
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

    /// 距离最近一次已启用 Cron 任务的下一次触发时间戳（UTC 毫秒）。
    pub fn next_cron_at_ms(&self, now_ms: i64) -> Option<i64> {
        self.cron_jobs
            .iter()
            .filter(|job| job.enabled)
            .filter_map(|job| job.next_run_at_ms)
            .filter(|&ts| ts >= now_ms)
            .min()
    }

    /// 取指定 Agent 缓存的动态 `/` 命令列表；未单独缓存时回退全局 `""` 键。
    pub fn commands_for_agent(&self, agent: &str) -> &[OpenClawCommandInfo] {
        if let Some(cmds) = self.commands_by_agent.get(agent) {
            return cmds.as_slice();
        }
        if let Some(cmds) = self.commands_by_agent.get("") {
            return cmds.as_slice();
        }
        &[]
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

    /// 全部未读消息总数。
    pub fn total_unread(&self) -> usize {
        self.unread_sessions.values().sum()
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
