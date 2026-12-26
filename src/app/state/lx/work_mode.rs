//! Plan / Build 独立实施审批面板状态（纯数据，无 IO）。

use crate::chat::work_mode::{BuildReviewRequest, ReviewBody};

use super::slash::PanelWindow;

/// 上下文占用达到或超过该百分比时，审批面板将「压缩上下文并按计划执行」动态置顶为第 1 项。
pub const BUILD_REVIEW_COMPACT_RECOMMEND_PERCENT: u8 = 40;

/// 审批面板中的单条可执行动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildReviewOptionKind {
    ApproveAndBuild,
    /// 先执行 `/compact` 压缩当前 Plan 上下文，成功后自动批准切 Build 并按计划执行。
    CompactAndBuild,
    /// 多轮 Plan Q&A（无正式 `request_build` 提案）：保持当前上下文直接切 Build 并实施。
    BuildFromPlanContext,
    /// 多轮 Plan Q&A（无正式提案）：先 `/compact` 压缩上下文，完成后自动切 Build 并实施。
    CompactAndBuildFromPlanContext,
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

/// 压缩完成后自动继续执行 Build 切换与实施的来源类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingBuildSource {
    /// 来自正式 `request_build` 待审提案：压缩完成后走 Fail-Closed DB 批准并派发。
    Reviewed {
        request_id: String,
        content_version: String,
        /// 最终 `approve_build_review` 的幂等操作 ID。
        approval_operation_id: String,
        review_title: String,
        review_body: ReviewBody,
    },
    /// 来自 Plan 多轮 Q&A / 未提交绑定文档：压缩完成后直接切 Build 并派发执行指令。
    DirectPlanContext { bound_docs: Vec<String> },
}

/// `CompactAndBuild` 事务化延续状态：记录等待某次 `/compact` 完成的待切 Build 上下文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingBuildAfterCompact {
    /// 关联的 `/compact` 操作 ID（用于在 `CompactFinished` 时精确匹配）。
    pub compact_operation_id: String,
    pub session_id: String,
    pub epoch: u64,
    pub source: PendingBuildSource,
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

fn compact_option_label(used_percent: Option<u8>) -> String {
    use crate::ui::text::work_mode as txt;
    match used_percent {
        Some(pct) => format!(
            "{} ({pct}% used) {}",
            txt::LX_BUILD_REVIEW_COMPACT_PREFIX,
            txt::LX_BUILD_REVIEW_COMPACT_SUFFIX
        ),
        None => format!(
            "{} {}",
            txt::LX_BUILD_REVIEW_COMPACT_PREFIX,
            txt::LX_BUILD_REVIEW_COMPACT_SUFFIX
        ),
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
            label: compact_option_label(used_percent),
            preview: txt::LX_BUILD_REVIEW_COMPACT_DESC.to_string(),
            kind: BuildReviewOptionKind::CompactAndBuild,
        };
        let prefer_compact =
            used_percent.is_some_and(|p| p >= BUILD_REVIEW_COMPACT_RECOMMEND_PERCENT);
        let mut options = Vec::with_capacity(4);
        if prefer_compact {
            options.push(compact);
            options.push(approve);
        } else {
            options.push(approve);
            options.push(compact);
        }
        options.push(BuildReviewOption {
            label: txt::LX_BUILD_REVIEW_EMPTY_RETURN.to_string(),
            preview: txt::LX_BUILD_REVIEW_EMPTY_RETURN_DESC.to_string(),
            kind: BuildReviewOptionKind::ReturnToBuildEmpty,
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

    /// 为多轮 Plan Q&A（无正式 `request_build` 提案，或含未提交绑定文档）构造 4 项 Build 切换面板。
    pub fn for_plan_context_with_usage(bound_docs: &[String], used_percent: Option<u8>) -> Self {
        use crate::ui::text::work_mode as txt;
        let mut context_lines = Vec::new();
        let header_meta = if !bound_docs.is_empty() {
            context_lines.push((txt::LX_BUILD_REVIEW_CTX_DOCS, bound_docs.join(", ")));
            context_lines.push((
                txt::LX_BUILD_REVIEW_CTX_SUMMARY,
                txt::LX_BUILD_REVIEW_UNSUBMITTED_DOCS_NOTE.to_string(),
            ));
            let unit = if bound_docs.len() == 1 { "doc" } else { "docs" };
            format!("{} {unit} · unsubmitted", bound_docs.len())
        } else if let Some(pct) = used_percent {
            format!("context {pct}%")
        } else {
            String::new()
        };
        let build_now = BuildReviewOption {
            label: txt::LX_BUILD_REVIEW_DIRECT_BUILD.to_string(),
            preview: txt::LX_BUILD_REVIEW_DIRECT_BUILD_DESC.to_string(),
            kind: BuildReviewOptionKind::BuildFromPlanContext,
        };
        let compact = BuildReviewOption {
            label: compact_option_label(used_percent),
            preview: txt::LX_BUILD_REVIEW_DIRECT_COMPACT_DESC.to_string(),
            kind: BuildReviewOptionKind::CompactAndBuildFromPlanContext,
        };
        let prefer_compact =
            used_percent.is_some_and(|p| p >= BUILD_REVIEW_COMPACT_RECOMMEND_PERCENT);
        let mut options = Vec::with_capacity(4);
        if prefer_compact {
            options.push(compact);
            options.push(build_now);
        } else {
            options.push(build_now);
            options.push(compact);
        }
        options.push(BuildReviewOption {
            label: txt::LX_BUILD_REVIEW_EMPTY_RETURN.to_string(),
            preview: txt::LX_BUILD_REVIEW_EMPTY_RETURN_DESC.to_string(),
            kind: BuildReviewOptionKind::ReturnToBuildEmpty,
        });
        options.push(BuildReviewOption {
            label: txt::LX_BUILD_REVIEW_STAY.to_string(),
            preview: txt::LX_BUILD_REVIEW_STAY_DESC.to_string(),
            kind: BuildReviewOptionKind::StayInPlan,
        });
        Self {
            request: None,
            header_meta,
            context_lines,
            options,
            window: PanelWindow::new(0),
        }
    }

    /// 面板是否属于「真正空 Plan」的精简 2 项模式。
    pub fn is_empty_plan(&self) -> bool {
        self.request.is_none()
            && !self.options.iter().any(|opt| {
                matches!(
                    opt.kind,
                    BuildReviewOptionKind::BuildFromPlanContext
                        | BuildReviewOptionKind::CompactAndBuildFromPlanContext
                )
            })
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
