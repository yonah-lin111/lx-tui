//! 工作区数据模型与工作区列表分组/排序查询。

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::app::prompt::{Prompt, PromptPanel};
use crate::tiling::PaneId;

use super::AppState;
use super::pane::Tab;

/// 当前路径无最后一段且显示为空时的兜底工作区名。
const FALLBACK_WORKSPACE_NAME: &str = "workspace";

/// 远程工作区在数据库 `workspace.path` 与 `todo.workspace_key` 中使用的逻辑前缀。
/// 不会与任何规范化本地绝对路径冲突，且在所有平台作为不透明字符串键读写（永不传给文件系统 API）。
pub const REMOTE_WORKSPACE_KEY_PREFIX: &str = "remote://";

/// 由远程主机 ID 构造稳定的逻辑作用域键（如 `remote://remote-1`）。
pub fn remote_workspace_key(host_id: &str) -> PathBuf {
    PathBuf::from(format!("{REMOTE_WORKSPACE_KEY_PREFIX}{host_id}"))
}

/// 若路径为远程工作区逻辑键，提取其中的 `host_id`；否则返回 `None`。
pub fn parse_remote_workspace_key(path: &Path) -> Option<&str> {
    path.to_str()?
        .strip_prefix(REMOTE_WORKSPACE_KEY_PREFIX)
        .filter(|id| !id.is_empty())
}

/// 判断持久化键是否代表远程工作区。
pub fn is_remote_workspace_key(path: &Path) -> bool {
    parse_remote_workspace_key(path).is_some()
}

/// 远程工作区绑定元数据（与 `config/remote.json` 中单台主机 1:1 对应）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRemote {
    /// 对应 `RemoteHostConfig::id`（唯一稳定标识）。
    pub host_id: String,
    /// 最近一次已知展示目标（`user@ip` 或 `user@ip:port`）；配置变更时同步更新。
    pub display_target: String,
    /// 持久化逻辑键（恒为 `remote_workspace_key(&host_id)`），供 `repo_key()` 零分配返回 `&Path`。
    pub scope_key: PathBuf,
    /// 当前 `AppState.remote_config` 中该主机配置是否仍存在；false 时列表标红展示失效态。
    pub host_available: bool,
}

/// 工作区。
#[derive(Debug)]
pub struct Workspace {
    pub name: String,
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    /// 用户是否手动改过名；为真时 cwd 变化不再自动改名。
    pub name_is_manual: bool,
    /// 驱动命名的窗格 cwd（自动命名跟踪用）。
    pub cwd: Option<PathBuf>,
    /// 是否为启动时创建的工作区；列表项显示不可移除的 `*` 标记。
    pub is_initial: bool,
    /// 所属 git checkout 的元数据；非仓库或尚未查询到时为 None。
    pub git: Option<WorkspaceGit>,
    /// 挂起的 prompt 草稿；None 表示该工作区草稿正被显示
    /// （位于 `AppState.prompt` / `AppState.prompt_root`），全局恒有且仅有一处为 None。
    pub prompt: Option<PromptDraft>,
    /// 提示词树状管理器状态（树、视图模式、选中与滚动）。
    pub prompt_panel: PromptPanel,
    /// 本工作区最近一次实际使用/选择的模型（进程内）；新建 lx 窗格继承。
    pub lx_model: Option<crate::config::ai::ModelSelection>,
    /// 本工作区的 Tab/Pane/Agent 布局或标题是否自上次同步后发生变化。
    pub layout_dirty: bool,
    /// 后台 Git 元数据查询是否已发出且尚未返回（用于阻止 linked worktree 首帧误判）。
    pub git_pending: bool,
    /// 本工作区终端窗格是否允许启动 PTY（默认 true；启动恢复的后台工作区初始为 false，切入时激活）。
    pub pty_active: bool,
    /// 远程工作区绑定信息；Some 时 `cwd` 与 `git` 恒为 None。
    pub remote: Option<WorkspaceRemote>,
}

