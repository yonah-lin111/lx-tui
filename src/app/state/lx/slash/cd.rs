//! `/cd` 二级目录选择面板状态：固定项目参照分组（`Project` / `Worktrees` / `External`）、
//! 同仓可用工作树发现、最近实际切入来源标记与稳定路径选择。

use std::path::{Path, PathBuf};

use super::PanelWindow;
use crate::chat::tools::cwd::{abbreviate_home, paths_same};
use crate::db::cwd_switch::CwdSwitchSource;

/// `/cd` 面板目录归属分组（展示与排序固定为 `Project` -> `Worktrees` -> `External`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CdGroup {
    /// 会话固定项目起点所在 checkout（非 Git 时为启动目录及普通子目录）。
    Project = 0,
    /// 同仓库的其他可用 worktree 根及其已访问子目录。
    Worktrees = 1,
    /// 外部目录、独立 clone、其他仓库或嵌套独立仓库。
    External = 2,
}

/// 后台 Git 探测发现的一条同仓其他可用工作树根（纯数据，不含 git 依赖）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdWorktreeItem {
    /// 规范化工作树根路径。
    pub path: PathBuf,
    /// 分支短名（detached 为 `None`）。
    pub branch: Option<String>,
}

/// 后台对指定项目起点执行一次工作树与嵌套仓库探测后的纯数据快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdDiscoverySnapshot {
    /// 本次探测对应的固定项目起点。
    pub startup_cwd: PathBuf,
    /// 起点是否位于有效 Git 仓库内。
    pub is_git_repo: bool,
    /// 起点所在 checkout 的根目录（Git 仓库时为 `Some`）。
    pub project_checkout_root: Option<PathBuf>,
    /// 同仓其他可用工作树根（已过滤 bare、失效路径及起点自身 checkout）。
    pub other_worktrees: Vec<CdWorktreeItem>,
    /// 历史目录中识别出的独立 Git 仓库根（用于避免将嵌套独立仓库误归入 `Project`）。
    pub independent_git_roots: Vec<PathBuf>,
}

/// 后台工作树发现回执结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CdDiscoveryOutcome {
    /// 探测成功（含 `Repository` 与 `NotRepository` 两种确定结果）。
    Resolved(CdDiscoverySnapshot),
    /// Git 查询失败：调用方应复用同起点既有快照或保守降级，不误判仓库消失。
    Failed,
}

/// `/cd` 二级面板单条目录候选。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdCandidate {
    /// 真实目录路径（确认切换时直接提交给 `Effect::ChangeSessionCwd`）。
    pub path: PathBuf,
    /// 展示标签（`$HOME` 缩写为 `~`，如 `~/projects/lx-tui`）。
    pub display: String,
    /// 目录归属分组。
    pub group: CdGroup,
    /// 是否为本会话固定项目启动路径（无查询时固定排在首位，显示 `Start` 标记）。
    pub is_start: bool,
    /// 是否为当前会话生效执行目录（显示蓝色 `❯` 与蓝色主名称）。
    pub is_current: bool,
    /// 最近一次实际切入该目录的来源（仅 `from != to` 的 `to_cwd` 记录；`Tool` 显示 `Agent`）。
    pub last_source: Option<CwdSwitchSource>,
    /// 若该候选为已发现的同仓工作树根，附带分支短名（次要信息）。
    pub branch: Option<String>,
}

/// `/cd` 二级目录选择面板状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdPanel {
    /// 全量候选（按 `Project` -> `Worktrees` -> `External` 连续分组；组内 `Start` 优先，
    /// 其次按最近访问倒序，最后为未访问的同仓工作树根按展示路径稳定排序）。
    pub all_entries: Vec<CdCandidate>,
    /// 过滤后的下标列表（指向 `all_entries`）。
    pub filtered: Vec<usize>,
    /// 当前过滤词（即 `/cd ` 之后的用户输入）。
    pub query: String,
    /// 面板高亮、窗口锚点与显式视口。
    pub window: PanelWindow,
    /// 后台刷新导致原已选路径失效后置为 `true`：清除当前高亮，避免原下标静默映射到另一路径；
    /// 用户上下移动、点击或修改过滤词后自动恢复。
    pub selection_cleared: bool,
}

/// 组件级路径归属判定：`path` 是否等于 `root` 或位于其子树下（绝不用字符串前缀匹配）。
pub(crate) fn path_is_within(path: &Path, root: &Path) -> bool {
    if path.as_os_str().is_empty() || root.as_os_str().is_empty() {
        return false;
    }
    if paths_same(path, root) {
        return true;
    }
    let norm_path = crate::platform::sandbox::roots::normalize_path(path);
    let norm_root = crate::platform::sandbox::roots::normalize_path(root);
    norm_path.starts_with(&norm_root)
}

fn component_depth(path: &Path) -> usize {
    crate::platform::sandbox::roots::normalize_path(path)
        .components()
        .count()
}

