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
    /// 带草稿变体时冻结的用户补充指令（失败时仅在编辑器未被后续改写时还原）。
    pub custom_message: Option<String>,
    /// 消费草稿清空输入框后的编辑器修订号基准（用于区分“用户未动编辑器”与“用户新写后主动清空”）。
    pub post_consume_revision: Option<u64>,
}

impl PendingBuildAfterCompact {
    /// 仅当窗格仍绑定原会话、输入框为空且编辑器修订号与消费草稿后的基准一致时还原旧附言；
    /// 压缩期间用户新输入的草稿或主动清空后的状态绝不被旧附言覆盖。
    pub fn restore_draft_if_unchanged(&self, lx: &mut crate::app::state::Lx) {
        let Some(draft) = self
            .custom_message
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        else {
            return;
        };
        if lx.chat.session_id.as_deref() == Some(self.session_id.as_str())
            && lx.input.trim().is_empty()
            && self
                .post_consume_revision
                .is_none_or(|rev| lx.revision() == rev)
        {
            lx.import_full_text(draft);
        }
    }
}

/// 审批面板的显式类型标识（取代靠 `request.is_none()` 与选项反推空 Plan 的旧推断）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildReviewPanelKind {
    /// 存在正式 `request_build` 待审提案。
    FormalReview,
    /// 纯讨论或仅绑定未提审文档的 Plan 上下文执行面板。
    PlanContext,
    /// 无消息且无绑定的空白 Plan 退出确认面板。
    EmptyPlan,
    /// 已提审文档变更/失效后必须重新提审的受限面板（仅允许 Stay 或 Switch to Build only）。
    NeedsReview,
}

/// 独立实施审批面板状态（`/build` 与 `request_build` 共享同一入口）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildReviewPanel {
    /// 显式面板类型（正式审批 / 讨论上下文 / 空白 Plan / 需重审）。
    pub kind: BuildReviewPanelKind,
    /// 关联的待审提案；非正式审批面板为 `None`。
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
                context.push((
                    txt::LX_BUILD_REVIEW_CTX_SUMMARY,
                    txt::LX_BUILD_REVIEW_DOC_SCOPE_NOTE.to_string(),
                ));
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

    fn stay_option() -> BuildReviewOption {
        use crate::ui::text::work_mode as txt;
        BuildReviewOption {
            label: txt::LX_BUILD_REVIEW_STAY.to_string(),
            preview: txt::LX_BUILD_REVIEW_STAY_DESC.to_string(),
            kind: BuildReviewOptionKind::StayInPlan,
        }
    }

    fn push_stay_and_window(options: &mut Vec<BuildReviewOption>) -> PanelWindow {
        let stay_index = options.len();
        options.push(Self::stay_option());
        PanelWindow::new(stay_index)
    }

    /// 为待审提案构造审批面板（无上下文读数时默认 `Approve and build` 排第 1，默认高亮 `Stay in plan`）。
    pub fn for_review(req: BuildReviewRequest) -> Self {
        Self::for_review_with_usage(req, None)
    }

    /// 为待审提案构造审批面板，按上下文占用 `>= 40%` 动态将压缩执行项置顶，默认选中 `Stay in plan`。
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
        let window = Self::push_stay_and_window(&mut options);
        Self {
            kind: BuildReviewPanelKind::FormalReview,
            request: Some(req),
            header_meta,
            context_lines,
            options,
            window,
        }
    }

    /// 为多轮 Plan Q&A（无正式 `request_build` 提案，或含未提交绑定文档）构造 4 项 Build 切换面板，默认选中 `Stay in plan`。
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
        let window = Self::push_stay_and_window(&mut options);
        Self {
            kind: BuildReviewPanelKind::PlanContext,
            request: None,
            header_meta,
            context_lines,
            options,
            window,
        }
    }

    /// 面板是否属于「真正空 Plan」的精简 2 项模式。
    pub fn is_empty_plan(&self) -> bool {
        self.kind == BuildReviewPanelKind::EmptyPlan
    }

    /// 面板是否属于「已提审文档失效、必须重审」的受限模式。
    pub fn is_needs_review(&self) -> bool {
        self.kind == BuildReviewPanelKind::NeedsReview
    }

    /// 为空白 Plan（无提案且无绑定文档）构造两项退出确认面板，默认选中 `Stay in plan`。
    pub fn for_empty_plan() -> Self {
        let mut options = vec![BuildReviewOption {
            label: crate::ui::text::work_mode::LX_BUILD_REVIEW_EMPTY_RETURN.to_string(),
            preview: crate::ui::text::work_mode::LX_BUILD_REVIEW_EMPTY_RETURN_DESC.to_string(),
            kind: BuildReviewOptionKind::ReturnToBuildEmpty,
        }];
        let window = Self::push_stay_and_window(&mut options);
        Self {
            kind: BuildReviewPanelKind::EmptyPlan,
            request: None,
            header_meta: String::new(),
            context_lines: Vec::new(),
            options,
            window,
        }
    }

    /// 为“已提审文档变更/失效，必须重新提审”状态构造受限面板（仅允许 Stay 或只切换，不允许按讨论一键实施）。
    pub fn for_needs_review(bound_docs: &[String]) -> Self {
        use crate::ui::text::work_mode as txt;
        let mut context_lines = Vec::new();
        let header_meta = if !bound_docs.is_empty() {
            context_lines.push((txt::LX_BUILD_REVIEW_CTX_DOCS, bound_docs.join(", ")));
            let unit = if bound_docs.len() == 1 { "doc" } else { "docs" };
            format!("{} {unit} · review required", bound_docs.len())
        } else {
            "review required".to_string()
        };
        context_lines.push((
            txt::LX_BUILD_REVIEW_CTX_SUMMARY,
            txt::LX_BUILD_REVIEW_NEEDS_REVIEW_NOTE.to_string(),
        ));
        let mut options = vec![BuildReviewOption {
            label: txt::LX_BUILD_REVIEW_EMPTY_RETURN.to_string(),
            preview: txt::LX_BUILD_REVIEW_EMPTY_RETURN_DESC.to_string(),
            kind: BuildReviewOptionKind::ReturnToBuildEmpty,
        }];
        let window = Self::push_stay_and_window(&mut options);
        Self {
            kind: BuildReviewPanelKind::NeedsReview,
            request: None,
            header_meta,
            context_lines,
            options,
            window,
        }
    }

    /// 返回 `StayInPlan` 选项下标（所有构造路径均保证存在）。
    pub fn stay_index(&self) -> usize {
        self.options
            .iter()
            .position(|opt| opt.kind == BuildReviewOptionKind::StayInPlan)
            .unwrap_or_else(|| self.options.len().saturating_sub(1))
    }

    /// 将键盘选择重置回 `StayInPlan` 并恢复跟随视口（例如草稿被编辑后撤销之前的执行选择）。
    pub fn reset_to_stay(&mut self) -> bool {
        let stay = self.stay_index();
        if self.window.active == stay && self.window.viewport.is_none() {
            return false;
        }
        self.window = PanelWindow::new(stay);
        true
    }

    /// 滚轮真正移动后撤销执行选择并回到 `StayInPlan`，但保留用户当前的滚动视口继续浏览。
    pub fn reset_active_to_stay_keeping_viewport(&mut self) {
        let stay = self.stay_index();
        if self.window.active != stay {
            self.window.active = stay;
            self.window.anchor = stay;
        }
    }

    pub fn active_option(&self) -> Option<&BuildReviewOption> {
        self.options.get(self.window.active)
    }
}