/// 工作区挂起的 prompt 草稿：编辑器完整状态与显式上下文根绑定。
#[derive(Debug)]
pub struct PromptDraft {
    pub editor: Prompt,
    pub root: Option<PathBuf>,
}

impl PromptDraft {
    pub fn new() -> Self {
        Self {
            editor: Prompt::new(PaneId::alloc()),
            root: None,
        }
    }
}

impl Default for PromptDraft {
    fn default() -> Self {
        Self::new()
    }
}

/// 工作区所属 git checkout 的只读元数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceGit {
    /// 仓库主 checkout 路径（同一仓库的分组键）。
    pub repo_root: PathBuf,
    /// 本工作区 cwd 所在 checkout 路径。
    pub checkout_path: PathBuf,
    /// 是否为 linked worktree（非主 checkout）。
    pub is_linked: bool,
    /// 当前分支短名；detached 或 bare 为 None。
    pub branch: Option<String>,
    /// 仓库主 checkout 的分支短名；linked worktree 的状态栏展示用。
    pub main_branch: Option<String>,
}

impl WorkspaceGit {
    /// 展示用分支名：去掉 `worktree/` 前缀；detached 或 bare 为 None。
    pub fn short_branch(&self) -> Option<&str> {
        self.branch
            .as_deref()
            .map(|branch| branch.strip_prefix("worktree/").unwrap_or(branch))
    }

    /// 状态栏展示分支：linked worktree 取主 checkout 分支（回退本 checkout 分支），
    /// 主 checkout 取自身分支；去掉 `worktree/` 前缀。
    pub fn status_branch(&self) -> Option<&str> {
        if self.is_linked
            && let Some(main) = self.main_branch.as_deref()
        {
            return Some(main.strip_prefix("worktree/").unwrap_or(main));
        }
        self.short_branch()
    }
}

/// git 查询失败后的重试计划：指数退避，避免失败后永久停留在未知态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GitRetry {
    /// 已安排的重试次数（从 1 开始）。
    pub attempts: u32,
    /// 下一次重试时刻。
    pub next_at: Instant,
}

/// 侧栏未打开（灰色）git worktree 行的点击打开载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnopenedWorktreeTarget {
    pub repo_root: PathBuf,
    pub path: PathBuf,
    pub branch: Option<String>,
    pub main_branch: Option<String>,
}

/// 侧栏工作区列表的可见行种类：已打开工作区或展开显示的未打开 git worktree 预览项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceRowKind {
    Open {
        /// 工作区索引。
        index: usize,
        /// 分组子项：缩进并显示分支短名。
        child: bool,
        /// 分组父项：显示折叠箭头。
        parent: bool,
        /// 父项所在组是否已折叠。
        collapsed: bool,
        /// 是否通过右键菜单开启了「Show git worktrees」（决定小三角蓝色 vs 默认色）。
        git_worktrees_shown: bool,
        /// 是否允许左键点击小三角切换折叠（已开启展示或存在已打开子项时为 true）。
        can_toggle_collapse: bool,
        /// 子项标签与组内更早子项重复时的去重序号（2、3…）；无重复为 None。
        child_index: Option<u32>,
    },
    UnopenedWorktree {
        repo_root: PathBuf,
        path: PathBuf,
        branch: Option<String>,
        main_branch: Option<String>,
        label: String,
        child_index: Option<u32>,
    },
}

/// 侧栏工作区列表的可见行；折叠的组只保留父项与当前激活子项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRow {
    pub kind: WorkspaceRowKind,
}

impl WorkspaceRow {
    fn open(
        index: usize,
        child: bool,
        parent: bool,
        collapsed: bool,
        git_worktrees_shown: bool,
        can_toggle_collapse: bool,
        child_index: Option<u32>,
    ) -> Self {
        Self {
            kind: WorkspaceRowKind::Open {
                index,
                child,
                parent,
                collapsed,
                git_worktrees_shown,
                can_toggle_collapse,
                child_index,
            },
        }
    }

