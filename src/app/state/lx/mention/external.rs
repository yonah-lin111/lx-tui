//! `@` 面板 `External` Tab 的候选过滤、排序与引用插入格式化（从 `mention.rs` 拆分）。

use crate::chat::hybrid::ExternalAgentCatalogEntry;

use super::super::hybrid::ExternalAgentMentionEntry;

/// `@` 面板 `External` Tab 归一化候选（存活实例置顶，其余为已注册外部 Agent 目录）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalMentionCandidate {
    /// 当前会话仍处于活跃态（`running` / `idle`）的外部 ACP Agent 实例。
    ActiveRun(ExternalAgentMentionEntry),
    /// 已注册外部 ACP Agent 目录条目（如 `opencode`）。
    Catalog(ExternalAgentCatalogEntry),
}

impl ExternalMentionCandidate {
    /// 查询词匹配（大小写不敏感）。
    pub fn matches_query(&self, query_lower: &str) -> bool {
        if query_lower.is_empty() {
            return true;
        }
        match self {
            Self::ActiveRun(run) => {
                run.agent_id.to_lowercase().contains(query_lower)
                    || run.short_id().to_lowercase().contains(query_lower)
                    || run.provider.to_lowercase().contains(query_lower)
                    || run.title.to_lowercase().contains(query_lower)
                    || run.status.as_str().contains(query_lower)
                    || "active".contains(query_lower)
            }
            Self::Catalog(entry) => {
                let status_tag = if entry.installed {
                    "ready installed"
                } else {
                    "not installed missing"
                };
                entry.id.to_lowercase().contains(query_lower)
                    || entry.display_name.to_lowercase().contains(query_lower)
                    || entry.description.to_lowercase().contains(query_lower)
                    || status_tag.contains(query_lower)
            }
        }
    }
}

/// 过滤并排序 `@` `External` Tab 候选：
/// 1. 当前会话活跃外部实例置顶（按创建逆序，最新创建的排在最前）；
/// 2. 目录条目按「已安装 → 未安装」排序，保持适配器注册顺序；
/// 3. 按 `query` 做大小写不敏感子串过滤。
pub fn filtered_external_candidates(
    catalog: &[ExternalAgentCatalogEntry],
    runs: &[ExternalAgentMentionEntry],
    query: &str,
) -> Vec<ExternalMentionCandidate> {
    let query_lower = query.trim().to_lowercase();
    let active_iter = runs
        .iter()
        .rev()
        .filter(|run| run.status.is_active())
        .cloned()
        .map(ExternalMentionCandidate::ActiveRun);
    let installed_iter = catalog
        .iter()
        .filter(|entry| entry.installed)
        .cloned()
        .map(ExternalMentionCandidate::Catalog);
    let missing_iter = catalog
        .iter()
        .filter(|entry| !entry.installed)
        .cloned()
        .map(ExternalMentionCandidate::Catalog);

    active_iter
        .chain(installed_iter)
        .chain(missing_iter)
        .filter(|candidate| candidate.matches_query(&query_lower))
        .collect()
}

/// 构造确认插入的 `@[refer-external](...) ` 文本；未安装条目返回 `None`（调用方弹 Warning Toast）。
pub fn format_external_insert(candidate: &ExternalMentionCandidate) -> Option<String> {
    match candidate {
        ExternalMentionCandidate::ActiveRun(run) => Some(format!(
            "@[refer-external]({}:{}) ",
            run.agent_id, run.provider
        )),
        ExternalMentionCandidate::Catalog(entry) => entry
            .installed
            .then(|| format!("@[refer-external]({}) ", entry.id)),
    }
}

/// 若高亮候选是未安装外部 Agent，返回其展示名以构造告警 Toast。
pub(super) fn unavailable_name(
    candidates: &[ExternalMentionCandidate],
    active: usize,
) -> Option<String> {
    match candidates.get(active)? {
        ExternalMentionCandidate::Catalog(entry) if !entry.installed => {
            Some(entry.display_name.clone())
        }
        _ => None,
    }
}
