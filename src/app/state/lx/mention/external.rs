//! `@` 面板 `External` Tab 的候选过滤、排序与引用插入格式化（从 `mention.rs` 拆分）。

use std::collections::BTreeMap;

use crate::app::overlay::TextInput;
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
        ExternalMentionCandidate::ActiveRun(run) => {
            let target = format!("{}:{}", run.agent_id, run.provider);
            Some(format!(
                "@[refer-external]({}) ",
                crate::app::markdown::encode_path(&target)
            ))
        }
        ExternalMentionCandidate::Catalog(entry) => {
            if !entry.installed {
                return None;
            }
            let target = match entry
                .default_model
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty())
            {
                Some(model) => format!("{}:{model}", entry.id),
                None => entry.id.clone(),
            };
            Some(format!(
                "@[refer-external]({}) ",
                crate::app::markdown::encode_path(&target)
            ))
        }
    }
}

/// 若高亮候选是未就绪外部 Agent，返回 `(展示名, 是否仅缺 ACP 适配器)` 以构造告警 Toast。
pub(super) fn unavailable_info(
    candidates: &[ExternalMentionCandidate],
    active: usize,
) -> Option<(String, bool)> {
    match candidates.get(active)? {
        ExternalMentionCandidate::Catalog(entry) if !entry.installed => Some((
            entry.display_name.clone(),
            entry.cli_installed && entry.requires_adapter,
        )),
        _ => None,
    }
}

/// `@` 面板 `External` 模型选择器的阶段（对齐 `/model` 的两级交互）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalModelStage {
    /// 第一级：模糊搜索或手输模型 ID。
    Models,
    /// 第二级：选择该模型配置的思考等级（不显示过滤输入框，`Esc` 退回第一级）。
    Variants {
        model: String,
        variants: Vec<String>,
    },
}

/// `@` 面板 `External` 二级模型选择器：选择当前实例或 provider 的默认模型（含思考等级）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalModelPickerState {
    /// 存活实例 ID；目录条目为 None（只影响插入引用中的模型）。
    pub agent_id: Option<String>,
    pub provider: String,
    pub current: Option<String>,
    pub options: Vec<AcpModelOption>,
    /// 按模型 ID（`provider/model`）记录的可选思考等级列表。
    pub variants_by_model: BTreeMap<String, Vec<String>>,
    /// 当前阶段（选模型 / 选思考等级）。
    pub stage: ExternalModelStage,
    /// 第一级模型过滤输入框（复用 `TextInput`，与 Subagent 后台搜索框一致）。
    pub filter: TextInput,
    pub window: PanelWindow,
    /// 进入 `Variants` 前保存的第一级窗口位置，按 `Esc` 退回时恢复。
    pub saved_models_window: Option<PanelWindow>,
}

impl ExternalModelPickerState {
    /// 当前是否处于第二级思考等级选择阶段。
    pub fn in_variants(&self) -> bool {
        matches!(self.stage, ExternalModelStage::Variants { .. })
    }

    /// 拆分 `current` 中的基础模型 ID（去掉 `#variant` 后缀）。
    pub fn current_model_base(&self) -> Option<&str> {
        self.current
            .as_deref()
            .map(|c| c.split_once('#').map_or(c, |(base, _)| base))
    }

    /// 拆分 `current` 中的思考等级（`#variant` 之后部分）。
    pub fn current_variant(&self) -> Option<&str> {
        self.current
            .as_deref()
            .and_then(|c| c.split_once('#').map(|(_, v)| v))
            .filter(|v| !v.is_empty())
    }

    /// 查询指定模型是否配置了可选思考等级。
    pub fn variants_for(&self, model: &str) -> Option<&[String]> {
        let base = model.split_once('#').map_or(model, |(b, _)| b);
        self.variants_by_model
            .get(base)
            .filter(|list| !list.is_empty())
            .map(Vec::as_slice)
    }

    /// 进入思考等级选择阶段，默认高亮当前生效等级。
    pub fn enter_variants(&mut self, model: String, variants: Vec<String>) {
        self.saved_models_window = Some(self.window);
        let active = if self.current_model_base() == Some(model.as_str()) {
            match self.current_variant() {
                Some(cur) => variants.iter().position(|v| v.eq_ignore_ascii_case(cur)),
                None => variants
                    .iter()
                    .position(|v| v.eq_ignore_ascii_case("default")),
            }
            .unwrap_or(0)
        } else {
            0
        };
        self.stage = ExternalModelStage::Variants { model, variants };
        self.window = PanelWindow::new(active);
    }

    /// 从思考等级阶段退回第一级模型列表；本就在第一级时返回 false。
    pub fn exit_variants(&mut self) -> bool {
        if !self.in_variants() {
            return false;
        }
        self.stage = ExternalModelStage::Models;
        self.window = self.saved_models_window.take().unwrap_or_default();
        true
    }