    /// 返回已打开工作区在 `AppState.workspaces` 中的索引；未打开预览项为 None。
    pub fn open_index(&self) -> Option<usize> {
        match &self.kind {
            WorkspaceRowKind::Open { index, .. } => Some(*index),
            WorkspaceRowKind::UnopenedWorktree { .. } => None,
        }
    }

    pub fn is_parent(&self) -> bool {
        matches!(self.kind, WorkspaceRowKind::Open { parent: true, .. })
    }

    pub fn is_child(&self) -> bool {
        matches!(
            self.kind,
            WorkspaceRowKind::Open { child: true, .. } | WorkspaceRowKind::UnopenedWorktree { .. }
        )
    }

    pub fn is_collapsed(&self) -> bool {
        matches!(
            self.kind,
            WorkspaceRowKind::Open {
                collapsed: true,
                ..
            }
        )
    }

    pub fn git_worktrees_shown(&self) -> bool {
        matches!(
            self.kind,
            WorkspaceRowKind::Open {
                git_worktrees_shown: true,
                ..
            }
        )
    }

    pub fn can_toggle_collapse(&self) -> bool {
        matches!(
            self.kind,
            WorkspaceRowKind::Open {
                parent: true,
                can_toggle_collapse: true,
                ..
            }
        )
    }

    pub fn is_unopened(&self) -> bool {
        matches!(self.kind, WorkspaceRowKind::UnopenedWorktree { .. })
    }

    pub fn child_index(&self) -> Option<u32> {
        match &self.kind {
            WorkspaceRowKind::Open { child_index, .. }
            | WorkspaceRowKind::UnopenedWorktree { child_index, .. } => *child_index,
        }
    }

    /// 返回行归属的仓库根路径（用于子项末位连接符判定）。
    pub fn repo_root<'a>(&'a self, state: &'a AppState) -> Option<&'a Path> {
        match &self.kind {
            WorkspaceRowKind::Open { index, .. } => state
                .workspaces
                .get(*index)
                .and_then(|workspace| workspace.git.as_ref())
                .map(|git| git.repo_root.as_path()),
            WorkspaceRowKind::UnopenedWorktree { repo_root, .. } => Some(repo_root.as_path()),
        }
    }

    /// 若为未打开预览项，提取点击打开载荷。
    pub fn unopened_target(&self) -> Option<UnopenedWorktreeTarget> {
        match &self.kind {
            WorkspaceRowKind::UnopenedWorktree {
                repo_root,
                path,
                branch,
                main_branch,
                ..
            } => Some(UnopenedWorktreeTarget {
                repo_root: repo_root.clone(),
                path: path.clone(),
                branch: branch.clone(),
                main_branch: main_branch.clone(),
            }),
            WorkspaceRowKind::Open { .. } => None,
        }
    }
}

impl Workspace {
    /// 单窗格终端工作区；新建工作区使用，初始为自动命名。
    pub(crate) fn single_terminal(name: String, cwd: Option<PathBuf>) -> Self {
        Self {
            name,
            tabs: vec![Tab::single_terminal()],
            active_tab: 0,
            name_is_manual: false,
            cwd,
            is_initial: false,
            git: None,
            prompt: Some(PromptDraft::new()),
            prompt_panel: PromptPanel::new(),
            lx_model: None,
            layout_dirty: false,
            git_pending: false,
            pty_active: true,
            remote: None,
        }
    }

    /// 单窗格远程终端工作区；初始自动命名取 `remote.display_target`。
    pub fn single_remote(name: String, remote: WorkspaceRemote) -> Self {
        Self {
            name,
            tabs: vec![Tab::single_terminal()],
            active_tab: 0,
            name_is_manual: false,
            cwd: None,
            is_initial: false,
            git: None,
            prompt: Some(PromptDraft::new()),
            prompt_panel: PromptPanel::new(),
            lx_model: None,
            layout_dirty: false,
            git_pending: false,
            pty_active: true,
            remote: Some(remote),
        }
    }

