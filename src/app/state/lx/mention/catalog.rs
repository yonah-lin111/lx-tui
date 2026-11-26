//! `@` 面板各类候选目录（Skills / MCP / 引用文件夹 / Subagents / OpenClaw）同步与快照（从 `mention.rs` 拆分）。

use super::{LxMention, McpMentionEntry, SubagentRunMentionEntry};

impl LxMention {
    /// 当前可用 skill 快照；分割窗格时复制给新窗格。
    pub fn skills(&self) -> &[crate::skills::SkillEntry] {
        &self.skills
    }

    /// 写入当前可用 skill；有打开的 `@` 面板时立即重算候选。
    pub fn set_skills(
        &mut self,
        skills: Vec<crate::skills::SkillEntry>,
        text: &str,
        cursor: usize,
    ) {
        if self.skills == skills {
            return;
        }
        self.skills = skills;
        self.refresh_if_active(text, cursor);
    }

    /// 当前可用 MCP server 快照；分割窗格时复制给新窗格。
    pub fn mcp_servers(&self) -> &[McpMentionEntry] {
        &self.mcp_servers
    }

    /// 当前已禁用的 MCP server 集合；Agents composer 同步上下文时复制。
    pub fn disabled_mcp_servers(&self) -> &std::collections::BTreeSet<String> {
        &self.disabled_mcp_servers
    }

    /// 写入当前可用 MCP server；有打开的 `@` 面板时立即重算候选。
    pub fn set_mcp_servers(&mut self, servers: Vec<McpMentionEntry>, text: &str, cursor: usize) {
        if self.mcp_servers == servers {
            return;
        }
        self.mcp_servers = servers;
        self.refresh_if_active(text, cursor);
    }

    /// 同步本窗格已禁用的 MCP server 集合；有打开的 `@` 面板时立即重算候选。
    pub fn set_disabled_mcp_servers(
        &mut self,
        disabled: std::collections::BTreeSet<String>,
        text: &str,
        cursor: usize,
    ) {
        if self.disabled_mcp_servers == disabled {
            return;
        }
        self.disabled_mcp_servers = disabled;
        self.refresh_if_active(text, cursor);
    }

    /// 当前引用文件夹快照；新建窗格/标签时复制给新窗格。
    pub fn referenced_folders(&self) -> &[crate::app::referenced::ReferencedFolder] {
        &self.referenced_folders
    }

    /// 当前可用 subagent 角色快照；分割窗格时复制给新窗格。
    pub fn subagent_roles(&self) -> &[crate::config::subagents::ResolvedRoleSpec] {
        &self.subagent_roles
    }

    /// 写入当前可用 subagent 角色；有打开的 `@` 面板时立即重算候选。
    pub fn set_subagent_roles(
        &mut self,
        roles: Vec<crate::config::subagents::ResolvedRoleSpec>,
        text: &str,
        cursor: usize,
    ) {
        self.subagent_roles = roles;
        self.refresh_if_active(text, cursor);
    }

    /// 当前会话存活 subagent 快照。
    pub fn subagent_runs(&self) -> &[SubagentRunMentionEntry] {
        &self.subagent_runs
    }

    /// 同步存活 subagent 快照；内容变化时重算候选并返回 true。
    pub fn sync_subagent_runs(
        &mut self,
        runs: Vec<SubagentRunMentionEntry>,
        text: &str,
        cursor: usize,
    ) -> bool {
        if self.subagent_runs == runs {
            return false;
        }
        self.subagent_runs = runs;
        self.refresh_if_active(text, cursor);
        true
    }

    /// 切换是否使用 OpenClaw 隔离提及目录（仅供 `Automation` 入口使用）。
    pub fn set_openclaw_active(&mut self, active: bool, text: &str, cursor: usize) {
        if self.openclaw_active == active {
            return;
        }
        self.openclaw_active = active;
        self.refresh_if_active(text, cursor);
    }

    /// 写入 OpenClaw 隔离提及目录快照（Skills / MCP），不触碰原生槽位。
    pub fn set_openclaw_catalog(
        &mut self,
        skills: Vec<crate::skills::SkillEntry>,
        mcp_servers: Vec<McpMentionEntry>,
        text: &str,
        cursor: usize,
    ) {
        if self.openclaw_skills == skills && self.openclaw_mcp_servers == mcp_servers {
            return;
        }
        self.openclaw_skills = skills;
        self.openclaw_mcp_servers = mcp_servers;
        self.refresh_if_active(text, cursor);
    }
}
