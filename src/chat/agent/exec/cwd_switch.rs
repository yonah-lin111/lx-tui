//! `exec` 无头工作目录切换与沙箱计划重建。
//!
//! 边界：与 [`super::runner`] 同边界，不导入 `app` / `ui` / `tui` / `event`；
//! `exec` 模式恒禁止交互审批（`escalation = never`），外部目录直接拒绝。

use std::path::{Path, PathBuf};

use tokio::sync::oneshot;

use crate::chat::agent::render_auto_cwd_switch_update;
use crate::chat::agent_loop::{ChangeDirectoryHostOutcome, ChangeDirectoryTrigger, HostError};
use crate::chat::tools::cwd::{
    CwdAuthContext, CwdAuthorization, classify_cwd_target, resolve_target_directory,
};
use crate::chat::tools::{ToolErrorCode, ToolFailure};
use crate::db::Database;
use crate::db::chat::{CwdSwitchCommit, CwdSwitchSource};

/// 一次 `change_directory` 请求的无头执行上下文。
pub(super) struct ExecCwdContext<'a> {
    pub db: &'a Database,
    pub workspace: &'a Path,
    pub startup_cwd: &'a Path,
    pub approved_external_dirs: &'a [PathBuf],
    pub session_id: &'a str,
}

/// 处理 `change_directory` 请求：解析路径、按 D3 判定免批/拒绝、落库并重建沙箱计划。
///
/// 实际切换成功时返回新目录，供事件循环同步更新子 agent 池默认继承路径。
pub(super) fn handle_change_directory(
    ctx: ExecCwdContext<'_>,
    current_cwd: PathBuf,
    directory: String,
    trigger: ChangeDirectoryTrigger,
    reply: oneshot::Sender<Result<ChangeDirectoryHostOutcome, HostError>>,
) -> Option<PathBuf> {
    let target = match resolve_target_directory(&current_cwd, &directory) {
        Ok(target) => target,
        Err(failure) => {
            let _ = reply.send(Ok(ChangeDirectoryHostOutcome::Rejected(failure)));
            return None;
        }
    };
    let siblings: Vec<PathBuf> = crate::git::list_worktrees(ctx.workspace)
        .map(|list| list.entries.into_iter().map(|entry| entry.path).collect())
        .unwrap_or_default();
    let sandbox_settings = effective_exec_sandbox_settings(ctx.db, ctx.workspace, ctx.session_id);
    let auth = classify_cwd_target(
        &target,
        &CwdAuthContext {
            current_cwd: &current_cwd,
            startup_cwd: Some(ctx.startup_cwd),
            sibling_worktrees: &siblings,
            session_approved_dirs: ctx.approved_external_dirs,
            extra_writable_roots: &sandbox_settings.writable_roots,
            sandbox_mode: sandbox_settings.mode,
            sandbox_allow_all: false,
        },
    );
    match auth {
        CwdAuthorization::Unchanged => {
            let _ = reply.send(Ok(ChangeDirectoryHostOutcome::Unchanged {
                directory: target,
            }));
            None
        }
        CwdAuthorization::AutoAllowed => {
            let (source, injected_prompt) = match &trigger {
                ChangeDirectoryTrigger::ExplicitTool => (CwdSwitchSource::Tool, String::new()),
                ChangeDirectoryTrigger::AutoBeforeWrite { tool_name } => (
                    CwdSwitchSource::User,
                    render_auto_cwd_switch_update(
                        &current_cwd,
                        &target,
                        tool_name,
                        &sandbox_settings,
                        Some(ctx.startup_cwd),
                    ),
                ),
            };
            let commit = CwdSwitchCommit {
                session_id: ctx.session_id.to_string(),
                from_cwd: current_cwd.to_string_lossy().into_owned(),
                to_cwd: target.to_string_lossy().into_owned(),
                source,
                injected_prompt,
            };
            if let Err(error) = ctx.db.record_cwd_switch(ctx.workspace, &commit) {
                tracing::warn!(
                    target: "lx::exec",
                    session = %ctx.session_id,
                    code = error.code(),
                    "cwd switch persistence failed"
                );
                let _ = reply.send(Err(HostError::Failed {
                    code: error.code().to_string(),
                }));
                return None;
            }
            let sandbox_plan = exec_sandbox_plan(ctx.db, ctx.workspace, ctx.session_id, &target);
            let next_cwd = target.clone();
            let _ = reply.send(Ok(ChangeDirectoryHostOutcome::Moved {
                from: current_cwd,
                to: target,
                sandbox_plan,
            }));
            Some(next_cwd)
        }
        CwdAuthorization::RequiresApproval => {
            let _ = reply.send(Ok(ChangeDirectoryHostOutcome::Rejected(ToolFailure::new(
                ToolErrorCode::SandboxDenied,
                "changing working directory to external path requires interactive approval",
            ))));
            None
        }
    }
}

/// 解析无头主轮生效沙箱设置：强制 `escalation = never` 并恢复会话 DB 模式覆盖。
fn effective_exec_sandbox_settings(
    db: &Database,
    workspace: &Path,
    session_id: &str,
) -> crate::config::sandbox::SandboxSettings {
    let mut sandbox_settings = crate::config::sandbox::load_sandbox_or_default();
    sandbox_settings.escalation = crate::config::sandbox::EscalationPolicy::Never;
    if let Some(mode) = db
        .session_sandbox_mode(workspace, session_id)
        .ok()
        .flatten()
        .and_then(|text| crate::config::sandbox::SandboxMode::parse(&text))
    {
        sandbox_settings.mode = mode;
    }
    sandbox_settings
}

/// 装配无头主轮的冻结沙箱计划：强制 `escalation = never` 并恢复会话 DB 规则。
pub(super) fn exec_sandbox_plan(
    db: &Database,
    workspace: &Path,
    session_id: &str,
    cwd: &Path,
) -> crate::chat::sandbox::SandboxPlan {
    let sandbox_settings = effective_exec_sandbox_settings(db, workspace, session_id);
    let rules = db.sandbox_rules(workspace, session_id).unwrap_or_default();
    crate::chat::sandbox::SandboxPlan::for_turn(&sandbox_settings, cwd).with_rules(&rules)
}
