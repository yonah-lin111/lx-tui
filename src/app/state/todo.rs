//! 全局 todo 日程面板状态：按日切片列表、选中、视口、编辑现场、聚合组与删除撤销槽。
//!
//! 纯数据、无 IO；当前选中日期的列表恒按 `position` 升序且 `position == 下标`，
//! 因此「行下标」可以直接当「position」用，渲染与命中无需换算。

pub mod binding;
pub mod group;
pub mod prompt_binding;
pub mod schedule;
pub mod scope;
pub mod type_panel;

use std::collections::{BTreeMap, BTreeSet};

pub use binding::{ResolvedTodoBinding, TodoBindCandidate};
pub use group::TodoGroupRole;
pub use prompt_binding::TodoPromptTarget;
pub use schedule::WeekDayView;
pub use scope::{
    GLOBAL_WORKSPACE_KEY, TodoScope, TodoScopeListState, TodoScopeMode, TodoScopeRow, TodoViewMode,
};
pub use type_panel::{TYPE_PANEL_MAX_ROWS, TodoTypePanelState};

use crate::app::overlay::TextInput;
use crate::config::todo::{TodoTypeEntry, TodoTypesConfig};
use crate::db::PromptTodoPageBinding;
use crate::db::todo::{TodoRecord, TodoStatus, today_date};

use group::normalize_slice_groups_and_positions;

/// 编辑目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoEditTarget {
    /// 末尾追加。
    New,
    /// 当前项之后插入；在聚合组内触发时继承该组（`o` 的既有语义）。
    After(usize),
    /// `Shift+Enter`：当前**整块**之后新建独立条目（聚合组内落到组尾，不拆组）。
    AfterStandalone(usize),
    /// `Ctrl+Enter`：当前项之后新建组内条目；独立条目延迟到提交时再与锚点成组。
    AfterGrouped(usize),
    /// 编辑当前项本身。
    Current(usize),
}

/// 编辑现场：`target` 为 None 表示新建（提交时才分配 id 与 position）。
#[derive(Debug)]
pub struct TodoEdit {
    /// 编辑的既有条目 id；None 表示新建。
    pub target: Option<String>,
    pub input: TextInput,
    /// 新建时的插入位置（提交时用）。
    pub at: usize,
    /// 多行编辑视口的首行偏移（由 `resolve_todo_viewport` 随光标滑动更新）。
    pub scroll_row: usize,
    /// 新建幽灵行归属的聚合组 ID（`o` / `Ctrl+Enter` 在组内触发时继承该组 ID；`a` / `[+]` 为 None）。
    pub group_id: Option<String>,
    /// 延迟聚合锚点：仅独立条目上的 `Ctrl+Enter` 记录，提交时才与锚点同批分配 `group_id`。
    pub pending_group_anchor: Option<String>,
    /// 新建幽灵行的初始状态（组内新建时继承该组当前状态；普通新建为 `TodoStatus::Todo`）。
    pub initial_status: TodoStatus,
    /// `@` 类型命令面板交互态。
    pub type_panel: TodoTypePanelState,
}

impl TodoEdit {
    /// 新建一条待编辑记录。
    pub fn new(target: Option<String>, text: impl Into<String>, at: usize) -> Self {
        Self {
            target,
            input: TextInput::new(text),
            at,
            scroll_row: 0,
            group_id: None,
            pending_group_anchor: None,
            initial_status: TodoStatus::Todo,
            type_panel: TodoTypePanelState::default(),
        }
    }

    /// 设定新建幽灵行的聚合组归属与初始状态。
    pub fn with_group(mut self, group_id: Option<String>, initial_status: TodoStatus) -> Self {
        self.group_id = group_id;
        self.initial_status = initial_status;
        self
    }

    /// 设定延迟聚合锚点：提交时才与锚点条目同批成组。
    pub fn with_pending_group_anchor(mut self, anchor_id: Option<String>) -> Self {
        self.pending_group_anchor = anchor_id;
        self
    }

