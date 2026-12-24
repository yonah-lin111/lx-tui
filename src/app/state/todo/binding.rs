//! Prompt 页绑定的 Todo 解析、候选列表构建、跨日状态切换与跳转定位。

use crate::db::PromptTodoBinding;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

use super::TodoPanel;
use super::group::slice_group_range;
use super::scope::{TodoScope, TodoScopeMode, TodoViewMode};

/// Prompt 页绑定 Todo 的实时解析视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedTodoBinding {
    /// 绑定到单条 Todo（可能跨日期）。
    Item { date: String, record: TodoRecord },
    /// 绑定到聚合组（`records.len() >= 2` 才视为有效；否则退化为 `Missing`）。
    Group {
        date: String,
        group_id: String,
        records: Vec<TodoRecord>,
    },
    /// 目标已删除、或聚合组已拆散为 `< 2` 条；展示失效占位以保护 `Ctrl+Z` 撤销恢复。
    Missing,
}

impl ResolvedTodoBinding {
    /// 所属日期（有效绑定时有值）。
    pub fn date(&self) -> Option<&str> {
        match self {
            Self::Item { date, .. } | Self::Group { date, .. } => Some(date.as_str()),
            Self::Missing => None,
        }
    }

    /// 组/条目的生效状态。
    pub fn status(&self) -> Option<TodoStatus> {
        match self {
            Self::Item { record, .. } => Some(record.status),
            Self::Group { records, .. } => records.first().map(|r| r.status),
            Self::Missing => None,
        }
    }
}

/// `/todo` 选择器展示的一条可绑定候选（单条或折叠后的聚合组）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TodoBindCandidate {
    Item {
        date: String,
        record: TodoRecord,
    },
    Group {
        date: String,
        group_id: String,
        records: Vec<TodoRecord>,
    },
}

impl TodoBindCandidate {
    /// 转为持久化的绑定值。
    pub fn binding(&self) -> PromptTodoBinding {
        match self {
            Self::Item { record, .. } => PromptTodoBinding::Item(record.id.clone()),
            Self::Group { group_id, .. } => PromptTodoBinding::Group(group_id.clone()),
        }
    }

    /// 所在日期（`YYYY-MM-DD`）。
    pub fn date(&self) -> &str {
        match self {
            Self::Item { date, .. } | Self::Group { date, .. } => date.as_str(),
        }
    }

    /// 候选当前状态。
    pub fn status(&self) -> TodoStatus {
        match self {
            Self::Item { record, .. } => record.status,
            Self::Group { records, .. } => records.first().map_or(TodoStatus::Todo, |r| r.status),
        }
    }

    /// 候选优先级（聚合组取组内最高优先级，即枚举最小）。
    pub fn priority(&self) -> TodoPriority {
        match self {
            Self::Item { record, .. } => record.priority,
            Self::Group { records, .. } => {
                records.iter().map(|r| r.priority).min().unwrap_or_default()
            }
        }
    }

    /// 块首条目位置（聚合组取组内首条）。
    fn first_position(&self) -> i64 {
        match self {
            Self::Item { record, .. } => record.position,
            Self::Group { records, .. } => records.first().map_or(0, |record| record.position),
        }
    }

    /// 块首条目 id（聚合组取组内首条）。
    fn first_id(&self) -> &str {
        match self {
            Self::Item { record, .. } => record.id.as_str(),
            Self::Group { records, .. } => records.first().map_or("", |record| record.id.as_str()),
        }
    }

    /// 单行展示摘要：单条为原文，聚合组以 ` / ` 串联各成员文本。
    pub fn summary_text(&self) -> String {
        self.member_lines().join(" / ")
    }

    /// 供双行选择器展示的各成员单行文本（单条 1 项，聚合组为各成员列表）。
    pub fn member_lines(&self) -> Vec<String> {
        match self {
            Self::Item { record, .. } => vec![single_line(&record.text)],
            Self::Group { records, .. } => records.iter().map(|r| single_line(&r.text)).collect(),
        }
    }

    /// 供 `/addTodo` 选择器展示的各成员 `(优先级, 单行文本)` 列表。
    pub fn member_entries(&self) -> Vec<(TodoPriority, String)> {
        match self {
            Self::Item { record, .. } => vec![(record.priority, single_line(&record.text))],
            Self::Group { records, .. } => records
                .iter()
                .map(|r| (r.priority, single_line(&r.text)))
                .collect(),
        }
    }

