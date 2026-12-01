//! Todo 多作用域类型定义与纯内存跨作用域读写原语。
//!
//! 维护二维存储 `(TodoScope, entry_date)` 严格不变式：
//! - `other_scopes` 永不包含 `active_scope`；
//! - `other_dates` 永不包含 `selected_date`；
//! - 所有日期切片均满足 `position == index as i64` 与聚合组连续/非单成员归拢；
//! - 每条记录的 `workspace_key` 恒等于所属桶 `scope.to_db_key()`。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub use crate::db::todo::GLOBAL_WORKSPACE_KEY;
use crate::db::todo::{TodoRecord, TodoStatus, resolve_collision_group_id};

use super::TodoPanel;
use super::group::{normalize_slice_groups_and_positions, slice_group_range};

/// Todo 面板所属作用域。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum TodoScope {
    #[default]
    Global,
    /// 工作区规范化路径键（与 `Workspace::repo_key()` 一致：Git 为 `repo_root`，非 Git 为 `cwd`）。
    Workspace(PathBuf),
}

impl TodoScope {
    /// 由数据库 `workspace_key` 文本还原作用域（空串或全空白映射为 `Global`）。
    pub fn from_db_key(key: &str) -> Self {
        let trimmed = key.trim();
        if trimmed.is_empty() {
            Self::Global
        } else {
            Self::Workspace(PathBuf::from(trimmed))
        }
    }

    /// 转为数据库持久化使用的 `workspace_key` 文本（`Global` 为空串 `""`）。
    pub fn to_db_key(&self) -> String {
        match self {
            Self::Global => String::new(),
            Self::Workspace(path) => path.to_string_lossy().into_owned(),
        }
    }

    /// 是否为全局作用域。
    pub fn is_global(&self) -> bool {
        matches!(self, Self::Global)
    }

    /// 若为工作区作用域，返回其规范化路径键。
    pub fn workspace_path(&self) -> Option<&Path> {
        match self {
            Self::Global => None,
            Self::Workspace(path) => Some(path.as_path()),
        }
    }
}

/// Todo 面板的作用域跟踪策略。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TodoScopeMode {
    /// 默认：跟随 `state.prompt_workspace()`（未 `[pin]` 时随侧栏激活工作区变化，已 `[pin]` 时留在被钉住的工作区）。
    #[default]
    FollowWorkspace,
    /// 用户显式切入 Global：侧栏切换工作区时保持停留，直到重新选定工作区。
    PinnedGlobal,
    /// 用户在列表中显式切入某特定工作区；若在侧栏主动切换工作区且未 `[pin]`，恢复 `FollowWorkspace`。
    ExplicitWorkspace(PathBuf),
}

/// Todo 面板当前显示的视图模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TodoViewMode {
    /// 常规按日待办列表视图（含 7 日周带、顺延横幅、待办条目）。
    #[default]
    Items,
    /// 作用域列表管理视图（搜索框 + Global + 工作区列表 + 计数 + 右键管理）。
    ScopeList,
}

/// 列表管理视图中的单行快照（只读投影，由 `update` 层基于内存状态计算，UI 绝不做 IO）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoScopeRow {
    pub scope: TodoScope,
    /// 显示名：`Global` 或工作区名。
    pub label: String,
    /// 是否属于当前未打开的历史工作区。
    pub closed: bool,
    /// 是否为远程工作区作用域。
    pub is_remote: bool,
    /// 是否为 Todo 面板当前正在查看的作用域。
    pub current: bool,
    /// 该作用域下所有日期的未完成条目数（`status != Done`）。
    pub open_count: usize,
    /// 该作用域下所有日期的总条目数。
    pub total_count: usize,
}

/// 列表管理视图交互态（内嵌于 `TodoPanel`）。
#[derive(Debug, Default)]
pub struct TodoScopeListState {
    pub search: crate::app::overlay::TextInput,
    pub selected: usize,
    pub scroll: usize,
    pub hover: Option<usize>,
    pub scroll_drag: Option<u16>,
    pub visible_rows: usize,
}

impl TodoPanel {
    /// 当前正在查看的作用域。
    pub fn active_scope(&self) -> &TodoScope {
        &self.active_scope
    }

