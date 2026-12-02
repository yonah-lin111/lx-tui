//! prompt 文件提及面板：`@` 查询对应的候选、本地/远端扫描缓存、
//! 异步结果代号与模板块 worktree 绑定解析。

pub mod remote;

use std::ops::Range;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::super::markdown::{
    self, MentionEntry, MentionPanel, WorktreeBinding, WorktreeCandidate, block_worktree_branch,
    resolve_binding,
};
pub use remote::{MentionScanRequest, RemoteMentionContext, RemoteMentionStatus};
use remote::{
    REMOTE_MENTION_CACHE_TTL, RemoteMentionState, is_absolute_mount_prefix, is_scope_covered_in,
    join_remote_dir, merge_remote_entries, query_relative_scope,
};

/// 未解析绑定的 worktree 列表最小重试间隔：避免持续停在块内时反复起 git。
const WORKTREE_RETRY_INTERVAL: Duration = Duration::from_secs(2);

/// @ 面板取根选择：绑定 linked worktree 时先选主 checkout 或绑定 checkout。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MentionRootChoice {
    Main,
    Worktree,
}

/// @ 命令面板顶栏 Tab。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MentionTab {
    #[default]
    Files,
    RefDir,
    Skills,
    Mcp,
    Subagents,
    External,
}

impl MentionTab {
    /// `lx` 主输入框（Native）完整 Tab 列表（5 项）。
    pub const ALL: [Self; 5] = [
        Self::Files,
        Self::RefDir,
        Self::Skills,
        Self::Mcp,
        Self::Subagents,
    ];

    /// `lx` Hybrid 入口完整 Tab 列表（6 项，含 `External`）。
    pub const HYBRID_ALL: [Self; 6] = [
        Self::Files,
        Self::RefDir,
        Self::Skills,
        Self::Mcp,
        Self::Subagents,
        Self::External,
    ];

    /// 右侧 `Prompt` 编辑器 Tab 列表（保持 4 项，不含会话态 `Subagents` 与 `External`）。
    pub const PROMPT_ALL: [Self; 4] = [Self::Files, Self::RefDir, Self::Skills, Self::Mcp];

    /// 由顶栏 Tab 下标（0..5）解析。
    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    /// 由 Hybrid 顶栏 Tab 下标（0..6）解析。
    pub fn from_hybrid_index(index: usize) -> Option<Self> {
        Self::HYBRID_ALL.get(index).copied()
    }

    /// 由右侧 `Prompt` 顶栏 Tab 下标（0..4）解析。
    pub fn from_prompt_index(index: usize) -> Option<Self> {
        Self::PROMPT_ALL.get(index).copied()
    }

    /// `lx` 主输入框向后循环切换（5 Tab）。
    pub fn next(self) -> Self {
        match self {
            Self::Files => Self::RefDir,
            Self::RefDir => Self::Skills,
            Self::Skills => Self::Mcp,
            Self::Mcp => Self::Subagents,
            Self::Subagents | Self::External => Self::Files,
        }
    }

    /// `lx` 主输入框向前循环切换（5 Tab）。
    pub fn prev(self) -> Self {
        match self {
            Self::Files => Self::Subagents,
            Self::RefDir => Self::Files,
            Self::Skills => Self::RefDir,
            Self::Mcp => Self::Skills,
            Self::Subagents | Self::External => Self::Mcp,
        }
    }

    /// 右侧 `Prompt` 编辑器向后循环切换（4 Tab）。
    pub fn next_prompt(self) -> Self {
        match self {
            Self::Files => Self::RefDir,
            Self::RefDir => Self::Skills,
            Self::Skills => Self::Mcp,
            Self::Mcp | Self::Subagents | Self::External => Self::Files,
        }
    }

    /// 右侧 `Prompt` 编辑器向前循环切换（4 Tab）。
    pub fn prev_prompt(self) -> Self {
        match self {
            Self::Files | Self::Subagents | Self::External => Self::Mcp,
            Self::RefDir => Self::Files,
            Self::Skills => Self::RefDir,
            Self::Mcp => Self::Skills,
        }
    }
}

/// `@` 面板 `MCP` Tab 的候选条目（纯数据，由事件层按生效配置同步）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpMentionEntry {
    pub name: String,
    pub detail: String,
}

impl McpMentionEntry {
    pub fn new(name: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            detail: detail.into(),
        }
    }
}

