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
pub const LX_WORK_MODE_COMPACT_APPROVED_BUILD: &str =
    "Compacted & approved — switched to Build mode";
pub const LX_WORK_MODE_COMPACT_FAILED_STAY_PLAN: &str = "Compaction failed — staying in Plan mode";
pub const LX_WORK_MODE_REVIEW_REJECTED: &str = "Staying in Plan mode — describe requested changes";
pub const LX_WORK_MODE_FOLLOW_UP_PROMPT: &str =
    "Staying in Plan mode — type your follow-up question";
pub const LX_WORK_MODE_REVISE_DOCS_PROMPT: &str =
    "Staying in Plan mode — describe changes to the plan docs";
pub const LX_WORK_MODE_REVIEW_STALE: &str =
    "Build review is stale or documents changed; please request review again";
pub const LX_WORK_MODE_REVIEW_ALREADY_CONSUMED: &str = "Build approval already applied";
pub const LX_WORK_MODE_REVIEW_MISSING_DOCS: &str =
    "Bound plan documents have not been submitted for review yet";

pub const LX_WORK_MODE_BUSY_MAIN: &str = "Cannot enter Plan mode while a turn is running";
pub const LX_WORK_MODE_BUSY_SHELL: &str = "Cannot enter Plan mode while a command is still running";
pub const LX_WORK_MODE_BUSY_SUBAGENT: &str =
    "Cannot enter Plan mode while writable subagents are running";
pub const LX_WORK_MODE_BUSY_EXTERNAL: &str =
    "Cannot enter Plan mode while external agents are active";
pub const LX_WORK_MODE_BUSY_QUEUE: &str =
    "Cannot enter Plan mode while queued or steered inputs are pending";
pub const LX_WORK_MODE_BUSY_COMPACT: &str = "Cannot enter Plan mode while compaction is running";

pub const LX_BUILD_REVIEW_HEADER: &str = "Build Approval";
pub const LX_BUILD_REVIEW_EMPTY_HEADER: &str = "Exit Empty Plan";
pub const LX_BUILD_REVIEW_APPROVE: &str = "Approve and build";
pub const LX_BUILD_REVIEW_APPROVE_DESC: &str =
    "Keep current context and implement the reviewed plan";
pub const LX_BUILD_REVIEW_APPROVE_WITH_MSG: &str = "Approve and build with message";
pub const LX_BUILD_REVIEW_APPROVE_WITH_MSG_DESC: &str =
    "Keep current context and implement with your message";
pub const LX_BUILD_REVIEW_COMPACT_PREFIX: &str = "Compact context";
pub const LX_BUILD_REVIEW_COMPACT_SUFFIX: &str = "and build";
pub const LX_BUILD_REVIEW_COMPACT_WITH_MSG_SUFFIX: &str = "and build with message";
pub const LX_BUILD_REVIEW_COMPACT_DESC: &str =
    "Summarize plan conversation, then implement the reviewed plan";
pub const LX_BUILD_REVIEW_COMPACT_WITH_MSG_DESC: &str =
    "Summarize plan conversation, then implement with your message";
pub const LX_BUILD_REVIEW_ASK_FOLLOW_UP: &str = "Ask follow-up in plan";
pub const LX_BUILD_REVIEW_ASK_FOLLOW_UP_DESC: &str =
    "Keep pending plan and ask a follow-up question";
pub const LX_BUILD_REVIEW_ASK_FOLLOW_UP_WITH_MSG: &str = "Ask follow-up with message";
pub const LX_BUILD_REVIEW_ASK_FOLLOW_UP_WITH_MSG_DESC: &str =
    "Send as a Plan Q&A turn and re-open approval afterward";
pub const LX_BUILD_REVIEW_REVISE_DOCS: &str = "Revise plan docs";
pub const LX_BUILD_REVIEW_REVISE_DOCS_DESC: &str =
    "Stay in Plan mode to update bound .md plan documents";
pub const LX_BUILD_REVIEW_REVISE_DOCS_WITH_MSG: &str = "Revise plan docs with message";
pub const LX_BUILD_REVIEW_REVISE_DOCS_WITH_MSG_DESC: &str =
    "Keep Plan mode, update bound .md docs, and re-submit approval";
pub const LX_BUILD_REVIEW_CHANGES: &str = "Request changes";
pub const LX_BUILD_REVIEW_CHANGES_DESC: &str = "Stay in Plan mode and provide revision feedback";
pub const LX_BUILD_REVIEW_SEND_FEEDBACK: &str = "Send as plan feedback";
pub const LX_BUILD_REVIEW_SEND_FEEDBACK_DESC: &str =
    "Keep Plan mode and revise plan with your message";
pub const LX_BUILD_REVIEW_STAY: &str = "Stay in plan";
pub const LX_BUILD_REVIEW_STAY_DESC: &str = "Close review panel and remain in Plan mode";
pub const LX_BUILD_REVIEW_STAY_KEEP_DRAFT_DESC: &str = "Close panel and keep your draft";
pub const LX_BUILD_REVIEW_EMPTY_RETURN: &str = "Return to build without starting work";
pub const LX_BUILD_REVIEW_EMPTY_RETURN_DESC: &str =
    "Switch back to Build mode without sending a new turn";
pub const LX_BUILD_REVIEW_CTX_PLAN: &str = "plan";
pub const LX_BUILD_REVIEW_CTX_DOCS: &str = "docs";
pub const LX_BUILD_REVIEW_CTX_SUMMARY: &str = "summary";
/// Plan 批准切 Build 的系统卡片标题（渲染为 `◆ Build approved · ...`）。
pub const LX_BUILD_APPROVED_NOTICE_TITLE: &str = "Build approved";