    /// 当前 `@<query>` 查询：文本以 `@` 开头且光标仍在首个 token 内时返回 `Some`。
    ///
    /// 查询只取 `@` 与光标之间的字符；该区间出现空白（空格/换行/制表符）即视为
    /// 已离开命令面板。只认行首的 `@`，正文中的 `@` 不触发。
    pub fn type_query(&self) -> Option<String> {
        let characters: Vec<char> = self.input.text().chars().collect();
        if characters.first() != Some(&'@') {
            return None;
        }
        let cursor = self.input.cursor().min(characters.len());
        if cursor < 1 || characters[1..cursor].iter().any(|ch| ch.is_whitespace()) {
            return None;
        }
        Some(characters[1..cursor].iter().collect())
    }

    /// 采纳类型候选：把行首 `@<query>` 替换为 `<type>: `，光标落在前缀之后，保持编辑态。
    ///
    /// 只替换光标之前的 `@` 前缀（光标后若已有一个空格则一并吃掉，避免双空格），
    /// 光标之后的正文原样保留。
    pub fn adopt_type(&mut self, entry: &TodoTypeEntry) -> bool {
        let characters: Vec<char> = self.input.text().chars().collect();
        let cursor = self.input.cursor().min(characters.len());
        if characters.first() != Some(&'@')
            || cursor < 1
            || characters[1..cursor].iter().any(|ch| ch.is_whitespace())
        {
            return false;
        }
        let replace_end = if characters.get(cursor) == Some(&' ') {
            cursor + 1
        } else {
            cursor
        };
        let resulting_chars = characters
            .len()
            .saturating_sub(replace_end)
            .saturating_add(entry.name.chars().count())
            .saturating_add(2);
        if resulting_chars > crate::db::todo::MAX_TODO_TEXT_CHARS {
            return false;
        }
        self.input.set_selection(0, replace_end);
        self.input.insert_str(&format!("{}: ", entry.name));
        self.type_panel.reset();
        true
    }
}

/// todo 面板状态。
#[derive(Debug)]
pub struct TodoPanel {
    /// 当前正在查看的作用域（`Global` 或 `Workspace(repo_key)`）。
    active_scope: TodoScope,
    /// 作用域跟随策略（`FollowWorkspace` / `PinnedGlobal` / `ExplicitWorkspace`）。
    scope_mode: TodoScopeMode,
    /// 当前面板视图模式（`Items` / `ScopeList`）。
    view_mode: TodoViewMode,
    /// 列表管理视图交互态。
    pub scope_list: TodoScopeListState,
    /// 当前选中查看的日期（`YYYY-MM-DD`）。
    selected_date: String,
    /// 今日日期基准（`YYYY-MM-DD`）。
    today_date: String,
    /// 当前作用域 + 当前选中日期的条目列表，始终按 `position` 升序且 `position == 下标`（不变式）。
    items: Vec<TodoRecord>,
    /// 当前作用域其它日期的条目归档（按日期键索引，各日内部保持 `position == 下标`）。
    other_dates: BTreeMap<String, Vec<TodoRecord>>,
    /// 其它作用域的全部日期归档：`scope -> (entry_date -> Vec<TodoRecord>)`。
    other_scopes: BTreeMap<TodoScope, BTreeMap<String, Vec<TodoRecord>>>,
    /// 选中行下标；列表为空时为 None。
    selected: Option<usize>,
    /// 视口首行下标；0 表示贴顶。
    scroll: usize,
    /// 编辑现场。
    editing: Option<TodoEdit>,
    /// 删除撤销槽：一次删除（单条或一批）的记录快照。
    undo: Option<Vec<TodoRecord>>,
    /// 等待第二个 `g` 的标记（`gg` 跳首）。
    pending_g: bool,
    /// 最近一次渲染的可见行数；0 表示尚未渲染（此时不钳制视口）。
    rows: usize,
    /// 最近一帧同步的各显示条目视觉行高（`1..=3`）；空切片时退回按单行估算。
    item_rows: Vec<u16>,
    /// 最近一帧同步的编辑框首行可用列宽（软折行导航与渲染同源）。
    edit_text_width: usize,
    /// 最近一帧同步的编辑框续行可用列宽（`P(n)` 不缩进，比首行宽 3 列）。
    edit_cont_width: usize,
    /// 是否自动将选中/编辑项滚入视口（键盘移动/选中/编辑时置 true，手动滚轮/滚动条置 false）。
    follow_selected: bool,
    /// 当前会话中已手动忽略（或已完成）历史未完成顺延提醒的作用域集合。
    dismissed_rollovers: BTreeSet<TodoScope>,
    /// 已保存 Prompt 页的 Todo 绑定快照（跨工作区；启动载入，绑定变更时同步）。
    saved_prompt_bindings: Vec<PromptTodoPageBinding>,
    /// Todo 类型前缀配置（内置 + 自定义；启动载入，设置页/磁盘变更热刷新）。
    todo_types: TodoTypesConfig,
}