/// 按最长真实 checkout 根优先规则判定目录归属分组。
fn classify_path(
    path: &Path,
    startup_cwd: Option<&Path>,
    discovery: Option<&CdDiscoverySnapshot>,
) -> CdGroup {
    let mut best: Option<(usize, u8, CdGroup)> = None;
    let mut consider = |root: &Path, priority: u8, group: CdGroup| {
        if path_is_within(path, root) {
            let depth = component_depth(root);
            let replace = match best {
                None => true,
                Some((best_depth, best_prio, _)) => {
                    depth > best_depth || (depth == best_depth && priority > best_prio)
                }
            };
            if replace {
                best = Some((depth, priority, group));
            }
        }
    };

    if let Some(snap) = discovery {
        if snap.is_git_repo {
            if let Some(project_root) = snap.project_checkout_root.as_deref() {
                consider(project_root, 1, CdGroup::Project);
            } else if let Some(start) = startup_cwd {
                consider(start, 1, CdGroup::Project);
            }
            for wt in &snap.other_worktrees {
                consider(&wt.path, 2, CdGroup::Worktrees);
            }
        } else if let Some(start) = startup_cwd {
            consider(start, 1, CdGroup::Project);
        }
        // 嵌套或外部独立 Git 仓库根优先于更浅的祖先 checkout，归入 External。
        for indep in &snap.independent_git_roots {
            consider(indep, 3, CdGroup::External);
        }
    } else if let Some(start) = startup_cwd {
        consider(start, 1, CdGroup::Project);
    }

    best.map_or(CdGroup::External, |(_, _, group)| group)
}

fn lookup_source(path: &Path, arrivals: &[(PathBuf, CwdSwitchSource)]) -> Option<CwdSwitchSource> {
    arrivals
        .iter()
        .find(|(target, _)| paths_same(target, path))
        .map(|(_, source)| *source)
}

fn lookup_branch(path: &Path, discovery: Option<&CdDiscoverySnapshot>) -> Option<String> {
    discovery?
        .other_worktrees
        .iter()
        .find(|wt| paths_same(&wt.path, path))
        .and_then(|wt| wt.branch.clone())
}

fn is_exact_query_match(trimmed: &str, entry: &CdCandidate) -> bool {
    if trimmed.is_empty() {
        return false;
    }
    if entry.display == trimmed || entry.path.to_string_lossy() == trimmed {
        return true;
    }
    let query_path = Path::new(trimmed);
    query_path.is_absolute() && paths_same(&entry.path, query_path)
}

impl CdPanel {
    /// 兼容快捷构造：仅由启动目录、当前生效目录与历史路径构建（无来源与工作树快照）。
    pub fn new(
        startup_cwd: Option<&Path>,
        current_cwd: Option<&Path>,
        history_newest_first: &[PathBuf],
    ) -> Self {
        Self::build(startup_cwd, current_cwd, history_newest_first, &[], None)
    }

    /// 完整构造：结合固定项目起点、当前生效目录、已访问历史、最近实际切入来源与工作树发现快照。
    pub fn build(
        startup_cwd: Option<&Path>,
        current_cwd: Option<&Path>,
        history_newest_first: &[PathBuf],
        arrivals: &[(PathBuf, CwdSwitchSource)],
        discovery: Option<&CdDiscoverySnapshot>,
    ) -> Self {
        let effective = current_cwd.or(startup_cwd);
        let mut raw_entries: Vec<CdCandidate> = Vec::new();

        let mut push_candidate = |path: &Path, is_start: bool| {
            if path.as_os_str().is_empty() {
                return;
            }
            if raw_entries.iter().any(|item| paths_same(&item.path, path)) {
                return;
            }
            let group = if is_start {
                CdGroup::Project
            } else {
                classify_path(path, startup_cwd, discovery)
            };
            let is_current = effective.is_some_and(|cur| paths_same(path, cur));
            let last_source = lookup_source(path, arrivals);
            let branch = lookup_branch(path, discovery);
            raw_entries.push(CdCandidate {
                path: path.to_path_buf(),
                display: abbreviate_home(path),
                group,
                is_start,
                is_current,
                last_source,
                branch,
            });
        };

        if let Some(start) = startup_cwd {
            push_candidate(start, true);
        }
        for dir in history_newest_first {
            push_candidate(dir, false);
        }
        if let Some(snap) = discovery
            && snap.is_git_repo
        {
            let mut discovered: Vec<&CdWorktreeItem> = snap.other_worktrees.iter().collect();
            discovered.sort_by(|a, b| abbreviate_home(&a.path).cmp(&abbreviate_home(&b.path)));
            for wt in discovered {
                push_candidate(&wt.path, false);
            }
        }

        // 按组连续排序：`Project` -> `Worktrees` -> `External`；组内 `Start` 置顶，其余保留相对顺序。
        raw_entries.sort_by_key(|entry| (entry.group, !entry.is_start));

        let filtered: Vec<usize> = (0..raw_entries.len()).collect();
        Self {
            all_entries: raw_entries,
            filtered,
            query: String::new(),
            window: PanelWindow::new(0),
            selection_cleared: false,
        }
    }