    /// 当前作用域对应的数据库 `workspace_key` 字符串。
    pub fn active_workspace_key(&self) -> String {
        self.active_scope.to_db_key()
    }

    /// 当前作用域跟踪策略。
    pub fn scope_mode(&self) -> &TodoScopeMode {
        &self.scope_mode
    }

    /// 设定作用域跟踪策略。
    pub fn set_scope_mode(&mut self, mode: TodoScopeMode) {
        self.scope_mode = mode;
    }

    /// 当前面板视图模式（`Items` / `ScopeList`）。
    pub fn view_mode(&self) -> TodoViewMode {
        self.view_mode
    }

    /// 切换面板视图模式（`Items` / `ScopeList`）。
    pub fn set_view_mode(&mut self, mode: TodoViewMode) {
        self.view_mode = mode;
    }

    /// 切换当前活跃作用域（保留 `selected_date`）；返回是否发生了作用域变更。
    ///
    /// 维持严格不变量：`other_scopes` 不含 `active_scope`，`other_dates` 不含 `selected_date`，
    /// 切换后复位瞬时编辑/滚动/撤销态，并保留各作用域独立的顺延忽略状态。
    pub fn select_scope(&mut self, target: TodoScope) -> bool {
        if target == self.active_scope {
            return false;
        }
        // 1. 结算当前作用域：将 `items` 归档回 `other_dates`，再整体存回 `other_scopes`。
        let old_scope = std::mem::replace(&mut self.active_scope, target.clone());
        let mut old_dates = std::mem::take(&mut self.other_dates);
        let mut old_items = std::mem::take(&mut self.items);
        if !old_items.is_empty() {
            normalize_slice_groups_and_positions(
                &mut old_items,
                &self.selected_date,
                &self.today_date,
            );
            old_dates.insert(self.selected_date.clone(), old_items);
        } else {
            old_dates.remove(&self.selected_date);
        }
        old_dates.retain(|_, list| !list.is_empty());
        if !old_dates.is_empty() {
            self.other_scopes.insert(old_scope, old_dates);
        } else {
            self.other_scopes.remove(&old_scope);
        }

        // 2. 载入目标作用域并按当前 `selected_date` 切出活跃日切片。
        let mut next_dates = self.other_scopes.remove(&target).unwrap_or_default();
        self.items = next_dates.remove(&self.selected_date).unwrap_or_default();
        next_dates.retain(|_, list| !list.is_empty());
        self.other_dates = next_dates;
        self.normalize_positions();

        // 3. 复位瞬时编辑、撤销与视口态。
        self.selected = (!self.items.is_empty()).then_some(0);
        self.scroll = 0;
        self.editing = None;
        self.undo = None;
        self.pending_g = false;
        self.item_rows.clear();
        self.follow_selected = true;
        true
    }

    /// 统计所有含至少 1 条 Todo 的作用域计数：`(open_count, total_count)`（跨全日期汇总）。
    pub fn scope_counts(&self) -> BTreeMap<TodoScope, (usize, usize)> {
        let mut counts = BTreeMap::new();
        let (mut active_open, mut active_total) = count_slice(&self.items);
        for list in self.other_dates.values() {
            let (open, total) = count_slice(list);
            active_open += open;
            active_total += total;
        }
        if active_total > 0 {
            counts.insert(self.active_scope.clone(), (active_open, active_total));
        }

        for (scope, dates) in &self.other_scopes {
            let mut scope_open = 0usize;
            let mut scope_total = 0usize;
            for list in dates.values() {
                let (open, total) = count_slice(list);
                scope_open += open;
                scope_total += total;
            }
            if scope_total > 0 {
                counts.insert(scope.clone(), (scope_open, scope_total));
            }
        }
        counts
    }

    /// 查询指定作用域下已完成（`Done`）条目总数（跨全日期汇总）。
    pub fn scope_completed_count(&self, scope: &TodoScope) -> usize {
        if *scope == self.active_scope {
            let in_items = self
                .items
                .iter()
                .filter(|item| item.status == TodoStatus::Done)
                .count();
            let in_other_dates: usize = self
                .other_dates
                .values()
                .map(|list| {
                    list.iter()
                        .filter(|item| item.status == TodoStatus::Done)
                        .count()
                })
                .sum();
            return in_items + in_other_dates;
        }
        self.other_scopes
            .get(scope)
            .map(|dates| {
                dates
                    .values()
                    .map(|list| {
                        list.iter()
                            .filter(|item| item.status == TodoStatus::Done)
                            .count()
                    })
                    .sum()
            })
            .unwrap_or(0)
    }