impl Default for TodoPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl TodoPanel {
    /// 空列表，默认定位到今天、全局作用域与跟随工作区策略。
    pub fn new() -> Self {
        let today = today_date();
        Self {
            active_scope: TodoScope::Global,
            scope_mode: TodoScopeMode::FollowWorkspace,
            view_mode: TodoViewMode::Items,
            scope_list: TodoScopeListState::default(),
            selected_date: today.clone(),
            today_date: today,
            items: Vec::new(),
            other_dates: BTreeMap::new(),
            other_scopes: BTreeMap::new(),
            selected: None,
            scroll: 0,
            editing: None,
            undo: None,
            pending_g: false,
            rows: 0,
            item_rows: Vec::new(),
            edit_text_width: 0,
            edit_cont_width: 0,
            follow_selected: true,
            dismissed_rollovers: BTreeSet::new(),
            saved_prompt_bindings: Vec::new(),
            todo_types: TodoTypesConfig::default(),
        }
    }

    /// 当前选中日期的全部条目（按显示顺序）。
    pub fn items(&self) -> &[TodoRecord] {
        &self.items
    }

    /// 当前选中日期的条目数量。
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// 当前显示序列总行数（含新建幽灵槽位）。
    pub fn display_len(&self) -> usize {
        let ghost = self
            .editing
            .as_ref()
            .map_or(0, |edit| usize::from(edit.target.is_none()));
        self.items.len() + ghost
    }

    /// 当前选中日期是否为空。
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 选中行下标。
    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// 视口首行下标。
    pub fn scroll(&self) -> usize {
        self.scroll
    }

    /// 最近一帧的可见行数（0 表示尚未渲染）。
    pub fn viewport_rows(&self) -> usize {
        self.rows
    }

    /// 回写最近一帧的可见行数；顺带钳制视口。返回是否发生变化。
    pub fn set_viewport_rows(&mut self, rows: usize) -> bool {
        if self.rows == rows {
            return false;
        }
        self.rows = rows;
        let max = self.max_scroll();
        if self.scroll > max {
            self.scroll = max;
        }
        true
    }

    /// 同步当前视口的物理行数、各显示条目的视觉行高（`1..=3`）、多行编辑视口起点
    /// 与编辑框可用列宽，并按需钳制 `scroll` 或跟随焦点项。
    pub fn sync_viewport(
        &mut self,
        rows: usize,
        item_rows: Vec<u16>,
        edit_scroll_row: Option<usize>,
        edit_text_width: usize,
    ) -> bool {
        self.sync_viewport_indented(
            rows,
            item_rows,
            edit_scroll_row,
            edit_text_width,
            edit_text_width,
        )
    }

