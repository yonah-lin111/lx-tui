//! lx 页的后台任务页面：在**窗格内**整页显示本会话的后台进程与子 agent。
//!
//! 与浮层（`app::overlay`）不同，这里是窗格自己的第二个页面：进入它不覆盖屏幕，
//! 也不销毁 lx 页状态——`pane.lx` 的会话、消息、草稿、滚动位置全部原样保留，
//! 退出页面即可回到离开时的样子。因此「打开后台任务」不需要保存/恢复任何东西。
//!
//! 页面结构对齐 opencode 的 composer 多 tab：顶部一条 tab（`Processes` / `Agents` / `BTW`），
//! 主体是当前 tab 的列表，底部一行键位提示。`Agents` / `BTW` 上半区是选中目标的完整
//! 消息流（复用主历史渲染与折叠），下半区是列表（滚动/点击切换）。

use crate::chat::agent::AgentStatus;
use crate::ui::text;

use super::Lx;
use super::agent::{AgentsState, SubagentRun};
use super::slash::PanelWindow;

/// 后台任务页的 tab（固定顺序，←/→ 轮转）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TaskTab {
    /// 后台进程列表。
    #[default]
    Processes,
    /// 子代理列表（运行时记录 + 历史记录）。
    Agents,
    /// 外部 ACP Agent 列表与执行流（仅 `LxEntry::Hybrid` 可见）。
    External,
    /// 旁路问答：对话、QA 列表与独立输入框。
    Btw,
}

impl TaskTab {
    /// 默认 tab（非 Hybrid 入口固定 3 项）。
    pub const ALL: [TaskTab; 3] = [TaskTab::Processes, TaskTab::Agents, TaskTab::Btw];

    /// Hybrid 入口完整 tab（4 项，含 `External`）。
    pub const HYBRID_ALL: [TaskTab; 4] = [
        TaskTab::Processes,
        TaskTab::Agents,
        TaskTab::External,
        TaskTab::Btw,
    ];

    /// 按 `lx` 入口返回可用 tab 列表。
    pub const fn tabs_for(entry: super::LxEntry) -> &'static [TaskTab] {
        if entry.is_hybrid() {
            &Self::HYBRID_ALL
        } else {
            &Self::ALL
        }
    }

    /// tab 标签。
    pub fn label(self) -> &'static str {
        match self {
            Self::Processes => text::LX_TASK_TAB_PROCESSES,
            Self::Agents => text::LX_TASK_TAB_AGENTS,
            Self::External => text::LX_TASK_TAB_EXTERNAL,
            Self::Btw => text::LX_TASK_TAB_BTW,
        }
    }
}

/// Agents 面板列表的状态筛选器。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentFilter {
    /// 全部子 agent。
    #[default]
    All,
    /// 仅活动态（`running` / `idle` / `blocked`）。
    Active,
    /// 仅已结束态（`completed` / `failed` / `interrupted` / `cancelled`）。
    Done,
}

impl AgentFilter {
    /// 固定展示顺序。
    pub const ALL: [Self; 3] = [Self::All, Self::Active, Self::Done];

    /// 筛选胶囊标签。
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Active => "active",
            Self::Done => "done",
        }
    }

    /// 轮转到下一个筛选器。
    pub const fn next(self) -> Self {
        match self {
            Self::All => Self::Active,
            Self::Active => Self::Done,
            Self::Done => Self::All,
        }
    }

    /// 外部实例是否满足当前筛选（状态语义与子 agent 一致）。
    pub fn matches_external(self, status: crate::chat::hybrid::ExternalAgentStatus) -> bool {
        use crate::chat::hybrid::ExternalAgentStatus as Status;
        match self {
            Self::All => true,
            Self::Active => matches!(status, Status::Running | Status::Idle),
            Self::Done => matches!(
                status,
                Status::Completed | Status::Failed | Status::Interrupted | Status::Cancelled
            ),
        }
    }

    /// 该 run 是否满足当前筛选。
    pub fn matches(self, run: &SubagentRun) -> bool {
        let status = AgentStatus::parse(&run.status).unwrap_or(AgentStatus::Completed);
        match self {
            Self::All => true,
            Self::Active => matches!(
                status,
                AgentStatus::Running | AgentStatus::Idle | AgentStatus::Blocked
            ),
            Self::Done => matches!(
                status,
                AgentStatus::Completed
                    | AgentStatus::Failed
                    | AgentStatus::Interrupted
                    | AgentStatus::Cancelled
            ),
        }
    }
}

/// 后台进程快照的来源：客户端本地（`!cmd` 或无 Daemon 模式）与 Daemon 远端（`exec_command`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessListSource {
    Local,
    Daemon,
}