    /// 用 `/cd ` 之后的参数字符串过滤候选；沿用 `markdown::fuzzy::fuzzy_score` 全路径打分器。
    ///
    /// 列表顺序与默认选中分开：
    /// - 列表仍按组连续排列，组内 `Start` 优先，再按分数降序与原序；
    /// - 默认选中优先命中原路径或 `~` 展示路径完整精确匹配的条目，否则选第 0 项。
    pub fn set_query(&mut self, query: &str) {
        let trimmed = query.trim();
        if self.query == trimmed {
            return;
        }
        self.query = trimmed.to_string();
        self.apply_query_filter();
    }

    /// 按当前 `query` 重算过滤列表与初始默认选中项。
    fn apply_query_filter(&mut self) {
        let trimmed = self.query.trim();
        if trimmed.is_empty() {
            self.filtered = (0..self.all_entries.len()).collect();
            self.window = PanelWindow::new(0);
            self.selection_cleared = false;
            return;
        }
        let mut scored: Vec<(usize, f64, CdGroup, bool)> = self
            .all_entries
            .iter()
            .enumerate()
            .filter_map(|(idx, entry)| {
                let full = entry.path.to_string_lossy();
                let s_disp = crate::app::markdown::fuzzy::fuzzy_score(trimmed, &entry.display);
                let s_full = crate::app::markdown::fuzzy::fuzzy_score(trimmed, &full);
                let best = match (s_disp, s_full) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (Some(a), None) | (None, Some(a)) => Some(a),
                    (None, None) => None,
                }?;
                Some((idx, best, entry.group, entry.is_start))
            })
            .collect();
        scored.sort_by(|a, b| {
            a.2.cmp(&b.2)
                .then_with(|| b.3.cmp(&a.3))
                .then_with(|| b.1.total_cmp(&a.1))
                .then_with(|| a.0.cmp(&b.0))
        });
        self.filtered = scored.into_iter().map(|(idx, _, _, _)| idx).collect();
        let default_pos = self
            .filtered
            .iter()
            .position(|&idx| {
                self.all_entries
                    .get(idx)
                    .is_some_and(|entry| is_exact_query_match(trimmed, entry))
            })
            .unwrap_or(0);
        self.window = PanelWindow::new(default_pos);
        self.selection_cleared = false;
    }

    /// 异步发现或会话刷新后恢复原选中路径与滚动视口（design §3.1.1）：
    /// - 原路径仍在过滤结果中 -> 精确恢复到新下标；
    /// - 原无匹配且新出现匹配 -> 沿用当前 `query` 的默认选中；
    /// - 原选中路径已失效且存在其他匹配 -> 清除选中（`selection_cleared = true`），不把旧下标映射到另一路径。
    pub fn restore_selection_after_refresh(
        &mut self,
        prev_selected_path: Option<&Path>,
        prev_had_matches: bool,
        prev_viewport: Option<usize>,
    ) {
        if self.filtered.is_empty() {
            self.selection_cleared = false;
            self.window = PanelWindow::new(0);
            return;
        }
        if let Some(prev_path) = prev_selected_path {
            if let Some(pos) = self.filtered.iter().position(|&idx| {
                self.all_entries
                    .get(idx)
                    .is_some_and(|entry| paths_same(&entry.path, prev_path))
            }) {
                self.window.active = pos;
                self.window.anchor = pos;
                self.window.viewport =
                    prev_viewport.map(|start| start.min(self.filtered.len().saturating_sub(1)));
                self.selection_cleared = false;
            } else {
                // 原高亮项已消失：清除选中，要求用户重新选择或修改输入。
                self.selection_cleared = true;
                self.window.viewport =
                    prev_viewport.map(|start| start.min(self.filtered.len().saturating_sub(1)));
            }
        } else if !prev_had_matches {
            // 原为空集且新出现候选：保留 apply_query_filter 计算出的默认选中。
            self.selection_cleared = false;
        } else {
            // 原已处于 selection_cleared 状态：保持无选中直到用户显式操作。
            self.selection_cleared = true;
        }
    }

    /// 是否有至少一条匹配的历史或工作树目录。
    pub fn has_matches(&self) -> bool {
        !self.filtered.is_empty()
    }

    /// 当前高亮候选（无匹配或选中已清除时为 `None`）。
    pub fn active_entry(&self) -> Option<&CdCandidate> {
        if self.selection_cleared {
            return None;
        }
        let idx = *self.filtered.get(self.window.active)?;
        self.all_entries.get(idx)
    }

    /// 当前生效目录在过滤结果中的下标（供无边框面板绘制蓝色 `❯` 与蓝色名称）。
    pub fn current_index(&self) -> Option<usize> {
        self.filtered
            .iter()
            .position(|&idx| self.all_entries.get(idx).is_some_and(|e| e.is_current))
    }
}

#[cfg(test)]
mod tests;
