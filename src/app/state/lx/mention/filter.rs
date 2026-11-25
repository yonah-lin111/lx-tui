//! `@` 面板各 Tab 的查询过滤（从 `mention.rs` 拆分）。

use super::{
    ExternalMentionCandidate, McpMentionEntry, SubagentMentionItem, filtered_external_candidates,
    subagent,
};

impl super::LxMention {
    /// 获取基于当前触发词过滤后的引用文件夹列表。
    pub fn filtered_ref_folders(&self) -> Vec<&crate::app::referenced::ReferencedFolder> {
        let query = self.current_query();
        if query.is_empty() {
            return self.referenced_folders.iter().collect();
        }
        let query_lower = query.to_lowercase();
        self.referenced_folders
            .iter()
            .filter(|folder| {
                folder.display_name().to_lowercase().contains(&query_lower)
                    || folder
                        .path
                        .to_string_lossy()
                        .to_lowercase()
                        .contains(&query_lower)
            })
            .collect()
    }

    /// 获取基于当前触发词过滤后的已启用 skill 列表。
    pub fn filtered_skills(&self) -> Vec<&crate::skills::SkillEntry> {
        let query_lower = self.current_query().to_lowercase();
        let skills = if self.openclaw_active {
            &self.openclaw_skills
        } else {
            &self.skills
        };
        skills
            .iter()
            .filter(|skill| skill.enabled && skill.shadowed_by.is_none())
            .filter(|skill| {
                query_lower.is_empty()
                    || skill.name.to_lowercase().contains(&query_lower)
                    || skill.description.to_lowercase().contains(&query_lower)
            })
            .collect()
    }

    /// 获取基于当前触发词过滤后的 MCP server 列表。
    pub fn filtered_mcp_servers(&self) -> Vec<&McpMentionEntry> {
        let query_lower = self.current_query().to_lowercase();
        if self.openclaw_active {
            return self
                .openclaw_mcp_servers
                .iter()
                .filter(|server| {
                    query_lower.is_empty()
                        || server.name.to_lowercase().contains(&query_lower)
                        || server.detail.to_lowercase().contains(&query_lower)
                })
                .collect();
        }
        self.mcp_servers
            .iter()
            .filter(|server| !self.disabled_mcp_servers.contains(&server.name))
            .filter(|server| {
                query_lower.is_empty()
                    || server.name.to_lowercase().contains(&query_lower)
                    || server.detail.to_lowercase().contains(&query_lower)
            })
            .collect()
    }

    /// 获取基于当前触发词过滤后的 subagent 候选：Automation 下严格隔离返回空，
    /// 原生模式下为存活实例 → 内置角色 → 项目级自定义角色 → 用户级自定义角色。
    pub fn filtered_subagents(&self) -> Vec<SubagentMentionItem<'_>> {
        if self.openclaw_active {
            return Vec::new();
        }
        subagent::filtered_subagents(
            &self.subagent_roles,
            &self.subagent_runs,
            self.current_query(),
        )
    }

    /// 获取基于当前触发词过滤后的外部 ACP Agent 候选（活跃实例置顶 + 目录条目）。
    pub fn filtered_external(&self) -> Vec<ExternalMentionCandidate> {
        filtered_external_candidates(
            &self.external_catalog,
            &self.external_runs,
            self.current_query(),
        )
    }
}
