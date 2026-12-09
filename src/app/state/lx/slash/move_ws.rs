//! `/move`（别名 `/mv`）双 Tab 会话迁移面板状态：
//! - Tab 1（`Switched`）：当前会话切换过的工作区/目录（`/cd` 与 `change_directory` 历史）；
//! - Tab 2（`Workspaces`）：`Active` + `History` 分层本地工作区（过滤 Remote、git worktree 归一主仓库、按 `repo_key` 去重）。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::PanelWindow;
use crate::app::state::is_remote_workspace_key;
use crate::chat::tools::cwd::{abbreviate_home, paths_same};
use crate::tiling::PaneId;

/// `/move` 二级面板顶部 Tab。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MoveTab {
    /// Tab 1：当前会话历史切换目录。
    #[default]
    Switched,
    /// Tab 2：左侧 Active + History 本地主工作区。
    Workspaces,
}

impl MoveTab {
    /// Tab 固定展示顺序。
    pub const ALL: [Self; 2] = [Self::Switched, Self::Workspaces];

    /// 按下标解析 Tab。
    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    /// 按偏移切换 Tab（循环）。
    pub const fn step(self, delta: isize) -> Self {
        let len = Self::ALL.len() as isize;
        let idx = match self {
            Self::Switched => 0,
            Self::Workspaces => 1,
        };
        let next = (idx as isize + delta).rem_euclid(len) as usize;
        Self::ALL[next]
    }
}

/// `/move` 面板候选条目所属分段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveSection {
    Switched,
    ActiveWorkspaces,
    HistoryWorkspaces,
}

/// `/move` 单条候选工作区。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveCandidate {
    /// 展示名（工作区名或目录末段）。
    pub name: String,
    /// 目标生效路径（Switched Tab 为实际切换目录；Workspaces Tab 为 git 主工作区路径或非 git 目录）。
    pub target_path: PathBuf,
    /// 归属的 DB `workspace_id` 路径键（git 仓库统一为 `repo_root`，非 git 为 `target_path`）。
    pub repo_key: PathBuf,
    /// 可选 git 分支标签（用于渲染 `git: <branch>`）。
    pub git_branch: Option<String>,
    pub section: MoveSection,
    /// 是否已是当前会话所在目标（归属与 cwd 均一致时为 true）。
    pub is_current: bool,
}

/// 信任浮层挂起中的 `/move` 会话迁移请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSessionMove {
    pub pane: PaneId,
    pub session_id: String,
    pub target_path: PathBuf,
    pub repo_key: PathBuf,
}

/// 后台解析后的工作区原始输入（供纯函数 `build_workspace_candidates` 归一与去重）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawMoveWorkspace {
    pub name: String,
    pub path: PathBuf,
    pub is_remote: bool,
    /// git 主仓库根（非 git 为 `None`）。
    pub git_repo_root: Option<PathBuf>,
    /// git 主仓库名称（已有记录自定义名或目录末段）。
    pub git_main_name: Option<String>,
    /// git 主分支名称。
    pub git_main_branch: Option<String>,
}

/// 后台解析后的历史切换目录原始输入（供纯函数 `build_switched_candidates` 去重）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawMoveSwitched {
    pub name: String,
    pub target_path: PathBuf,
    pub repo_key: PathBuf,
    pub git_branch: Option<String>,
}

/// 纯函数构建 `Switched` Tab 候选（按规范路径去重保序并标记 `is_current`）。
pub fn build_switched_candidates(
    raw: Vec<RawMoveSwitched>,
    current_repo_key: Option<&Path>,
    current_cwd: Option<&Path>,
) -> Vec<MoveCandidate> {
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        if item.target_path.as_os_str().is_empty()
            || is_remote_workspace_key(&item.target_path)
            || is_remote_workspace_key(&item.repo_key)
        {
            continue;
        }
        if out
            .iter()
            .any(|existing: &MoveCandidate| paths_same(&existing.target_path, &item.target_path))
        {
            continue;
        }
        let is_current = is_candidate_current(
            &item.repo_key,
            &item.target_path,
            current_repo_key,
            current_cwd,
        );
        out.push(MoveCandidate {
            name: item.name,
            target_path: item.target_path,
            repo_key: item.repo_key,
            git_branch: item.git_branch,
            section: MoveSection::Switched,
            is_current,
        });
    }
    out
}

