//! Todo 条目/聚合组与跨工作区 Prompt 页绑定的内存索引、绑定判定与 `Open prompt` 目标解析。
//!
//! 已保存页的索引是数据库快照（启动时全量载入，绑定/解绑/删页时同步更新）；
//! 已载入树与临时提示词是实时真源，查询时覆盖同一工作区的快照，避免异步落库造成陈旧。

use std::path::PathBuf;

use crate::app::prompt::PromptPageId;
use crate::app::state::AppState;
use crate::db::PromptTodoBinding;
use crate::db::PromptTodoPageBinding;
use crate::db::todo::TodoRecord;

use super::TodoPanel;

/// `Open prompt` 解析出的 Prompt 页目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TodoPromptTarget {
    /// 已保存页：`workspace` 为已打开工作区索引，工作区未打开时为 None。
    Saved {
        workspace: Option<usize>,
        workspace_path: PathBuf,
        prompt_id: i64,
        page_id: i64,
        /// 目标工作区的提示词树是否已载入（未载入时需延迟到载入后打开）。
        loaded: bool,
    },
    /// 仅存在于内存的临时提示词页。
    Temp {
        workspace: usize,
        temp_id: u64,
        page_id: u64,
    },
}

impl TodoPromptTarget {
    /// 页 id 的数值形式（排序平手时取新页优先）。
    fn page_order(&self) -> i128 {
        match self {
            Self::Saved { page_id, .. } => i128::from(*page_id),
            Self::Temp { page_id, .. } => i128::from(*page_id),
        }
    }
}

/// 候选页的排序键：工作区优先级 → 来源（临时 > 实时树 > DB 快照）→ 最后修改时间。
struct PromptCandidate {
    workspace_rank: u8,
    source_rank: u8,
    updated_at: i64,
    target: TodoPromptTarget,
}

impl PromptCandidate {
    fn sort_key(&self) -> (u8, u8, std::cmp::Reverse<i64>, std::cmp::Reverse<i128>) {
        (
            self.workspace_rank,
            self.source_rank,
            std::cmp::Reverse(self.updated_at),
            std::cmp::Reverse(self.target.page_order()),
        )
    }
}

impl TodoPanel {
    /// 整体替换已保存 Prompt 页绑定快照（启动加载）。
    pub fn replace_saved_prompt_bindings(&mut self, bindings: Vec<PromptTodoPageBinding>) {
        self.saved_prompt_bindings = bindings;
        self.sort_saved_prompt_bindings();
    }

    /// 已保存 Prompt 页绑定快照。
    pub fn saved_prompt_bindings(&self) -> &[PromptTodoPageBinding] {
        &self.saved_prompt_bindings
    }

    /// 写入或清除单页快照（`binding == None` 时移除）。
    pub fn set_saved_prompt_binding(
        &mut self,
        workspace_path: PathBuf,
        prompt_id: i64,
        page_id: i64,
        binding: Option<PromptTodoBinding>,
        updated_at: i64,
    ) {
        self.saved_prompt_bindings
            .retain(|entry| entry.page_id != page_id);
        if let Some(binding) = binding {
            self.saved_prompt_bindings.push(PromptTodoPageBinding {
                workspace_path,
                prompt_id,
                page_id,
                binding,
                updated_at,
            });
            self.sort_saved_prompt_bindings();
        }
    }

    /// 移除某页的快照（页被删除）。
    pub fn remove_saved_prompt_page(&mut self, page_id: i64) {
        self.saved_prompt_bindings
            .retain(|entry| entry.page_id != page_id);
    }

    /// 移除某条提示词的全部页快照（条目被删除）。
    pub fn remove_saved_prompt(&mut self, prompt_id: i64) {
        self.saved_prompt_bindings
            .retain(|entry| entry.prompt_id != prompt_id);
    }

    /// 移除匹配任一 Todo 绑定目标的快照（批量解绑）。
    pub fn remove_saved_prompt_bindings_for_targets(&mut self, targets: &[PromptTodoBinding]) {
        self.saved_prompt_bindings
            .retain(|entry| !targets.contains(&entry.binding));
    }

