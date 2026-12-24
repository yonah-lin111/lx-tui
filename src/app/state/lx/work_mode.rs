//! Plan / Build 独立实施审批面板状态（纯数据，无 IO）。

use crate::chat::work_mode::{BuildReviewRequest, ReviewBody};

use super::slash::PanelWindow;

/// 上下文占用达到或超过该百分比时，审批面板将「压缩上下文并按计划执行」动态置顶为第 1 项。
pub const BUILD_REVIEW_COMPACT_RECOMMEND_PERCENT: u8 = 40;

/// 无草稿态在 Build Approval 面板点击“追问”或“修订文档”时记录的意图，供下次带草稿回车时默认高亮对应选项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanReviewDraftIntent {
    AskFollowUp,
    ReviseDocs,
}

/// 审批面板中的单条可执行动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildReviewOptionKind {
    ApproveAndBuild,
    /// 待审态用户关闭面板后手动发消息被拦截：批准切 Build 并带着输入正文发出。
    ApproveAndBuildWithDraft,
    /// 先执行 `/compact` 压缩当前 Plan 上下文，成功后自动批准切 Build 并按计划执行。
    CompactAndBuild,
    /// 待审态带草稿拦截变体：先 `/compact`，成功后自动批准切 Build 并携带冻结草稿发起实施轮。
    CompactAndBuildWithDraft,
    /// 留在 Plan 模式继续追问（保留待审提案与绑定文档；带草稿时发出追问并在回答结束后自动重弹审批面板，支持多次选择）。
    AskFollowUpInPlan,
    /// 留在 Plan 模式修订绑定 `.md` 文档（保留 `plan_bound_docs`；带草稿时作废旧版本并要求更新文档后重新 `request_build`）。
    RevisePlanDocs,
    RequestChanges,
    /// 待审态用户关闭面板后手动发消息被拦截：保持 Plan、作废旧提案并把输入作为修订意见发出。
    SendAsPlanFeedback,
    StayInPlan,
    ReturnToBuildEmpty,
}

/// 审批面板中的单条选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildReviewOption {
    pub label: String,
    pub preview: String,
    pub kind: BuildReviewOptionKind,
}

/// `CompactAndBuild` 事务化延续状态：记录等待某次 `/compact` 完成的待审 Build 审批上下文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingBuildAfterCompact {
    /// 关联的 `/compact` 操作 ID（用于在 `CompactFinished` 时精确匹配）。
    pub compact_operation_id: String,
    pub session_id: String,
    pub request_id: String,
    pub epoch: u64,
    pub content_version: String,
    /// 最终 `approve_build_review` 的幂等操作 ID。
    pub approval_operation_id: String,
    pub review_title: String,
    pub review_body: ReviewBody,
    /// 带草稿变体时冻结的用户补充指令（失败时若输入框为空自动还原）。
    pub custom_message: Option<String>,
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

