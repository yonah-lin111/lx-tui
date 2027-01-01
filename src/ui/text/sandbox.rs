//! 沙箱与权限面板用户可见英文文案。

/// 权限切换提示条目标题（独立时间线条目）。
pub const LX_PERMISSION_SWITCH_NOTICE_TITLE: &str = "Permission switched";

/// 权限切换提示条目标题：统一返回基础标题，不拼接计数。
pub fn permission_switch_notice_title(_count: usize) -> String {
    LX_PERMISSION_SWITCH_NOTICE_TITLE.to_string()
}

/// 权限切换提示条目的目标行：`mode: Workspace Write · 16:59`。
pub fn permission_switch_notice_head(mode_label: &str, time: &str) -> String {
    format!("mode: {mode_label} · {time}")
}

/// `/cd` 命令描述、参数占位提示与反馈文案。
pub const LX_CD_COMMAND_DESC: &str = "Change the session working directory";
pub const LX_CD_ARG_HINT: &str = "[path]";
pub const LX_CD_STANDALONE_FAILED: &str = "Run /cd on its own line";
pub const LX_CD_BUSY: &str = "Cannot change directory while a response is running";
pub const LX_CD_EMPTY_AT_STARTUP: &str = "Already in startup directory; enter a path to switch";
/// `/cd` 二级目录选择面板标题、页脚、分组名、标签与空态/手敲提示文案。
pub const LX_CD_PANEL_TITLE: &str = "/cd";
pub const LX_CD_PANEL_FOOTER: &str = "[select ↑↓] [switch ↵] [close esc]";
pub const LX_CD_TAG_PROJECT: &str = "Project";
pub const LX_CD_GROUP_PROJECT: &str = "Project";
pub const LX_CD_GROUP_WORKTREES: &str = "Worktrees";
pub const LX_CD_GROUP_EXTERNAL: &str = "External";
pub const LX_CD_GROUP_PROJECT_SHORT: &str = "Proj";
pub const LX_CD_GROUP_WORKTREES_SHORT: &str = "Tree";
pub const LX_CD_GROUP_EXTERNAL_SHORT: &str = "Ext";
pub const LX_CD_TAG_START: &str = "Start";
pub const LX_CD_TAG_START_SHORT: &str = "S";
pub const LX_CD_TAG_AGENT: &str = "Agent";
pub const LX_CD_TAG_AGENT_SHORT: &str = "A";
pub const LX_CD_PANEL_CUSTOM_HINT: &str = "No match · press Enter to use the typed path";
pub const LX_CD_PANEL_EMPTY: &str = "No directories available";
pub const LX_CD_EMPTY_MESSAGES: &str = "Send a message before using /cd.";

/// 统一上下文更新卡片（`Context update`）标题、字段标签与可点击 `Prompt` 入口文案。
pub const CONTEXT_UPDATE_TITLE: &str = "Context update";
pub const CONTEXT_UPDATE_DIR_USER: &str = "Directory · User";
pub const CONTEXT_UPDATE_DIR_AGENT: &str = "Directory · Agent";
pub const CONTEXT_UPDATE_MODEL: &str = "Model";
pub const CONTEXT_UPDATE_REASONING: &str = "Reasoning";
pub const CONTEXT_UPDATE_DEFAULT_REASONING: &str = "Default";
pub const CONTEXT_UPDATE_PROMPT_LABEL: &str = "Prompt";

/// `Context update` 末节点可点击首行文案：宽屏 `Prompt · N lines`（单行 `1 line`），窄屏退为 `Prompt`。
pub fn context_update_prompt_header(lines: usize, narrow: bool) -> String {
    if narrow {
        return CONTEXT_UPDATE_PROMPT_LABEL.to_string();
    }
    if lines == 1 {
        format!("{CONTEXT_UPDATE_PROMPT_LABEL} · 1 line")
    } else {
        format!("{CONTEXT_UPDATE_PROMPT_LABEL} · {lines} lines")
    }
}

/// `/permission` 命令描述。
pub const LX_PERMISSION_COMMAND_DESC: &str = "Switch the sandbox mode for this session";
/// `/permission` 命令面板标题。
pub const LX_PERMISSION_PANEL_TITLE: &str = "Permission";
/// `/permission` 候选模式说明。
pub const LX_PERMISSION_READ_ONLY_DESC: &str = "Model can read, shell cannot write";
pub const LX_PERMISSION_WORKSPACE_DESC: &str = "Only the workspace is writable (default)";
pub const LX_PERMISSION_FULL_DESC: &str = "No sandbox at all";

/// `/permission` 切档后的窗格内提示文案。
pub fn permission_switched_toast(mode_label: &str) -> String {
    format!("Permission: {mode_label} (applies to the next turn)")
}

/// 权限切换卡片展开首行的前后跃迁描述。
pub fn permission_switch_transition(from_label: &str, to_label: &str) -> String {
    format!("switched {from_label} -> {to_label}")
}