    /// 纯内存原子移动指定 ID 列表到目标作用域：
    /// 保留各自 `entry_date` 并追加到目标作用域该日期末尾；
    /// `detach_group = true` 时剥离 `group_id`；`detach_group = false` 时若与目标已有 `group_id`
    /// 碰撞或源作用域存在未移出的同组成员（部分拆组），确定性重映射批次 `group_id`；
    /// 更新 `workspace_key = target.to_db_key()` 并失效撤销槽；
    /// 对受影响的源与目标日期同步执行组归拢、孤儿单成员解散与位置重排。返回实际移动条数。
    pub fn move_items_to_scope(
        &mut self,
        ids: &[String],
        target: &TodoScope,
        detach_group: bool,
    ) -> usize {
        if ids.is_empty() {
            return 0;
        }
        let target_key = target.to_db_key();
        let today = self.today_date.clone();
        let mut moved_records: Vec<(TodoScope, TodoRecord)> = Vec::new();
        let mut active_selected_touched = false;
        let mut active_other_dates_touched: BTreeSet<String> = BTreeSet::new();
        let mut other_scope_dates_touched: BTreeSet<(TodoScope, String)> = BTreeSet::new();

        for id in ids {
            if let Some(pos) = self.items.iter().position(|item| item.id == *id) {
                if self.active_scope == *target {
                    continue;
                }
                let mut record = self.items.remove(pos);
                record.entry_date = self.selected_date.clone();
                active_selected_touched = true;
                moved_records.push((self.active_scope.clone(), record));
                continue;
            }
            let active_other_match = self.other_dates.iter().find_map(|(date, list)| {
                list.iter()
                    .position(|item| item.id == *id)
                    .map(|pos| (date.clone(), pos))
            });
            if let Some((date, pos)) = active_other_match {
                if self.active_scope == *target {
                    continue;
                }
                if let Some(list) = self.other_dates.get_mut(&date) {
                    let mut record = list.remove(pos);
                    record.entry_date = date.clone();
                    active_other_dates_touched.insert(date);
                    moved_records.push((self.active_scope.clone(), record));
                }
                continue;
            }
            let other_match = self.other_scopes.iter().find_map(|(scope, dates)| {
                dates.iter().find_map(|(date, list)| {
                    list.iter()
                        .position(|item| item.id == *id)
                        .map(|pos| (scope.clone(), date.clone(), pos))
                })
            });
            if let Some((src_scope, date, pos)) = other_match {
                if src_scope == *target {
                    continue;
                }
                if let Some(list) = self
                    .other_scopes
                    .get_mut(&src_scope)
                    .and_then(|dates| dates.get_mut(&date))
                {
                    let mut record = list.remove(pos);
                    record.entry_date = date.clone();
                    other_scope_dates_touched.insert((src_scope.clone(), date));
                    moved_records.push((src_scope, record));
                }
            }
        }

        if moved_records.is_empty() {
            return 0;
        }
        let moved_count = moved_records.len();
        self.undo = None;

        if detach_group {
            for (_, record) in &mut moved_records {
                record.group_id = None;
            }
        } else {
            let mut target_gids = BTreeSet::new();
            self.collect_scope_group_ids(target, &mut target_gids);
            let mut occupied = target_gids.clone();
            let mut claimed_target_gids = target_gids;

            let src_scopes: BTreeSet<TodoScope> =
                moved_records.iter().map(|(s, _)| s.clone()).collect();
            let mut remaining_src_gids: BTreeSet<(TodoScope, String)> = BTreeSet::new();
            for src_scope in src_scopes {
                let mut remaining = BTreeSet::new();
                self.collect_scope_group_ids(&src_scope, &mut remaining);
                for gid in remaining {
                    occupied.insert(gid.clone());
                    remaining_src_gids.insert((src_scope.clone(), gid));
                }
            }
            for (_, record) in &mut moved_records {
                if record.group_id.as_deref().is_some_and(str::is_empty) {
                    record.group_id = None;
                }
                if let Some(ref gid) = record.group_id {
                    occupied.insert(gid.clone());
                }
            }
            let mut remapped: BTreeMap<(TodoScope, String, String), String> = BTreeMap::new();
            for (src_scope, record) in &mut moved_records {
                let Some(old_gid) = record.group_id.clone() else {
                    continue;
                };
                let key = (
                    src_scope.clone(),
                    record.entry_date.clone(),
                    old_gid.clone(),
                );
                let final_gid = if let Some(existing) = remapped.get(&key) {
                    existing.clone()
                } else {
                    let needs_remap = claimed_target_gids.contains(&old_gid)
                        || remaining_src_gids.contains(&(src_scope.clone(), old_gid.clone()));
                    let chosen = if needs_remap {
                        resolve_collision_group_id(&old_gid, &mut occupied)
                    } else {
                        old_gid.clone()
                    };
                    claimed_target_gids.insert(chosen.clone());
                    remapped.insert(key, chosen.clone());
                    chosen
                };
                record.group_id = Some(final_gid);
            }
        }

        for (_, mut record) in moved_records {
            record.workspace_key = target_key.clone();
            let date = record.entry_date.clone();
            if *target == self.active_scope {
                if date == self.selected_date {
                    self.items.push(record);
                    active_selected_touched = true;
                } else {
                    self.other_dates
                        .entry(date.clone())
                        .or_default()
                        .push(record);
                    active_other_dates_touched.insert(date);
                }
            } else {
                self.other_scopes
                    .entry(target.clone())
                    .or_default()
                    .entry(date.clone())
                    .or_default()
                    .push(record);
                other_scope_dates_touched.insert((target.clone(), date));
            }
        }

        if active_selected_touched {
            if self
                .editing
                .as_ref()
                .and_then(|edit| edit.target.as_deref())
                .is_some_and(|edit_id| !self.items.iter().any(|item| item.id == edit_id))
            {
                self.editing = None;
            }
            self.normalize_positions();
            self.item_rows.clear();
            self.clamp_selection();
        }
        for date in active_other_dates_touched {
            if let Some(list) = self.other_dates.get_mut(&date) {
                if list.is_empty() {
                    self.other_dates.remove(&date);
                } else {
                    normalize_slice_groups_and_positions(list, &date, &today);
                }
            }
        }
        for (scope, date) in other_scope_dates_touched {
            if let Some(dates) = self.other_scopes.get_mut(&scope) {
                if let Some(list) = dates.get_mut(&date) {
                    if list.is_empty() {
                        dates.remove(&date);
                    } else {
                        normalize_slice_groups_and_positions(list, &date, &today);
                    }
                }
                if dates.is_empty() {
                    self.other_scopes.remove(&scope);
                }
            }
        }
        moved_count
    }