fn compact_option_label(used_percent: Option<u8>, with_draft: bool) -> String {
    use crate::ui::text::work_mode as txt;
    let suffix = if with_draft {
        txt::LX_BUILD_REVIEW_COMPACT_WITH_MSG_SUFFIX
    } else {
        txt::LX_BUILD_REVIEW_COMPACT_SUFFIX
    };
    match used_percent {
        Some(pct) => format!(
            "{} ({pct}% used) {suffix}",
            txt::LX_BUILD_REVIEW_COMPACT_PREFIX
        ),
        None => format!("{} {suffix}", txt::LX_BUILD_REVIEW_COMPACT_PREFIX),
    }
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

    /// 为待审提案构造审批面板（无上下文读数时默认 `Approve and build` 排第 1）。
    pub fn for_review(req: BuildReviewRequest) -> Self {
        Self::for_review_with_usage(req, None)
    }

    /// 为待审提案构造审批面板，按上下文占用 `>= 40%` 动态将压缩执行项置顶。
    pub fn for_review_with_usage(req: BuildReviewRequest, used_percent: Option<u8>) -> Self {
        use crate::ui::text::work_mode as txt;
        let (header_meta, context_lines) = Self::review_header_and_context(&req);
        let approve = BuildReviewOption {
            label: txt::LX_BUILD_REVIEW_APPROVE.to_string(),
            preview: txt::LX_BUILD_REVIEW_APPROVE_DESC.to_string(),
            kind: BuildReviewOptionKind::ApproveAndBuild,
        };
        let compact = BuildReviewOption {
            label: compact_option_label(used_percent, false),
            preview: txt::LX_BUILD_REVIEW_COMPACT_DESC.to_string(),
            kind: BuildReviewOptionKind::CompactAndBuild,
        };
        let prefer_compact =
            used_percent.is_some_and(|p| p >= BUILD_REVIEW_COMPACT_RECOMMEND_PERCENT);
        let mut options = Vec::with_capacity(5);
        if prefer_compact {
            options.push(compact);
            options.push(approve);
        } else {
            options.push(approve);
            options.push(compact);
        }
        options.push(BuildReviewOption {
            label: txt::LX_BUILD_REVIEW_ASK_FOLLOW_UP.to_string(),
            preview: txt::LX_BUILD_REVIEW_ASK_FOLLOW_UP_DESC.to_string(),
            kind: BuildReviewOptionKind::AskFollowUpInPlan,
        });
        options.push(BuildReviewOption {
            label: txt::LX_BUILD_REVIEW_REVISE_DOCS.to_string(),
            preview: txt::LX_BUILD_REVIEW_REVISE_DOCS_DESC.to_string(),
            kind: BuildReviewOptionKind::RevisePlanDocs,
        });
        options.push(BuildReviewOption {
            label: txt::LX_BUILD_REVIEW_STAY.to_string(),
            preview: txt::LX_BUILD_REVIEW_STAY_DESC.to_string(),
            kind: BuildReviewOptionKind::StayInPlan,
        });
        Self {
            request: Some(req),
            header_meta,
            context_lines,
            options,
            window: PanelWindow::new(0),
        }
    }

    /// 待审态用户关闭面板后手动发消息时的拦截面板（无上下文读数时默认直接批准排第 1）。
    pub fn for_review_with_draft(req: BuildReviewRequest) -> Self {
        Self::for_review_with_draft_and_usage(req, None)
    }

    /// 待审态带草稿拦截面板，按上下文占用 `>= 40%` 动态将压缩执行项置顶。
    pub fn for_review_with_draft_and_usage(
        req: BuildReviewRequest,
        used_percent: Option<u8>,
    ) -> Self {
        Self::for_review_with_draft_and_intent(req, used_percent, None)
    }

    /// 待审态带草稿拦截面板：支持按上次无草稿态选择的意图自动高亮「追问」或「修订文档」。
    pub fn for_review_with_draft_and_intent(
        req: BuildReviewRequest,
        used_percent: Option<u8>,
        intent: Option<PlanReviewDraftIntent>,
    ) -> Self {
        use crate::ui::text::work_mode as txt;
        let (header_meta, context_lines) = Self::review_header_and_context(&req);
        let approve = BuildReviewOption {
            label: txt::LX_BUILD_REVIEW_APPROVE_WITH_MSG.to_string(),
            preview: txt::LX_BUILD_REVIEW_APPROVE_WITH_MSG_DESC.to_string(),
            kind: BuildReviewOptionKind::ApproveAndBuildWithDraft,
        };
        let compact = BuildReviewOption {
            label: compact_option_label(used_percent, true),
            preview: txt::LX_BUILD_REVIEW_COMPACT_WITH_MSG_DESC.to_string(),
            kind: BuildReviewOptionKind::CompactAndBuildWithDraft,
        };
        let prefer_compact =
            used_percent.is_some_and(|p| p >= BUILD_REVIEW_COMPACT_RECOMMEND_PERCENT);
        let mut options = Vec::with_capacity(5);
        if prefer_compact {
            options.push(compact);
            options.push(approve);
        } else {
            options.push(approve);
            options.push(compact);
        }
        options.push(BuildReviewOption {
            label: txt::LX_BUILD_REVIEW_ASK_FOLLOW_UP_WITH_MSG.to_string(),
            preview: txt::LX_BUILD_REVIEW_ASK_FOLLOW_UP_WITH_MSG_DESC.to_string(),
            kind: BuildReviewOptionKind::AskFollowUpInPlan,
        });
        options.push(BuildReviewOption {
            label: txt::LX_BUILD_REVIEW_REVISE_DOCS_WITH_MSG.to_string(),
            preview: txt::LX_BUILD_REVIEW_REVISE_DOCS_WITH_MSG_DESC.to_string(),
            kind: BuildReviewOptionKind::RevisePlanDocs,
        });
        options.push(BuildReviewOption {
            label: txt::LX_BUILD_REVIEW_STAY.to_string(),
            preview: txt::LX_BUILD_REVIEW_STAY_KEEP_DRAFT_DESC.to_string(),
            kind: BuildReviewOptionKind::StayInPlan,
        });
        let target_kind = match intent {
            Some(PlanReviewDraftIntent::AskFollowUp) => {
                Some(BuildReviewOptionKind::AskFollowUpInPlan)
            }
            Some(PlanReviewDraftIntent::ReviseDocs) => Some(BuildReviewOptionKind::RevisePlanDocs),
            None => None,
        };
        let initial_active = target_kind
            .and_then(|kind| options.iter().position(|opt| opt.kind == kind))
            .unwrap_or(0);
        Self {
            request: Some(req),
            header_meta,
            context_lines,
            options,
            window: PanelWindow::new(initial_active),
        }
    }

    /// 为空白 Plan（无提案且无绑定文档）构造两项退出确认面板。
    pub fn for_empty_plan() -> Self {
        let options = vec![
            BuildReviewOption {
                label: crate::ui::text::work_mode::LX_BUILD_REVIEW_EMPTY_RETURN.to_string(),
                preview: crate::ui::text::work_mode::LX_BUILD_REVIEW_EMPTY_RETURN_DESC.to_string(),
                kind: BuildReviewOptionKind::ReturnToBuildEmpty,
            },
            BuildReviewOption {
                label: crate::ui::text::work_mode::LX_BUILD_REVIEW_STAY.to_string(),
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
