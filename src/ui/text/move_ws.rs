//! `/move`（别名 `/mv`）会话迁移命令、双 Tab 面板与系统卡片的用户可见英文文案。

/// 命令描述。
pub const LX_MOVE_COMMAND_DESC: &str = "Move current session to another workspace";

/// 二级面板标题与双 Tab 标签。
pub const LX_MOVE_PANEL_TITLE: &str = "Move";
pub const LX_MOVE_TAB_SWITCHED: &str = "Switched";
pub const LX_MOVE_TAB_WORKSPACES: &str = "Workspaces";

/// `Workspaces` Tab 分组标题（不可选）。
pub const LX_MOVE_SECTION_ACTIVE: &str = "Active";
pub const LX_MOVE_SECTION_HISTORY: &str = "History";

/// 候选项标签与状态占位文案。
pub const LX_MOVE_CURRENT_SUFFIX: &str = "(current)";
pub const LX_MOVE_LOADING: &str = "Loading workspaces…";
pub const LX_MOVE_EMPTY_SWITCHED: &str = "No switched workspaces in this session";
pub const LX_MOVE_EMPTY_WORKSPACES: &str = "No local workspaces available";
pub const LX_MOVE_NO_MATCHES: &str = "No matching workspaces";

/// 底栏快捷键提示。
pub const LX_MOVE_PANEL_FOOTER: &str = "←→ tabs · ↑↓ select · ↵ move · esc close";

/// 前置守卫与取消/成功/失败反馈文案。
pub const LX_MOVE_NO_SESSION: &str = "No active session to move";
pub const LX_MOVE_BUSY: &str = "Wait for the current turn to finish before moving";
pub const LX_MOVE_ALREADY_THERE: &str = "Session is already in this workspace";
pub const LX_MOVE_CANCELLED: &str = "Session move cancelled";

/// 历史时间线卡片标题（`◆ Session moved · HH:MM`）。
pub const LX_MOVE_NOTICE_TITLE: &str = "Session moved";

/// 候选条目的 git 分支标签文案。
pub fn move_git_branch_tag(branch: &str) -> String {
    format!("git: {branch}")
}

/// 迁移成功窗格 Toast 文案。
pub fn move_succeeded_toast(display: &str) -> String {
    format!("Session moved to {display}")
}

/// 迁移失败窗格 Toast 文案。
pub fn move_failed_toast(reason: &str) -> String {
    format!("Failed to move session: {reason}")
}
