//! Plan / Build 工作模式与独立实施审批的用户可见英文文案。

pub const LX_PLAN_COMMAND_DESC: &str = "Switch to read-only Plan mode (optional task)";
pub const LX_BUILD_COMMAND_DESC: &str = "Review pending plan and approve switching to Build mode";
pub const LX_PLAN_ARG_HINT: &str = "[task]";
pub const LX_BUILD_ARG_HINT: &str = "[enter to review]";

pub const LX_WORK_MODE_ENTERED_PLAN: &str = "Switched to Plan mode (read-only)";
pub const LX_WORK_MODE_ALREADY_PLAN: &str = "Already in Plan mode";
pub const LX_WORK_MODE_ALREADY_BUILD: &str = "Already in Build mode";
pub const LX_WORK_MODE_RETURNED_BUILD_EMPTY: &str = "Returned to Build mode";
pub const LX_WORK_MODE_APPROVED_BUILD: &str = "Approved — switched to Build mode";
pub const LX_WORK_MODE_SWITCHED_BUILD_FROM_PLAN: &str =
    "Switched to Build mode — implementing Plan discussion";
pub const LX_WORK_MODE_COMPACT_APPROVED_BUILD: &str =
    "Compacted & approved — switched to Build mode";
pub const LX_WORK_MODE_COMPACT_SWITCHED_BUILD: &str = "Compacted & switched to Build mode";
pub const LX_WORK_MODE_COMPACT_FAILED_STAY_PLAN: &str = "Compaction failed — staying in Plan mode";
pub const LX_WORK_MODE_REVIEW_STALE: &str =
    "Build review is stale or documents changed; please request review again";
pub const LX_WORK_MODE_REVIEW_ALREADY_CONSUMED: &str = "Build approval already applied";

pub const LX_WORK_MODE_BUSY_MAIN: &str = "Cannot enter Plan mode while a turn is running";
pub const LX_WORK_MODE_BUSY_BUILD: &str = "Cannot start Build while a turn or compact is running";
pub const LX_WORK_MODE_BUSY_SHELL: &str = "Cannot enter Plan mode while a command is still running";
pub const LX_WORK_MODE_BUSY_SUBAGENT: &str =
    "Cannot enter Plan mode while writable subagents are running";
pub const LX_WORK_MODE_BUSY_EXTERNAL: &str =
    "Cannot enter Plan mode while external agents are active";
pub const LX_WORK_MODE_BUSY_QUEUE: &str =
    "Cannot enter Plan mode while queued or steered inputs are pending";
pub const LX_WORK_MODE_BUSY_COMPACT: &str = "Cannot enter Plan mode while compaction is running";
pub const LX_WORK_MODE_SUBAGENT_FOLLOWUP_DISABLED: &str =
    "Subagent follow-ups are disabled in Plan mode.";

pub const LX_BUILD_REVIEW_HEADER: &str = "Build Approval";
pub const LX_BUILD_REVIEW_PLAN_CONTEXT_HEADER: &str = "Switch to Build";
pub const LX_BUILD_REVIEW_EMPTY_HEADER: &str = "Exit Empty Plan";
pub const LX_BUILD_REVIEW_NEEDS_REVIEW_HEADER: &str = "Plan needs review";
pub const LX_BUILD_REVIEW_NEEDS_REVIEW_NOTE: &str =
    "The plan documents changed. Submit them for review again.";
pub const LX_BUILD_REVIEW_DOC_SCOPE_NOTE: &str = "Approval covers these documents and your note.";
pub const LX_BUILD_REVIEW_DRAFT_NOTICE: &str = "Your draft will be sent with the plan.";
pub const LX_BUILD_REVIEW_DRAFT_SHORT: &str = "Includes draft";
pub const LX_BUILD_REVIEW_FOOTER: &str = "↑↓ select · ↵ confirm · Esc close";
pub const LX_BUILD_REVIEW_APPROVE: &str = "Approve and build";
pub const LX_BUILD_REVIEW_APPROVE_DESC: &str =
    "Keep current context and implement the reviewed plan";
pub const LX_BUILD_REVIEW_DIRECT_BUILD: &str = "Build with current context";
pub const LX_BUILD_REVIEW_DIRECT_BUILD_DESC: &str =
    "Keep Plan Q&A context and start implementing in Build mode";
pub const LX_BUILD_REVIEW_COMPACT_PREFIX: &str = "Compact context";
pub const LX_BUILD_REVIEW_COMPACT_SUFFIX: &str = "and build";
pub const LX_BUILD_REVIEW_COMPACT_DESC: &str =
    "Summarize plan conversation, then implement the reviewed plan";
pub const LX_BUILD_REVIEW_DIRECT_COMPACT_DESC: &str =
    "Summarize Plan Q&A context, then switch to Build and implement";
pub const LX_BUILD_REVIEW_STAY: &str = "Stay in plan";
pub const LX_BUILD_REVIEW_STAY_DESC: &str =
    "Close panel and keep planning; send a message to continue";
pub const LX_BUILD_REVIEW_EMPTY_RETURN: &str = "Switch to Build only";
pub const LX_BUILD_REVIEW_EMPTY_RETURN_DESC: &str = "Keeps your draft. No message will be sent.";
pub const LX_BUILD_REVIEW_CTX_PLAN: &str = "plan";
pub const LX_BUILD_REVIEW_CTX_DOCS: &str = "docs";
pub const LX_BUILD_REVIEW_CTX_SUMMARY: &str = "summary";
pub const LX_BUILD_REVIEW_CTX_DRAFT: &str = "draft";
pub const LX_BUILD_REVIEW_UNSUBMITTED_DOCS_NOTE: &str =
    "unsubmitted bound docs will be referenced in Build";
/// Plan 批准切 Build 的系统卡片标题（渲染为 `◆ Build approved · ...`）。
pub const LX_BUILD_APPROVED_NOTICE_TITLE: &str = "Build approved";
/// 无附言实施轮在历史正文与置顶栏展示的英文默认动作短句（仅用于展示/复制/置顶，不写入模型 wire）。
pub const LX_BUILD_DEFAULT_IMPLEMENT_NOTE: &str = "Implement the plan.";
