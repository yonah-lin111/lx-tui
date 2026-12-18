//! Plan / Build 独立实施审批面板状态（纯数据，无 IO）。

use crate::chat::work_mode::{BuildReviewDecision, BuildReviewRequest, ReviewBody};

use super::slash::PanelWindow;

/// 审批面板中的单条可执行动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildReviewOptionKind {
    ApproveAndBuild,
    RequestChanges,
    StayInPlan,
    ReturnToBuildEmpty,
}

impl BuildReviewOptionKind {
    pub fn into_decision(self) -> BuildReviewDecision {
        match self {
            Self::ApproveAndBuild => BuildReviewDecision::ApproveAndBuild,
            Self::RequestChanges => BuildReviewDecision::RequestChanges {
                feedback: String::new(),
            },
            Self::StayInPlan => BuildReviewDecision::StayInPlan,
            Self::ReturnToBuildEmpty => BuildReviewDecision::ReturnToBuildEmpty,
        }
    }
}

/// 审批面板中的单条选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildReviewOption {
    pub label: &'static str,
    pub preview: String,
    pub kind: BuildReviewOptionKind,
}

/// 独立实施审批面板状态（`/build` 与 `request_build` 共享同一入口）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildReviewPanel {
    /// 关联的待审提案；空 Plan 退出确认时为 `None`。
    pub request: Option<BuildReviewRequest>,
    /// 顶部说明行（标题 / 绑定文件路径 / 版本短指纹）。
    pub summary_line: String,
    /// 可选动作列表。
    pub options: Vec<BuildReviewOption>,
    /// 高亮与滚动窗口。
    pub window: PanelWindow,
}

impl BuildReviewPanel {
    /// 为待审提案构造三项审批面板（Approve and build / Request changes / Stay in plan）。
    pub fn for_review(req: BuildReviewRequest) -> Self {
        let short_ver: String = req.content_version.chars().take(8).collect();
        let detail = match &req.body {
            ReviewBody::Documents { files } => {
                let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
                format!("{} · {} [v:{short_ver}]", req.title, paths.join(", "))
            }
            ReviewBody::Proposal { text } => {
                let first_line = text
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or("");
                if first_line.is_empty() {
                    format!("{} [v:{short_ver}]", req.title)
                } else {
                    format!("{} · {} [v:{short_ver}]", req.title, first_line)
                }
            }
        };
        let options = vec![
            BuildReviewOption {
                label: crate::ui::text::work_mode::LX_BUILD_REVIEW_APPROVE,
                preview: crate::ui::text::work_mode::LX_BUILD_REVIEW_APPROVE_DESC.to_string(),
                kind: BuildReviewOptionKind::ApproveAndBuild,
            },
            BuildReviewOption {
                label: crate::ui::text::work_mode::LX_BUILD_REVIEW_CHANGES,
                preview: crate::ui::text::work_mode::LX_BUILD_REVIEW_CHANGES_DESC.to_string(),
                kind: BuildReviewOptionKind::RequestChanges,
            },
            BuildReviewOption {
                label: crate::ui::text::work_mode::LX_BUILD_REVIEW_STAY,
                preview: crate::ui::text::work_mode::LX_BUILD_REVIEW_STAY_DESC.to_string(),
                kind: BuildReviewOptionKind::StayInPlan,
            },
        ];
        Self {
            request: Some(req),
            summary_line: detail,
            options,
            window: PanelWindow::new(0),
        }
    }

    /// 为空白 Plan（无提案且无绑定文档）构造两项退出确认面板。
    pub fn for_empty_plan() -> Self {
        let options = vec![
            BuildReviewOption {
                label: crate::ui::text::work_mode::LX_BUILD_REVIEW_EMPTY_RETURN,
                preview: crate::ui::text::work_mode::LX_BUILD_REVIEW_EMPTY_RETURN_DESC.to_string(),
                kind: BuildReviewOptionKind::ReturnToBuildEmpty,
            },
            BuildReviewOption {
                label: crate::ui::text::work_mode::LX_BUILD_REVIEW_STAY,
                preview: crate::ui::text::work_mode::LX_BUILD_REVIEW_STAY_DESC.to_string(),
                kind: BuildReviewOptionKind::StayInPlan,
            },
        ];
        Self {
            request: None,
            summary_line: crate::ui::text::work_mode::LX_BUILD_REVIEW_EMPTY_HEADER.to_string(),
            options,
            window: PanelWindow::new(0),
        }
    }

    pub fn active_option(&self) -> Option<&BuildReviewOption> {
        self.options.get(self.window.active)
    }
}