/// 后台进程在页面列表里的一行。
///
/// 只装**展示 + 定位**所需的数据：`session_id` 是模型见过的进程会话 ID（停止操作的
/// 唯一键），其余字段供列表行显示。进程句柄不进 `AppState`（`app/` 不持有进程）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessEntry {
    /// 模型见到的进程会话 ID（停止操作的唯一键）。
    pub session_id: u64,
    /// 命令原文（单行化后的展示文本）。
    pub command: String,
    /// 该进程的原始工作目录。
    pub cwd: String,
    /// 是否使用 PTY（交互式）。
    pub tty: bool,
    /// 启动时刻（UTC 毫秒）：用于计算已运行时长。
    pub started_at_ms: i64,
}

impl ProcessEntry {
    /// 已运行时长（毫秒）；`now_ms` 早于启动时刻时按 0 计。
    pub fn elapsed_ms(&self, now_ms: i64) -> i64 {
        now_ms.saturating_sub(self.started_at_ms).max(0)
    }

    /// 运行时长标签：`1m 30s` / `12s` / `2h 05m`（裸时长，前缀由调用方决定）。
    pub fn age_label(&self, now_ms: i64) -> String {
        age_label(self.elapsed_ms(now_ms))
    }
}

/// 毫秒时长 → `12s` / `1m 30s` / `2h 05m`（进程与子 agent 共用一个口径）。
pub(crate) fn age_label(elapsed_ms: i64) -> String {
    let seconds = elapsed_ms / 1_000;
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3_600 {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h {:02}m", seconds / 3_600, (seconds % 3_600) / 60)
    }
}

/// lx 窗格的第二个页面：后台任务管理。
///
/// 数据由事件层按需回投（`app/` 不持有进程句柄）；页面自身只保存展示状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskPage {
    /// 当前 tab。
    pub tab: TaskTab,
    /// 本会话当前运行中的后台进程（由本地与 Daemon 两路来源合并而成）。
    pub processes: Vec<ProcessEntry>,
    /// 最近一次本地进程快照（用于与 Daemon 快照无闪烁合并）。
    pub local_processes: Vec<ProcessEntry>,
    /// 最近一次 Daemon 进程快照（用于与本地快照无闪烁合并）。
    pub daemon_processes: Vec<ProcessEntry>,
    /// 计算运行时长的"现在"（UTC 毫秒），由事件循环每轮刷新。
    pub now_ms: i64,
    /// 进程列表的窗口状态（高亮/锚点/显式视口）。
    pub window: PanelWindow,
    /// `[open]` 带进来的目标进程会话 ID：**一次性定位请求**。
    ///
    /// 落地由 [`Self::resolve_focus`] 消费（高亮落到该任务并清空），因此不会
    /// 干扰后续的 ↑/↓ 操作；目标进程已经退出时回落列表首项。
    pub focus: Option<u64>,
    /// 高亮任务的输出尾部快照（事件层回投；`app/` 不持有进程句柄）。
    pub output: Vec<String>,
    /// 输出区顶部行偏移（`PageUp`/`PageDown` 与滚轮用）。
    pub output_scroll: usize,
    /// 输出区可见行数（事件循环在绘制前写入）。
    ///
    /// 翻页与滚动条几何需要知道「一屏几行」，而 `app/` 拿不到窗格几何——与
    /// `LxChat::viewport_top` 同一套做法：渲染只读、事件循环写。
    /// 面板打开时历史区根本没画，因此**不**维护历史行数（那会白烧每帧一次
    /// markdown 排版，且没有任何读者）。
    pub output_visible: usize,
    /// Agents 页签的窗口状态（与进程列表的 `window` 分开）。
    pub agents_window: PanelWindow,
    /// 一次性的 agent 定位请求（点击卡片链接时写入；列表回投后消费）。
    pub agents_focus: Option<String>,
    /// Agents 列表的状态筛选器。
    pub agent_filter: AgentFilter,
    /// Agents 列表搜索框；列表态常驻焦点。
    pub agents_search: crate::app::overlay::TextInput,
    /// 正在编辑的 agent_id；None 为列表态。
    pub agent_edit: Option<String>,
    /// Agents 列表请求在途（打开/切到该页时置位，列表回投后清除）。
    pub agents_loading: bool,
    /// External 页签列表高亮窗口状态。
    pub external_window: PanelWindow,
    /// External 详情区滚动偏移。
    pub external_scroll: usize,
    /// External 详情区是否跟随底部（新输出自动滚到最新）。
    pub external_follow: bool,
    /// External 详情区可见行数（事件循环/渲染前写入）。
    pub external_visible: usize,
    /// 一次性的外部 Agent 定位请求（`agent_id`）。
    pub external_focus: Option<String>,
    /// External 列表搜索框；列表态常驻焦点。
    pub external_search: crate::app::overlay::TextInput,
    /// External 列表状态筛选器。
    pub external_filter: AgentFilter,
    /// External 详情区上一帧总行数（折叠补偿用）。
    pub external_total_rows: usize,
    /// External 详情区内容/折叠状态已变更，下一轮绘制前需结合块级锚点重算行数。
    pub external_rows_dirty: bool,
}