    /// 是否为远程工作区。
    pub fn is_remote(&self) -> bool {
        self.remote.is_some()
    }

    /// 远程工作区绑定的主机 ID。
    pub fn remote_host_id(&self) -> Option<&str> {
        self.remote.as_ref().map(|r| r.host_id.as_str())
    }

    /// 远程工作区对应主机配置是否仍然存在。
    pub fn is_remote_available(&self) -> bool {
        self.remote.as_ref().is_some_and(|r| r.host_available)
    }

    /// 工作区级持久化键：远程工作区取 `remote.scope_key`，本地工作区取 `cwd`。
    pub fn persistence_key(&self) -> Option<&Path> {
        self.remote
            .as_ref()
            .map(|r| r.scope_key.as_path())
            .or(self.cwd.as_deref())
    }

    /// 身份窗格：第一个标签的根窗格，工作区命名跟随它的 cwd。
    pub fn root_pane(&self) -> Option<PaneId> {
        self.tabs.first().and_then(|tab| tab.root_pane())
    }

    /// 仓库级持久化键：远程工作区取 `remote.scope_key`，git 工作区取仓库主 checkout
    /// （同一仓库的主 checkout 与 linked worktree 共享一棵树），其余取工作区 cwd。
    ///
    /// prompt 面板、提示词与 chat 会话共用此键；agent 执行 cwd 另用
    /// [`AppState::workspace_cwd_for_pane`]，不得混用。
    pub fn repo_key(&self) -> Option<&Path> {
        if let Some(remote) = self.remote.as_ref() {
            return Some(remote.scope_key.as_path());
        }
        self.git
            .as_ref()
            .map(|git| git.repo_root.as_path())
            .or(self.cwd.as_deref())
    }

    /// 边框身份标签的分段数据：项目名必填，分支、工作区名与远程目标按可用信息可选。
    pub fn identity(&self) -> WorkspaceIdentity {
        if let Some(remote) = self.remote.as_ref() {
            return WorkspaceIdentity {
                project: self.name.clone(),
                branch: None,
                worktree: None,
                remote: Some(remote.display_target.clone()),
            };
        }
        let project = self
            .git
            .as_ref()
            .map(|git| git.repo_root.as_path())
            .or(self.cwd.as_deref())
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.name.clone());
        let branch = self
            .git
            .as_ref()
            .and_then(WorkspaceGit::status_branch)
            .map(str::to_string);
        // 仅 linked worktree 有"工作区名"这一段；主 checkout 自己就是仓库。
        let worktree = self
            .git
            .as_ref()
            .filter(|git| git.is_linked)
            .map(|_| self.name.clone());
        WorkspaceIdentity {
            project,
            branch,
            worktree,
            remote: None,
        }
    }
}

/// 边框身份标签分段：`项目 · b:分支 · wt:工作区名` 或远程工作区 `remote:<target>`，缺项为 None。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceIdentity {
    pub project: String,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    /// 远程工作区目标（`user@ip` 或 `user@ip:port`）；本地工作区恒为 None。
    pub remote: Option<String>,
}

/// 自动工作区名：HOME 显示 `~`，否则取路径末段；根路径等无末段时显示完整路径。
///
/// 与 herdr 的 `fallback_label_from_cwd` 对齐（HOME 特判 + file_name 回退 display）。
pub fn workspace_label(cwd: &Path, home: Option<&Path>) -> String {
    if home.is_some_and(|home| cwd == home) {
        return "~".to_string();
    }
    cwd.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| cwd.display().to_string())
}

/// 工作区自动名：当前进程工作目录的标签；读不到 cwd 时回退 `workspace`。
pub fn workspace_name() -> String {
    current_workspace_identity().1
}

