//! Plan / Build 独立实施审批面板状态（纯数据，无 IO）。

use crate::chat::work_mode::{BuildReviewDecision, BuildReviewRequest, ReviewBody};

use super::slash::PanelWindow;

/// 审批面板中的单条可执行动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildReviewOptionKind {
    ApproveAndBuild,
    /// 待审态用户关闭面板后手动发消息被拦截：批准切 Build 并带着输入正文发出。
    ApproveAndBuildWithDraft,
    RequestChanges,
    /// 待审态用户关闭面板后手动发消息被拦截：保持 Plan、作废旧提案并把输入作为修订意见发出。
    SendAsPlanFeedback,
    StayInPlan,
    ReturnToBuildEmpty,
}

impl BuildReviewOptionKind {
    pub fn into_decision(self) -> BuildReviewDecision {
        match self {
            Self::ApproveAndBuild | Self::ApproveAndBuildWithDraft => {
                BuildReviewDecision::ApproveAndBuild
            }
            Self::RequestChanges | Self::SendAsPlanFeedback => {
                BuildReviewDecision::RequestChanges {
                    feedback: String::new(),
                }
            }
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
    /// 标题右侧简短元信息（如 `2 docs · v:1a76d0b5` 或 `proposal · v:1a76d0b5`）。
    pub header_meta: String,
    /// 标题行下方另起的只读上下文行（如 `plan <标题>`、`docs <路径>`）。
    pub context_lines: Vec<(&'static str, String)>,
    /// 可选动作列表。
    pub options: Vec<BuildReviewOption>,
    /// 高亮与滚动窗口。
    pub window: PanelWindow,
}

impl BuildReviewPanel {
    fn review_header_and_context(
        req: &BuildReviewRequest,
    ) -> (String, Vec<(&'static str, String)>) {
        use crate::ui::text::work_mode as txt;
        let short_ver: String = req.content_version.chars().take(8).collect();
        let mut context = Vec::new();
        let title = req.title.trim();
        if !title.is_empty() {
            context.push((txt::LX_BUILD_REVIEW_CTX_PLAN, title.to_string()));
        }
        let header_meta = match &req.body {
            ReviewBody::Documents { files } => {
                let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
                if !paths.is_empty() {
                    context.push((txt::LX_BUILD_REVIEW_CTX_DOCS, paths.join(", ")));
                }
                let unit = if files.len() == 1 { "doc" } else { "docs" };
                format!("{} {unit} · v:{short_ver}", files.len())
            }
            ReviewBody::Proposal { text } => {
                if let Some(first_line) = text.lines().map(str::trim).find(|l| !l.is_empty()) {
                    context.push((txt::LX_BUILD_REVIEW_CTX_SUMMARY, first_line.to_string()));
                }
                format!("proposal · v:{short_ver}")
            }
        };
        (header_meta, context)
    }

    /// 为待审提案构造三项审批面板（Approve and build / Request changes / Stay in plan）。
    pub fn for_review(req: BuildReviewRequest) -> Self {
        use crate::ui::text::work_mode as txt;
        let (header_meta, context_lines) = Self::review_header_and_context(&req);
        let options = vec![
            BuildReviewOption {
                label: txt::LX_BUILD_REVIEW_APPROVE,
                preview: txt::LX_BUILD_REVIEW_APPROVE_DESC.to_string(),
                kind: BuildReviewOptionKind::ApproveAndBuild,
            },
            BuildReviewOption {
                label: txt::LX_BUILD_REVIEW_CHANGES,
                preview: txt::LX_BUILD_REVIEW_CHANGES_DESC.to_string(),
                kind: BuildReviewOptionKind::RequestChanges,
            },
            BuildReviewOption {
                label: txt::LX_BUILD_REVIEW_STAY,
                preview: txt::LX_BUILD_REVIEW_STAY_DESC.to_string(),
                kind: BuildReviewOptionKind::StayInPlan,
            },
        ];
        Self {
            request: Some(req),
            header_meta,
            context_lines,
            options,
            window: PanelWindow::new(0),
        }
    }

    /// 待审态用户关闭面板后手动发消息时的拦截面板（二选一：批准切 Build 发送 / 按 Plan 反馈发送 / 取消留草稿）。
    pub fn for_review_with_draft(req: BuildReviewRequest) -> Self {
        use crate::ui::text::work_mode as txt;
        let (header_meta, context_lines) = Self::review_header_and_context(&req);
        let options = vec![
            BuildReviewOption {
                label: txt::LX_BUILD_REVIEW_APPROVE_WITH_MSG,
                preview: txt::LX_BUILD_REVIEW_APPROVE_WITH_MSG_DESC.to_string(),
                kind: BuildReviewOptionKind::ApproveAndBuildWithDraft,
            },
            BuildReviewOption {
                label: txt::LX_BUILD_REVIEW_SEND_FEEDBACK,
                preview: txt::LX_BUILD_REVIEW_SEND_FEEDBACK_DESC.to_string(),
                kind: BuildReviewOptionKind::SendAsPlanFeedback,
            },
            BuildReviewOption {
                label: txt::LX_BUILD_REVIEW_STAY,
                preview: txt::LX_BUILD_REVIEW_STAY_KEEP_DRAFT_DESC.to_string(),
                kind: BuildReviewOptionKind::StayInPlan,
            },
        ];
        Self {
            request: Some(req),
            header_meta,
            context_lines,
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
            header_meta: String::new(),
            context_lines: Vec::new(),
            options,
            window: PanelWindow::new(0),
        }
    }

    pub fn active_option(&self) -> Option<&BuildReviewOption> {
        self.options.get(self.window.active)
    }
}