impl Default for TaskPage {
    fn default() -> Self {
        Self {
            tab: TaskTab::default(),
            processes: Vec::new(),
            local_processes: Vec::new(),
            daemon_processes: Vec::new(),
            now_ms: 0,
            window: PanelWindow::default(),
            focus: None,
            output: Vec::new(),
            output_scroll: 0,
            output_visible: 0,
            agents_window: PanelWindow::default(),
            agents_focus: None,
            agent_filter: AgentFilter::default(),
            agents_search: crate::app::overlay::TextInput::default(),
            agent_edit: None,
            agents_loading: false,
            external_window: PanelWindow::default(),
            external_scroll: 0,
            external_follow: true,
            external_visible: 0,
            external_focus: None,
            external_search: crate::app::overlay::TextInput::default(),
            external_filter: AgentFilter::default(),
            external_total_rows: 0,
            external_rows_dirty: false,
        }
    }
}

impl TaskPage {
    /// 当前 Agents 页签筛选 + 搜索后的真实下标。
    pub fn agent_visible_indices(&self, agents: &AgentsState) -> Vec<usize> {
        agents.visible_indices(self.agent_filter, self.agents_search.text())
    }

    /// 当前 tab 的条目数。
    pub fn len(&self, agents: &AgentsState) -> usize {
        match self.tab {
            TaskTab::Processes => self.processes.len(),
            TaskTab::Agents => agents
                .visible_indices(self.agent_filter, self.agents_search.text())
                .len(),
            // BTW / External 列表不通过 `AgentsState` 计数；请使用 `len_for(&lx)`。
            TaskTab::External | TaskTab::Btw => 0,
        }
    }

    /// 完整上下文下的当前 tab 条目数（含 External 运行列表）。
    pub fn len_for(&self, lx: &Lx) -> usize {
        match self.tab {
            TaskTab::External => lx.external_agents.runs.len(),
            _ => self.len(&lx.agents),
        }
    }

    /// 当前 tab 是否没有条目。
    pub fn is_empty(&self, agents: &AgentsState) -> bool {
        self.len(agents) == 0
    }

    /// 完整上下文下当前 tab 是否为空。
    pub fn is_empty_for(&self, lx: &Lx) -> bool {
        self.len_for(lx) == 0
    }

    /// 当前激活页签的上方内容区是否处于最底部。
    ///
    /// 只读派生，供 `chat_bar` 决定是否显示「回到底部」按钮：`Processes` 看输出偏移，
    /// `Agents` 看选中子 agent 的 `follow`，`Btw` 看当前线程的滚动是否贴尾。
    /// 消息为空时没有可滚动的历史，一律视为触底。
    pub fn is_at_bottom(&self, lx: &Lx) -> bool {
        match self.tab {
            TaskTab::Processes => {
                self.output_visible == 0 || self.output_scroll >= self.output_max_scroll()
            }
            TaskTab::Agents => self
                .detail_agent_index(&lx.agents)
                .and_then(|index| lx.agents.runs.get(index))
                .is_none_or(|run| {
                    run.chat.messages.is_empty()
                        || run.follow
                        || (run.visible > 0
                            && run.scroll >= run.total_rows.saturating_sub(run.visible))
                }),
            TaskTab::External => {
                self.detail_external_index(&lx.external_agents)
                    .and_then(|index| lx.external_agents.runs.get(index))
                    .is_none_or(|run| run.chat.messages.is_empty())
                    || self.external_follow
            }
            TaskTab::Btw => lx.btw.active_thread().is_none_or(|thread| {
                thread.chat.messages.is_empty()
                    || thread.follow
                    || (thread.visible > 0
                        && thread.scroll >= thread.total_rows.saturating_sub(thread.visible))
            }),
        }
    }

    /// 直接设置 External 详情顶部偏移；触底时恢复跟随；返回是否变化。
    ///
    /// `max = total_rows - visible_rows`。渲染只读 `external_follow` / `external_scroll`，
    /// 不在这里之外重算顶部行。
    pub fn set_external_detail_scroll(&mut self, offset: usize, max: usize) -> bool {
        let next = offset.min(max);
        let follow = next >= max;
        let changed = self.external_scroll != next || self.external_follow != follow;
        self.external_scroll = next;
        self.external_follow = follow;
        changed
    }