    /// 移除命中 targets 的快照，但保留指定页（当前正在设置绑定的页）。
    pub fn remove_saved_prompt_bindings_for_targets_except(
        &mut self,
        targets: &[PromptTodoBinding],
        keep_page: Option<i64>,
    ) {
        self.saved_prompt_bindings
            .retain(|entry| keep_page == Some(entry.page_id) || !targets.contains(&entry.binding));
    }

    /// 批量移除指定页的快照（被抢占的旧页）。
    pub fn remove_saved_prompt_pages(&mut self, page_ids: &[i64]) {
        if page_ids.is_empty() {
            return;
        }
        self.saved_prompt_bindings
            .retain(|entry| !page_ids.contains(&entry.page_id));
    }

    /// 用某工作区树重载后的真实页绑定替换该工作区的快照（保留其它工作区）。
    pub fn replace_saved_prompt_bindings_for_workspace(
        &mut self,
        workspace_path: &std::path::Path,
        bindings: Vec<PromptTodoPageBinding>,
    ) {
        self.saved_prompt_bindings
            .retain(|entry| entry.workspace_path != workspace_path);
        self.saved_prompt_bindings.extend(bindings);
        self.sort_saved_prompt_bindings();
    }

    fn sort_saved_prompt_bindings(&mut self) {
        self.saved_prompt_bindings.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.page_id.cmp(&left.page_id))
        });
    }

    /// 全作用域按 id 查条目。
    pub fn record_by_id(&self, id: &str) -> Option<&TodoRecord> {
        self.items
            .iter()
            .find(|record| record.id == id)
            .or_else(|| {
                self.other_dates
                    .values()
                    .flatten()
                    .find(|record| record.id == id)
            })
            .or_else(|| {
                self.other_scopes
                    .values()
                    .flat_map(|dates| dates.values())
                    .flatten()
                    .find(|record| record.id == id)
            })
    }

    /// 聚合组全部成员 id（全作用域查找；不含组外条目）。
    fn group_member_ids(&self, group_id: &str) -> Vec<String> {
        if group_id.trim().is_empty() {
            return Vec::new();
        }
        let matches = |record: &&TodoRecord| record.group_id.as_deref() == Some(group_id);
        self.items
            .iter()
            .chain(self.other_dates.values().flatten())
            .chain(
                self.other_scopes
                    .values()
                    .flat_map(|dates| dates.values())
                    .flatten(),
            )
            .filter(matches)
            .map(|record| record.id.clone())
            .collect()
    }

    /// 条目对应的全部持久化绑定目标：独立条目为 `Item(id)`；
    /// 聚合组为 `Group(group_id)` 加全部成员的 `Item(id)`（散落的成员绑定也算命中）。
    pub fn binding_targets_for_record(&self, record: &TodoRecord) -> Vec<PromptTodoBinding> {
        let mut targets = Vec::new();
        if let Some(group_id) = record
            .group_id
            .as_deref()
            .filter(|group_id| !group_id.trim().is_empty())
        {
            push_unique(&mut targets, PromptTodoBinding::Group(group_id.to_string()));
            for member in self.group_member_ids(group_id) {
                push_unique(&mut targets, PromptTodoBinding::Item(member));
            }
        }
        push_unique(&mut targets, PromptTodoBinding::Item(record.id.clone()));
        targets
    }

    /// 把单个绑定目标展开为完整冲突等价类（自身、聚合组与全部成员 `Item`）。
    ///
    /// 已删除/不存在的条目只能按精确目标匹配。
    pub fn binding_targets_for_binding(
        &self,
        binding: &PromptTodoBinding,
    ) -> Vec<PromptTodoBinding> {
        match binding {
            PromptTodoBinding::Group(group_id) => {
                let mut targets = vec![PromptTodoBinding::Group(group_id.clone())];
                if !group_id.trim().is_empty() {
                    for member in self.group_member_ids(group_id) {
                        push_unique(&mut targets, PromptTodoBinding::Item(member));
                    }
                }
                targets
            }
            PromptTodoBinding::Item(id) => self
                .record_by_id(id)
                .map(|record| self.binding_targets_for_record(record))
                .unwrap_or_else(|| vec![PromptTodoBinding::Item(id.clone())]),
        }
    }
}

