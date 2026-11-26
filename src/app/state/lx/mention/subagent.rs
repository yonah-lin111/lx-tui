//! `@` 面板 `Subagents` Tab 的候选条目模型与过滤匹配（从 `mention.rs` 拆分）。

/// `@` 面板 `Subagents` Tab 中的存活实例快照（由当前窗格 `agents.runs` 同步）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentRunMentionEntry {
    /// 稳定 agent_id。
    pub agent_id: String,
    /// 可选昵称（如 `"Turing"`）。
    pub nickname: Option<String>,
    /// 角色名（如 `"explorer"`）。
    pub role: String,
    /// 活动状态（`"running"` / `"idle"` / `"blocked"`）。
    pub status: String,
    /// 任务短标题。
    pub title: String,
}

impl SubagentRunMentionEntry {
    /// 引用标记中使用的目标标识：优先昵称，无昵称回退 `agent_id`。
    pub fn target_key(&self) -> &str {
        self.nickname
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(self.agent_id.as_str())
    }

    /// 首行展示标签：`<nickname_or_id> [<role>]`。
    pub fn display_label(&self) -> String {
        format!("{} [{}]", self.target_key(), self.role)
    }

    /// 确认后写入 `@[refer-subagent](...)` 括号内的目标串：`<nickname_or_id>:<role>`。
    pub fn reference_target(&self) -> String {
        format!("{}:{}", self.target_key(), self.role)
    }
}

/// `@` 面板 `Subagents` Tab 归一化后的可展示候选（存活实例 / 内置角色 / 自定义角色）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentMentionItem<'a> {
    /// 当前会话存活的 subagent 实例（`running` / `idle` / `blocked`）。
    Active(&'a SubagentRunMentionEntry),
    /// 内置或自定义角色规格。
    Role(&'a crate::config::subagents::ResolvedRoleSpec),
}

impl SubagentMentionItem<'_> {
    /// 确认选择时写入 `@[refer-subagent](<target>)` 的 `<target>`。
    pub fn reference_target(&self) -> String {
        match self {
            Self::Active(run) => run.reference_target(),
            Self::Role(role) => role.name.clone(),
        }
    }

    /// 查询词匹配（大小写不敏感）。
    pub fn matches_query(&self, query_lower: &str) -> bool {
        if query_lower.is_empty() {
            return true;
        }
        match self {
            Self::Active(run) => {
                run.target_key().to_lowercase().contains(query_lower)
                    || run.agent_id.to_lowercase().contains(query_lower)
                    || run.role.to_lowercase().contains(query_lower)
                    || run.status.to_lowercase().contains(query_lower)
                    || run.title.to_lowercase().contains(query_lower)
                    || "active".contains(query_lower)
            }
            Self::Role(role) => {
                let scope_tag = if role.is_builtin {
                    "built-in builtin"
                } else if role.is_project_scoped {
                    "custom project"
                } else {
                    "custom user"
                };
                role.name.to_lowercase().contains(query_lower)
                    || role.base_role.as_str().contains(query_lower)
                    || role.description.to_lowercase().contains(query_lower)
                    || scope_tag.contains(query_lower)
            }
        }
    }
}

/// 过滤并排序 `Subagents` Tab 候选（存活实例 → 内置角色 → 项目自定义 → 用户自定义）。
pub(super) fn filtered_subagents<'a>(
    roles: &'a [crate::config::subagents::ResolvedRoleSpec],
    runs: &'a [SubagentRunMentionEntry],
    query: &str,
) -> Vec<SubagentMentionItem<'a>> {
    let query_lower = query.to_lowercase();
    let active_iter = runs.iter().map(SubagentMentionItem::Active);
    let builtin_iter = roles
        .iter()
        .filter(|role| role.is_builtin)
        .map(SubagentMentionItem::Role);
    let project_custom_iter = roles
        .iter()
        .filter(|role| !role.is_builtin && role.is_project_scoped)
        .map(SubagentMentionItem::Role);
    let user_custom_iter = roles
        .iter()
        .filter(|role| !role.is_builtin && !role.is_project_scoped)
        .map(SubagentMentionItem::Role);
    active_iter
        .chain(builtin_iter)
        .chain(project_custom_iter)
        .chain(user_custom_iter)
        .filter(|item| item.matches_query(&query_lower))
        .collect()
}

/// 格式化 `Subagents` Tab 选中项的插入引用串（不含尾随空格）。
pub(super) fn format_subagent_ref(item: SubagentMentionItem<'_>, plain: bool) -> String {
    let target = item.reference_target();
    if plain {
        format!("@{target}")
    } else {
        crate::app::markdown::format_reference(
            crate::app::markdown::ReferKind::Subagent,
            std::path::Path::new(&target),
        )
        .unwrap_or_else(|| format!("@[refer-subagent]({target})"))
    }
}
