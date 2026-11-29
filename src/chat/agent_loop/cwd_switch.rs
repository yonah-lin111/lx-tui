//! `change_directory` 工具在 `agent_loop` 中的串行调度与热更新。
//!
//! 边界：参数校验与 `context.cwd()` / `executor.sandbox_plan()` 同步在此收口；
//! 路径解析、D3 授权审批、数据库落库与新 `SandboxPlan` 构造由宿主（`AgentHost`）完成。

use std::path::PathBuf;

use crate::chat::tools::{ToolErrorCode, ToolExecutionResult, ToolFailure};

use super::context::ModelContext;
use super::{AgentHost, HostError, ReadyToolCall, ToolExecutor};

/// 宿主处理 `change_directory` 请求的回执。
// 单次 `change_directory` 调用只通过 oneshot 传递一次，不进入集合；直接按值携带 `SandboxPlan` 以保持调用方接口简洁。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum ChangeDirectoryHostOutcome {
    /// 目标与当前目录相同（无操作）。
    Unchanged { directory: PathBuf },
    /// 已校验/批准并落库，携带本轮新 `SandboxPlan` 供立即热替换。
    Moved {
        from: PathBuf,
        to: PathBuf,
        sandbox_plan: crate::chat::sandbox::SandboxPlan,
    },
    /// 工具业务级失败（路径不存在、非目录、用户拒绝审批、非交互拒绝等）。
    Rejected(ToolFailure),
}

/// 单次 `change_directory` 串行调用的调度结果。
pub(super) enum ChangeDirectoryStep {
    /// 已产生工具结果（成功、业务拒绝或非致命宿主错误），按常规 `commit_result` 结算。
    Completed(ToolExecutionResult),
    /// 宿主回执取消（Esc / 窗格关闭 / 会话切换），由上层结算 `Cancelled` 并中断本轮。
    Cancelled,
}

/// 执行单次 `change_directory`：校验参数 → 委托宿主 → 若切换则立即更新 `context.cwd` 与 `sandbox_plan`。
pub(super) async fn execute<H, E>(
    host: &mut H,
    context: &mut ModelContext,
    executor: &E,
    call: &ReadyToolCall,
) -> ChangeDirectoryStep
where
    H: AgentHost,
    E: ToolExecutor,
{
    let args = match crate::chat::tools::cwd::parse_change_directory_args(&call.arguments_json) {
        Ok(args) => args,
        Err(failure) => return ChangeDirectoryStep::Completed(failure.into_result(Vec::new())),
    };
    match host
        .change_directory(
            call.call_id.clone(),
            context.cwd().to_path_buf(),
            args.directory,
            args.reason.clone(),
        )
        .await
    {
        Ok(ChangeDirectoryHostOutcome::Moved {
            from,
            to,
            sandbox_plan,
        }) => {
            context.set_cwd(to.clone());
            executor.update_sandbox_plan(sandbox_plan);
            ChangeDirectoryStep::Completed(ToolExecutionResult::ChangeDirectory {
                from,
                to,
                changed: true,
                reason: args.reason,
            })
        }
        Ok(ChangeDirectoryHostOutcome::Unchanged { directory }) => {
            ChangeDirectoryStep::Completed(ToolExecutionResult::ChangeDirectory {
                from: directory.clone(),
                to: directory,
                changed: false,
                reason: args.reason,
            })
        }
        Ok(ChangeDirectoryHostOutcome::Rejected(failure)) => {
            ChangeDirectoryStep::Completed(failure.into_result(Vec::new()))
        }
        Err(HostError::Cancelled) => ChangeDirectoryStep::Cancelled,
        Err(HostError::Failed { code }) => ChangeDirectoryStep::Completed(
            ToolFailure::new(ToolErrorCode::Io, code).into_result(Vec::new()),
        ),
    }
}
