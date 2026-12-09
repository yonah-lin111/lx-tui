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

use crate::chat::hooks::HookRunStatus;

pub fn hook_review_warning(count: usize) -> String {
    let noun = if count == 1 { "hook" } else { "hooks" };
    format!(
        "{count} {noun} in .lx/hooks.json are new or modified. Hooks run outside the agent sandbox after you trust them."
    )
}

/// 大折叠摘要与工具标题行正常 Hook 计数：`1 hook` / `N hooks`。
pub fn summary_hooks_label(count: usize) -> String {
    if count == 1 {
        "1 hook".to_string()
    } else {
        format!("{count} hooks")
    }
}

/// 工具标题行异常 Hook 徽标：`1 hook blocked` / `N hooks (1 failed)`。
pub fn tool_hook_badge_anomalous(
    total: usize,
    blocked: usize,
    failed: usize,
    stopped: usize,
) -> String {
    if total == 1 {
        let state = if failed > 0 {
            "failed"
        } else if stopped > 0 {
            "stopped"
        } else {
            "blocked"
        };
        return format!("1 hook {state}");
    }
    let mut parts = Vec::new();
    if failed > 0 {
        parts.push(format!("{failed} failed"));
    }
    if stopped > 0 {
        parts.push(format!("{stopped} stopped"));
    }
    if blocked > 0 {
        parts.push(format!("{blocked} blocked"));
    }
    if parts.is_empty() {
        summary_hooks_label(total)
    } else {
        format!("{total} hooks ({})", parts.join(", "))
    }
}

/// 工具底部异常 Hook 紧凑外露行前缀。
pub fn tool_hook_alert_prefix(status: HookRunStatus) -> &'static str {
    match status {
        HookRunStatus::Blocked => "hook blocked",
        HookRunStatus::Failed => "hook failed",
        HookRunStatus::Stopped => "hook stopped",
        HookRunStatus::Completed => "hook",
    }
}

/// 工具卡片展开后 Hook 子树头：`hooks · 2 calls (20ms)`。
pub fn tool_hook_subtree_header(count: usize, total_duration_ms: u64) -> String {
    format!(
        "hooks · {} ({})",
        super::agent::group_calls_label(count),
        super::agent::duration_label(total_duration_ms)
    )
}
