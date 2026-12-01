//! Todo 移动模态弹窗模型：目标作用域过滤、模式切换与列表滚动。

use super::TextInput;

/// 移动 Todo 的范围模式（仅聚合组成员可见）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MoveTodoMode {
    /// 只移动当前单条（自动拆出原组，原组仅剩 1 条自动解散）。
    #[default]
    SingleItem,
    /// 移动整个聚合组（保留原 `group_id` 与内部顺序）。
    EntireGroup,
}

impl MoveTodoMode {
    /// 在单条与整组模式之间切换。
    pub fn toggle(self) -> Self {
        match self {
            Self::SingleItem => Self::EntireGroup,
            Self::EntireGroup => Self::SingleItem,
        }
    }
}

/// 移动目标候选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveTodoTarget {
    pub scope: crate::app::state::todo::TodoScope,
    pub label: String,
    pub closed: bool,
    pub is_remote: bool,
}

/// Todo 移动模态弹窗状态（视觉与交互对齐 `NewAgentDialog`）。
#[derive(Debug)]
pub struct MoveTodoDialog {
    /// 被右键的 Todo ID。
    pub todo_id: String,
    /// 该 Todo 当前所在作用域（候选列表自动排除）。
    pub source_scope: crate::app::state::todo::TodoScope,
    /// 当前所在作用域的短显示名（如 `Global` 或工作区名，展示在弹窗标题行）。
    pub source_label: String,
    /// 若该 Todo 属于聚合组，记录其 `group_id` 与组内条目数（`>= 2`）。
    pub group: Option<(String, usize)>,
    /// 当前移动模式（独立条目恒为 `SingleItem`）。
    pub mode: MoveTodoMode,
    /// 全部目标候选（Global + 已打开 + 历史，已排除 `source_scope`）。
    pub targets: Vec<MoveTodoTarget>,
    /// 顶部搜索输入。
    pub query: TextInput,
    /// 过滤结果中的高亮索引。
    pub selected: usize,
    /// 滚轮显式视口起点；键盘导航清空。
    pub viewport: Option<usize>,
    /// 滚动条拖拽抓取偏移。
    pub scroll_drag: Option<u16>,
    /// 双击判定记录。
    pub last_click: Option<(usize, std::time::Instant)>,
}

impl MoveTodoDialog {
    /// 构造弹窗：默认单条模式、高亮第一项。
    pub fn new(
        todo_id: String,
        source_scope: crate::app::state::todo::TodoScope,
        source_label: String,
        group: Option<(String, usize)>,
        targets: Vec<MoveTodoTarget>,
    ) -> Self {
        Self {
            todo_id,
            source_scope,
            source_label,
            group,
            mode: MoveTodoMode::SingleItem,
            targets,
            query: TextInput::new(String::new()),
            selected: 0,
            viewport: None,
            scroll_drag: None,
            last_click: None,
        }
    }

    /// 搜索命中的候选下标：按显示名与工作区路径做大小写不敏感子串匹配。
    pub fn filtered_indices(&self) -> Vec<usize> {
        let query = self.query.text().trim().to_lowercase();
        self.targets
            .iter()
            .enumerate()
            .filter(|(_, target)| {
                query.is_empty()
                    || target.label.to_lowercase().contains(&query)
                    || target
                        .scope
                        .workspace_path()
                        .is_some_and(|path| path.to_string_lossy().to_lowercase().contains(&query))
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// 搜索词变更后重置高亮到过滤结果首行，并复位滚动与点击现场。
    pub fn normalize_selection(&mut self) {
        self.selected = 0;
        self.viewport = None;
        self.scroll_drag = None;
        self.last_click = None;
    }

    /// 当前高亮的目标候选；空列表或无匹配返回 None。
    pub fn selected_target(&self) -> Option<&MoveTodoTarget> {
        let index = *self.filtered_indices().get(self.selected)?;
        self.targets.get(index)
    }

    /// 按步长移动高亮（钳制，不循环）；返回是否变化。
    pub fn move_selection(&mut self, delta: isize) -> bool {
        let len = self.filtered_indices().len();
        if len == 0 {
            self.viewport = None;
            return false;
        }
        let last = len - 1;
        let next = if delta.is_negative() {
            self.selected.min(last).saturating_sub(delta.unsigned_abs())
        } else {
            self.selected
                .min(last)
                .saturating_add(delta.unsigned_abs())
                .min(last)
        };
        let moved = next != self.selected || self.viewport.is_some();
        self.selected = next;
        self.viewport = None;
        moved
    }

    /// 选中一行（越界忽略）；保留鼠标滚动视口以免双击跳行，返回是否变化。
    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.filtered_indices().len() {
            return false;
        }
        let changed = index != self.selected;
        self.selected = index;
        changed
    }

    /// 滚轮滚动过滤列表视口（高亮不变，越界钳制）；返回是否变化。
    pub fn scroll_viewport(&mut self, delta: isize, start: usize, visible: usize) -> bool {
        let visible = visible.max(1);
        let max_start = self.filtered_indices().len().saturating_sub(visible);
        let current = self.viewport.unwrap_or(start).min(max_start);
        let next = (current as isize + delta).clamp(0, max_start as isize) as usize;
        if next == current && self.viewport.is_some() {
            return false;
        }
        self.viewport = Some(next);
        next != current
    }

    /// 直接设置列表视口起点（滚动条点击/拖拽）；返回是否变化。
    pub fn set_viewport(&mut self, offset: usize, visible: usize) -> bool {
        let visible = visible.max(1);
        let max_start = self.filtered_indices().len().saturating_sub(visible);
        let next = offset.min(max_start);
        if self.viewport == Some(next) {
            return false;
        }
        self.viewport = Some(next);
        true
    }
}