/// 纯函数构建 `Workspaces` Tab 候选：
/// - 严格过滤 `is_remote` 与 `remote://` 键；
/// - git linked worktree 统一归一为主仓库 `repo_root`（绝不展开磁盘全部 worktree）；
/// - 按 `Active` 在前、`History` 在后顺序，以 `repo_key` 严格去重。
pub fn build_workspace_candidates(
    active: Vec<RawMoveWorkspace>,
    history: Vec<RawMoveWorkspace>,
    current_repo_key: Option<&Path>,
    current_cwd: Option<&Path>,
) -> Vec<MoveCandidate> {
    let mut out = Vec::with_capacity(active.len().saturating_add(history.len()));
    let mut seen_repos: HashSet<PathBuf> = HashSet::new();

    for (section, list) in [
        (MoveSection::ActiveWorkspaces, active),
        (MoveSection::HistoryWorkspaces, history),
    ] {
        for item in list {
            if item.is_remote
                || item.path.as_os_str().is_empty()
                || is_remote_workspace_key(&item.path)
            {
                continue;
            }
            let (target_path, repo_key, name) = match item.git_repo_root {
                Some(repo_root) => {
                    if is_remote_workspace_key(&repo_root) {
                        continue;
                    }
                    let name = item
                        .git_main_name
                        .filter(|n| !n.trim().is_empty())
                        .unwrap_or_else(|| item.name.clone());
                    (repo_root.clone(), repo_root, name)
                }
                None => (item.path.clone(), item.path, item.name),
            };
            if seen_repos.iter().any(|seen| paths_same(seen, &repo_key)) {
                continue;
            }
            seen_repos.insert(repo_key.clone());
            let is_current =
                is_candidate_current(&repo_key, &target_path, current_repo_key, current_cwd);
            out.push(MoveCandidate {
                name,
                target_path,
                repo_key,
                git_branch: item.git_main_branch,
                section,
                is_current,
            });
        }
    }
    out
}

fn is_candidate_current(
    repo_key: &Path,
    target_path: &Path,
    current_repo_key: Option<&Path>,
    current_cwd: Option<&Path>,
) -> bool {
    current_repo_key.is_some_and(|cur_repo| paths_same(repo_key, cur_repo))
        && current_cwd.is_some_and(|cur_cwd| paths_same(target_path, cur_cwd))
}

/// `/move` 双 Tab 二级选择面板状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovePanel {
    pub tab: MoveTab,
    pub loading: bool,
    pub switched: Vec<MoveCandidate>,
    pub workspaces: Vec<MoveCandidate>,
    pub filtered_switched: Vec<usize>,
    pub filtered_workspaces: Vec<usize>,
    pub query: String,
    pub window: PanelWindow,
    pub opened_with_prefix: bool,
}

impl MovePanel {
    /// 打开面板时的初始加载骨架。
    pub fn loading(opened_with_prefix: bool) -> Self {
        Self {
            tab: MoveTab::Switched,
            loading: true,
            switched: Vec::new(),
            workspaces: Vec::new(),
            filtered_switched: Vec::new(),
            filtered_workspaces: Vec::new(),
            query: String::new(),
            window: PanelWindow::new(0),
            opened_with_prefix,
        }
    }

    /// 用已加载的候选构造面板。
    pub fn new(switched: Vec<MoveCandidate>, workspaces: Vec<MoveCandidate>) -> Self {
        let mut panel = Self::loading(false);
        panel.set_candidates(switched, workspaces);
        panel
    }

    /// 填充后台加载完成的双 Tab 候选并按当前过滤词重算视图。
    pub fn set_candidates(&mut self, switched: Vec<MoveCandidate>, workspaces: Vec<MoveCandidate>) {
        self.loading = false;
        self.switched = switched;
        self.workspaces = workspaces;
        self.refilter_both();
        self.window = PanelWindow::new(0);
    }