/// 文件提及面板状态：面板、扫描根、缓存、在途代号、高亮与 worktree / 远端绑定。
#[derive(Debug)]
pub struct MentionState {
    panel: Option<MentionPanel>,
    /// 显式绑定根（prompt 底栏 `ws:` 或工作区 cwd）；未绑定或 Remote 工作区时 None。
    root: Option<PathBuf>,
    cache: Option<Vec<MentionEntry>>,
    /// 缓存已过期（新 `@` 会话/外部写入/重新聚焦），下一次请求后台静默重扫。
    cache_dirty: bool,
    /// 最近一次成功写入 `cache` 的时刻。
    cached_at: Option<Instant>,
    generation: u64,
    pending: bool,
    /// 显示中工作区的 git 仓库根（主 checkout）。
    worktree_repo: Option<PathBuf>,
    /// 仓库的 worktree 候选（已排除 detached/bare）。
    worktree_candidates: Option<Vec<WorktreeCandidate>>,
    /// 候选查询在途标记。
    worktree_pending: bool,
    /// 最近一次发起 worktree 查询的时刻；用于未解析绑定的重试节流。
    worktree_queried_at: Option<Instant>,
    /// 面板压制：Esc/确认后保持关闭，只有下一次文本编辑才解除。
    suppressed: bool,
    /// @ 面板取根选择（绑定 linked worktree 时先选 main / wt）。
    choice: Option<MentionRootChoice>,
    /// 取根选择器高亮索引（0 = main，1 = wt）；选择器未显示时为 None。
    chooser: Option<usize>,
    /// 选择取根时的块绑定签名；绑定变化时选择复位。
    choice_binding: Option<(usize, String)>,
    /// 当前活跃 Tab：Files / refDir / Skills / MCP。
    tab: MentionTab,
    /// 引用文件夹列表快照（由上层同步注入）。
    referenced_folders: Vec<crate::app::referenced::ReferencedFolder>,
    /// 当前可用 skill 列表快照（由上层同步注入）。
    skills: Vec<crate::skills::SkillEntry>,
    /// 当前可用 MCP server 列表快照（由上层同步注入）。
    mcp_servers: Vec<McpMentionEntry>,
    /// 非 Files Tab（refDir / Skills / MCP）列表的高亮索引。
    ref_active: usize,
    /// 非 Files Tab 列表的窗口锚点索引。
    ref_anchor: usize,
    /// 非 Files Tab 显式视口起点。
    ref_viewport: Option<usize>,
    /// 当前触发区间与查询词。
    trigger: Option<markdown::MentionTrigger>,
    /// 是否解析 `&&&` 块内的 `{wt:...}` 取根选择；Docs 编辑器禁用。
    allow_block_binding: bool,
    /// Remote 工作区远端目录扫描状态（`context == None` 表示本地工作区）。
    remote: RemoteMentionState,
}

impl Default for MentionState {
    fn default() -> Self {
        Self {
            panel: None,
            root: None,
            cache: None,
            cache_dirty: true,
            cached_at: None,
            generation: 0,
            pending: false,
            worktree_repo: None,
            worktree_candidates: None,
            worktree_pending: false,
            worktree_queried_at: None,
            suppressed: false,
            choice: None,
            chooser: None,
            choice_binding: None,
            tab: MentionTab::default(),
            referenced_folders: Vec::new(),
            skills: Vec::new(),
            mcp_servers: Vec::new(),
            ref_active: 0,
            ref_anchor: 0,
            ref_viewport: None,
            trigger: None,
            allow_block_binding: true,
            remote: RemoteMentionState::default(),
        }
    }
}

impl MentionRootChoice {
    /// 全部选项；面板按此顺序展示（0 = main，1 = wt）。
    pub const ALL: [Self; 2] = [Self::Main, Self::Worktree];

    /// 条目与面板标题后缀文案。
    pub fn label(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Worktree => "wt",
        }
    }
}

impl MentionState {
    /// 按是否启用模板块 worktree 绑定构造状态。
    pub(super) fn with_block_binding(allow_block_binding: bool) -> Self {
        Self {
            allow_block_binding,
            ..Self::default()
        }
    }

    /// 当前面板；未打开时为 None。
    pub fn panel(&self) -> Option<&MentionPanel> {
        self.panel.as_ref()
    }

    /// 取根选择器高亮索引；选择器未显示时为 None。
    pub fn chooser(&self) -> Option<usize> {
        self.chooser
    }

    /// 当前活跃 Tab。
    pub fn tab(&self) -> MentionTab {
        self.tab
    }

    /// 当前触发信息。
    pub fn trigger(&self) -> Option<&markdown::MentionTrigger> {
        self.trigger.as_ref()
    }

    /// refDir 高亮索引。
    pub fn ref_active(&self) -> usize {
        self.ref_active
    }

    /// refDir 窗口锚点。
    pub fn ref_anchor(&self) -> usize {
        self.ref_anchor
    }

    /// refDir 显式视口。
    pub fn ref_viewport(&self) -> Option<usize> {
        self.ref_viewport
    }

    /// 当前 Remote 工作区远端 `@` 连接状态；本地工作区为 `None`。
    pub fn remote_status(&self) -> Option<RemoteMentionStatus> {
        self.remote.context.as_ref().map(|ctx| ctx.status)
    }

    /// 最近一次远端 `@` 扫描失败原因。
    pub fn remote_error(&self) -> Option<&str> {
        self.remote.last_error.as_deref()
    }

    /// 同步引用文件夹快照。
    pub fn sync_referenced_folders(
        &mut self,
        folders: &[crate::app::referenced::ReferencedFolder],
    ) {
        self.referenced_folders = folders.to_vec();
    }

    /// 同步 skill 快照。
    pub fn set_skills(&mut self, skills: Vec<crate::skills::SkillEntry>) {
        self.skills = skills;
    }

    /// 同步 MCP server 快照。
    pub fn set_mcp_servers(&mut self, servers: Vec<McpMentionEntry>) {
        self.mcp_servers = servers;
    }

