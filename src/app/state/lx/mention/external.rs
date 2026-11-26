//! `@` 面板 `External` Tab 的候选过滤、排序与引用插入格式化（从 `mention.rs` 拆分）。

use crate::chat::hybrid::{AcpModelOption, ExternalAgentCatalogEntry};

use super::super::hybrid::ExternalAgentMentionEntry;
use crate::app::state::lx::slash::PanelWindow;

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

/// `@` 面板 `External` 二级模型选择器：选择当前实例或 provider 的默认模型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalModelPickerState {
    /// 存活实例 ID；目录条目为 None（只影响插入引用中的模型）。
    pub agent_id: Option<String>,
    pub provider: String,
    pub current: Option<String>,
    pub options: Vec<AcpModelOption>,
    /// 二级面板自己的过滤词；不复用 `@` 查询词（它用于选 agent，不用于选模型）。
    pub filter: String,
    pub window: PanelWindow,
}

impl ExternalModelPickerState {
    /// 按查询词做模糊匹配（前缀/子串优先，其次有序子序列按紧密度评分）并返回模型下标。
    pub fn filtered_indices(&self) -> Vec<usize> {
        let query = self.filter.trim().to_lowercase();
        if query.is_empty() {
            return (0..self.options.len()).collect();
        }
        let mut scored: Vec<(u32, usize)> = self
            .options
            .iter()
            .enumerate()
            .filter_map(|(index, option)| {
                let score = model_option_score(option, &query);
                (score > 0).then_some((score, index))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored.into_iter().map(|(_, index)| index).collect()
    }

    /// 无探测模型匹配但输入了非空模型 ID 时，返回可作为自定义模型提交的值。
    pub fn custom_model(&self) -> Option<&str> {
        let trimmed = self.filter.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
            return None;
        }
        if !self.filtered_indices().is_empty() {
            return None;
        }
        Some(trimmed)
    }

    /// 当前可见可选项总数（匹配项，或无匹配时的单条自定义模型提交项）。
    pub fn display_len(&self) -> usize {
        let count = self.filtered_indices().len();
        if count > 0 {
            count
        } else {
            usize::from(self.custom_model().is_some())
        }
    }

    /// 当前高亮模型（过滤后位置）。
    pub fn selected(&self) -> Option<&AcpModelOption> {
        let filtered = self.filtered_indices();
        filtered
            .get(self.window.active)
            .and_then(|index| self.options.get(*index))
    }

    /// 当前确认应提交的模型 ID：优先选中的探测模型，其次无匹配时的自定义输入。
    pub fn selected_model_value(&self) -> Option<String> {
        self.selected()
            .map(|option| option.value.clone())
            .or_else(|| self.custom_model().map(str::to_string))
    }

    /// 过滤文本变化后回到首项。
    pub fn reset_window(&mut self) {
        self.window = PanelWindow::new(0);
    }

    /// 追加过滤字符并回到首项。
    pub fn insert_char(&mut self, ch: char) {
        self.filter.push(ch);
        self.reset_window();
    }

    /// 删除过滤词末尾一个字符。
    pub fn backspace(&mut self) {
        self.filter.pop();
        self.reset_window();
    }

    /// 清空过滤词（`Ctrl+U`）。
    pub fn clear_filter(&mut self) {
        if !self.filter.is_empty() {
            self.filter.clear();
            self.reset_window();
        }
    }

    /// 向前删除一个词段（`Ctrl+W`）：跳过尾随空白与分隔符，再删掉一段连续字母数字。
    pub fn delete_word_backward(&mut self) {
        if self.filter.is_empty() {
            return;
        }
        while self.filter.ends_with(char::is_whitespace) {
            self.filter.pop();
        }
        let mut removed_word = false;
        while let Some(ch) = self.filter.chars().next_back() {
            if ch.is_whitespace() || matches!(ch, '/' | ':' | '-' | '_' | '.') {
                if removed_word {
                    break;
                }
                self.filter.pop();
                break;
            }
            self.filter.pop();
            removed_word = true;
        }
        self.reset_window();
    }
}

/// 单个模型候选的模糊匹配分（0 表示不匹配）：精确 > 前缀 > 子串 > 有序子序列。
fn model_option_score(option: &AcpModelOption, query: &str) -> u32 {
    let value_score = field_fuzzy_score(&option.value.to_lowercase(), query, 3000);
    let name_score = field_fuzzy_score(&option.name.to_lowercase(), query, 2400);
    let desc_score = option
        .description
        .as_deref()
        .map_or(0, |desc| field_fuzzy_score(&desc.to_lowercase(), query, 1200));
    value_score.max(name_score).max(desc_score)
}

fn field_fuzzy_score(haystack: &str, needle: &str, base: u32) -> u32 {
    if haystack == needle {
        return base + 1000;
    }
    if haystack.starts_with(needle) {
        return base + 800;
    }
    if haystack.contains(needle) {
        return base + 500;
    }
    if let Some(span) = subsequence_span(haystack, needle) {
        return base.saturating_sub(span.min(base.saturating_sub(1)));
    }
    0
}

/// 子序列匹配的字符跨度（首末距离 + 1）；未命中返回 None。
fn subsequence_span(haystack: &str, needle: &str) -> Option<u32> {
    let mut expected = needle.chars();
    let mut current = expected.next()?;
    let mut first: Option<u32> = None;
    for (position, ch) in haystack.chars().enumerate() {
        if ch != current {
            continue;
        }
        let position = u32::try_from(position).ok()?;
        let start = *first.get_or_insert(position);
        match expected.next() {
            Some(next) => current = next,
            None => return Some(position - start + 1),
        }
    }
    None
}