    /// 清空指定作用域下全部已完成（`Done`）条目并重排受影响日期；返回删除条数。
    pub fn clear_scope_completed(&mut self, scope: &TodoScope) -> usize {
        let today = self.today_date.clone();
        if *scope == self.active_scope {
            let before_items = self.items.len();
            self.items.retain(|item| item.status != TodoStatus::Done);
            let removed_items = before_items - self.items.len();
            if removed_items > 0 {
                if self
                    .editing
                    .as_ref()
                    .and_then(|edit| edit.target.as_deref())
                    .is_some_and(|edit_id| !self.items.iter().any(|item| item.id == edit_id))
                {
                    self.editing = None;
                }
                self.normalize_positions();
                self.item_rows.clear();
                self.clamp_selection();
            }
            let mut removed = removed_items;
            let dates: Vec<String> = self.other_dates.keys().cloned().collect();
            for date in dates {
                if let Some(list) = self.other_dates.get_mut(&date) {
                    let before = list.len();
                    list.retain(|item| item.status != TodoStatus::Done);
                    let diff = before - list.len();
                    removed += diff;
                    if list.is_empty() {
                        self.other_dates.remove(&date);
                    } else if diff > 0 {
                        normalize_slice_groups_and_positions(list, &date, &today);
                    }
                }
            }
            if removed > 0 {
                self.undo = None;
            }
            return removed;
        }

        let Some(dates) = self.other_scopes.get_mut(scope) else {
            return 0;
        };
        let mut removed = 0usize;
        let date_keys: Vec<String> = dates.keys().cloned().collect();
        for date in date_keys {
            if let Some(list) = dates.get_mut(&date) {
                let before = list.len();
                list.retain(|item| item.status != TodoStatus::Done);
                let diff = before - list.len();
                removed += diff;
                if list.is_empty() {
                    dates.remove(&date);
                } else if diff > 0 {
                    normalize_slice_groups_and_positions(list, &date, &today);
                }
            }
        }
        if dates.is_empty() {
            self.other_scopes.remove(scope);
        }
        if removed > 0 {
            self.undo = None;
        }
        removed
    }