    /// 获取基于当前触发词过滤后的引用文件夹列表。
    pub fn filtered_ref_folders(&self) -> Vec<&crate::app::referenced::ReferencedFolder> {
        let query = self
            .trigger
            .as_ref()
            .map(|t| t.query.as_str())
            .unwrap_or("");
        let query_lower = query.to_lowercase();
        self.referenced_folders
            .iter()
            .filter(|f| {
                query_lower.is_empty()
                    || f.path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.to_lowercase().contains(&query_lower))
                    || f.path
                        .to_string_lossy()
                        .to_lowercase()
                        .contains(&query_lower)
            })
            .collect()
    }

    /// 获取基于当前触发词过滤后的已启用 skill 列表。
    pub fn filtered_skills(&self) -> Vec<&crate::skills::SkillEntry> {
        let query = self
            .trigger
            .as_ref()
            .map(|t| t.query.as_str())
            .unwrap_or("");
        let query_lower = query.to_lowercase();
        self.skills
            .iter()
            .filter(|skill| skill.enabled && skill.shadowed_by.is_none())
            .filter(|skill| {
                query_lower.is_empty()
                    || skill.name.to_lowercase().contains(&query_lower)
                    || skill.description.to_lowercase().contains(&query_lower)
            })
            .collect()
    }

    /// 获取基于当前触发词过滤后的 MCP server 列表。
    pub fn filtered_mcp_servers(&self) -> Vec<&McpMentionEntry> {
        let query = self
            .trigger
            .as_ref()
            .map(|t| t.query.as_str())
            .unwrap_or("");
        let query_lower = query.to_lowercase();
        self.mcp_servers
            .iter()
            .filter(|server| {
                query_lower.is_empty()
                    || server.name.to_lowercase().contains(&query_lower)
                    || server.detail.to_lowercase().contains(&query_lower)
            })
            .collect()
    }

    fn secondary_count(&self) -> usize {
        match self.tab {
            MentionTab::Files | MentionTab::Subagents | MentionTab::External => 0,
            MentionTab::RefDir => self.filtered_ref_folders().len(),
            MentionTab::Skills => self.filtered_skills().len(),
            MentionTab::Mcp => self.filtered_mcp_servers().len(),
        }
    }

    /// 扫描是否在途且当前展示尚无可用候选列表。
    pub fn is_loading(&self) -> bool {
        if let Some(ctx) = self.remote.context.as_ref() {
            if ctx.status != RemoteMentionStatus::Connected {
                return false;
            }
            return self.pending && (self.active_cache().is_none() || self.panel.is_none());
        }
        self.pending && self.cache.is_none()
    }

    fn active_cache(&self) -> Option<&Vec<MentionEntry>> {
        if self.remote.context.is_some()
            && self
                .trigger
                .as_ref()
                .and_then(|t| markdown::parse_remote_absolute_scope(&t.query))
                .is_some()
        {
            self.remote.abs_cache.as_ref()
        } else {
            self.cache.as_ref()
        }
    }

    /// 切换 Tab：循环左右切换；未处于可见状态返回 false。
    pub fn switch_tab(&mut self, delta: isize) -> bool {
        if !self.view_open() {
            return false;
        }
        let next = if delta > 0 {
            self.tab.next_prompt()
        } else {
            self.tab.prev_prompt()
        };
        if next == self.tab {
            return false;
        }
        self.tab = next;
        self.ref_active = 0;
        self.ref_anchor = 0;
        self.ref_viewport = None;
        true
    }

    /// 直接设置活跃 Tab；右侧 `Prompt` 不支持会话态 `Subagents` 与 `External`。
    pub fn set_tab(&mut self, tab: MentionTab) -> bool {
        if matches!(tab, MentionTab::Subagents | MentionTab::External)
            || !self.view_open()
            || self.tab == tab
        {
            return false;
        }
        self.tab = tab;
        self.ref_active = 0;
        self.ref_anchor = 0;
        self.ref_viewport = None;
        true
    }

    /// 会话结束：状态复位；保留缓存但标记过期，下次打开先复用旧列表再后台刷新。
    fn reset_session(&mut self) {
        self.cache_dirty = true;
        self.remote.abs_cache_dirty = true;
        self.panel = None;
        self.chooser = None;
        self.choice = None;
        self.choice_binding = None;
        self.trigger = None;
        self.tab = MentionTab::Files;
        self.ref_active = 0;
        self.ref_anchor = 0;
        self.ref_viewport = None;
    }

    /// 选择器或文件面板是否可见。
    pub fn view_open(&self) -> bool {
        self.trigger.is_some() && !self.suppressed
    }

    /// 面板标题后缀：绑定 linked worktree 且已选定取根时为 `main` / `wt`。
    pub fn root_label(&self, text: &str, cursor: usize) -> Option<&'static str> {
        self.root_choices(text, cursor)?;
        self.choice.map(MentionRootChoice::label)
    }

    /// 绑定块需要取根选择时返回（主 checkout, 绑定 checkout）；否则 None。
    fn root_choices(&self, text: &str, cursor: usize) -> Option<(PathBuf, PathBuf)> {
        let Some(WorktreeBinding::Bound(candidate)) = self.block_binding(text, cursor) else {
            return None;
        };
        let main = self.worktree_repo.clone()?;
        (main != candidate.path).then_some((main, candidate.path))
    }

    /// 当前提及扫描根（调用方比较变化用）。
    pub(super) fn root(&self) -> Option<&std::path::Path> {
        self.root.as_deref()
    }

    /// 当前仓库根（调用方比较变化用）。
    pub fn worktree_repo(&self) -> Option<&std::path::Path> {
        self.worktree_repo.as_deref()
    }

    /// 设置显示中工作区的 git 仓库根；变化时作废 worktree 候选与在途结果。
    pub fn set_worktree_repo(&mut self, repo: Option<PathBuf>, text: &str, cursor: usize) {
        if self.worktree_repo == repo {
            return;
        }
        self.worktree_repo = repo;
        self.worktree_candidates = None;
        self.worktree_pending = false;
        self.refresh_if_active(text, cursor);
    }

    /// 选择器打开时清空旧候选并允许新一轮加载（不直接发起，由事件层调度）。
    pub fn request_worktree_list(&mut self) {
        self.worktree_candidates = None;
        self.worktree_pending = false;
    }

    /// worktree 候选（已加载时）。
    pub fn worktree_candidates(&self) -> Option<&[WorktreeCandidate]> {
        self.worktree_candidates.as_deref()
    }

    /// worktree 列表是否在途（渲染加载占位）。
    pub fn worktree_loading(&self) -> bool {
        self.worktree_pending && self.worktree_candidates.is_none()
    }

    /// worktree 查询是否在途（含已有缓存时的后台重试）。
    pub fn worktree_pending(&self) -> bool {
        self.worktree_pending
    }

    /// 光标所在块的 worktree 绑定；无块或无绑定返回 None。
    pub fn block_binding(&self, text: &str, cursor: usize) -> Option<WorktreeBinding> {
        if !self.allow_block_binding {
            return None;
        }
        let (_, branch) = block_worktree_branch(text, cursor)?;
        let Some(candidates) = self.worktree_candidates.as_ref() else {
            // 候选未加载：绑定存在但结果未知，按缺失处理（调用方触发加载）。
            return Some(WorktreeBinding::Missing(branch));
        };
        Some(resolve_binding(candidates, &branch))
    }

    /// 需要新扫描时返回（本地或远端请求）并标记处理中；仅事件循环调用。
    pub fn take_scan_request(&mut self, text: &str, cursor: usize) -> Option<MentionScanRequest> {
        if self.pending || self.suppressed || self.trigger.is_none() {
            return None;
        }
        if self.remote.context.is_some() {
            return self.take_remote_scan_request();
        }
        let masked = crate::app::paste::mask_pasted_text(text);
        let root = self.effective_root(masked.as_ref(), cursor)?;
        if !self.needs_rescan() {
            return None;
        }
        self.pending = true;
        self.cache_dirty = false;
        Some(MentionScanRequest::Local {
            generation: self.generation,
            root,
        })
    }

    fn take_remote_scan_request(&mut self) -> Option<MentionScanRequest> {
        let ctx = self.remote.context.as_ref()?.clone();
        if ctx.status != RemoteMentionStatus::Connected {
            return None;
        }
        let query = self.trigger.as_ref()?.query.as_str();

        if let Some((base_dir, mount_prefix)) = markdown::parse_remote_absolute_scope(query) {
            if !self.remote.needs_abs_rescan(&mount_prefix) {
                return None;
            }
            if self.remote.last_error_scope.as_deref() == Some(mount_prefix.as_str()) {
                return None;
            }
            let max_depth = crate::remote::choose_remote_scan_depth(Some(&base_dir), false);
            self.pending = true;
            self.remote.abs_cache_dirty = false;
            self.remote.inflight_scope = Some(mount_prefix.clone());
            self.remote.inflight_depth = max_depth;
            return Some(MentionScanRequest::Remote {
                generation: self.generation,
                host_id: ctx.host_id,
                os: ctx.os,
                base_dir: Some(base_dir),
                mount_prefix,
                max_depth,
            });
        }

        let scope = query_relative_scope(query);
        if !scope.is_empty() && !is_scope_covered_in(&self.remote.scanned_scopes, &scope) {
            if self.remote.last_error_scope.as_deref() == Some(scope.as_str()) {
                return None;
            }
            let base_cwd = ctx
                .cwd
                .as_deref()
                .or(self.remote.resolved_base_cwd.as_deref());
            let base_dir = join_remote_dir(base_cwd, &scope);
            let max_depth = crate::remote::choose_remote_scan_depth(base_dir.as_deref(), true);
            self.pending = true;
            self.remote.inflight_scope = Some(scope.clone());
            self.remote.inflight_depth = max_depth;
            return Some(MentionScanRequest::Remote {
                generation: self.generation,
                host_id: ctx.host_id,
                os: ctx.os,
                base_dir,
                mount_prefix: scope,
                max_depth,
            });
        }

        if !self.needs_remote_relative_rescan() {
            return None;
        }
        if self.remote.last_error_scope.as_deref() == Some("") {
            return None;
        }
        let max_depth = crate::remote::choose_remote_scan_depth(ctx.cwd.as_deref(), false);
        self.pending = true;
        self.cache_dirty = false;
        self.remote.inflight_scope = Some(String::new());
        self.remote.inflight_depth = max_depth;
        Some(MentionScanRequest::Remote {
            generation: self.generation,
            host_id: ctx.host_id,
            os: ctx.os,
            base_dir: ctx.cwd,
            mount_prefix: String::new(),
            max_depth,
        })
    }

    /// 缓存是否需要后台重扫（无缓存、显式置脏或超过 TTL）。
    fn needs_rescan(&self) -> bool {
        self.cache.is_none()
            || self.cache_dirty
            || self
                .cached_at
                .is_none_or(|at| at.elapsed() >= markdown::MENTION_CACHE_TTL)
    }

    fn needs_remote_relative_rescan(&self) -> bool {
        self.cache.is_none()
            || self.cache_dirty
            || self
                .cached_at
                .is_none_or(|at| at.elapsed() >= REMOTE_MENTION_CACHE_TTL)
    }

    /// 下一次 `@` 后台 SWR 过期重扫的唤醒时刻（仅在面板打开、有效根就绪且等待 TTL 时返回）。
    pub fn next_rescan_deadline(&self) -> Option<Instant> {
        if self.pending || self.suppressed || self.trigger.is_none() || self.chooser.is_some() {
            return None;
        }
        if let Some(ctx) = self.remote.context.as_ref() {
            if ctx.status != RemoteMentionStatus::Connected || self.remote.last_error.is_some() {
                return None;
            }
            let query = self
                .trigger
                .as_ref()
                .map(|t| t.query.as_str())
                .unwrap_or("");
            if markdown::parse_remote_absolute_scope(query).is_some() {
                if self.remote.abs_cache_dirty || self.remote.abs_cache.is_none() {
                    return None;
                }
                return self
                    .remote
                    .abs_cached_at
                    .map(|at| at + REMOTE_MENTION_CACHE_TTL);
            }
            if self.cache_dirty || self.cache.is_none() {
                return None;
            }
            return self.cached_at.map(|at| at + REMOTE_MENTION_CACHE_TTL);
        }
        if self.cache_dirty
            || self.cache.is_none()
            || (self.root.is_none() && self.choice.is_none())
        {
            return None;
        }
        self.cached_at.map(|at| at + markdown::MENTION_CACHE_TTL)
    }

    /// 标记缓存过期（工具写入/切换编辑器/重新聚焦/重连成功）；不清空旧列表。
    pub fn mark_cache_dirty(&mut self) {
        self.cache_dirty = true;
        self.remote.abs_cache_dirty = true;
    }

    /// 需要 worktree 列表时返回仓库根；查询在途或仓库未知时 None。
    pub fn take_worktree_request(&mut self, text: &str, cursor: usize) -> Option<PathBuf> {
        let repo = self.worktree_repo.clone()?;
        if self.worktree_pending {
            return None;
        }
        let load = self.worktree_candidates.is_none();
        let unresolved = self.binding_unresolved(text, cursor);
        // 首次加载立即发起；块内绑定未解析时节流重试（外部可能新建 worktree）。
        let stale = unresolved
            && self
                .worktree_queried_at
                .is_none_or(|at| at.elapsed() >= WORKTREE_RETRY_INTERVAL);
        if !load && !stale {
            return None;
        }
        self.worktree_pending = true;
        self.worktree_queried_at = Some(Instant::now());
        Some(repo)
    }

    /// 选择器打开期间的强制刷新；结果到达前不重复发起。
    pub fn request_worktree_refresh(&mut self) -> Option<PathBuf> {
        let repo = self.worktree_repo.clone()?;
        if self.worktree_pending || self.worktree_candidates.is_some() {
            return None;
        }
        self.worktree_pending = true;
        self.worktree_queried_at = Some(Instant::now());
        Some(repo)
    }

    /// 绑定存在但无法解析（分支缺失或多个 checkout 同分支）。
    pub fn binding_unresolved(&self, text: &str, cursor: usize) -> bool {
        matches!(
            self.block_binding(text, cursor),
            Some(WorktreeBinding::Missing(_) | WorktreeBinding::Ambiguous(_))
        )
    }

    /// 写入 worktree 列表结果；列表变化时清空旧扫描缓存并作废在途结果。
    pub fn apply_worktree_entries(
        &mut self,
        candidates: Vec<WorktreeCandidate>,
        text: &str,
        cursor: usize,
    ) {
        self.worktree_pending = false;
        if self.worktree_candidates.as_deref() != Some(candidates.as_slice()) {
            self.worktree_candidates = Some(candidates);
            self.cache = None;
            self.pending = false;
            self.generation = self.generation.wrapping_add(1);
        }
        self.refresh_if_active(text, cursor);
    }

    /// worktree 查询失败：清除在途标记并允许后续重试。
    pub fn worktree_failed(&mut self, text: &str, cursor: usize) {
        self.worktree_pending = false;
        if self.worktree_candidates.is_none() {
            self.refresh_if_active(text, cursor);
        }
    }

    /// 取根选择器确认：记录选择、作废旧候选并转为文件面板；返回是否消费。
    pub fn choose_root(&mut self, text: &str, cursor: usize) -> bool {
        let Some(active) = self.chooser else {
            return false;
        };
        self.choice = Some(if active == 0 {
            MentionRootChoice::Main
        } else {
            MentionRootChoice::Worktree
        });
        self.choice_binding = markdown::block_worktree_branch(text, cursor);
        self.chooser = None;
        self.cache = None;
        self.pending = false;
        self.generation = self.generation.wrapping_add(1);
        self.refresh(text, cursor);
        true
    }

    /// 按偏移循环移动高亮；面板未打开返回 false。
    pub fn move_active(&mut self, delta: isize) -> bool {
        if self.tab != MentionTab::Files {
            let count = self.secondary_count();
            if count == 0 {
                return false;
            }
            let next = (self.ref_active as isize + delta).rem_euclid(count as isize) as usize;
            self.ref_active = next;
            self.ref_anchor = next;
            self.ref_viewport = None;
            return true;
        }
        if let Some(active) = self.chooser {
            let next = (active as isize + delta).rem_euclid(2) as usize;
            self.chooser = Some(next);
            return true;
        }
        match self.panel.as_mut() {
            Some(panel) => {
                panel.move_active(delta);
                true
            }
            None => false,
        }
    }

    /// 设置高亮索引；面板未打开、索引越界或未变化返回 false。
    pub fn set_active(&mut self, index: usize) -> bool {
        if self.tab != MentionTab::Files {
            let count = self.secondary_count();
            if index >= count || self.ref_active == index {
                return false;
            }
            self.ref_active = index;
            return true;
        }
        if let Some(active) = self.chooser {
            if index >= MentionRootChoice::ALL.len() || index == active {
                return false;
            }
            self.chooser = Some(index);
            return true;
        }
        let Some(panel) = self.panel.as_mut() else {
            return false;
        };
        if index >= panel.items().len() || panel.active() == index {
            return false;
        }
        panel.set_active(index);
        true
    }

    /// 滚轮滚动可见窗口：显式视口从 `base` 起偏移、越界钳制不循环；高亮不动。
    pub fn scroll_viewport(&mut self, delta: isize, base: usize) -> bool {
        if self.tab != MentionTab::Files {
            let count = self.secondary_count();
            if count == 0 {
                return false;
            }
            let max = count.saturating_sub(1) as isize;
            let clamped = (base.min(max as usize) as isize + delta).clamp(0, max) as usize;
            let changed = clamped != base;
            self.ref_viewport = Some(clamped);
            return changed;
        }
        match self.panel.as_mut() {
            Some(panel) => panel.scroll_viewport(delta, base),
            None => false,
        }
    }

    /// 确认高亮条目：关闭面板并返回替换区间与插入文本；未打开或区间越界返回 None。
    pub fn confirm(&mut self, text_len: usize) -> Option<(Range<usize>, String)> {
        if self.tab != MentionTab::Files {
            let trigger = self.trigger.as_ref()?;
            if trigger.from > trigger.to || trigger.to > text_len {
                return None;
            }
            let range = trigger.from..trigger.to;
            let ref_text = match self.tab {
                MentionTab::RefDir => {
                    let folder = *self.filtered_ref_folders().get(self.ref_active)?;
                    crate::app::markdown::format_reference(
                        crate::app::markdown::ReferKind::Folder,
                        &folder.path,
                    )
                    .unwrap_or_else(|| format!("@[refer-folder]({})", folder.path.display()))
                }
                MentionTab::Skills => {
                    let skill = *self.filtered_skills().get(self.ref_active)?;
                    crate::app::markdown::format_reference(
                        crate::app::markdown::ReferKind::Skill,
                        &skill.path,
                    )
                    .unwrap_or_else(|| format!("@[refer-skill]({})", skill.path.display()))
                }
                MentionTab::Mcp => {
                    let server = *self.filtered_mcp_servers().get(self.ref_active)?;
                    crate::app::markdown::format_reference(
                        crate::app::markdown::ReferKind::Mcp,
                        std::path::Path::new(&server.name),
                    )
                    .unwrap_or_else(|| format!("@[refer-mcp]({})", server.name))
                }
                MentionTab::Files | MentionTab::Subagents | MentionTab::External => return None,
            };
            let insertion = format!("{ref_text} ");
            self.reset_session();
            return Some((range, insertion));
        }
        let panel = self.panel.as_ref()?;
        let trigger = panel.trigger();
        if trigger.from > trigger.to || trigger.to > text_len {
            return None;
        }
        let entry = panel.items().get(panel.active())?.clone();
        let range = trigger.from..trigger.to;
        let insertion = markdown::mention_insertion(&entry);
        self.reset_session();
        Some((range, insertion))
    }

    /// 进入高亮目录：返回触发区间与写回文本（`@路径/`，保持提及触发不闭合）。
    ///
    /// 远端模式下即使深度边界目录尚未在缓存中拉取子项，也允许进入并触发按需补扫。
    pub fn enter_folder(&self, text_len: usize) -> Option<(Range<usize>, String)> {
        if self.tab != MentionTab::Files {
            return None;
        }
        let panel = self.panel.as_ref()?;
        let entry = panel.items().get(panel.active())?;
        if !entry.is_directory {
            return None;
        }
        let allowed = if self.remote.context.is_some() {
            let scope = format!("{}/", entry.path);
            self.has_children_in(&entry.path, &panel.trigger().query)
                || !self.remote.is_scope_covered(&scope)
        } else {
            self.has_children(&entry.path)
        };
        if !allowed {
            return None;
        }
        let trigger = panel.trigger();
        if trigger.from > trigger.to || trigger.to > text_len {
            return None;
        }
        Some((trigger.from..trigger.to, format!("@{}/", entry.path)))
    }

    /// 本地扫描缓存中是否存在该目录的后代。
    fn has_children(&self, path: &str) -> bool {
        let prefix = format!("{path}/");
        self.cache
            .as_ref()
            .is_some_and(|cache| cache.iter().any(|entry| entry.path.starts_with(&prefix)))
    }

    fn has_children_in(&self, path: &str, query: &str) -> bool {
        let prefix = format!("{path}/");
        let cache = if markdown::parse_remote_absolute_scope(query).is_some() {
            self.remote.abs_cache.as_ref()
        } else {
            self.cache.as_ref()
        };
        cache.is_some_and(|items| items.iter().any(|entry| entry.path.starts_with(&prefix)))
    }

    /// 关闭面板且不改文本；返回是否消费该按键。
    pub fn escape(&mut self) -> bool {
        if !self.view_open() {
            return false;
        }
        self.reset_session();
        true
    }

    /// 当前扫描缓存；未扫描时为空切片。
    pub fn entries(&self) -> &[MentionEntry] {
        self.active_cache().map(Vec::as_slice).unwrap_or_default()
    }

    /// 失焦或折叠时清空面板并作废在途结果。
    pub fn clear(&mut self) {
        self.reset_session();
        self.cache_dirty = true;
        self.remote.abs_cache_dirty = true;
        self.pending = false;
        self.remote.inflight_scope = None;
        self.generation = self.generation.wrapping_add(1);
    }

    /// 同步扫描根；根或 worktree 绑定变化时清除缓存并作废在途结果。
    pub fn set_root(&mut self, root: Option<PathBuf>, text: &str, cursor: usize) {
        let had_session = self.trigger.is_some() || self.suppressed;
        let masked = crate::app::paste::mask_pasted_text(text);
        let text = masked.as_ref();
        let previous = self.effective_root(text, cursor);
        self.root = root;
        let current = self.effective_root(text, cursor);
        if current != previous {
            self.cache = None;
            self.cached_at = None;
            self.cache_dirty = true;
            self.pending = false;
            self.generation = self.generation.wrapping_add(1);
        }
        if had_session {
            self.refresh(text, cursor);
        }
    }

    /// 同步 Remote 工作区远端上下文（支持 Pin 与 `remote_cwd` 实时变化）。
    pub fn set_remote_context(
        &mut self,
        next: Option<RemoteMentionContext>,
        text: &str,
        cursor: usize,
    ) {
        if self.remote.context == next {
            return;
        }
        let had_session = self.trigger.is_some() || self.suppressed;
        let masked = crate::app::paste::mask_pasted_text(text);
        let text = masked.as_ref();
        let prev = self.remote.context.take();
        self.remote.context = next.clone();

        match next {
            None => {
                self.remote.reset();
                self.cache = None;
                self.cached_at = None;
                self.cache_dirty = true;
                self.pending = false;
                self.generation = self.generation.wrapping_add(1);
            }
            Some(next_ctx) => {
                let host_changed =
                    prev.as_ref().map(|p| p.host_id.as_str()) != Some(next_ctx.host_id.as_str());
                if host_changed {
                    self.remote.clear_all_caches();
                    self.cache = None;
                    self.cached_at = None;
                    self.cache_dirty = true;
                    self.pending = false;
                    self.generation = self.generation.wrapping_add(1);
                } else {
                    let prev_cwd = prev.as_ref().and_then(|p| p.cwd.as_deref());
                    let next_cwd = next_ctx.cwd.as_deref();
                    let matches_resolved =
                        next_cwd.is_some() && self.remote.resolved_base_cwd.as_deref() == next_cwd;
                    if prev_cwd != next_cwd && !matches_resolved {
                        self.remote.clear_relative_cache();
                        self.cache = None;
                        self.cached_at = None;
                        self.cache_dirty = true;
                        self.pending = false;
                        self.generation = self.generation.wrapping_add(1);
                    }
                    let prev_status = prev.as_ref().map(|p| p.status);
                    if prev_status != Some(next_ctx.status) {
                        self.pending = false;
                        self.remote.inflight_scope = None;
                        if next_ctx.status == RemoteMentionStatus::Connected {
                            self.cache_dirty = true;
                            self.remote.abs_cache_dirty = true;
                            self.remote.clear_error_for_new_session();
                        } else {
                            self.generation = self.generation.wrapping_add(1);
                        }
                    }
                }
            }
        }

        if had_session {
            self.refresh(text, cursor);
        }
    }

    /// 面板压制标记：Esc 关闭或确认插入后不再重新弹出，只有文本编辑才解除。
    pub fn suppress(&mut self) {
        self.reset_session();
        self.suppressed = true;
    }

    /// 显式解除压制（文本编辑后由调用方清除；移动不解除）。
    pub fn unsuppress(&mut self) {
        self.suppressed = false;
    }

    /// 写入本地扫描结果；代号过期（根变化或失焦）时丢弃；返回是否采纳。
    pub fn apply_entries(
        &mut self,
        generation: u64,
        entries: Vec<MentionEntry>,
        text: &str,
        cursor: usize,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        self.pending = false;
        let prev_state = self.panel.as_ref().map(|panel| {
            let active = panel.active();
            let active_path = panel.items().get(active).map(|entry| entry.path.clone());
            (active_path, active, panel.anchor(), panel.viewport())
        });
        self.cache = Some(entries);
        self.cached_at = Some(Instant::now());
        self.cache_dirty = false;
        self.refresh_if_active(text, cursor);
        self.restore_swr_panel_state(prev_state);
        true
    }

    /// 写入远端扫描结果（含相对根、钻入子目录与绝对跨盘扫描，以及失败态收口）。
    pub fn apply_remote_entries(
        &mut self,
        generation: u64,
        mount_prefix: &str,
        resolved_root: Option<String>,
        result: Result<Vec<MentionEntry>, String>,
        text: &str,
        cursor: usize,
    ) -> bool {
        if generation != self.generation || self.remote.context.is_none() {
            return false;
        }
        let depth = self.remote.inflight_depth.max(1);
        self.pending = false;
        self.remote.inflight_scope = None;
        self.remote.inflight_depth = 0;

        match result {
            Err(err) => {
                self.remote.last_error = Some(err);
                self.remote.last_error_scope = Some(mount_prefix.to_string());
                self.refresh_if_active(text, cursor);
                true
            }
            Ok(entries) => {
                self.remote.last_error = None;
                self.remote.last_error_scope = None;
                let prev_state = if mount_prefix.is_empty() {
                    self.panel.as_ref().map(|panel| {
                        let active = panel.active();
                        let active_path = panel.items().get(active).map(|e| e.path.clone());
                        (active_path, active, panel.anchor(), panel.viewport())
                    })
                } else {
                    None
                };

                if is_absolute_mount_prefix(mount_prefix) {
                    merge_remote_entries(
                        &mut self.remote.abs_cache,
                        &mut self.remote.abs_scanned_scopes,
                        mount_prefix,
                        depth,
                        entries,
                    );
                    self.remote.abs_cached_at = Some(Instant::now());
                    self.remote.abs_cache_dirty = false;
                } else {
                    if mount_prefix.is_empty()
                        && let Some(root) = resolved_root
                    {
                        self.remote.resolved_base_cwd = Some(root);
                    }
                    merge_remote_entries(
                        &mut self.cache,
                        &mut self.remote.scanned_scopes,
                        mount_prefix,
                        depth,
                        entries,
                    );
                    self.cached_at = Some(Instant::now());
                    self.cache_dirty = false;
                }

                self.refresh_if_active(text, cursor);
                self.restore_swr_panel_state(prev_state);
                true
            }
        }
    }

    fn restore_swr_panel_state(
        &mut self,
        prev_state: Option<(Option<String>, usize, usize, Option<usize>)>,
    ) {
        if let (Some((active_path, prev_active, prev_anchor, prev_viewport)), Some(panel)) =
            (prev_state, self.panel.as_mut())
        {
            let next_active = active_path
                .as_deref()
                .and_then(|path| panel.items().iter().position(|entry| entry.path == path));
            match next_active {
                Some(index) => {
                    let delta = index as isize - prev_active as isize;
                    let next_anchor = if prev_anchor == prev_active {
                        index
                    } else {
                        (prev_anchor as isize + delta).max(0) as usize
                    };
                    panel.restore_view_state(index, next_anchor, prev_viewport);
                }
                None => {
                    panel.restore_view_state(panel.active(), prev_anchor, prev_viewport);
                }
            }
        }
    }

    /// 当前扫描根（仅本地工作区使用）。
    fn effective_root(&self, text: &str, cursor: usize) -> Option<PathBuf> {
        if self.remote.context.is_some() {
            return None;
        }
        match self.block_binding(text, cursor) {
            Some(WorktreeBinding::Bound(candidate)) => {
                let Some((main, bound)) = self.root_choices(text, cursor) else {
                    return Some(candidate.path);
                };
                match self.choice? {
                    MentionRootChoice::Main => Some(main),
                    MentionRootChoice::Worktree => Some(bound),
                }
            }
            Some(WorktreeBinding::Missing(_) | WorktreeBinding::Ambiguous(_)) => None,
            Some(WorktreeBinding::None) | None => self.root.clone(),
        }
    }

    /// 仅当当前已有 `@` 会话（含压制态）时重算；纯移动/后台同步不得新开面板。
    pub(super) fn refresh_if_active(&mut self, text: &str, cursor: usize) {
        if self.trigger.is_some() || self.suppressed {
            self.refresh(text, cursor);
        }
    }

    /// 重算面板：触发或缓存缺失时隐藏，同起点且同目录范围保留高亮。
    pub(super) fn refresh(&mut self, text: &str, cursor: usize) {
        let masked = crate::app::paste::mask_pasted_text(text);
        let text = masked.as_ref();
        if self.suppressed {
            self.reset_session();
            return;
        }
        let Some(trigger) = markdown::mention_trigger(text, cursor) else {
            self.reset_session();
            return;
        };
        let from_changed = self.trigger.as_ref().map(|t| t.from) != Some(trigger.from);
        let query_changed =
            self.trigger.as_ref().map(|t| t.query.as_str()) != Some(trigger.query.as_str());
        let prev_scope = self
            .trigger
            .as_ref()
            .and_then(|t| markdown::mention_scope(&t.query))
            .map(str::to_string);
        let next_scope = markdown::mention_scope(&trigger.query).map(str::to_string);
        if from_changed {
            self.cache_dirty = true;
            self.remote.abs_cache_dirty = true;
            self.remote.clear_error_for_new_session();
            self.tab = MentionTab::Files;
            self.ref_active = 0;
            self.ref_anchor = 0;
            self.ref_viewport = None;
        } else if query_changed {
            if prev_scope != next_scope {
                self.remote.clear_error_for_new_session();
            }
            self.ref_active = 0;
            self.ref_anchor = 0;
            self.ref_viewport = None;
        }
        self.trigger = Some(trigger.clone());
        let filtered_count = self.secondary_count();
        if self.ref_active >= filtered_count {
            self.ref_active = 0;
            self.ref_anchor = 0;
            self.ref_viewport = None;
        }
        if self.ref_viewport.is_some_and(|vp| vp >= filtered_count) {
            self.ref_viewport = None;
        }

        if let Some(ctx) = self.remote.context.as_ref() {
            self.chooser = None;
            if ctx.status != RemoteMentionStatus::Connected {
                self.panel = None;
                return;
            }
        } else {
            let binding = if self.allow_block_binding {
                markdown::block_worktree_branch(text, cursor)
            } else {
                None
            };
            if self.choice_binding.as_ref() != binding.as_ref() {
                if self.choice.take().is_some() {
                    self.cache = None;
                    self.pending = false;
                    self.generation = self.generation.wrapping_add(1);
                }
                self.chooser = None;
                self.choice_binding = binding;
            }
            let requiring_choice =
                self.root_choices(text, cursor).is_some() && self.choice.is_none();
            if requiring_choice {
                self.chooser = Some(self.chooser.unwrap_or(0).min(1));
                self.panel = None;
                return;
            }
            self.chooser = None;
        }

        let Some(cache) = self.active_cache() else {
            self.panel = None;
            return;
        };
        let items = markdown::filter_mentions(cache, &trigger.query);
        if items.is_empty() {
            self.panel = None;
            return;
        }
        let active = if from_changed || query_changed {
            0
        } else {
            let previous = self.panel.as_ref().filter(|panel| {
                panel.trigger().from == trigger.from
                    && markdown::mention_scope(&panel.trigger().query)
                        == markdown::mention_scope(&trigger.query)
            });
            previous
                .map_or(0, MentionPanel::active)
                .min(items.len() - 1)
        };
        self.panel = Some(MentionPanel::new(trigger, items, active));
    }
}

impl super::Prompt {
    /// 下一次 `@` 后台 SWR 过期重扫的唤醒时刻；无需唤醒时返回 None。
    pub fn next_mention_rescan_deadline(&self) -> Option<Instant> {
        self.mention.next_rescan_deadline()
    }
}

#[cfg(test)]
mod tests;
