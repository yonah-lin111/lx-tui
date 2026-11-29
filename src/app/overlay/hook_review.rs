//! 仓库 Hook（`.lx/hooks.json`）信任审查模态弹窗状态模型。

use std::path::PathBuf;

use crate::config::hooks::{HookEventName, HookListEntry, HookSource, HookTrustStatus};
use crate::tiling::PaneId;

/// 弹窗内的交互按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookReviewButton {
    ReviewInHooks,
    TrustAll,
    SkipUntrusted,
}

/// 一条待审查或已修改的仓库 Hook 清单项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookReviewItem {
    pub key: String,
    pub event_name: HookEventName,
    pub trust_status: HookTrustStatus,
    pub handler_type: String,
    pub summary: String,
    pub content_hash: String,
}

impl HookReviewItem {
    /// 从目录条目筛选需要审查的仓库级 Hook。
    pub fn from_entry(entry: &HookListEntry) -> Option<Self> {
        if entry.source != HookSource::Repo || entry.trust_status == HookTrustStatus::Trusted {
            return None;
        }
        Some(Self {
            key: entry.key.clone(),
            event_name: entry.event_name,
            trust_status: entry.trust_status,
            handler_type: entry.handler_type.clone(),
            summary: entry.summary.clone(),
            content_hash: entry.content_hash.clone(),
        })
    }

    /// 渲染用状态标签（`new` / `modified`）。
    pub const fn status_badge(&self) -> &'static str {
        match self.trust_status {
            HookTrustStatus::Untrusted => "new",
            HookTrustStatus::Modified => "modified",
            HookTrustStatus::Trusted => "trusted",
        }
    }
}

/// 仓库 Hook 信任审查弹窗状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookReviewDialog {
    /// 触发弹窗的源 `lx` 窗格（关闭后 Toast 落回此窗格）。
    pub source_pane: PaneId,
    /// 仓库主 checkout 根路径。
    pub repo_root: PathBuf,
    /// 本次待审查集合的规范化聚合指纹（防会话内重复弹出）。
    pub fingerprint: String,
    /// 待审查的仓库级 Hook 条目。
    pub items: Vec<HookReviewItem>,
    /// 清单垂直滚动偏移（行）。
    pub scroll: usize,
    /// `trust all` 二次确认状态（首次按/点进入确认，再次确认才写入信任）。
    pub confirming_trust_all: bool,
    /// 当前鼠标悬停的底部按钮。
    pub hovered_button: Option<HookReviewButton>,
}

impl HookReviewDialog {
    /// 构造仓库 Hook 审查弹窗。
    pub fn new(
        source_pane: PaneId,
        repo_root: PathBuf,
        fingerprint: String,
        items: Vec<HookReviewItem>,
    ) -> Self {
        Self {
            source_pane,
            repo_root,
            fingerprint,
            items,
            scroll: 0,
            confirming_trust_all: false,
            hovered_button: None,
        }
    }
}