fn push_unique(targets: &mut Vec<PromptTodoBinding>, binding: PromptTodoBinding) {
    if !targets.contains(&binding) {
        targets.push(binding);
    }
}

impl AppState {
    /// 清除所有工作区内存树/临时页中命中 targets 的绑定，返回是否变化与被清掉的已保存页 id。
    ///
    /// `keep_saved_page` / `keep_temp` 用于排除当前正在设置绑定的页。
    pub(crate) fn clear_prompt_bindings_for_targets(
        &mut self,
        targets: &[PromptTodoBinding],
        keep_saved_page: Option<i64>,
        keep_temp: Option<(usize, u64, u64)>,
    ) -> (bool, Vec<i64>) {
        if targets.is_empty() {
            return (false, Vec::new());
        }
        let mut changed = false;
        let mut cleared_saved = Vec::new();
        for (workspace_index, workspace) in self.workspaces.iter_mut().enumerate() {
            let panel = &mut workspace.prompt_panel;
            let item_ids: Vec<i64> = panel.tree.items().iter().map(|item| item.id).collect();
            for item_id in item_ids {
                let Some(item) = panel.tree.item_mut(item_id) else {
                    continue;
                };
                for page in &mut item.pages {
                    let PromptPageId::Saved(page_id) = page.id else {
                        continue;
                    };
                    if keep_saved_page == Some(page_id) {
                        continue;
                    }
                    if page
                        .todo_binding
                        .as_ref()
                        .is_some_and(|binding| targets.contains(binding))
                    {
                        page.todo_binding = None;
                        if !cleared_saved.contains(&page_id) {
                            cleared_saved.push(page_id);
                        }
                        changed = true;
                    }
                }
            }
            let temp_ids: Vec<u64> = panel.temps().iter().map(|temp| temp.id).collect();
            for temp_id in temp_ids {
                let Some(temp) = panel.temp_mut(temp_id) else {
                    continue;
                };
                for page in &mut temp.pages {
                    let PromptPageId::Temp(page_id) = page.id else {
                        continue;
                    };
                    if keep_temp == Some((workspace_index, temp_id, page_id)) {
                        continue;
                    }
                    if page
                        .todo_binding
                        .as_ref()
                        .is_some_and(|binding| targets.contains(binding))
                    {
                        page.todo_binding = None;
                        changed = true;
                    }
                }
            }
        }
        (changed, cleared_saved)
    }

    /// 清除所有工作区已载入内存树中命中 targets 的已保存页绑定（不动 Temp 页），
    /// 返回被清掉的已保存页 id（供 DB 事务/异步重载后的内存同步）。
    pub(crate) fn clear_saved_prompt_bindings_for_targets(
        &mut self,
        targets: &[PromptTodoBinding],
    ) -> Vec<i64> {
        if targets.is_empty() {
            return Vec::new();
        }
        let mut cleared = Vec::new();
        for workspace in &mut self.workspaces {
            let item_ids: Vec<i64> = workspace
                .prompt_panel
                .tree
                .items()
                .iter()
                .map(|item| item.id)
                .collect();
            for item_id in item_ids {
                let Some(item) = workspace.prompt_panel.tree.item_mut(item_id) else {
                    continue;
                };
                for page in &mut item.pages {
                    let PromptPageId::Saved(page_id) = page.id else {
                        continue;
                    };
                    if page
                        .todo_binding
                        .as_ref()
                        .is_some_and(|binding| targets.contains(binding))
                    {
                        page.todo_binding = None;
                        if !cleared.contains(&page_id) {
                            cleared.push(page_id);
                        }
                    }
                }
            }
        }
        cleared
    }

