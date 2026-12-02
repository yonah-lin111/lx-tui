//! `/cd` 二级目录选择面板状态：固定首位原项目目录、会话历史去重倒序与全路径模糊过滤。

use std::path::{Path, PathBuf};

use super::PanelWindow;
use crate::chat::tools::cwd::{abbreviate_home, paths_same};

/// `/cd` 二级面板单条目录候选。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdCandidate {
    /// 真实目录路径（确认切换时直接提交给 `Effect::ChangeSessionCwd`）。
    pub path: PathBuf,
    /// 展示标签（`$HOME` 缩写为 `~`，如 `~/projects/lx-tui`）。
    pub display: String,
    /// 是否为原本的项目启动目录（固定排第 1 位并显示 `[Project]` 标签）。
    pub is_project: bool,
    /// 是否为当前会话生效目录（显示蓝色 `❯` 与蓝色主名称）。
    pub is_current: bool,
}

/// `/cd` 二级目录选择面板状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdPanel {
    /// 全量候选（第 0 项固定为原项目启动目录，其余按最近切换倒序去重）。
    pub all_entries: Vec<CdCandidate>,
    /// 过滤后的下标列表（指向 `all_entries`）。
    pub filtered: Vec<usize>,
    /// 当前过滤词（即 `/cd ` 之后的用户输入）。
    pub query: String,
    /// 面板高亮、窗口锚点与显式视口。
    pub window: PanelWindow,
}

impl CdPanel {
    /// 由原项目目录、当前生效目录与历史访问目录构建 `/cd` 面板。
    ///
    /// 排序与置顶不变量：
    /// 1. `startup_cwd` 若存在且非空，必定位于 `all_entries[0]` 且 `is_project = true`；
    /// 2. 其余目录来自 `history_newest_first`，按规范路径语义去重，不与原项目或已有项重复；
    /// 3. 每一项按 `paths_same(&entry.path, effective_cwd)` 标定 `is_current`；
    /// 4. 初始 `window.active` 落 `0`（原项目），兼容“`/cd ` 直接回车回到项目目录”习惯。
    pub fn new(
        startup_cwd: Option<&Path>,
        current_cwd: Option<&Path>,
        history_newest_first: &[PathBuf],
    ) -> Self {
        let effective = current_cwd.or(startup_cwd);
        let mut all_entries = Vec::new();

        if let Some(project) = startup_cwd.filter(|p| !p.as_os_str().is_empty()) {
            let is_current = effective.is_some_and(|cur| paths_same(project, cur));
            all_entries.push(CdCandidate {
                path: project.to_path_buf(),
                display: abbreviate_home(project),
                is_project: true,
                is_current,
            });
        }

        for dir in history_newest_first {
            if dir.as_os_str().is_empty() {
                continue;
            }
            if all_entries.iter().any(|item| paths_same(&item.path, dir)) {
                continue;
            }
            let is_current = effective.is_some_and(|cur| paths_same(dir, cur));
            all_entries.push(CdCandidate {
                path: dir.clone(),
                display: abbreviate_home(dir),
                is_project: false,
                is_current,
            });
        }

        let filtered: Vec<usize> = (0..all_entries.len()).collect();
        Self {
            all_entries,
            filtered,
            query: String::new(),
            window: PanelWindow::new(0),
        }
    }

    /// 用 `/cd ` 之后的参数字符串过滤候选；沿用 `markdown::fuzzy::fuzzy_score` 全路径打分器。
    ///
    /// 过滤词变化时重置高亮到第 0 项；无过滤词时恢复「原项目第 1 位 + 最近切换倒序」；
    /// 有过滤词且原项目命中时，原项目继续固定置顶。
    pub fn set_query(&mut self, query: &str) {
        let trimmed = query.trim();
        if self.query == trimmed {
            return;
        }
        self.query = trimmed.to_string();
        if trimmed.is_empty() {
            self.filtered = (0..self.all_entries.len()).collect();
        } else {
            let mut scored: Vec<(usize, f64, bool)> = self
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
                    Some((idx, best, entry.is_project))
                })
                .collect();
            scored.sort_by(|a, b| {
                b.2.cmp(&a.2)
                    .then_with(|| b.1.total_cmp(&a.1))
                    .then_with(|| a.0.cmp(&b.0))
            });
            self.filtered = scored.into_iter().map(|(idx, _, _)| idx).collect();
        }
        self.window = PanelWindow::new(0);
    }

    /// 是否有至少一条匹配的历史目录。
    pub fn has_matches(&self) -> bool {
        !self.filtered.is_empty()
    }

    /// 当前高亮候选（无匹配时为 `None`）。
    pub fn active_entry(&self) -> Option<&CdCandidate> {
        let idx = *self.filtered.get(self.window.active)?;
        self.all_entries.get(idx)
    }

    /// 当前生效目录在过滤结果中的下标（供无边框面板绘制蓝色 `❯` 与蓝色名称）。
    pub fn current_index(&self) -> Option<usize> {
        self.filtered
            .iter()
            .position(|&idx| self.all_entries.get(idx).is_some_and(|e| e.is_current))
    }

    /// 面板条目数（含无匹配时的单行占位）。
    pub fn item_count(&self) -> usize {
        self.filtered.len().max(1)
    }
}

#[cfg(test)]
mod tests;