    /// 关键词模糊打分（精确 > 前缀 > 连续子串 > `fuzzy_score` 子序列）；空查询返回 `Some(100)`。
    pub fn fuzzy_score(&self, query: &str) -> Option<u32> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Some(100);
        }
        match self {
            Self::Item { record, .. } => todo_text_fuzzy_score(&record.text, &needle),
            Self::Group { records, .. } => {
                let mut best = todo_text_fuzzy_score(&self.summary_text(), &needle);
                for record in records {
                    if let Some(score) = todo_text_fuzzy_score(&record.text, &needle) {
                        best = Some(best.map_or(score, |cur| cur.max(score)));
                    }
                }
                best
            }
        }
    }

    /// 是否命中关键词（大小写不敏感模糊匹配；聚合组任一成员或汇总命中即算）。
    pub fn matches_query(&self, query: &str) -> bool {
        self.fuzzy_score(query).is_some()
    }
}

/// Todo 条目文本分层模糊打分：精确 > 前缀 > 连续子串 > `fuzzy_score` 词边界回溯最优子序列。
fn todo_text_fuzzy_score(target: &str, query_lower: &str) -> Option<u32> {
    if query_lower.is_empty() {
        return Some(100);
    }
    let lower = target.to_lowercase();
    if lower == query_lower {
        return Some(5_000);
    }
    if lower.starts_with(query_lower) {
        let tail_penalty = u32::try_from(lower.len().saturating_sub(query_lower.len()))
            .unwrap_or(u32::MAX)
            .min(500);
        return Some(4_000 - tail_penalty);
    }
    if let Some(pos) = lower.find(query_lower) {
        let pos_penalty = u32::try_from(pos).unwrap_or(u32::MAX).min(500);
        return Some(3_000 - pos_penalty);
    }
    let score = crate::app::markdown::fuzzy::fuzzy_score(query_lower, &lower)?;
    let scaled = 100 + (score.clamp(0.0, 1.0) * 2_390.0).round() as u32;
    Some(scaled.clamp(100, 2_490))
}