/// 路径末两段（`a/b`），用于 lx 窗格顶边框右侧 `ws:` 值。
///
/// 不足两段时用现有的全部段；无可用段（根路径等）时回退完整路径显示。
pub fn path_tail_two(path: &Path) -> String {
    let mut segments: Vec<&str> = path
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .filter(|name| !name.is_empty())
        .collect();
    let tail = segments.split_off(segments.len().saturating_sub(2));
    if tail.is_empty() {
        return path.display().to_string();
    }
    tail.join("/")
}

/// 当前进程 cwd 与其自动工作区名；读不到 cwd 时 cwd 为 None。
pub fn current_workspace_identity() -> (Option<PathBuf>, String) {
    match std::env::current_dir() {
        Ok(path) => {
            let path = std::fs::canonicalize(&path).unwrap_or(path);
            let name = workspace_label(&path, home_dir().as_deref());
            (Some(path), name)
        }
        // 读不到 cwd 属于极端环境问题，工作区名兜底即可，不阻断启动。
        Err(_) => (None, FALLBACK_WORKSPACE_NAME.to_string()),
    }
}

/// 当前用户家目录：优先 `HOME`，Windows 回退 `USERPROFILE` 及 `HOMEDRIVE` + `HOMEPATH`。
pub fn home_dir() -> Option<PathBuf> {
    crate::platform::home_dir()
}

/// 标签标题：重命名后显示自定义名，否则按位置显示 `tab N`。
pub fn tab_label(index: usize, name: Option<&str>) -> String {
    match name {
        Some(name) if !name.trim().is_empty() => name.to_string(),
        _ => format!("tab {}", index.saturating_add(1)),
    }
}

/// 去重命名：`base` 已被占用时追加最小未用序号（`base 2`、`base 3`…）。
///
/// `taken` 由调用方给出占用判定（排除自身）。
pub fn unique_workspace_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    let mut suffix: u32 = 2;
    loop {
        let candidate = format!("{base} {suffix}");
        if !taken(&candidate) {
            return candidate;
        }
        suffix = suffix.saturating_add(1);
    }
}

impl AppState {
    /// 指定仓库是否存在至少 1 个 linked worktree（已打开成员或后台查询到的磁盘 worktree）。
    pub fn repo_has_linked_worktrees(&self, repo_root: &Path) -> bool {
        let disk_linked = self.repo_worktrees.get(repo_root).is_some_and(|entries| {
            entries
                .iter()
                .any(|entry| !entry.is_bare && entry.path.as_path() != repo_root)
        });
        disk_linked
            || self.workspaces.iter().any(|workspace| {
                workspace
                    .git
                    .as_ref()
                    .is_some_and(|git| git.repo_root == repo_root && git.is_linked)
            })
    }

    /// 指定仓库当前是否通过右键菜单开启了「Show git worktrees」。
    pub fn is_git_worktrees_shown(&self, repo_root: &Path) -> bool {
        self.shown_git_worktrees
            .iter()
            .any(|root| root.as_path() == repo_root)
    }

    /// 指定仓库在当前工作区列表中的分组父项索引（创建最早的非 linked 主项）。
    pub fn group_parent_index(&self, repo_root: &Path) -> Option<usize> {
        if !self.repo_has_linked_worktrees(repo_root) {
            return None;
        }
        self.workspaces
            .iter()
            .enumerate()
            .filter(|(_, workspace)| {
                workspace
                    .git
                    .as_ref()
                    .is_some_and(|git| !git.is_linked && git.repo_root.as_path() == repo_root)
            })
            .map(|(index, _)| index)
            .min_by_key(|index| self.workspace_created_key(*index))
    }