    /// 同步当前视口的物理行数、各显示条目的视觉行高（`1..=3`）、多行编辑视口起点、
    /// 编辑框首行与续行可用列宽，并按需钳制 `scroll` 或跟随焦点项。
    pub fn sync_viewport_indented(
        &mut self,
        rows: usize,
        item_rows: Vec<u16>,
        edit_scroll_row: Option<usize>,
        edit_text_width: usize,
        edit_cont_width: usize,
    ) -> bool {
        let mut changed = self.rows != rows
            || self.item_rows != item_rows
            || self.edit_text_width != edit_text_width
            || self.edit_cont_width != edit_cont_width;
        self.rows = rows;
        self.item_rows = item_rows;
        self.edit_text_width = edit_text_width;
        self.edit_cont_width = edit_cont_width;
        if let (Some(edit), Some(scroll_row)) = (self.editing.as_mut(), edit_scroll_row)
            && edit.scroll_row != scroll_row
        {
            edit.scroll_row = scroll_row;
            changed = true;
        }
        let max = self.max_scroll();
        if self.scroll > max {
            self.scroll = max;
            changed = true;
        }
        if self.follow_selected {
            if self.is_editing() {
                changed |= self.scroll_to_edit();
            } else {
                changed |= self.scroll_into_view(self.rows);
            }
        }
        changed
    }

    /// 单个显示槽位的视觉行高（未同步时默认 1 行）。
    fn item_height(&self, display: usize) -> usize {
        if self.item_rows.len() == self.display_len() {
            return usize::from(self.item_rows[display]).max(1);
        }
        if let Some(edit) = self.editing.as_ref().filter(|e| e.target.is_none())
            && self.item_rows.len() + 1 == self.display_len()
        {
            if display == edit.at {
                return 1;
            }
            let idx = if display < edit.at {
                display
            } else {
                display - 1
            };
            return usize::from(self.item_rows[idx]).max(1);
        }
        self.item_rows
            .get(display)
            .copied()
            .map_or(1, |h| usize::from(h).max(1))
    }

    /// 当前视口下能完整显示末尾条目的最大起始条目下标。
    pub fn max_scroll(&self) -> usize {
        self.max_scroll_for_rows(self.rows)
    }

    fn max_scroll_for_rows(&self, rows: usize) -> usize {
        let total = self.display_len();
        if total == 0 {
            return 0;
        }
        if rows == 0 {
            return total.saturating_sub(1);
        }
        let mut used = 0usize;
        for index in (0..total).rev() {
            let height = self.item_height(index);
            if used + height > rows {
                return if index == total - 1 {
                    total - 1
                } else {
                    index + 1
                };
            }
            used += height;
        }
        0
    }

    /// 编辑现场。
    pub fn editing(&self) -> Option<&TodoEdit> {
        self.editing.as_ref()
    }

    /// 编辑现场（可变）。
    pub fn editing_mut(&mut self) -> Option<&mut TodoEdit> {
        self.editing.as_mut()
    }

    /// 最近一帧同步的编辑框首行可用列宽（软折行导航用）。
    pub fn edit_text_width(&self) -> usize {
        self.edit_text_width
    }

    /// 最近一帧同步的编辑框续行可用列宽（软折行导航用）。
    pub fn edit_cont_width(&self) -> usize {
        self.edit_cont_width.max(self.edit_text_width)
    }

    /// 是否正在编辑。
    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// 撤销槽是否有内容。
    pub fn can_undo(&self) -> bool {
        self.undo.is_some()
    }

    /// 选中条目。
    pub fn selected_item(&self) -> Option<&TodoRecord> {
        self.selected.and_then(|index| self.items.get(index))
    }