    /// 清空指定作用域下全部 Todo；返回删除条数。
    pub fn clear_scope_all(&mut self, scope: &TodoScope) -> usize {
        self.dismissed_rollovers.remove(scope);
        if *scope == self.active_scope {
            let removed = self.items.len() + self.other_dates.values().map(Vec::len).sum::<usize>();
            self.items.clear();
            self.other_dates.clear();
            self.selected = None;
            self.scroll = 0;
            self.editing = None;
            self.undo = None;
            self.pending_g = false;
            self.item_rows.clear();
            return removed;
        }
        let removed = self
            .other_scopes
            .remove(scope)
            .map_or(0, |dates| dates.values().map(Vec::len).sum());
        if removed > 0 {
            self.undo = None;
        }
        removed
    }

    /// 将指定工作区作用域下的全部 Todo 按原 `entry_date` 追加移入 `Global`，保留各自组结构；
    /// 若 Global 已存在同名 `group_id`，则确定性重映射源组 ID 以避免跨组/跨日期/混合状态误合并。
    /// 返回移动条数（源为 `Global` 时返回 0）。
    pub fn move_all_scope_todos_to_global(&mut self, source: &TodoScope) -> usize {
        if source.is_global() {
            return 0;
        }
        let today = self.today_date.clone();
        let mut global_gids = BTreeSet::new();
        self.collect_scope_group_ids(&TodoScope::Global, &mut global_gids);
        let mut source_gids = BTreeSet::new();
        self.collect_scope_group_ids(source, &mut source_gids);
        let mut occupied = global_gids.clone();
        occupied.extend(source_gids);
        let mut claimed = global_gids;
        let mut remapped: BTreeMap<(String, String), String> = BTreeMap::new();

        let source_dates = if *source == self.active_scope {
            let mut dates = std::mem::take(&mut self.other_dates);
            let old_items = std::mem::take(&mut self.items);
            if !old_items.is_empty() {
                dates.insert(self.selected_date.clone(), old_items);
            }
            dates.retain(|_, list| !list.is_empty());
            self.selected = None;
            self.scroll = 0;
            self.editing = None;
            self.pending_g = false;
            self.item_rows.clear();
            if dates.is_empty() {
                self.dismissed_rollovers.remove(source);
                return 0;
            }
            dates
        } else {
            let Some(mut dates) = self.other_scopes.remove(source) else {
                return 0;
            };
            dates.retain(|_, list| !list.is_empty());
            if dates.is_empty() {
                return 0;
            }
            dates
        };

        let mut moved = 0usize;
        let mut selected_touched = false;
        let mut touched_dates: BTreeSet<String> = BTreeSet::new();
        for (date, mut records) in source_dates {
            moved += records.len();
            for record in &mut records {
                record.workspace_key = GLOBAL_WORKSPACE_KEY.to_string();
                record.entry_date = date.clone();
                if record.group_id.as_deref().is_some_and(str::is_empty) {
                    record.group_id = None;
                }
                if let Some(old_gid) = record.group_id.clone() {
                    let key = (date.clone(), old_gid.clone());
                    let final_gid = if let Some(existing) = remapped.get(&key) {
                        existing.clone()
                    } else {
                        let chosen = if claimed.contains(&old_gid) {
                            resolve_collision_group_id(&old_gid, &mut occupied)
                        } else {
                            old_gid.clone()
                        };
                        claimed.insert(chosen.clone());
                        remapped.insert(key, chosen.clone());
                        chosen
                    };
                    record.group_id = Some(final_gid);
                }
            }
            if self.active_scope.is_global() {
                if date == self.selected_date {
                    selected_touched = true;
                    self.items.extend(records);
                } else {
                    touched_dates.insert(date.clone());
                    self.other_dates.entry(date).or_default().extend(records);
                }
            } else {
                touched_dates.insert(date.clone());
                self.other_scopes
                    .entry(TodoScope::Global)
                    .or_default()
                    .entry(date)
                    .or_default()
                    .extend(records);
            }
        }

        if self.active_scope.is_global() {
            if selected_touched {
                self.normalize_positions();
                self.item_rows.clear();
                self.clamp_selection();
            }
            for date in touched_dates {
                if let Some(list) = self.other_dates.get_mut(&date) {
                    normalize_slice_groups_and_positions(list, &date, &today);
                }
            }
        } else if let Some(global_dates) = self.other_scopes.get_mut(&TodoScope::Global) {
            for date in touched_dates {
                if let Some(list) = global_dates.get_mut(&date) {
                    normalize_slice_groups_and_positions(list, &date, &today);
                }
            }
        }

        self.undo = None;
        self.dismissed_rollovers.remove(source);
        moved
    }