/// 沙箱审批命令面板：显式提权标题。
pub const LX_APPROVAL_ESCALATION: &str = "Sandbox escalation";
/// 沙箱审批命令面板：on-failure 重试标题。
pub const LX_APPROVAL_RETRY: &str = "Sandbox blocked command";
/// 沙箱审批命令面板：规则文件 `prompt` 标题。
pub const LX_APPROVAL_RULE: &str = "Sandbox rule requires approval";
/// 沙箱审批命令面板：外部工作目录切换标题与上下文标签。
pub const LX_APPROVAL_CHANGE_DIR: &str = "Directory switch approval";
pub const LX_APPROVAL_FROM_LABEL: &str = "From:";
pub const LX_APPROVAL_TO_LABEL: &str = "To:";
/// 沙箱审批命令面板：子 agent 来源角标与上下文标签。
pub const LX_APPROVAL_SUBAGENT_TAG: &str = "[Subagent]";
pub const LX_APPROVAL_SUBAGENT_LABEL: &str = "Subagent:";
/// 沙箱审批命令面板：上下文原因/命令/申请摘要标签与默认拒绝文案。
pub const LX_APPROVAL_BLOCKED_LABEL: &str = "Blocked:";
pub const LX_APPROVAL_REASON_LABEL: &str = "Reason:";
pub const LX_APPROVAL_DENIED_FALLBACK: &str = "sandbox denied";
pub const LX_APPROVAL_COMMAND_LABEL: &str = "Command:";
pub const LX_APPROVAL_REQUESTED_LABEL: &str = "Requested:";

/// 沙箱审批面板右上角来源与排队余量标签。
pub fn approval_right_title(is_subagent: bool, pending_after_front: usize) -> Option<String> {
    match (is_subagent, pending_after_front) {
        (false, 0) => None,
        (true, 0) => Some(LX_APPROVAL_SUBAGENT_TAG.to_string()),
        (false, count) => Some(format!("+{count} pending")),
        (true, count) => Some(format!("{LX_APPROVAL_SUBAGENT_TAG} +{count} pending")),
    }
}

/// 审批选项文案。
pub const LX_APPROVAL_OPT_ONCE: &str = "Approve once";
pub const LX_APPROVAL_OPT_APPROVE_MOVE: &str = "Approve & move";
pub const LX_APPROVAL_OPT_SESSION: &str = "Approve for session";
pub const LX_APPROVAL_OPT_ALWAYS_ALLOW: &str = "Always allow prefix";
pub const LX_APPROVAL_OPT_ALLOW_ALL: &str = "Allow all for this session";
pub const LX_APPROVAL_OPT_MEMORY_ONLY_PREVIEW: &str = "memory only";
pub const LX_APPROVAL_OPT_DENY: &str = "Deny";
pub const LX_APPROVAL_OPT_RETRY_ONCE: &str = "Retry once";
pub const LX_APPROVAL_OPT_RETRY_SESSION: &str = "Always retry this command";
pub const LX_APPROVAL_OPT_SESSION_PREVIEW: &str = "this session";
pub const LX_APPROVAL_OPT_KEEP_BLOCKED: &str = "Keep blocked";
/// 启用或关闭会话级内存全放行时的窗格内 Toast 提示与输入框顶边框状态后缀。
pub const LX_APPROVAL_ALLOW_ALL_TOAST: &str =
    "Auto-approving all requests for this session (in-memory)";
pub const LX_APPROVAL_ALLOW_ALL_DISABLED_TOAST: &str = "Auto-approve disabled for this session";
pub const LX_APPROVAL_ALLOW_ALL_BADGE: &str = "Auto-approve";

/// 审批命令面板底栏提示（按是否支持会话级与是否重试区分快捷键）。
pub const LX_APPROVAL_FOOTER_ESCALATION: &str = "↑↓ select · ↵ confirm · y/a/A/n · esc deny";
pub const LX_APPROVAL_FOOTER_ONCE: &str = "↑↓ select · ↵ confirm · y/A/n · esc deny";
pub const LX_APPROVAL_FOOTER_RETRY: &str = "↑↓ select · ↵ confirm · r/a/A/n · esc deny";

/// 目录切换提示条目标题（独立时间线条目）。
pub const LX_CWD_SWITCH_NOTICE_TITLE: &str = "Working directory";

/// 目录切换提示条目标题：统一返回基础标题，不拼接计数。
pub fn cwd_switch_notice_title(_count: usize) -> String {
    LX_CWD_SWITCH_NOTICE_TITLE.to_string()
}

/// 目录切换提示条目的目标行：`cwd: ~/projects/opencode-v2 · 14:25`。
pub fn cwd_switch_notice_head(path: &str, time: &str) -> String {
    format!("cwd: {path} · {time}")
}

/// 目录切换卡片展开首行的前后跃迁描述。
pub fn cwd_switch_transition(from_path: &str, to_path: &str) -> String {
    format!("switched {from_path} -> {to_path}")
}

/// `/cd` 切目录成功后的窗格内提示文案。
pub fn cwd_switched_toast(path: &str) -> String {
    format!("Working directory: {path}")
}

/// `/cd` 目标与当前目录相同时的窗格内提示文案。
pub fn cwd_already_in_toast(path: &str) -> String {
    format!("Already in {path}")
}

/// `/resume` 恢复会话时已保存目录失效并回退到启动目录的警告文案。
pub fn cwd_missing_reverted_toast(missing: &str, startup: &str) -> String {
    format!("Saved directory missing ({missing}); reverted to {startup}")
}

/// `/cd` 切换失败的错误文案。
pub fn cwd_switch_failed_toast(reason: &str) -> String {
    format!("Failed to change directory: {reason}")
}