    /// 按查询词做模糊匹配（前缀/子串优先，其次有序子序列按紧密度评分）并返回模型下标。
    pub fn filtered_indices(&self) -> Vec<usize> {
        let query = self.filter.text().trim().to_lowercase();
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
        if self.in_variants() {
            return None;
        }
        let trimmed = self.filter.text().trim();
        if trimmed.is_empty()
            || trimmed
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == '(' || c == ')')
            || trimmed
                .split_once('#')
                .is_some_and(|(base, _)| base.is_empty())
        {
            return None;
        }
        if !self.filtered_indices().is_empty() {
            return None;
        }
        Some(trimmed)
    }

    /// 当前阶段可见可选项总数（第一级含无匹配时的自定义模型行；第二级为思考等级数）。
    pub fn display_len(&self) -> usize {
        match &self.stage {
            ExternalModelStage::Models => {
                let count = self.filtered_indices().len();
                if count > 0 {
                    count
                } else {
                    usize::from(self.custom_model().is_some())
                }
            }
            ExternalModelStage::Variants { variants, .. } => variants.len(),
        }
    }

    /// 第一级当前高亮模型（过滤后位置）。
    pub fn selected(&self) -> Option<&AcpModelOption> {
        if self.in_variants() {
            return None;
        }
        let filtered = self.filtered_indices();
        filtered
            .get(self.window.active)
            .and_then(|index| self.options.get(*index))
    }

    /// 第二级当前高亮思考等级。
    pub fn selected_variant(&self) -> Option<&str> {
        match &self.stage {
            ExternalModelStage::Variants { variants, .. } => {
                variants.get(self.window.active).map(String::as_str)
            }
            ExternalModelStage::Models => None,
        }
    }

    /// 第一级当前确认应提交的模型 ID：优先选中的探测模型，其次无匹配时的自定义输入。
    pub fn selected_model_value(&self) -> Option<String> {
        self.selected()
            .map(|option| option.value.clone())
            .or_else(|| self.custom_model().map(str::to_string))
    }

    /// 过滤文本变化后回到首项。
    pub fn reset_window(&mut self) {
        self.window = PanelWindow::new(0);
    }

    /// 候选目录更新后重新钳制窗口边界（保留过滤文本、光标与当前合法选择）。
    pub fn refilter(&mut self) {
        let len = self.display_len();
        if len == 0 {
            self.window = PanelWindow::new(0);
        } else {
            self.window.clamp(len);
        }
    }

    /// 追加过滤字符并回到首项（思考等级阶段忽略）。
    pub fn insert_char(&mut self, ch: char) {
        if self.in_variants() {
            return;
        }
        self.filter.insert_char(ch);
        self.reset_window();
    }

    /// 粘贴单行过滤文本并回到首项（思考等级阶段忽略）。
    pub fn insert_str(&mut self, text: &str) -> bool {
        if self.in_variants() {
            return false;
        }
        let cleaned = clean_single_line_paste(text);
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            return false;
        }
        let inserted = self.filter.insert_str(trimmed);
        if inserted {
            self.reset_window();
        }
        inserted
    }

    /// 删除光标前字符（思考等级阶段忽略）。
    pub fn backspace(&mut self) {
        if self.in_variants() {
            return;
        }
        let before = self.filter.text().len();
        self.filter.backspace();
        if self.filter.text().len() != before {
            self.reset_window();
        }
    }

    /// 删除光标后字符（思考等级阶段忽略）。
    pub fn delete(&mut self) {
        if self.in_variants() {
            return;
        }
        let before = self.filter.text().len();
        self.filter.delete();
        if self.filter.text().len() != before {
            self.reset_window();
        }
    }

    /// 清空过滤词（`Ctrl+C`，思考等级阶段忽略）。
    pub fn clear_filter(&mut self) {
        if self.in_variants() {
            return;
        }
        if !self.filter.text().is_empty() {
            self.filter.clear();
            self.reset_window();
        }
    }

    /// 向前删除一个词段（`Ctrl+W`，思考等级阶段忽略）。
    pub fn delete_word_backward(&mut self) {
        if self.in_variants() {
            return;
        }
        let before = self.filter.text().len();
        self.filter.delete_word_backward();
        if self.filter.text().len() != before {
            self.reset_window();
        }
    }
}

/// 清洗单行粘贴文本：合并 `\r`/`\n` 为单空格，制表符转为空格，过滤其余控制字符。
fn clean_single_line_paste(text: &str) -> String {
    let mut cleaned = String::with_capacity(text.len());
    let mut prev_newline = false;
    for ch in text.chars() {
        if matches!(ch, '\r' | '\n') {
            if !prev_newline {
                cleaned.push(' ');
                prev_newline = true;
            }
        } else {
            prev_newline = false;
            if ch == '\t' {
                cleaned.push(' ');
            } else if !ch.is_control() {
                cleaned.push(ch);
            }
        }
    }
    cleaned
}

/// 单个模型候选的模糊匹配分（0 表示不匹配）：精确 > 前缀 > 子串 > 有序子序列。
fn model_option_score(option: &AcpModelOption, query: &str) -> u32 {
    let value_score = field_fuzzy_score(&option.value.to_lowercase(), query, 3000);
    let name_score = field_fuzzy_score(&option.name.to_lowercase(), query, 2400);
    let desc_score = option.description.as_deref().map_or(0, |desc| {
        field_fuzzy_score(&desc.to_lowercase(), query, 1200)
    });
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