    /// 侧栏可见行：同仓库存在 ≥1 个 linked worktree（已打开或磁盘上有）且含非 linked 主项时成组，
    /// 根之后（索引更大）的 linked 项紧跟父项作为子项；开启展示时在同组末位追加未打开磁盘 worktree 预览行。
    /// 重复主 checkout 与非组项为独立顶层行；折叠的组只保留父项与当前激活子项。
    ///
    /// linked 子项标签与组内更早子项重复时给出显示去重序号（含被折叠隐藏的子项，序号稳定）。
    /// 渲染、命中与滚动共用此结果。
    pub fn workspace_rows(&self) -> Vec<WorkspaceRow> {
        use std::borrow::Cow;

        let parents = self.group_parents();
        let collapsed = |key: &Path| {
            self.collapsed_groups
                .iter()
                .any(|group| group.as_path() == key)
        };
        let home = home_dir();
        let mut child_counts: HashMap<(&Path, Cow<'_, str>), u32> = HashMap::new();
        let mut opened_child_indices: HashMap<usize, Option<u32>> = HashMap::new();
        let mut group_last_opened_child: HashMap<&Path, Option<usize>> = HashMap::new();
        let mut group_unopened_rows: HashMap<&Path, Vec<WorkspaceRow>> = HashMap::new();
        let mut group_flags: HashMap<&Path, (bool, bool, bool)> = HashMap::new();

        for (&key, &parent_idx) in &parents {
            let opened_children: Vec<usize> = self
                .workspaces
                .iter()
                .enumerate()
                .filter(|(index, workspace)| {
                    *index > parent_idx
                        && workspace
                            .git
                            .as_ref()
                            .is_some_and(|git| git.repo_root.as_path() == key && git.is_linked)
                })
                .map(|(index, _)| index)
                .collect();
            for &child_idx in &opened_children {
                let workspace = &self.workspaces[child_idx];
                let idx_val = if workspace.name_is_manual {
                    None
                } else if let Some(label) =
                    workspace.git.as_ref().and_then(WorkspaceGit::short_branch)
                {
                    let count = child_counts.entry((key, Cow::Borrowed(label))).or_insert(0);
                    *count += 1;
                    (*count > 1).then_some(*count)
                } else {
                    None
                };
                opened_child_indices.insert(child_idx, idx_val);
            }

            let shown = self.is_git_worktrees_shown(key);
            let can_toggle = shown || !opened_children.is_empty();
            let effective_collapsed = if !can_toggle { true } else { collapsed(key) };
            group_flags.insert(key, (shown, can_toggle, effective_collapsed));
            group_last_opened_child.insert(key, opened_children.last().copied());

            if shown && !effective_collapsed {
                let main_branch = self.workspaces[parent_idx]
                    .git
                    .as_ref()
                    .and_then(|git| git.main_branch.clone().or_else(|| git.branch.clone()));
                let mut unopened = Vec::new();
                if let Some(entries) = self.repo_worktrees.get(key) {
                    for entry in entries {
                        if entry.is_bare || entry.path.as_path() == key {
                            continue;
                        }
                        let already_open = self.workspaces.iter().any(|ws| {
                            ws.git
                                .as_ref()
                                .is_some_and(|git| git.checkout_path == entry.path)
                                || ws.cwd.as_deref() == Some(entry.path.as_path())
                        });
                        if already_open {
                            continue;
                        }
                        let saved_manual = self
                            .workspace_history
                            .entries
                            .iter()
                            .find(|h| {
                                h.path == entry.path
                                    && h.name_is_manual
                                    && !h.name.trim().is_empty()
                            })
                            .map(|h| h.name.clone());
                        let branch_short = entry
                            .branch
                            .as_deref()
                            .map(|b| b.strip_prefix("worktree/").unwrap_or(b).to_string());
                        let label = saved_manual.clone().unwrap_or_else(|| {
                            branch_short
                                .clone()
                                .unwrap_or_else(|| workspace_label(&entry.path, home.as_deref()))
                        });
                        let child_index = if saved_manual.is_none()
                            && let Some(short) = branch_short
                        {
                            let count = child_counts.entry((key, Cow::Owned(short))).or_insert(0);
                            *count += 1;
                            (*count > 1).then_some(*count)
                        } else {
                            None
                        };
                        unopened.push(WorkspaceRow {
                            kind: WorkspaceRowKind::UnopenedWorktree {
                                repo_root: key.to_path_buf(),
                                path: entry.path.clone(),
                                branch: entry.branch.clone(),
                                main_branch: main_branch.clone(),
                                label,
                                child_index,
                            },
                        });
                    }
                }
                group_unopened_rows.insert(key, unopened);
            }
        }

        let mut rows = Vec::with_capacity(self.workspaces.len());
        for (index, workspace) in self.workspaces.iter().enumerate() {
            let git = workspace.git.as_ref();
            let group = git.and_then(|git| {
                let parent = parents.get(git.repo_root.as_path())?;
                Some((git.repo_root.as_path(), *parent))
            });
            match group {
                Some((key, parent)) if parent == index => {
                    let (shown, can_toggle, effective_collapsed) = group_flags
                        .get(key)
                        .copied()
                        .unwrap_or((false, false, true));
                    rows.push(WorkspaceRow::open(
                        index,
                        false,
                        true,
                        effective_collapsed,
                        shown,
                        can_toggle,
                        None,
                    ));
                    if shown
                        && !effective_collapsed
                        && group_last_opened_child
                            .get(key)
                            .copied()
                            .flatten()
                            .is_none()
                        && let Some(unopened) = group_unopened_rows.remove(key)
                    {
                        rows.extend(unopened);
                    }
                }
                Some((key, parent)) if index > parent && git.is_some_and(|git| git.is_linked) => {
                    let (shown, _, effective_collapsed) = group_flags
                        .get(key)
                        .copied()
                        .unwrap_or((false, false, true));
                    let child_index = opened_child_indices.get(&index).copied().flatten();
                    if !effective_collapsed || self.active_workspace == index {
                        rows.push(WorkspaceRow::open(
                            index,
                            true,
                            false,
                            false,
                            false,
                            false,
                            child_index,
                        ));
                    }
                    if shown
                        && !effective_collapsed
                        && group_last_opened_child.get(key).copied().flatten() == Some(index)
                        && let Some(unopened) = group_unopened_rows.remove(key)
                    {
                        rows.extend(unopened);
                    }
                }
                _ => rows.push(WorkspaceRow::open(
                    index, false, false, false, false, false, None,
                )),
            }
        }
        rows
    }

    /// 已成立分组的根索引：仓库根 → 创建最早的非 linked 主项（根窗格标识随创建递增，
    /// 拖拽换位不改变）；无主项或不存在 linked worktree 时不成组（重复主 checkout 平铺）。
    fn group_parents(&self) -> BTreeMap<&Path, usize> {
        let mut members: BTreeMap<&Path, Vec<usize>> = BTreeMap::new();
        for (index, workspace) in self.workspaces.iter().enumerate() {
            if let Some(git) = workspace.git.as_ref() {
                members
                    .entry(git.repo_root.as_path())
                    .or_default()
                    .push(index);
            }
        }
        members
            .into_iter()
            .filter_map(|(key, indices)| {
                if !self.repo_has_linked_worktrees(key) {
                    return None;
                }
                let parent = indices
                    .iter()
                    .copied()
                    .filter(|index| self.workspace_git(*index).is_some_and(|git| !git.is_linked))
                    .min_by_key(|index| self.workspace_created_key(*index))?;
                Some((key, parent))
            })
            .collect()
    }

    /// 工作区 git 元数据。
    fn workspace_git(&self, index: usize) -> Option<&WorkspaceGit> {
        self.workspaces
            .get(index)
            .and_then(|workspace| workspace.git.as_ref())
    }

    /// 创建序键：根窗格标识随创建单调递增；无窗格时排最后。
    fn workspace_created_key(&self, index: usize) -> u32 {
        self.workspaces
            .get(index)
            .and_then(Workspace::root_pane)
            .map(PaneId::raw)
            .unwrap_or(u32::MAX)
    }

    /// 拖拽块：树的根与 linked 子项整体移动；重复主 checkout 等独立项返回自身。
    ///
    /// 折叠隐藏的子项在块内；根按创建序固定，拖拽换位不会改变树的归属。
    pub fn workspace_block(&self, index: usize) -> Vec<usize> {
        let Some(git) = self.workspace_git(index) else {
            return vec![index];
        };
        let Some(parent) = self.group_parents().get(git.repo_root.as_path()).copied() else {
            return vec![index];
        };
        if index != parent && !git.is_linked {
            return vec![index];
        }
        let block: Vec<usize> = self
            .workspaces
            .iter()
            .enumerate()
            .filter(|(other, workspace)| {
                workspace.git.as_ref().is_some_and(|other_git| {
                    other_git.repo_root == git.repo_root
                        && (*other == parent || (*other > parent && other_git.is_linked))
                })
            })
            .map(|(other, _)| other)
            .collect();
        if block.contains(&index) {
            block
        } else {
            vec![index]
        }
    }

    /// 抽取侧栏 WS 活跃工作区列表（含激活标记）与 Git 分组展示/折叠开关的持久化快照。
    pub fn to_persisted_active_workspaces(
        &self,
    ) -> crate::db::workspace_active::PersistedActiveWorkspaces {
        use std::collections::BTreeMap;

        use crate::db::workspace_active::{
            PersistedActiveWorkspaces, PersistedGitGroupState, PersistedOpenWorkspace,
        };

        let open = self
            .workspaces
            .iter()
            .enumerate()
            .filter_map(|(idx, ws)| {
                let path = ws.persistence_key()?.to_path_buf();
                Some(PersistedOpenWorkspace {
                    path,
                    name: ws.name.clone(),
                    is_active: idx == self.active_workspace,
                    is_remote: ws.is_remote(),
                })
            })
            .collect();

        let mut group_map: BTreeMap<PathBuf, (bool, bool)> = BTreeMap::new();
        for root in &self.shown_git_worktrees {
            group_map.entry(root.clone()).or_insert((false, false)).0 = true;
        }
        for root in &self.collapsed_groups {
            group_map.entry(root.clone()).or_insert((false, false)).1 = true;
        }
        let groups = group_map
            .into_iter()
            .map(
                |(repo_root, (shown_git_worktrees, collapsed))| PersistedGitGroupState {
                    repo_root,
                    shown_git_worktrees,
                    collapsed,
                },
            )
            .collect();

        PersistedActiveWorkspaces { open, groups }
    }

    /// 窗格是否属于某个远程工作区。
    pub fn pane_belongs_to_remote_workspace(&self, id: PaneId) -> bool {
        self.workspace_for_pane(id)
            .is_some_and(Workspace::is_remote)
    }

    /// 若窗格属于远程工作区，返回其绑定的远程主机 ID；否则返回 `None`。
    pub fn remote_workspace_host_for_pane(&self, id: PaneId) -> Option<&str> {
        self.workspace_for_pane(id)
            .and_then(Workspace::remote_host_id)
    }

    /// 按主机 ID 查找当前已打开的远程工作区下标。
    pub fn find_remote_workspace_index(&self, host_id: &str) -> Option<usize> {
        self.workspaces
            .iter()
            .position(|workspace| workspace.remote_host_id() == Some(host_id))
    }

    /// 当前已打开的所有远程工作区对应的主机 ID 集合。
    pub fn opened_remote_host_ids(&self) -> std::collections::HashSet<String> {
        self.workspaces
            .iter()
            .filter_map(|workspace| workspace.remote_host_id().map(str::to_string))
            .collect()
    }
}