    /// 高亮当前的进程条目（`Processes` tab 且索引有效时）。
    pub fn selected(&self) -> Option<&ProcessEntry> {
        matches!(self.tab, TaskTab::Processes)
            .then(|| self.processes.get(self.window.active))
            .flatten()
    }

    /// 高亮当前的子 agent（`Agents` tab 且索引有效时）。
    pub fn selected_agent<'a>(&self, agents: &'a AgentsState) -> Option<&'a SubagentRun> {
        matches!(self.tab, TaskTab::Agents)
            .then(|| self.selected_agent_index(agents))
            .flatten()
            .and_then(|index| agents.runs.get(index))
    }

    /// 详情区当前展示的子 agent（搜索无命中时仍保留最后选中项）。
    pub fn detail_agent<'a>(&self, agents: &'a AgentsState) -> Option<&'a SubagentRun> {
        matches!(self.tab, TaskTab::Agents)
            .then(|| self.detail_agent_index(agents))
            .flatten()
            .and_then(|index| agents.runs.get(index))
    }

    /// 把筛选 + 搜索后列表里的高亮位置映射回 `agents.runs` 的真实下标。
    pub fn selected_agent_index(&self, agents: &AgentsState) -> Option<usize> {
        agents
            .visible_indices(self.agent_filter, self.agents_search.text())
            .get(self.agents_window.active)
            .copied()
    }

    /// 详情区使用的 agent：可见选中项优先，搜索无命中时回退稳定 `selected_id`。
    pub fn detail_agent_index(&self, agents: &AgentsState) -> Option<usize> {
        self.selected_agent_index(agents).or_else(|| {
            let selected = agents.selected_id.as_deref()?;
            agents.runs.iter().position(|run| run.agent_id == selected)
        })
    }

    /// External 列表筛选 + 搜索后的真实下标序列。
    pub fn filtered_external_indices(
        &self,
        external: &super::hybrid::ExternalAgentsState,
    ) -> Vec<usize> {
        external.visible_indices(self.external_filter, self.external_search.text())
    }

    /// External tab 当前高亮索引（筛选位置映射回 `external.runs` 的真实下标）。
    pub fn selected_external_index(
        &self,
        external: &super::hybrid::ExternalAgentsState,
    ) -> Option<usize> {
        matches!(self.tab, TaskTab::External)
            .then(|| self.filtered_external_indices(external))
            .and_then(|visible| visible.get(self.external_window.active).copied())
    }

    /// 详情区使用的外部实例：可见选中项优先，筛选无命中时回退稳定 `selected_id`，最后回退首项。
    pub fn detail_external_index(
        &self,
        external: &super::hybrid::ExternalAgentsState,
    ) -> Option<usize> {
        self.selected_external_index(external).or_else(|| {
            external
                .selected_id
                .as_deref()
                .and_then(|selected| {
                    external
                        .runs
                        .iter()
                        .position(|run| run.agent_id == selected)
                })
                .or_else(|| (!external.runs.is_empty()).then_some(0))
        })
    }

    /// External tab 当前高亮的外部 Agent 实例。
    pub fn selected_external<'a>(
        &self,
        external: &'a super::hybrid::ExternalAgentsState,
    ) -> Option<&'a super::hybrid::ExternalAgentRunView> {
        self.selected_external_index(external)
            .and_then(|index| external.runs.get(index))
    }

    /// 按稳定 `selected_id` 恢复 External 列表高亮；缺失时落在首项并钳制视口。
    ///
    /// 高亮换了实例时详情区回到最新输出（`external_follow = true` 且偏移归零）；
    /// 同一实例的流式增量回投不会改高亮，用户上翻的阅读位置得以保留。
    pub fn sync_external_window(&mut self, external: &super::hybrid::ExternalAgentsState) {
        let visible = self.filtered_external_indices(external);
        let position = external
            .selected_id
            .as_deref()
            .and_then(|selected| {
                visible.iter().position(|index| {
                    external
                        .runs
                        .get(*index)
                        .is_some_and(|run| run.agent_id == selected)
                })
            })
            .unwrap_or(0);
        if position != self.external_window.active {
            self.external_scroll = 0;
            self.external_follow = true;
        }
        self.external_window.active = position;
        self.external_window.anchor = position;
        self.external_window.viewport = None;
        clamp_task_window_visible(
            &mut self.external_window,
            visible.len(),
            crate::ui::main_content::lx::task::LIST_MAX_SEARCH,
        );
    }

    /// 按稳定 `selected_id` 恢复 Agents 列表高亮；无稳定项时落在首个可见项。
    pub fn sync_agent_window(&mut self, agents: &AgentsState) {
        let visible = agents.visible_indices(self.agent_filter, self.agents_search.text());
        let position = agents
            .selected_id
            .as_deref()
            .and_then(|selected| {
                visible.iter().position(|index| {
                    agents
                        .runs
                        .get(*index)
                        .is_some_and(|run| run.agent_id == selected)
                })
            })
            .unwrap_or(0);
        self.agents_window.active = position;
        self.agents_window.anchor = position;
        self.agents_window.viewport = None;
        clamp_task_window_visible(
            &mut self.agents_window,
            visible.len(),
            crate::ui::main_content::lx::task::LIST_MAX_SEARCH,
        );
    }

    /// 当前 tab 的高亮窗口（进程 / 子 agent / 外部 agent 各一份）。
    fn active_window(&self) -> &PanelWindow {
        match self.tab {
            TaskTab::Processes => &self.window,
            TaskTab::Agents => &self.agents_window,
            TaskTab::External => &self.external_window,
            // BTW 没有列表窗口；保留主列表引用只为满足穷尽匹配。
            TaskTab::Btw => &self.window,
        }
    }

    /// 当前 tab 的高亮窗口（可变）。
    fn active_window_mut(&mut self) -> &mut PanelWindow {
        match self.tab {
            TaskTab::Processes => &mut self.window,
            TaskTab::Agents => &mut self.agents_window,
            TaskTab::External => &mut self.external_window,
            TaskTab::Btw => &mut self.window,
        }
    }

    /// 按当前 tab 集合钳制高亮窗口。
    pub fn clamp(&mut self, agents: &AgentsState) {
        clamp_task_window(&mut self.window, self.processes.len());
        clamp_task_window_visible(
            &mut self.agents_window,
            agents
                .visible_indices(self.agent_filter, self.agents_search.text())
                .len(),
            crate::ui::main_content::lx::task::LIST_MAX_SEARCH,
        );
    }

    /// 按全部数据源（含 External 列表）钳制高亮窗口。
    pub fn clamp_for(
        &mut self,
        agents: &AgentsState,
        external: &super::hybrid::ExternalAgentsState,
    ) {
        self.clamp(agents);
        let external_len = self.filtered_external_indices(external).len();
        clamp_task_window_visible(
            &mut self.external_window,
            external_len,
            crate::ui::main_content::lx::task::LIST_MAX_SEARCH,
        );
    }

    /// 按指定入口的 Tab 集合轮转（`Hybrid` 4 项，其余 3 项）。
    pub fn cycle_tab_for(&mut self, entry: super::LxEntry, delta: isize) -> bool {
        let tabs = TaskTab::tabs_for(entry);
        let count = tabs.len() as isize;
        let current = tabs.iter().position(|tab| *tab == self.tab).unwrap_or(0) as isize;
        let next = (current + delta).rem_euclid(count) as usize;
        self.select_tab(tabs[next])
    }

    /// 切换 tab（←/→ 轮转默认 3 项），并钳制高亮。
    pub fn cycle_tab(&mut self, delta: isize) -> bool {
        self.cycle_tab_for(super::LxEntry::Native, delta)
    }

    /// 直接切到指定 tab（鼠标点击）；返回是否变化。
    pub fn select_tab(&mut self, tab: TaskTab) -> bool {
        if self.tab == tab {
            return false;
        }
        self.tab = tab;
        self.agent_edit = None;
        self.agents_search.clear();
        self.agents_loading = false;
        self.external_search.clear();
        clamp_task_window(&mut self.window, self.processes.len());
        true
    }

    /// 移动高亮（**不循环**，到两端即停）；返回高亮是否真的移动了。
    ///
    /// 不循环是「↑ 在列表顶部回到输入框」的前提：面板要能分辨"上移成功"与
    /// "已经在顶部、无处可去"，后者才该退出面板。循环会把顶部再绕回底部，
    /// 用户永远退不出去。
    pub fn move_active(&mut self, agents: &AgentsState, delta: isize) -> bool {
        let len = self.len(agents);
        self.move_active_len(len, delta)
    }

    /// 已知条目数时移动高亮（避免在持有窗格可变借用时再借 `state`）。
    pub fn move_active_len(&mut self, len: usize, delta: isize) -> bool {
        if len == 0 {
            return false;
        }
        let visible = if matches!(self.tab, TaskTab::Agents | TaskTab::External) {
            crate::ui::main_content::lx::task::LIST_MAX_SEARCH
        } else {
            crate::ui::main_content::lx::task::LIST_MAX
        };
        let max_scroll = len.saturating_sub(visible);
        let last = len - 1;
        let active = self.active_window().active.min(last);
        let current_viewport = self.active_window().viewport.map(|v| v.min(max_scroll));
        let next = (active as isize + delta).clamp(0, last as isize) as usize;
        if next == active {
            // 高亮已在首项但视口被鼠标滚到了下方：按 ↑ 先把视口收回顶部，不误关面板。
            if delta < 0 && current_viewport.is_some_and(|v| v > 0) {
                self.active_window_mut().viewport = None;
                return true;
            }
            return false;
        }
        let tab = self.tab;
        let window = self.active_window_mut();
        window.active = next;
        window.anchor = next;
        window.viewport = current_viewport.map(|v| {
            if next < v {
                next
            } else if visible > 0 && next >= v.saturating_add(visible) {
                next.saturating_add(1)
                    .saturating_sub(visible)
                    .min(max_scroll)
            } else {
                v
            }
        });
        if tab == TaskTab::Processes {
            // 换任务就把输出贴到尾部：用户点开/切到某条任务，关心的是它**最新**的输出。
            self.pin_output_to_tail();
        }
        true
    }

    /// 消费一次性的 `[open]` 定位请求：高亮落到指定会话的进程。
    ///
    /// **列表还没到时要保留请求**：`[open]` 打开面板那一刻 `processes` 必然是空的
    /// （真正的列表由 `ListSessionProcesses` 在下一轮回投）。早先这里先 `take()`
    /// 再判空，请求就被吃掉了，高亮永远落在首项。现在只在列表非空时消费。
    ///
    /// 目标进程已消失（卡片还留在历史里，但进程早退出了）时回落列表首项——
    /// 面板照常打开，而不是给一个空高亮。请求无论成败都清空（一次性）。
    pub fn resolve_focus(&mut self) {
        self.resolve_focus_for(ProcessListSource::Daemon, false);
    }

    /// 按来源消费一次性的 `[open]` 定位请求：
    /// 当已连接 Daemon 且本地快照先到达但未命中目标时，保留 `focus` 等待 Daemon 回包再消费。
    pub fn resolve_focus_for(&mut self, source: ProcessListSource, daemon_connected: bool) {
        if self.processes.is_empty() {
            return;
        }
        let Some(session_id) = self.focus else {
            return;
        };
        if let Some(index) = self
            .processes
            .iter()
            .position(|process| process.session_id == session_id)
        {
            self.focus = None;
            self.window.active = index;
            self.window.anchor = index;
            self.window.viewport = None;
            self.window.clamp(self.processes.len());
            self.pin_output_to_tail();
            return;
        }
        if source == ProcessListSource::Local && daemon_connected {
            return;
        }
        self.focus = None;
        self.window.active = 0;
        self.window.anchor = 0;
        self.window.viewport = None;
        self.window.clamp(self.processes.len());
        self.pin_output_to_tail();
    }

    /// 清空双源进程快照与输出（会话切换或 `/new` 时调用，防止旧会话进程残留）。
    pub fn clear_processes(&mut self) {
        self.local_processes.clear();
        self.daemon_processes.clear();
        self.processes.clear();
        self.output.clear();
        self.output_scroll = 0;
        self.window = PanelWindow::default();
        self.focus = None;
    }

    /// 输出视口贴到尾部（最新输出）；总行数不足一屏时归零。
    pub fn pin_output_to_tail(&mut self) {
        self.output_scroll = self.output_max_scroll();
    }

    /// 输出区可滚动的最大偏移（总行数 − 可见行数）。
    ///
    /// `pub(crate)`：滚动条轨道点击/拖拽也要用它，**不能**在别处再写一遍公式，
    /// 否则「键盘滚到哪停」与「拖拽滚到哪停」会分叉。
    pub(crate) fn output_max_scroll(&self) -> usize {
        self.output.len().saturating_sub(self.output_visible)
    }

    /// 可见行数变化后调整滚动位置并写入新行数。
    ///
    /// 「是否原本贴尾」用**旧**可见行数判断（此时 `output_visible` 还是上一帧的值）：
    /// 直接在写入新行数之后再 `pin_output_to_tail()` 会在用户改窗口大小时把他从
    /// 日志中间甩到最新一屏——与 [`Self::set_output`] 里的 `was_at_tail` 同一规则。
    pub fn resize_output_viewport(&mut self, visible: usize) {
        let was_at_tail = self.output_scroll >= self.output_max_scroll();
        self.output_visible = visible;
        let max = self.output_max_scroll();
        self.output_scroll = if was_at_tail || self.output.len() <= visible.saturating_add(1) {
            max
        } else {
            self.output_scroll.min(max)
        };
    }

    /// 列表滚轮：移动显式视口起点（`visible` 为当前可见行数）；返回是否移动。
    pub fn scroll_window(&mut self, delta: isize, visible: usize) -> bool {
        let len = self.processes.len();
        scroll_window(&mut self.window, len, delta, visible)
    }

    /// Agents 列表滚轮：与进程列表同一套窗口语义（高亮可滚出视口）。
    pub fn scroll_agents_window(&mut self, delta: isize, visible: usize, len: usize) -> bool {
        scroll_window(&mut self.agents_window, len, delta, visible)
    }

    /// 直接设置进程列表显式视口起点（滚动条轨道点击/thumb 拖拽）；返回是否变化。
    pub fn set_window_scroll(&mut self, offset: usize, visible: usize) -> bool {
        let len = self.processes.len();
        set_window_scroll(&mut self.window, len, offset, visible)
    }

    /// 直接设置 Agents 列表显式视口起点（滚动条轨道点击/thumb 拖拽）；返回是否变化。
    pub fn set_agents_window_scroll(&mut self, offset: usize, visible: usize, len: usize) -> bool {
        set_window_scroll(&mut self.agents_window, len, offset, visible)
    }

    /// External 列表滚轮：移动显式视口起点；返回是否移动。
    pub fn scroll_external_window(&mut self, delta: isize, visible: usize, len: usize) -> bool {
        scroll_window(&mut self.external_window, len, delta, visible)
    }

    /// 直接设置 External 列表显式视口起点；返回是否变化。
    pub fn set_external_window_scroll(
        &mut self,
        offset: usize,
        visible: usize,
        len: usize,
    ) -> bool {
        set_window_scroll(&mut self.external_window, len, offset, visible)
    }

    /// 翻动输出区（负数向上）；返回视口是否移动。
    pub fn scroll_output(&mut self, delta: isize) -> bool {
        let max = self.output_max_scroll();
        let current = self.output_scroll.min(max);
        let mut next = (current as isize)
            .saturating_add(delta)
            .clamp(0, max as isize) as usize;
        if delta > 0 && next.saturating_add(1) >= max {
            next = max;
        }
        let moved = next != self.output_scroll;
        self.output_scroll = next;
        moved
    }

    /// 写入高亮任务的输出快照。
    ///
    /// **不改变滚动位置**：面板每轮都会重新拉一次输出，如果每次都贴尾，用户往上翻
    /// 看历史日志时就会被立刻拽回底部（用户报的 bug）。「贴尾」只发生在真正切换
    /// 目标的时刻——打开面板定位（[`Self::resolve_focus`]）与切换高亮
    /// （[`Self::move_active`]）。
    ///
    /// 内容变短时把偏移钳到新的上限，避免视口停在一个越界位置。
    pub fn set_output(&mut self, output: Vec<String>) -> bool {
        if self.output == output {
            return false;
        }
        let was_at_tail = self.output_scroll >= self.output_max_scroll();
        self.output = output;
        let max = self.output_max_scroll();
        self.output_scroll = if was_at_tail {
            // 原本就贴着底部（跟随最新）→ 继续跟随，新日志照常推进。
            max
        } else {
            // 用户手动上翻过 → 保持位置，只做越界钳制。
            self.output_scroll.min(max)
        };
        true
    }

    /// 以新列表替换进程并钳制高亮；返回**列表内容**是否变化。
    ///
    /// `now_ms` 只用于渲染时长，不参与「是否变化」判定：它由 `tick_task_pages`
    /// 单独按秒推进。早先把它算进变化判定，导致面板打开期间每次回投都判「有变化」
    /// → 每帧重绘。
    pub fn set_processes(&mut self, processes: Vec<ProcessEntry>, now_ms: i64) -> bool {
        let changed = self.processes != processes;
        self.processes = processes;
        self.now_ms = now_ms;
        // 列表长度变了才需要钳制（且按进程列表长度，不看当前 tab）。
        if changed {
            clamp_task_window(&mut self.window, self.processes.len());
        }
        changed
    }

    /// 按来源更新进程列表并合并为最终展示列表；仅在合并结果发生变化时返回 `true`。
    pub fn set_processes_for_source(
        &mut self,
        source: ProcessListSource,
        entries: Vec<ProcessEntry>,
        now_ms: i64,
    ) -> bool {
        let slot = match source {
            ProcessListSource::Local => &mut self.local_processes,
            ProcessListSource::Daemon => &mut self.daemon_processes,
        };
        if *slot == entries {
            self.now_ms = now_ms;
            return false;
        }
        *slot = entries;
        let merged = self.merge_process_sources();
        self.set_processes(merged, now_ms)
    }

    /// 合并 `local_processes` 与 `daemon_processes`（按 `session_id` 去重，保持稳定顺序）。
    fn merge_process_sources(&self) -> Vec<ProcessEntry> {
        let mut merged =
            Vec::with_capacity(self.local_processes.len() + self.daemon_processes.len());
        merged.extend(self.local_processes.iter().cloned());
        for entry in &self.daemon_processes {
            if !merged
                .iter()
                .any(|existing| existing.session_id == entry.session_id)
            {
                merged.push(entry.clone());
            }
        }
        merged
    }

    /// 判断当前高亮进程是否归属指定来源（用于在多源并存时防止非归属来源误清输出区）。
    pub fn selected_belongs_to(&self, source: ProcessListSource) -> bool {
        let Some(selected) = self.selected() else {
            return false;
        };
        match source {
            ProcessListSource::Local => self
                .local_processes
                .iter()
                .any(|p| p.session_id == selected.session_id),
            ProcessListSource::Daemon => self
                .daemon_processes
                .iter()
                .any(|p| p.session_id == selected.session_id),
        }
    }

    /// 按来源更新高亮进程的输出尾部：
    /// - 合并列表为空时清空输出；
    /// - 仅当当前高亮进程归属该来源时才更新 `self.output`，杜绝另一来源的空输出覆盖。
    pub fn set_output_for_source(
        &mut self,
        source: ProcessListSource,
        output: Vec<String>,
    ) -> bool {
        if self.processes.is_empty() {
            return self.set_output(Vec::new());
        }
        if !self.selected_belongs_to(source) {
            return false;
        }
        self.set_output(output)
    }

    /// 移除已退出的进程（保留高亮所及范围内最近的位置）；返回是否有变化。
    pub fn retain_process(&mut self, process_session_id: u64) -> bool {
        self.local_processes
            .retain(|process| process.session_id != process_session_id);
        self.daemon_processes
            .retain(|process| process.session_id != process_session_id);
        let before = self.processes.len();
        self.processes
            .retain(|process| process.session_id != process_session_id);
        if self.processes.len() == before {
            return false;
        }
        clamp_task_window(&mut self.window, self.processes.len());
        true
    }
}

