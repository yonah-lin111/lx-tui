//! 侧栏 Agents `Bind session` 居中模态弹窗状态：异步加载、过滤与选择滚动。

use crate::agent_session::AgentSessionSummary;
use crate::detect::AgentKind;
use crate::tiling::PaneId;

use super::TextInput;

/// 侧栏 Agents `Bind session` 弹窗状态。
#[derive(Debug)]
pub struct BindSessionDialog {
    /// 请求代号：丢弃迟到/过期后台发现结果。
    pub request_id: u64,
    pub workspace: usize,
    pub tab: usize,
    pub pane: PaneId,
    pub kind: AgentKind,
    /// 打开时窗格当前绑定的 `session_id`（用于 `(bound)` 标记与初选高亮）。
    pub current_session_id: Option<String>,
    /// 搜索过滤输入（标题或 session ID 子串）。
    pub query: TextInput,
    /// 当前工作区发现到的全部会话快照。
    pub sessions: Vec<AgentSessionSummary>,
    /// 当前高亮行（`filtered_indices` 中的下标）。
    pub selected: usize,
    /// 滚轮/滚动条滚动后的显式窗口起点；键盘移动或改搜索词后清空。
    pub viewport: Option<usize>,
    /// 后台列表尚未返回。
    pub loading: bool,
}

impl BindSessionDialog {
    /// 构造加载态弹窗。
    pub fn new(
        request_id: u64,
        workspace: usize,
        tab: usize,
        pane: PaneId,
        kind: AgentKind,
        current_session_id: Option<String>,
    ) -> Self {
        Self {
            request_id,
            workspace,
            tab,
            pane,
            kind,
            current_session_id,
            query: TextInput::new(String::new()),
            sessions: Vec::new(),
            selected: 0,
            viewport: None,
            loading: true,
        }
    }

    /// 填充异步加载到的会话列表，并尽量高亮当前已绑定会话。
    pub fn set_sessions(&mut self, sessions: Vec<AgentSessionSummary>) {
        self.loading = false;
        self.sessions = sessions;
        self.viewport = None;
        let filtered = self.filtered_indices();
        self.selected = self
            .current_session_id
            .as_deref()
            .and_then(|bound_id| {
                filtered
                    .iter()
                    .position(|&idx| self.sessions.get(idx).is_some_and(|s| s.id == bound_id))
            })
            .unwrap_or(0);
    }

    /// 搜索命中的候选下标：按会话标题与 session ID 大小写不敏感子串过滤。
    pub fn filtered_indices(&self) -> Vec<usize> {
        let query = self.query.text().trim().to_lowercase();
        self.sessions
            .iter()
            .enumerate()
            .filter(|(_, session)| {
                query.is_empty()
                    || session.id.to_lowercase().contains(&query)
                    || session
                        .title
                        .as_deref()
                        .is_some_and(|title| title.to_lowercase().contains(&query))
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// 搜索词变更后重置高亮到过滤结果首行，并恢复窗口自动跟随。
    pub fn normalize_selection(&mut self) {
        self.selected = 0;
        self.viewport = None;
    }

    /// 当前高亮的会话条目；加载中、空列表或无匹配返回 None。
    pub fn selected_session(&self) -> Option<&AgentSessionSummary> {
        let index = *self.filtered_indices().get(self.selected)?;
        self.sessions.get(index)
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