    /// 整体替换列表（启动加载或测试注入）：按 `(workspace_key, entry_date)` 分桶分发到当前切片、同作用域归档日与其它作用域。
    pub fn replace(&mut self, items: Vec<TodoRecord>) {
        self.items.clear();
        self.other_dates.clear();
        self.other_scopes.clear();
        for mut item in items {
            let scope = TodoScope::from_db_key(&item.workspace_key);
            item.workspace_key = scope.to_db_key();
            let date = if item.entry_date.is_empty() {
                self.selected_date.clone()
            } else {
                item.entry_date.clone()
            };
            item.entry_date = date.clone();
            if scope == self.active_scope {
                if date == self.selected_date {
                    self.items.push(item);
                } else {
                    self.other_dates.entry(date).or_default().push(item);
                }
            } else {
                self.other_scopes
                    .entry(scope)
                    .or_default()
                    .entry(date)
                    .or_default()
                    .push(item);
            }
        }
        self.items.sort_by_key(|item| item.position);
        self.normalize_positions();
        let today = self.today_date.clone();
        for (date, list) in &mut self.other_dates {
            list.sort_by_key(|item| item.position);
            normalize_slice_groups_and_positions(list, date, &today);
        }
        for dates in self.other_scopes.values_mut() {
            for (date, list) in dates {
                list.sort_by_key(|item| item.position);
                normalize_slice_groups_and_positions(list, date, &today);
            }
        }
        self.selected = (!self.items.is_empty()).then_some(0);
        self.scroll = 0;
        self.editing = None;
        self.undo = None;
        self.pending_g = false;
        self.item_rows.clear();
        self.follow_selected = true;
        self.dismissed_rollovers.clear();
    }

    /// 内存侧位置与聚合组不变量归一。
    pub fn normalize_positions(&mut self) {
        normalize_slice_groups_and_positions(
            &mut self.items,
            &self.selected_date,
            &self.today_date,
        );
    }

    /// 钳制选中到合法范围并让选中可见；列表为空时清空选中。
    pub fn clamp_selection(&mut self) {
        if self.items.is_empty() {
            self.selected = None;
            self.scroll = 0;
        } else if let Some(index) = self.selected {
            self.selected = Some(index.min(self.items.len() - 1));
        } else {
            self.selected = Some(0);
        }
        self.follow_selected = true;
        self.scroll_into_view(self.rows);
    }

    /// 移动选中；`delta` 可传 `isize::MIN/MAX` 做跳首尾（内部饱和）。
    pub fn move_selection(&mut self, delta: isize) -> bool {
        if self.items.is_empty() {
            return false;
        }
        let last = self.items.len() - 1;
        let current = self.selected.unwrap_or(0).min(last);
        let next = if delta < 0 {
            current.saturating_sub(delta.unsigned_abs())
        } else {
            current.saturating_add(delta as usize).min(last)
        };
        if self.selected == Some(next) {
            return false;
        }
        self.selected = Some(next);
        self.follow_selected = true;
        self.scroll_into_view(self.rows);
        true
    }