/// 按后台任务列表可见高度钳制高亮与显式视口起点（`len <= LIST_MAX` 时归 `None`）。
pub(crate) fn clamp_task_window(window: &mut PanelWindow, len: usize) {
    clamp_task_window_visible(window, len, crate::ui::main_content::lx::task::LIST_MAX);
}

/// 按指定可见行数钳制高亮与显式视口（Agents 用 5 行，Processes 用 6 行）。
pub(crate) fn clamp_task_window_visible(window: &mut PanelWindow, len: usize, visible: usize) {
    window.clamp(len);
    if len <= visible {
        window.viewport = None;
    } else if let Some(viewport) = window.viewport.as_mut() {
        *viewport = (*viewport).min(len - visible);
    }
}

/// 滚轮移动任意列表的显式视口（进程与 Agents 共用）。
pub(crate) fn scroll_window(
    window: &mut PanelWindow,
    len: usize,
    delta: isize,
    visible: usize,
) -> bool {
    if len == 0 || visible == 0 || len <= visible {
        window.viewport = None;
        return false;
    }
    let max = len.saturating_sub(visible);
    let current = window.viewport.map(|v| v.min(max)).unwrap_or_else(|| {
        // 没有显式视口时以高亮为准（与渲染的 `window_start` 同口径）。
        let active = window.active.min(len - 1);
        active.saturating_sub(visible - 1).min(max)
    });
    let next = (current as isize)
        .saturating_add(delta)
        .clamp(0, max as isize) as usize;
    if next == current {
        if let Some(viewport) = window.viewport.as_mut() {
            *viewport = next;
        }
        return false;
    }
    window.viewport = Some(next);
    true
}

/// 直接设置任意列表显式视口起点（滚动条轨道点击/thumb 拖拽）。
fn set_window_scroll(window: &mut PanelWindow, len: usize, offset: usize, visible: usize) -> bool {
    if len == 0 || visible == 0 || len <= visible {
        window.viewport = None;
        return false;
    }
    let max = len.saturating_sub(visible);
    let current = window.viewport.map(|v| v.min(max)).unwrap_or_else(|| {
        let active = window.active.min(len - 1);
        active.saturating_sub(visible - 1).min(max)
    });
    let next = offset.min(max);
    if next == current {
        if let Some(viewport) = window.viewport.as_mut() {
            *viewport = next;
        }
        return false;
    }
    window.viewport = Some(next);
    true
}

#[cfg(test)]
mod tests;