fn single_line(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn resolve_in_slice(
    date: &str,
    list: &[TodoRecord],
    binding: &PromptTodoBinding,
) -> Option<ResolvedTodoBinding> {
    match binding {
        PromptTodoBinding::Item(id) => {
            list.iter()
                .find(|item| item.id == *id)
                .map(|record| ResolvedTodoBinding::Item {
                    date: date.to_string(),
                    record: record.clone(),
                })
        }
        PromptTodoBinding::Group(gid) => {
            let start = list
                .iter()
                .position(|item| item.group_id.as_deref() == Some(gid.as_str()))?;
            let range = slice_group_range(list, start);
            if range.len() < 2 {
                return None;
            }
            Some(ResolvedTodoBinding::Group {
                date: date.to_string(),
                group_id: gid.clone(),
                records: list[range].to_vec(),
            })
        }
    }
}

fn collect_slice_candidates(
    date: &str,
    list: &[TodoRecord],
    only_incomplete: bool,
    out: &mut Vec<TodoBindCandidate>,
) {
    let mut index = 0usize;
    while index < list.len() {
        let range = slice_group_range(list, index);
        if range.len() >= 2
            && let Some(gid) = list[range.start].group_id.clone()
        {
            let slice = &list[range.clone()];
            if !only_incomplete || slice.iter().any(|item| item.status != TodoStatus::Done) {
                out.push(TodoBindCandidate::Group {
                    date: date.to_string(),
                    group_id: gid,
                    records: slice.to_vec(),
                });
            }
            index = range.end;
        } else {
            let record = &list[index];
            if !only_incomplete || record.status != TodoStatus::Done {
                out.push(TodoBindCandidate::Item {
                    date: date.to_string(),
                    record: record.clone(),
                });
            }
            index += 1;
        }
    }
}

impl TodoPanel {
    /// 全作用域解析 Prompt 页绑定的 Todo（返回绑定目标及它所在的实际作用域）。
    pub fn resolve_bound_todo_with_scope(
        &self,
        binding: &PromptTodoBinding,
    ) -> Option<(TodoScope, ResolvedTodoBinding)> {
        if let Some(resolved) = resolve_in_slice(&self.selected_date, &self.items, binding) {
            return Some((self.active_scope.clone(), resolved));
        }
        for (date, list) in &self.other_dates {
            if let Some(resolved) = resolve_in_slice(date, list, binding) {
                return Some((self.active_scope.clone(), resolved));
            }
        }
        for (scope, dates) in &self.other_scopes {
            for (date, list) in dates {
                if let Some(resolved) = resolve_in_slice(date, list, binding) {
                    return Some((scope.clone(), resolved));
                }
            }
        }
        None
    }

    /// 解析 Prompt 页绑定的 Todo（全作用域查找）。
    pub fn resolve_bound_todo(&self, binding: &PromptTodoBinding) -> ResolvedTodoBinding {
        self.resolve_bound_todo_with_scope(binding)
            .map(|(_, resolved)| resolved)
            .unwrap_or(ResolvedTodoBinding::Missing)
    }

    /// 收集指定作用域今天（`today_date`）的 `/addTodo` 候选（聚合组合并为一条）。
    ///
    /// 只改变展示顺序，不改写列表与持久化 `position`：聚合组作为不可分割块，按
    /// `(状态 InProgress → Todo → Done, 组内最高优先级, 块首 position, 块首 id)` 升序。
    pub fn bind_candidates_for_scope(&self, scope: &TodoScope) -> Vec<TodoBindCandidate> {
        let mut out = Vec::new();
        if *scope == self.active_scope {
            if self.selected_date == self.today_date {
                collect_slice_candidates(&self.today_date, &self.items, false, &mut out);
            } else if let Some(today_items) = self.other_dates.get(&self.today_date) {
                collect_slice_candidates(&self.today_date, today_items, false, &mut out);
            }
        } else if let Some(today_items) = self
            .other_scopes
            .get(scope)
            .and_then(|dates| dates.get(&self.today_date))
        {
            collect_slice_candidates(&self.today_date, today_items, false, &mut out);
        }
        out.sort_by(|left, right| {
            left.status()
                .sort_rank()
                .cmp(&right.status().sort_rank())
                .then_with(|| left.priority().cmp(&right.priority()))
                .then_with(|| left.first_position().cmp(&right.first_position()))
                .then_with(|| left.first_id().cmp(right.first_id()))
        });
        out
    }

    /// 收集 `/addTodo` 选择器候选：默认取当前活跃作用域今天（`today_date`）的全部条目；
    /// 同一聚合组始终折叠为一条候选。
    pub fn bind_candidates(&self) -> Vec<TodoBindCandidate> {
        self.bind_candidates_for_scope(&self.active_scope)
    }

    /// 全作用域设定绑定 Todo（单条或其所在聚合组）的目标状态并返回所有发生变更的记录（携带各自 `workspace_key`）。
    pub fn set_bound_status(
        &mut self,
        binding: &PromptTodoBinding,
        next_status: TodoStatus,
    ) -> Vec<TodoRecord> {
        let today = self.today_date.clone();
        if let Some(range) = find_binding_range(&self.items, binding) {
            return apply_status_to_range(&mut self.items[range], next_status, &today);
        }
        for list in self.other_dates.values_mut() {
            if let Some(range) = find_binding_range(list, binding) {
                return apply_status_to_range(&mut list[range], next_status, &today);
            }
        }
        for dates in self.other_scopes.values_mut() {
            for list in dates.values_mut() {
                if let Some(range) = find_binding_range(list, binding) {
                    return apply_status_to_range(&mut list[range], next_status, &today);
                }
            }
        }
        Vec::new()
    }

    /// 跳转到绑定 Todo 所在的实际作用域与日期并选中高亮目标条目（自动退出列表管理视图）；失效返回 false。
    pub fn jump_to_bound(&mut self, binding: &PromptTodoBinding) -> bool {
        let Some((scope, resolved)) = self.resolve_bound_todo_with_scope(binding) else {
            return false;
        };
        let (date, target_id) = match resolved {
            ResolvedTodoBinding::Item { date, record } => (date, record.id),
            ResolvedTodoBinding::Group { date, records, .. } => {
                let Some(first) = records.first() else {
                    return false;
                };
                (date, first.id.clone())
            }
            ResolvedTodoBinding::Missing => return false,
        };
        self.set_view_mode(TodoViewMode::Items);
        if scope != *self.active_scope() {
            let next_mode = match &scope {
                TodoScope::Global => TodoScopeMode::PinnedGlobal,
                TodoScope::Workspace(path) => TodoScopeMode::ExplicitWorkspace(path.clone()),
            };
            self.set_scope_mode(next_mode);
            self.select_scope(scope);
        }
        if date != self.selected_date {
            self.select_date(date);
        }
        let Some(index) = self.items.iter().position(|item| item.id == target_id) else {
            return false;
        };
        self.selected = Some(index);
        self.follow_selected = true;
        self.scroll_into_view(self.rows);
        true
    }
}

fn find_binding_range(
    list: &[TodoRecord],
    binding: &PromptTodoBinding,
) -> Option<std::ops::Range<usize>> {
    match binding {
        PromptTodoBinding::Item(id) => list
            .iter()
            .position(|item| item.id == *id)
            .map(|idx| slice_group_range(list, idx)),
        PromptTodoBinding::Group(gid) => list
            .iter()
            .position(|item| item.group_id.as_deref() == Some(gid.as_str()))
            .map(|idx| slice_group_range(list, idx))
            .filter(|range| range.len() >= 2),
    }
}

fn apply_status_to_range(
    slice: &mut [TodoRecord],
    next_status: TodoStatus,
    today: &str,
) -> Vec<TodoRecord> {
    if slice.iter().all(|item| item.status == next_status) {
        return Vec::new();
    }
    let completed_date = (next_status == TodoStatus::Done).then(|| today.to_string());
    let mut updated = Vec::with_capacity(slice.len());
    for item in slice {
        item.status = next_status;
        item.completed_date = completed_date.clone();
        updated.push(item.clone());
    }
    updated
}
