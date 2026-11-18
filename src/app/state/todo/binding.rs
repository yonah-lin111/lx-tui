//! Prompt 页绑定的 Todo 解析、候选列表构建、跨日状态切换与跳转定位。

use crate::db::PromptTodoBinding;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

use super::TodoPanel;
use super::group::slice_group_range;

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

    /// 单行展示摘要：单条为原文，聚合组以 ` / ` 串联各成员文本。
    pub fn summary_text(&self) -> String {
        match self {
            Self::Item { record, .. } => single_line(&record.text),
            Self::Group { records, .. } => records
                .iter()
                .map(|r| single_line(&r.text))
                .collect::<Vec<_>>()
                .join(" / "),
        }
    }

    /// 是否命中关键词（大小写不敏感子串；聚合组任一成员或汇总命中即算）。
    pub fn matches_query(&self, query: &str) -> bool {
        let needle = query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return true;
        }
        match self {
            Self::Item { record, .. } => record.text.to_ascii_lowercase().contains(&needle),
            Self::Group { records, .. } => {
                records
                    .iter()
                    .any(|r| r.text.to_ascii_lowercase().contains(&needle))
                    || self.summary_text().to_ascii_lowercase().contains(&needle)
            }
        }
    }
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
    /// 解析 Prompt 页绑定的 Todo（先查当前日期，再查其他日期归档）。
    pub fn resolve_bound_todo(&self, binding: &PromptTodoBinding) -> ResolvedTodoBinding {
        if let Some(resolved) = resolve_in_slice(&self.selected_date, &self.items, binding) {
            return resolved;
        }
        for (date, list) in &self.other_dates {
            if let Some(resolved) = resolve_in_slice(date, list, binding) {
                return resolved;
            }
        }
        ResolvedTodoBinding::Missing
    }

    /// 收集 `/todo` 选择器候选：
    /// 1. 当前查看日期的全部条目；
    /// 2. 今天（若与当前查看日期不同）的全部条目；
    /// 3. 其余日期（按日期倒序）的未完成条目。
    ///
    /// 同一聚合组始终折叠为一条候选。
    pub fn bind_candidates(&self) -> Vec<TodoBindCandidate> {
        let mut out = Vec::new();
        collect_slice_candidates(&self.selected_date, &self.items, false, &mut out);
        if self.today_date != self.selected_date
            && let Some(today_items) = self.other_dates.get(&self.today_date)
        {
            collect_slice_candidates(&self.today_date, today_items, false, &mut out);
        }
        for (date, list) in self.other_dates.iter().rev() {
            if date == &self.selected_date || date == &self.today_date {
                continue;
            }
            collect_slice_candidates(date, list, true, &mut out);
        }
        out
    }

    /// 同步设定绑定 Todo（单条或其所在聚合组）的目标状态并返回所有发生变更的记录。
    pub fn set_bound_status(
        &mut self,
        binding: &PromptTodoBinding,
        next_status: TodoStatus,
    ) -> Vec<TodoRecord> {
        let today = self.today_date.clone();
        let current_range = match binding {
            PromptTodoBinding::Item(id) => self
                .items
                .iter()
                .position(|item| item.id == *id)
                .map(|idx| slice_group_range(&self.items, idx)),
            PromptTodoBinding::Group(gid) => self
                .items
                .iter()
                .position(|item| item.group_id.as_deref() == Some(gid.as_str()))
                .map(|idx| slice_group_range(&self.items, idx))
                .filter(|range| range.len() >= 2),
        };
        if let Some(range) = current_range {
            return apply_status_to_range(&mut self.items[range], next_status, &today);
        }
        for list in self.other_dates.values_mut() {
            let range = match binding {
                PromptTodoBinding::Item(id) => list
                    .iter()
                    .position(|item| item.id == *id)
                    .map(|idx| slice_group_range(list, idx)),
                PromptTodoBinding::Group(gid) => list
                    .iter()
                    .position(|item| item.group_id.as_deref() == Some(gid.as_str()))
                    .map(|idx| slice_group_range(list, idx))
                    .filter(|range| range.len() >= 2),
            };
            if let Some(range) = range {
                return apply_status_to_range(&mut list[range], next_status, &today);
            }
        }
        Vec::new()
    }

    /// 跳转到绑定 Todo 所在日期并选中高亮目标条目（聚合组定位到首条）；失效返回 false。
    pub fn jump_to_bound(&mut self, binding: &PromptTodoBinding) -> bool {
        let (date, target_id) = match self.resolve_bound_todo(binding) {
            ResolvedTodoBinding::Item { date, record } => (date, record.id),
            ResolvedTodoBinding::Group { date, records, .. } => {
                let Some(first) = records.first() else {
                    return false;
                };
                (date, first.id.clone())
            }
            ResolvedTodoBinding::Missing => return false,
        };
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
