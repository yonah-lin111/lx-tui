//! Runtime Hook 相关全部英文用户可见文案（`/hooks`、历史卡片与信任审查弹窗）。

/// `/hooks` 命令描述。
pub const LX_HOOK_COMMAND_DESC: &str = "View and manage agent runtime hooks";
/// `/hooks` 面板标题与底栏提示。
pub const LX_HOOK_PANEL_EVENTS_TITLE: &str = "Hooks";
pub const LX_HOOK_PANEL_EVENTS_FOOTER: &str = "↑↓ select · ↵ open · r reload · esc close";
pub const LX_HOOK_PANEL_HANDLERS_FOOTER: &str =
    "↑↓ select · space toggle · t trust · ← back · esc close";
pub const LX_HOOK_PANEL_EMPTY_HANDLERS: &str = "No hooks configured for this event";
pub const LX_HOOK_ONLY_REPO_TRUST: &str = "Only repository hooks require trust approval.";
pub const LX_HOOK_RELOADED_TOAST: &str = "Reloaded hook configuration";
pub const LX_HOOK_TRUSTED_ALL_TOAST: &str = "Approved repository hooks";
pub const LX_HOOK_SKIPPED_UNTRUSTED_TOAST: &str = "Skipped untrusted repository hooks";
/// Hook 历史卡片标题与运行态文案。
pub const LX_HOOK_RUNNING_TITLE: &str = "Hook running";
pub const LX_HOOK_BLOCKED_TITLE: &str = "Blocked by hook";
pub const LX_HOOK_FAILED_TITLE: &str = "Hook failed";
pub const LX_HOOK_STOPPED_TITLE: &str = "Stopped by hook";
pub const LX_HOOK_NOTICE_TITLE: &str = "Hook";
/// Hook 仓库信任审查弹窗文案。
pub const LX_HOOK_REVIEW_TITLE: &str = "Review repository hooks";
pub const LX_HOOK_REVIEW_BTN_REVIEW: &str = " ↵ review in /hooks ";
pub const LX_HOOK_REVIEW_BTN_TRUST: &str = " trust all ";
pub const LX_HOOK_REVIEW_BTN_TRUST_CONFIRM: &str = " confirm trust all ";
pub const LX_HOOK_REVIEW_BTN_SKIP: &str = " esc skip untrusted ";

pub fn hook_review_warning(count: usize) -> String {
    let noun = if count == 1 { "hook" } else { "hooks" };
    format!(
        "{count} {noun} in .lx/hooks.json are new or modified. Hooks run outside the agent sandbox after you trust them."
    )
}