    /// 选中指定行。
    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.items.len() || self.selected == Some(index) {
            return false;
        }
        self.selected = Some(index);
        self.follow_selected = true;
        self.scroll_into_view(self.rows);
        true
    }

    /// 视口滚到目标偏移（钳制到 `0..=max`，含新建幽灵行槽位）。
    pub fn set_scroll(&mut self, offset: usize) -> bool {
        self.follow_selected = false;
        let max = self.max_scroll();
        let next = offset.min(max);
        if next == self.scroll {
            return false;
        }
        self.scroll = next;
        true
    }

    /// 按行数增量滚动视口（滚轮）。
    pub fn scroll_by(&mut self, delta: isize) -> bool {
        let next = if delta < 0 {
            self.scroll.saturating_sub(delta.unsigned_abs())
        } else {
            self.scroll.saturating_add(delta as usize)
        };
        self.set_scroll(next)
    }

    /// 把编辑行滚入视口（新建/插入/编辑开始时调用）。
    pub fn scroll_to_edit(&mut self) -> bool {
        let Some(edit) = self.editing.as_ref() else {
            return false;
        };
        let target = match &edit.target {
            None => edit.at,
            Some(id) => self
                .items
                .iter()
                .position(|item| item.id == *id)
                .unwrap_or(edit.at),
        };
        self.follow_selected = true;
        self.scroll_target_into_view(target, self.rows)
    }

    /// 保证选中行在视口内（键盘移动后调用）。
    pub fn scroll_into_view(&mut self, rows: usize) -> bool {
        let Some(selected) = self.selected else {
            return false;
        };
        let shift = self
            .editing
            .as_ref()
            .is_some_and(|edit| edit.target.is_none() && edit.at <= selected);
        let target = selected + usize::from(shift);
        self.follow_selected = true;
        self.scroll_target_into_view(target, rows)
    }

    fn scroll_target_into_view(&mut self, target: usize, rows: usize) -> bool {
        let total = self.display_len();
        if rows == 0 || total == 0 {
            return false;
        }
        let target = target.min(total - 1);
        let next = if target < self.scroll {
            target
        } else {
            let mut used = 0usize;
            let mut min_start = target;
            for index in (self.scroll..=target).rev() {
                let height = self.item_height(index);
                if used + height > rows {
                    min_start = if index == target { target } else { index + 1 };
                    break;
                }
                used += height;
                min_start = index;
            }
            min_start
        };
        let max = self.max_scroll_for_rows(rows);
        let next = next.min(max);
        if next == self.scroll {
            return false;
        }
        self.scroll = next;
        true
    }

    /// 进入编辑现场。
    pub fn begin_edit(&mut self, edit: TodoEdit) {
        self.editing = Some(edit);
        self.pending_g = false;
        self.follow_selected = true;
    }

    /// 结束编辑并返回现场。
    pub fn take_edit(&mut self) -> Option<TodoEdit> {
        self.editing.take()
    }

    /// 当前编辑输入（只读）。
    pub fn edit_input(&self) -> Option<&TextInput> {
        self.editing.as_ref().map(|edit| &edit.input)
    }

    /// 当前编辑输入（若有）。
    pub fn edit_input_mut(&mut self) -> Option<&mut TextInput> {
        if self.editing.is_some() {
            self.follow_selected = true;
        }
        self.editing.as_mut().map(|edit| &mut edit.input)
    }

    /// 清除当前编辑输入框与作用域列表搜索框选区（不触发视口跟随重置）；任一存在有效选区时返回 `true`。
    pub fn clear_selection(&mut self) -> bool {
        let mut cleared = false;
        if let Some(edit) = self.editing.as_mut() {
            cleared |= edit.input.has_selection();
            edit.input.clear_selection();
        }
        cleared |= self.scope_list.search.has_selection();
        self.scope_list.search.clear_selection();
        cleared
    }

    /// 在 `at` 处插入一条记录并归一位置；返回插入条目在归一化后的下标。
    pub fn insert(&mut self, at: usize, mut record: TodoRecord) -> usize {
        let at = at.min(self.items.len());
        let id = record.id.clone();
        record.workspace_key = self.active_scope.to_db_key();
        record.entry_date = self.selected_date.clone();
        record.position = at as i64;
        self.items.insert(at, record);
        self.normalize_positions();
        self.item_rows.clear();
        self.items
            .iter()
            .position(|item| item.id == id)
            .unwrap_or(at)
    }

    /// 移除一条并归一位置；返回被移除的记录。
    pub fn remove(&mut self, index: usize) -> Option<TodoRecord> {
        if index >= self.items.len() {
            return None;
        }
        let removed = self.items.remove(index);
        self.normalize_positions();
        if self.item_rows.len() == self.items.len() + 1 && index < self.item_rows.len() {
            self.item_rows.remove(index);
        } else {
            self.item_rows.clear();
        }
        Some(removed)
    }

    /// 就地修改一条的文本与状态。
    pub fn update(&mut self, index: usize, text: String, status: TodoStatus) -> Option<TodoRecord> {
        let today = self.today_date.clone();
        let item = self.items.get_mut(index)?;
        item.text = text;
        item.status = status;
        item.completed_date = (status == TodoStatus::Done).then_some(today);
        Some(item.clone())
    }

    /// 就地循环切换优先级（`P0 → P1 → P2 → P3 → P0`）；返回改动后的记录。
    pub fn cycle_priority(&mut self, index: usize) -> Option<TodoRecord> {
        let item = self.items.get_mut(index)?;
        item.priority = item.priority.cycle();
        Some(item.clone())
    }

    /// 按原位置把一批记录插回（撤销）。
    pub fn restore(&mut self, records: Vec<TodoRecord>) {
        let mut records = records;
        records.sort_by_key(|record| record.position);
        let today = self.today_date.clone();
        let active_key = self.active_scope.to_db_key();
        for mut record in records {
            let scope = TodoScope::from_db_key(&record.workspace_key);
            if scope == self.active_scope {
                record.workspace_key = active_key.clone();
                if record.entry_date.is_empty() || record.entry_date == self.selected_date {
                    record.entry_date = self.selected_date.clone();
                    restore_into_slice(&mut self.items, record);
                } else {
                    let date = record.entry_date.clone();
                    let list = self.other_dates.entry(date).or_default();
                    restore_into_slice(list, record);
                }
            } else {
                let date = if record.entry_date.is_empty() {
                    self.selected_date.clone()
                } else {
                    record.entry_date.clone()
                };
                record.workspace_key = scope.to_db_key();
                record.entry_date = date.clone();
                let list = self
                    .other_scopes
                    .entry(scope)
                    .or_default()
                    .entry(date)
                    .or_default();
                restore_into_slice(list, record);
            }
        }
        self.normalize_positions();
        for (date, list) in &mut self.other_dates {
            normalize_slice_groups_and_positions(list, date, &today);
        }
        for dates in self.other_scopes.values_mut() {
            for (date, list) in dates {
                normalize_slice_groups_and_positions(list, date, &today);
            }
        }
        self.item_rows.clear();
    }

    /// 写入撤销槽（覆盖上一条）。
    pub fn set_undo(&mut self, records: Vec<TodoRecord>) {
        self.undo = (!records.is_empty()).then_some(records);
    }

    /// 取走撤销槽内容（撤销一次后即失效）。
    pub fn take_undo(&mut self) -> Option<Vec<TodoRecord>> {
        self.undo.take()
    }

    /// `gg` 的挂起标记。
    pub fn pending_g(&self) -> bool {
        self.pending_g
    }

    /// 设置 `gg` 的挂起标记；返回是否发生变化。
    pub fn set_pending_g(&mut self, pending: bool) -> bool {
        if self.pending_g == pending {
            return false;
        }
        self.pending_g = pending;
        true
    }

    /// Todo 类型配置（内置 + 自定义）。
    pub fn types(&self) -> &TodoTypesConfig {
        &self.todo_types
    }

    /// 整体替换类型配置；返回是否变化，并钳制已打开的 `@` 面板高亮/视口。
    pub fn set_types(&mut self, config: TodoTypesConfig) -> bool {
        if self.todo_types == config {
            return false;
        }
        self.todo_types = config;
        if let Some(edit) = self.editing.as_mut() {
            let len = edit
                .type_query()
                .as_deref()
                .map_or(0, |query| self.todo_types.filter_types(query).len());
            edit.type_panel.clamp(len);
        }
        true
    }

    /// `@` 类型面板是否应展示（编辑中、首 token 命中且未被 `Esc` 关闭）。
    pub fn type_panel_open(&self) -> bool {
        self.editing
            .as_ref()
            .is_some_and(|edit| !edit.type_panel.dismissed && edit.type_query().is_some())
    }

    /// 当前查询过滤后的类型候选（面板关闭时为空）。
    pub fn type_panel_candidates(&self) -> Vec<TodoTypeEntry> {
        let Some(edit) = self.editing.as_ref() else {
            return Vec::new();
        };
        if edit.type_panel.dismissed {
            return Vec::new();
        }
        let Some(query) = edit.type_query() else {
            return Vec::new();
        };
        self.todo_types.filter_types(&query)
    }

    /// `@` 面板高亮下标。
    pub fn type_panel_active(&self) -> usize {
        self.editing
            .as_ref()
            .map_or(0, |edit| edit.type_panel.active)
    }

    /// `@` 面板视口起点。
    pub fn type_panel_scroll(&self) -> usize {
        self.editing
            .as_ref()
            .map_or(0, |edit| edit.type_panel.scroll)
    }

    /// 文本变化后同步 `@` 面板：查询变化重置高亮/视口，前缀离开首 token 则清空状态。
    pub fn sync_type_panel(&mut self) -> bool {
        let Some(edit) = self.editing.as_mut() else {
            return false;
        };
        let Some(query) = edit.type_query() else {
            if edit.type_panel.is_idle() {
                return false;
            }
            edit.type_panel.reset();
            return true;
        };
        if edit.type_panel.dismissed {
            return false;
        }
        let len = self.todo_types.filter_types(&query).len();
        edit.type_panel.sync_query(query, len)
    }

    /// `Esc`：仅关闭 `@` 面板并抑制其重新弹出（编辑现场保持不变）。
    pub fn dismiss_type_panel(&mut self) -> bool {
        if !self.type_panel_open() {
            return false;
        }
        let Some(edit) = self.editing.as_mut() else {
            return false;
        };
        edit.type_panel.dismissed = true;
        true
    }

    /// 循环移动 `@` 面板高亮；候选为空时不产生变化。
    pub fn move_type_panel(&mut self, delta: isize) -> bool {
        let len = self.type_panel_candidates().len();
        if len == 0 {
            return false;
        }
        let Some(edit) = self.editing.as_mut() else {
            return false;
        };
        let next = (edit.type_panel.active as isize + delta).rem_euclid(len as isize) as usize;
        if next == edit.type_panel.active {
            return false;
        }
        edit.type_panel.active = next;
        edit.type_panel.follow_active(len);
        true
    }

    /// 悬停命中：把高亮移到指定候选；越界或未变化返回 false。
    pub fn set_type_panel_active(&mut self, index: usize) -> bool {
        let len = self.type_panel_candidates().len();
        if index >= len {
            return false;
        }
        let Some(edit) = self.editing.as_mut() else {
            return false;
        };
        if edit.type_panel.active == index {
            return false;
        }
        edit.type_panel.active = index;
        edit.type_panel.follow_active(len);
        true
    }

    /// 渲染前同步 `@` 面板实际可见行数，保证键盘窗口与裁切后的面板一致。
    pub fn sync_type_panel_viewport(&mut self, visible: usize) -> bool {
        let len = self.type_panel_candidates().len();
        let Some(edit) = self.editing.as_mut() else {
            return false;
        };
        edit.type_panel.sync_visible(visible, len)
    }

    /// 滚轮滚动 `@` 面板视口（按实际可见行数钳制，不移动高亮）。
    pub fn scroll_type_panel(&mut self, delta: isize, visible: usize) -> bool {
        let len = self.type_panel_candidates().len();
        let visible = visible.max(1);
        let max = len.saturating_sub(visible);
        let Some(edit) = self.editing.as_mut() else {
            return false;
        };
        let next = if delta < 0 {
            edit.type_panel.scroll.saturating_sub(delta.unsigned_abs())
        } else {
            edit.type_panel.scroll.saturating_add(delta as usize)
        }
        .min(max);
        if next == edit.type_panel.scroll {
            return false;
        }
        edit.type_panel.scroll = next;
        true
    }

    /// 采纳当前高亮的类型候选；空候选返回 false。
    pub fn adopt_type_panel_active(&mut self) -> bool {
        let index = self.type_panel_active();
        self.adopt_type(index)
    }

    /// 采纳指定候选（鼠标点击与 `Tab` / `Enter` 共用）。
    pub fn adopt_type(&mut self, index: usize) -> bool {
        let candidates = self.type_panel_candidates();
        let Some(entry) = candidates.get(index) else {
            return false;
        };
        let Some(edit) = self.editing.as_mut() else {
            return false;
        };
        edit.adopt_type(entry)
    }
}

fn restore_into_slice(list: &mut Vec<TodoRecord>, record: TodoRecord) {
    if let Some(existing) = list.iter_mut().find(|item| item.id == record.id) {
        existing.group_id = record.group_id;
        existing.status = record.status;
        existing.completed_date = record.completed_date;
        return;
    }
    let at = usize::try_from(record.position.max(0))
        .unwrap_or(usize::MAX)
        .min(list.len());
    list.insert(at, record);
}

#[cfg(test)]
mod tests;