    fn collect_scope_group_ids(&self, scope: &TodoScope, out: &mut BTreeSet<String>) {
        if *scope == self.active_scope {
            for item in &self.items {
                if let Some(gid) = item.group_id.as_deref().filter(|g| !g.is_empty()) {
                    out.insert(gid.to_string());
                }
            }
            for list in self.other_dates.values() {
                for item in list {
                    if let Some(gid) = item.group_id.as_deref().filter(|g| !g.is_empty()) {
                        out.insert(gid.to_string());
                    }
                }
            }
        } else if let Some(dates) = self.other_scopes.get(scope) {
            for list in dates.values() {
                for item in list {
                    if let Some(gid) = item.group_id.as_deref().filter(|g| !g.is_empty()) {
                        out.insert(gid.to_string());
                    }
                }
            }
        }
    }

    /// 若 `id` 属于成员数 `>= 2` 的聚合组，返回 `(group_id, member_count)`。
    pub fn group_info_for_id(&self, id: &str) -> Option<(String, usize)> {
        let (slice, idx) = self.find_slice_containing_id(id)?;
        let range = slice_group_range(slice, idx);
        if range.len() >= 2
            && let Some(gid) = slice[idx].group_id.clone()
        {
            return Some((gid, range.len()));
        }
        None
    }

    /// 若 `id` 属于聚合组（同作用域同日成员数 `>= 2`），返回有序成员 ID 列表；否则返回 `vec![id]`。
    pub fn group_member_ids_for_id(&self, id: &str) -> Vec<String> {
        let Some((slice, idx)) = self.find_slice_containing_id(id) else {
            return vec![id.to_string()];
        };
        let range = slice_group_range(slice, idx);
        if range.len() >= 2 && slice[idx].group_id.is_some() {
            slice[range].iter().map(|item| item.id.clone()).collect()
        } else {
            vec![id.to_string()]
        }
    }

    /// 查询指定 ID 的 Todo 当前所属作用域。
    pub fn scope_of_id(&self, id: &str) -> Option<TodoScope> {
        if self.items.iter().any(|item| item.id == id)
            || self
                .other_dates
                .values()
                .any(|list| list.iter().any(|item| item.id == id))
        {
            return Some(self.active_scope.clone());
        }
        for (scope, dates) in &self.other_scopes {
            if dates
                .values()
                .any(|list| list.iter().any(|item| item.id == id))
            {
                return Some(scope.clone());
            }
        }
        None
    }

    fn find_slice_containing_id(&self, id: &str) -> Option<(&[TodoRecord], usize)> {
        if let Some(pos) = self.items.iter().position(|item| item.id == id) {
            return Some((&self.items, pos));
        }
        for list in self.other_dates.values() {
            if let Some(pos) = list.iter().position(|item| item.id == id) {
                return Some((list, pos));
            }
        }
        for dates in self.other_scopes.values() {
            for list in dates.values() {
                if let Some(pos) = list.iter().position(|item| item.id == id) {
                    return Some((list, pos));
                }
            }
        }
        None
    }
}

fn count_slice(list: &[TodoRecord]) -> (usize, usize) {
    let open = list
        .iter()
        .filter(|item| item.status != TodoStatus::Done)
        .count();
    (open, list.len())
}

#[cfg(test)]
mod tests;
