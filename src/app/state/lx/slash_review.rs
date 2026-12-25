//! `/review` 交互目标选择面板状态（Codex 4 项预设 + 分支/提交二级选择）。

use super::PanelWindow;
pub use crate::chat::agent::ReviewTarget;

/// `/review` 一级预设项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewPreset {
    Uncommitted,
    BaseBranch,
    Commit,
    Custom,
}

impl ReviewPreset {
    pub const ALL: [ReviewPreset; 4] = [
        ReviewPreset::Uncommitted,
        ReviewPreset::BaseBranch,
        ReviewPreset::Commit,
        ReviewPreset::Custom,
    ];
}

/// `/review` 面板阶段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewPanelStage {
    /// 一级预设选择（4 项）。
    Presets,
    /// 二级选择基线分支。
    PickBaseBranch { branches: Vec<String> },
    /// 二级选择最近提交 `(short_sha, subject)`。
    PickCommit { commits: Vec<(String, String)> },
}

/// `/review` 上方面板状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewPanel {
    pub stage: ReviewPanelStage,
    pub window: PanelWindow,
    pub default_base_branch: Option<String>,
    pub branches: Vec<String>,
    pub commits: Vec<(String, String)>,
}

impl ReviewPanel {
    pub fn new(
        default_base_branch: Option<String>,
        branches: Vec<String>,
        commits: Vec<(String, String)>,
    ) -> Self {
        Self {
            stage: ReviewPanelStage::Presets,
            window: PanelWindow::default(),
            default_base_branch,
            branches,
            commits,
        }
    }

    pub fn len(&self) -> usize {
        match &self.stage {
            ReviewPanelStage::Presets => ReviewPreset::ALL.len(),
            ReviewPanelStage::PickBaseBranch { branches } => branches.len(),
            ReviewPanelStage::PickCommit { commits } => commits.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn active_preset(&self) -> Option<ReviewPreset> {
        match &self.stage {
            ReviewPanelStage::Presets => ReviewPreset::ALL.get(self.window.active).copied(),
            _ => None,
        }
    }

    pub fn enter_base_branch_picker(&mut self) -> bool {
        if self.branches.is_empty() {
            return false;
        }
        let default_idx = self
            .default_base_branch
            .as_deref()
            .and_then(|def| self.branches.iter().position(|b| b == def))
            .unwrap_or(0);
        self.stage = ReviewPanelStage::PickBaseBranch {
            branches: self.branches.clone(),
        };
        self.window = PanelWindow::new(default_idx);
        true
    }

    pub fn enter_commit_picker(&mut self) -> bool {
        if self.commits.is_empty() {
            return false;
        }
        self.stage = ReviewPanelStage::PickCommit {
            commits: self.commits.clone(),
        };
        self.window = PanelWindow::new(0);
        true
    }

    pub fn back_to_presets(&mut self) -> bool {
        if matches!(self.stage, ReviewPanelStage::Presets) {
            return false;
        }
        self.stage = ReviewPanelStage::Presets;
        self.window = PanelWindow::new(0);
        true
    }
}