    /// 按偏移切换 Tab（`←`/`→`），重置高亮到首项。
    pub fn switch_tab(&mut self, delta: isize) -> bool {
        let next = self.tab.step(delta);
        self.set_tab(next)
    }

    /// 显式切换 Tab（鼠标点击 Tab）；未变化返回 false。
    pub fn set_tab(&mut self, tab: MoveTab) -> bool {
        if self.tab == tab {
            return false;
        }
        self.tab = tab;
        self.window = PanelWindow::new(0);
        true
    }

    /// 用最新过滤词更新双 Tab 的过滤索引；过滤词变化时重置高亮到首项。
    pub fn set_query(&mut self, query: &str) {
        let trimmed = query.trim();
        if self.query == trimmed {
            return;
        }
        self.query = trimmed.to_string();
        self.refilter_both();
        self.window = PanelWindow::new(0);
    }

    /// 当前活跃 Tab 的原始候选切片。
    pub fn active_candidates(&self) -> &[MoveCandidate] {
        match self.tab {
            MoveTab::Switched => &self.switched,
            MoveTab::Workspaces => &self.workspaces,
        }
    }

    /// 当前活跃 Tab 过滤后的候选下标列表（仅含可选条目，不含分组头）。
    pub fn active_filtered(&self) -> &[usize] {
        match self.tab {
            MoveTab::Switched => &self.filtered_switched,
            MoveTab::Workspaces => &self.filtered_workspaces,
        }
    }

    /// 当前 Tab 是否有至少一条匹配候选。
    pub fn has_matches(&self) -> bool {
        !self.active_filtered().is_empty()
    }

    /// 当前高亮候选（加载中或无匹配时为 `None`）。
    pub fn active_entry(&self) -> Option<&MoveCandidate> {
        if self.loading {
            return None;
        }
        let idx = *self.active_filtered().get(self.window.active)?;
        self.active_candidates().get(idx)
    }

    /// 当前生效目标在活跃 Tab 过滤视图中的下标（用于渲染 `❯` 与强调色）。
    pub fn current_index(&self) -> Option<usize> {
        if self.loading {
            return None;
        }
        let candidates = self.active_candidates();
        self.active_filtered()
            .iter()
            .position(|&idx| candidates.get(idx).is_some_and(|c| c.is_current))
    }

    fn refilter_both(&mut self) {
        self.filtered_switched = filter_candidates(&self.switched, &self.query, false);
        self.filtered_workspaces = filter_candidates(&self.workspaces, &self.query, true);
    }
}

fn filter_candidates(
    candidates: &[MoveCandidate],
    query: &str,
    preserve_sections: bool,
) -> Vec<usize> {
    if query.is_empty() {
        return (0..candidates.len()).collect();
    }
    let mut scored: Vec<(usize, u8, f64)> = candidates
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let best = score_candidate(item, query)?;
            let section_rank = if preserve_sections {
                match item.section {
                    MoveSection::ActiveWorkspaces => 0,
                    MoveSection::HistoryWorkspaces => 1,
                    MoveSection::Switched => 0,
                }
            } else {
                0
            };
            Some((idx, section_rank, best))
        })
        .collect();
    scored.sort_by(|a, b| {
        a.1.cmp(&b.1)
            .then_with(|| b.2.total_cmp(&a.2))
            .then_with(|| a.0.cmp(&b.0))
    });
    scored.into_iter().map(|(idx, _, _)| idx).collect()
}

fn score_candidate(item: &MoveCandidate, query: &str) -> Option<f64> {
    use crate::app::markdown::fuzzy::fuzzy_score;
    let full = item.target_path.to_string_lossy();
    let abbr = abbreviate_home(&item.target_path);
    let mut best: Option<f64> = None;
    for hay in [
        Some(item.name.as_str()),
        Some(full.as_ref()),
        Some(abbr.as_str()),
        item.git_branch.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(score) = fuzzy_score(query, hay) {
            best = Some(best.map_or(score, |prev| prev.max(score)));
        }
    }
    best
}

#[cfg(test)]
mod tests;