    /// 按已保存页 id 清除所有工作区内存树里的绑定（DB 侧已被事务清除后的同步）。
    pub(crate) fn clear_saved_prompt_bindings_for_pages(&mut self, page_ids: &[i64]) -> bool {
        if page_ids.is_empty() {
            return false;
        }
        let mut changed = false;
        for workspace in &mut self.workspaces {
            let item_ids: Vec<i64> = workspace
                .prompt_panel
                .tree
                .items()
                .iter()
                .map(|item| item.id)
                .collect();
            for item_id in item_ids {
                let Some(item) = workspace.prompt_panel.tree.item_mut(item_id) else {
                    continue;
                };
                for page in &mut item.pages {
                    let PromptPageId::Saved(page_id) = page.id else {
                        continue;
                    };
                    if page_ids.contains(&page_id) && page.todo_binding.is_some() {
                        page.todo_binding = None;
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    /// 判定给定单个 `binding` 是否命中该 `/addTodo` 候选（单条或聚合组任一成员）。
    pub(crate) fn binding_matches_candidate(
        &self,
        candidate: &super::binding::TodoBindCandidate,
        binding: &PromptTodoBinding,
    ) -> bool {
        match candidate {
            super::binding::TodoBindCandidate::Item { record, .. } => {
                binding_matches_record(&self.todo, record, binding)
            }
            super::binding::TodoBindCandidate::Group {
                group_id, records, ..
            } => {
                matches!(binding, PromptTodoBinding::Group(gid) if gid == group_id)
                    || records
                        .iter()
                        .any(|record| binding_matches_record(&self.todo, record, binding))
            }
        }
    }

    /// 判定该 `/addTodo` 候选是否已被任意 Prompt 页绑定（与右侧 `Todo` 面板完全同源：
    /// 覆盖全部已打开工作区的权威 Prompt 树、临时页以及已关闭工作区的 DB 绑定索引）。
    pub(crate) fn is_todo_candidate_bound(
        &self,
        candidate: &super::binding::TodoBindCandidate,
    ) -> bool {
        match candidate {
            super::binding::TodoBindCandidate::Item { record, .. } => {
                self.is_todo_record_bound(record)
            }
            // 同组全员共用同一 group_id，binding_matches_record 已按等价类匹配，取首个代表成员即可。
            super::binding::TodoBindCandidate::Group { records, .. } => records
                .first()
                .is_some_and(|record| self.is_todo_record_bound(record)),
        }
    }

    /// 条目（或所属聚合组任一成员）是否绑定到至少一个 Prompt 页。
    pub fn is_todo_record_bound(&self, record: &TodoRecord) -> bool {
        for workspace in &self.workspaces {
            if authoritative_tree(workspace) {
                for item in workspace.prompt_panel.tree.items() {
                    for page in &item.pages {
                        if page.id.saved().is_some()
                            && page.todo_binding.as_ref().is_some_and(|binding| {
                                binding_matches_record(&self.todo, record, binding)
                            })
                        {
                            return true;
                        }
                    }
                }
            }
            for temp in workspace.prompt_panel.temps() {
                for page in &temp.pages {
                    if matches!(page.id, PromptPageId::Temp(_))
                        && page.todo_binding.as_ref().is_some_and(|binding| {
                            binding_matches_record(&self.todo, record, binding)
                        })
                    {
                        return true;
                    }
                }
            }
        }
        for entry in self.todo.saved_prompt_bindings() {
            if !binding_matches_record(&self.todo, record, &entry.binding) {
                continue;
            }
            let open_index = open_workspace_for(self, &entry.workspace_path);
            if open_index.is_some_and(|index| authoritative_tree(&self.workspaces[index])) {
                continue;
            }
            return true;
        }
        false
    }

    /// 解析 `Open prompt` 的最佳目标：当前工作区优先，其次其它已打开工作区，最后未打开工作区；
    /// 同级内临时页 > 实时树 > DB 快照，再按 `updated_at` 降序。
    pub fn todo_prompt_target(&self, record: &TodoRecord) -> Option<TodoPromptTarget> {
        let targets = self.todo.binding_targets_for_record(record);
        let mut candidates = self.prompt_candidates_for_targets(&targets);
        candidates.sort_by_key(PromptCandidate::sort_key);
        candidates
            .into_iter()
            .next()
            .map(|candidate| candidate.target)
    }

    fn prompt_candidates_for_targets(&self, targets: &[PromptTodoBinding]) -> Vec<PromptCandidate> {
        let mut candidates = Vec::new();
        for (index, workspace) in self.workspaces.iter().enumerate() {
            let workspace_rank =
                u8::from(index != self.active_workspace && index != self.prompt_workspace());
            let workspace_path = workspace.repo_key().map(PathBuf::from);
            if authoritative_tree(workspace) {
                for item in workspace.prompt_panel.tree.items() {
                    for page in &item.pages {
                        let Some(binding) = page.todo_binding.as_ref() else {
                            continue;
                        };
                        if !targets.contains(binding) {
                            continue;
                        }
                        let Some(page_id) = page.id.saved() else {
                            continue;
                        };
                        candidates.push(PromptCandidate {
                            workspace_rank,
                            source_rank: 1,
                            updated_at: page.updated_at,
                            target: TodoPromptTarget::Saved {
                                workspace: Some(index),
                                workspace_path: workspace_path.clone().unwrap_or_default(),
                                prompt_id: item.id,
                                page_id,
                                loaded: true,
                            },
                        });
                    }
                }
            }
            for temp in workspace.prompt_panel.temps() {
                for page in &temp.pages {
                    let Some(binding) = page.todo_binding.as_ref() else {
                        continue;
                    };
                    if !targets.contains(binding) {
                        continue;
                    }
                    let PromptPageId::Temp(page_id) = page.id else {
                        continue;
                    };
                    candidates.push(PromptCandidate {
                        workspace_rank,
                        source_rank: 0,
                        updated_at: 0,
                        target: TodoPromptTarget::Temp {
                            workspace: index,
                            temp_id: temp.id,
                            page_id,
                        },
                    });
                }
            }
        }
        for entry in self.todo.saved_prompt_bindings() {
            if !targets.contains(&entry.binding) {
                continue;
            }
            let open_index = open_workspace_for(self, &entry.workspace_path);
            if open_index.is_some_and(|index| authoritative_tree(&self.workspaces[index])) {
                continue;
            }
            let workspace_rank = open_index.map_or(2, |index| {
                u8::from(index != self.active_workspace && index != self.prompt_workspace())
            });
            candidates.push(PromptCandidate {
                workspace_rank,
                source_rank: 2,
                updated_at: entry.updated_at,
                target: TodoPromptTarget::Saved {
                    workspace: open_index,
                    workspace_path: entry.workspace_path.clone(),
                    prompt_id: entry.prompt_id,
                    page_id: entry.page_id,
                    loaded: false,
                },
            });
        }
        candidates
    }
}

/// 判定单条 Prompt 绑定是否命中给定 Todo 条目（或其所属聚合组任一成员），零分配。
fn binding_matches_record(
    todo: &TodoPanel,
    record: &TodoRecord,
    binding: &PromptTodoBinding,
) -> bool {
    match binding {
        PromptTodoBinding::Group(group_id) => record.group_id.as_deref() == Some(group_id.as_str()),
        PromptTodoBinding::Item(item_id) => {
            if item_id == &record.id {
                return true;
            }
            let Some(group_id) = record.group_id.as_deref() else {
                return false;
            };
            todo.items
                .iter()
                .chain(todo.other_dates.values().flatten())
                .chain(
                    todo.other_scopes
                        .values()
                        .flat_map(|dates| dates.values())
                        .flatten(),
                )
                .any(|candidate| {
                    candidate.id == *item_id && candidate.group_id.as_deref() == Some(group_id)
                })
        }
    }
}

/// 提示词树是否为该工作区的权威快照（已载入且键匹配）。
fn authoritative_tree(workspace: &crate::app::state::Workspace) -> bool {
    workspace.prompt_panel.loaded
        && workspace.prompt_panel.loaded_key.as_deref() == workspace.repo_key()
}

/// 按 prompt 键查找已打开工作区；优先激活/显示中的工作区。
fn open_workspace_for(state: &AppState, path: &std::path::Path) -> Option<usize> {
    let mut fallback = None;
    for (index, workspace) in state.workspaces.iter().enumerate() {
        if workspace.repo_key() != Some(path) {
            continue;
        }
        if index == state.active_workspace || index == state.prompt_workspace() {
            return Some(index);
        }
        fallback.get_or_insert(index);
    }
    fallback
}

#[cfg(test)]
mod tests;
