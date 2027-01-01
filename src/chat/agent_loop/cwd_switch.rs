//! `change_directory` 工具与写前自动切换工作目录在 `agent_loop` 中的串行调度与热更新。
//!
//! 边界：参数校验与 `context.cwd()` / `executor.sandbox_plan()` 同步在此收口；
//! 路径解析、D3 授权审批、数据库落库与新 `SandboxPlan` 构造由宿主（`AgentHost`）完成。

use std::path::{Path, PathBuf};

use crate::chat::tools::cwd::{
    WorkspaceWriteCheck, abbreviate_home, auto_switch_call_id, check_write_workspace_boundary,
    extract_write_or_edit_targets, paths_same, relocate_write_or_edit_arguments,
};
use crate::chat::tools::{ToolErrorCode, ToolExecutionResult, ToolFailure};

use super::context::ModelContext;
use super::{AgentHost, HostError, ReadyToolCall, ToolExecutor, ToolOutcome};

/// 目录切换触发方式：显式 `change_directory` 工具调用 vs 写工具前自动衔接切换。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeDirectoryTrigger {
    /// 模型显式调用 `change_directory`（已有独立 `■ Change directory` 工具卡）。
    ExplicitTool,
    /// 运行时在 `write`/`edit` 落盘前自动触发（需落库并在时间线显示 `◆ Working directory` 卡）。
    AutoBeforeWrite { tool_name: String },
}

/// 宿主处理 `change_directory` 请求的回执。
// 单次 `change_directory` 调用只通过 oneshot 传递一次，不进入集合；直接按值携带 `SandboxPlan` 以保持调用方接口简洁。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum ChangeDirectoryHostOutcome {
    /// 目标与当前目录相同（无操作）。
    Unchanged { directory: PathBuf },
    /// 已校验/批准并落库，携带本轮新 `SandboxPlan` 与可选的 Plan 模式刷新快照供立即热替换。
    Moved {
        from: PathBuf,
        to: PathBuf,
        sandbox_plan: crate::chat::sandbox::SandboxPlan,
        /// 目录切换若同事务更新了 Plan 模式 epoch / 绑定文档，供同轮 `ModelContext` 立即同步。
        work_mode_sync: Option<(crate::chat::work_mode::ModeSnapshot, Vec<String>)>,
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

/// 写工具（`write` / `edit`）调用前的工作区自动衔接结果。
pub(super) enum PreWriteSwitchOutcome {
    /// 属于当前工作区、系统临时目录或受限制跳过自动切换，按原参数继续执行。
    Proceed,
    /// 已自动切换工作目录并重定位 `call.arguments_json`，附带切换前后的路径用于结果尾注。
    Switched { from: PathBuf, to: PathBuf },
    /// 已成功切换目录，但随后父写工具参数重定位失败：仍携带切换信息把目录说明随父错误返回给模型（design §4.3）。
    RejectAfterSwitch {
        result: ToolExecutionResult,
        from: PathBuf,
        to: PathBuf,
    },
    /// 跨多工作区或宿主拒绝切换，直接返回工具失败（绝不写盘）。
    Reject(ToolExecutionResult),
    /// 等待审批/切换期间取消，上层按 `Cancelled` 结算并中断本轮。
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
            ChangeDirectoryTrigger::ExplicitTool,
        )
        .await
    {
        Ok(ChangeDirectoryHostOutcome::Moved {
            from,
            to,
            sandbox_plan,
            work_mode_sync,
        }) => {
            context.set_cwd(to.clone());
            executor.update_sandbox_plan(sandbox_plan);
            if let Some((snap, bound_docs)) = work_mode_sync {
                context.sync_work_mode(snap.mode, snap.epoch, bound_docs);
            }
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

/// 在 `write` / `edit` 执行前预检目标所属工作区：若需要切换且唯一归属一个目标工作区，
/// 自动经 `AgentHost::change_directory` 完成 D3 授权与热切换，并重定位相对路径参数以防双拼。
pub(super) async fn maybe_auto_switch_for_write<H, E>(
    host: &mut H,
    context: &mut ModelContext,
    executor: &E,
    call: &mut ReadyToolCall,
) -> PreWriteSwitchOutcome
where
    H: AgentHost,
    E: ToolExecutor,
{
    if call.name != "write"
        && call.name != "edit"
        && call.name != crate::chat::tools::APPLY_PATCH_TOOL
    {
        return PreWriteSwitchOutcome::Proceed;
    }
    // Guard 1：只读模式直接交给工具报 read-only，不触发工作目录切换审批。
    if executor
        .sandbox_plan()
        .is_some_and(|plan| plan.mode == crate::config::sandbox::SandboxMode::ReadOnly)
    {
        return PreWriteSwitchOutcome::Proceed;
    }
    // Guard 2：无 `change_directory` 工具面（如子 Agent）跳过自动切换，交由 sandbox_gate 硬拦截。
    if !super::call_allowed(context, "change_directory") {
        return PreWriteSwitchOutcome::Proceed;
    }
    // Guard 3：参数或路径格式异常（如空路径、`..`、未知字段）交给工具/沙箱按原错误口径处理。
    let Some(targets) =
        extract_write_or_edit_targets(&call.name, &call.arguments_json, context.cwd())
    else {
        return PreWriteSwitchOutcome::Proceed;
    };
    if targets.is_empty() {
        return PreWriteSwitchOutcome::Proceed;
    }

    // Guard 4：逐路径判定工作区边界（当前工作区 / 临时目录 / 唯一外部或嵌套工作区）。
    let mut inside_targets: Vec<PathBuf> = Vec::new();
    let mut switch_roots: Vec<PathBuf> = Vec::new();
    let mut switch_targets: Vec<PathBuf> = Vec::new();
    for target in &targets {
        match check_write_workspace_boundary(context.cwd(), target) {
            WorkspaceWriteCheck::InsideActiveWorkspace => {
                push_unique_path(&mut inside_targets, target);
            }
            WorkspaceWriteCheck::ExemptTempDir => {}
            WorkspaceWriteCheck::NeedsSwitch { suggested_root, .. } => {
                push_unique_path(&mut switch_targets, target);
                push_unique_path(&mut switch_roots, &suggested_root);
            }
        }
    }
    if switch_roots.is_empty() {
        return PreWriteSwitchOutcome::Proceed;
    }
    if !inside_targets.is_empty() {
        return PreWriteSwitchOutcome::Reject(
            ToolFailure::new(
                ToolErrorCode::SandboxDenied,
                format!(
                    "{} targets span both the active working directory \"{}\" ({}) and external workspace(s) {} ({}); split the changes and switch working directory per workspace.",
                    call.name,
                    abbreviate_home(context.cwd()),
                    format_abbreviated_paths(&inside_targets),
                    format_abbreviated_paths(&switch_roots),
                    format_abbreviated_paths(&switch_targets),
                ),
            )
            .into_result(Vec::new()),
        );
    }

    let Some(candidate_root) = switch_roots
        .iter()
        .min_by_key(|root| root.components().count())
        .cloned()
    else {
        return PreWriteSwitchOutcome::Proceed;
    };
    let mut conflicting_roots = vec![candidate_root.clone()];
    for target in &targets {
        if let WorkspaceWriteCheck::NeedsSwitch { suggested_root, .. } =
            check_write_workspace_boundary(&candidate_root, target)
        {
            push_unique_path(&mut conflicting_roots, &suggested_root);
        }
    }
    if conflicting_roots.len() > 1 {
        return PreWriteSwitchOutcome::Reject(
            ToolFailure::new(
                ToolErrorCode::SandboxDenied,
                format!(
                    "{} targets multiple distinct workspaces or git checkouts {} ({}); split the changes and switch working directory per workspace.",
                    call.name,
                    format_abbreviated_paths(&conflicting_roots),
                    format_abbreviated_paths(&switch_targets),
                ),
            )
            .into_result(Vec::new()),
        );
    }

    let old_cwd = context.cwd().to_path_buf();
    let reason = format!(
        "Automatically switch working directory before running `{}`.",
        call.name
    );
    let cd_args = serde_json::json!({
        "directory": candidate_root.to_string_lossy(),
        "reason": reason,
    })
    .to_string();
    let cd_call = ReadyToolCall {
        call_id: auto_switch_call_id(&call.call_id),
        name: "change_directory".to_string(),
        arguments_json: cd_args,
        ordinal: call.ordinal,
        provider_metadata_json: None,
    };
    let cd_ticket = match host.begin_tool(cd_call).await {
        Ok(ticket) => ticket,
        Err(HostError::Cancelled) => return PreWriteSwitchOutcome::Cancelled,
        Err(HostError::Failed { code }) => {
            return PreWriteSwitchOutcome::Reject(
                ToolFailure::new(ToolErrorCode::Io, code).into_result(Vec::new()),
            );
        }
    };
    match host
        .change_directory(
            call.call_id.clone(),
            old_cwd.clone(),
            candidate_root.to_string_lossy().into_owned(),
            Some(reason.clone()),
            ChangeDirectoryTrigger::AutoBeforeWrite {
                tool_name: call.name.clone(),
            },
        )
        .await
    {
        Ok(ChangeDirectoryHostOutcome::Moved {
            from,
            to,
            sandbox_plan,
            work_mode_sync,
        }) => {
            let cd_result = ToolExecutionResult::ChangeDirectory {
                from: from.clone(),
                to: to.clone(),
                changed: true,
                reason: Some(reason),
            };
            match host
                .finish_tool(cd_ticket, ToolOutcome::Executed(cd_result), None)
                .await
            {
                Ok(()) => {}
                Err(HostError::Cancelled) => return PreWriteSwitchOutcome::Cancelled,
                Err(HostError::Failed { code }) => {
                    return PreWriteSwitchOutcome::Reject(
                        ToolFailure::new(ToolErrorCode::Io, code).into_result(Vec::new()),
                    );
                }
            }
            context.set_cwd(to.clone());
            executor.update_sandbox_plan(sandbox_plan);
            if let Some((snap, bound_docs)) = work_mode_sync {
                context.sync_work_mode(snap.mode, snap.epoch, bound_docs);
            }
            let Some(relocated) =
                relocate_write_or_edit_arguments(&call.name, &call.arguments_json, &old_cwd, &to)
            else {
                return PreWriteSwitchOutcome::RejectAfterSwitch {
                    result: ToolFailure::new(
                        ToolErrorCode::PatchInvalid,
                        format!(
                            "failed to relocate relative paths for `{}` after switching working directory from \"{}\" to \"{}\"",
                            call.name,
                            abbreviate_home(&from),
                            abbreviate_home(&to)
                        ),
                    )
                    .into_result(Vec::new()),
                    from,
                    to,
                };
            };
            call.arguments_json = relocated;
            PreWriteSwitchOutcome::Switched { from, to }
        }
        Ok(ChangeDirectoryHostOutcome::Unchanged { directory }) => {
            let cd_result = ToolExecutionResult::ChangeDirectory {
                from: directory.clone(),
                to: directory,
                changed: false,
                reason: Some(reason),
            };
            match host
                .finish_tool(cd_ticket, ToolOutcome::Executed(cd_result), None)
                .await
            {
                Ok(()) => PreWriteSwitchOutcome::Proceed,
                Err(HostError::Cancelled) => PreWriteSwitchOutcome::Cancelled,
                Err(HostError::Failed { code }) => PreWriteSwitchOutcome::Reject(
                    ToolFailure::new(ToolErrorCode::Io, code).into_result(Vec::new()),
                ),
            }
        }
        Ok(ChangeDirectoryHostOutcome::Rejected(failure)) => {
            match host
                .finish_tool(
                    cd_ticket,
                    ToolOutcome::Executed(failure.clone().into_result(Vec::new())),
                    None,
                )
                .await
            {
                Ok(()) => PreWriteSwitchOutcome::Reject(failure.into_result(Vec::new())),
                Err(HostError::Cancelled) => PreWriteSwitchOutcome::Cancelled,
                Err(HostError::Failed { code }) => PreWriteSwitchOutcome::Reject(
                    ToolFailure::new(ToolErrorCode::Io, code).into_result(Vec::new()),
                ),
            }
        }
        Err(HostError::Cancelled) => {
            let _ = host
                .finish_tool(cd_ticket, ToolOutcome::Cancelled, None)
                .await;
            PreWriteSwitchOutcome::Cancelled
        }
        Err(HostError::Failed { code }) => {
            let failure = ToolFailure::new(ToolErrorCode::Io, code);
            let _ = host
                .finish_tool(
                    cd_ticket,
                    ToolOutcome::Executed(failure.clone().into_result(Vec::new())),
                    None,
                )
                .await;
            PreWriteSwitchOutcome::Reject(failure.into_result(Vec::new()))
        }
    }
}

/// 生成附在写工具 `model_output` 末尾的英文自动切换说明。
pub(super) fn auto_switch_model_note(from: &Path, to: &Path, tool_name: &str) -> String {
    let base = format!(
        "[Working directory automatically switched from \"{}\" to \"{}\" before {}.]",
        from.display(),
        to.display(),
        tool_name
    );
    if let Ok(rel) = to.strip_prefix(from)
        && !rel.as_os_str().is_empty()
    {
        return format!(
            "{base}\n[Note: subsequent relative paths resolve against \"{}\" — do not repeat the \"{}/\" prefix.]",
            to.display(),
            rel.display()
        );
    }
    format!(
        "{base}\n[Note: subsequent relative paths now resolve against \"{}\".]",
        to.display()
    )
}

fn push_unique_path(list: &mut Vec<PathBuf>, path: &Path) {
    if !list.iter().any(|existing| paths_same(existing, path)) {
        list.push(path.to_path_buf());
    }
}

fn format_abbreviated_paths(paths: &[PathBuf]) -> String {
    const MAX_SHOWN: usize = 4;
    let shown: Vec<String> = paths
        .iter()
        .take(MAX_SHOWN)
        .map(|path| format!("\"{}\"", abbreviate_home(path)))
        .collect();
    if paths.len() > MAX_SHOWN {
        format!("{} (+{} more)", shown.join(", "), paths.len() - MAX_SHOWN)
    } else {
        shown.join(", ")
    }
}

/// 词法归一化路径（折叠 `.` 与 `..` 组件），供同批兄弟调用相对路径重定位使用。
fn clean_lexical_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let norm = crate::platform::sandbox::roots::normalize_path(path);
    let mut out = PathBuf::new();
    for comp in norm.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// 将相对于 `old_cwd` 的单个路径字段重定位到 `new_cwd`（仅作用于执行副本，不污染持久化参数）。
fn relocate_json_path_field(
    obj: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    old_cwd: &Path,
    new_cwd: &Path,
    default_to_old_cwd: bool,
    remove_when_same_as_new: bool,
    skip_tilde: bool,
) -> bool {
    let old_norm = clean_lexical_path(old_cwd);
    let new_norm = clean_lexical_path(new_cwd);
    let raw = obj.get(key).and_then(serde_json::Value::as_str);
    let trimmed = raw.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        if !default_to_old_cwd {
            return false;
        }
        obj.insert(
            key.to_string(),
            serde_json::Value::String(old_norm.to_string_lossy().into_owned()),
        );
        return true;
    }
    if Path::new(trimmed).is_absolute() || (skip_tilde && trimmed.starts_with('~')) {
        return false;
    }
    let resolved = clean_lexical_path(&old_norm.join(trimmed));
    if paths_same(&resolved, &new_norm) {
        if remove_when_same_as_new {
            obj.remove(key);
        } else {
            obj.insert(key.to_string(), serde_json::Value::String(".".to_string()));
        }
    } else if let Ok(rel) = resolved.strip_prefix(&new_norm) {
        let rel_str = rel.to_string_lossy().into_owned();
        if rel_str.is_empty() {
            if remove_when_same_as_new {
                obj.remove(key);
            } else {
                obj.insert(key.to_string(), serde_json::Value::String(".".to_string()));
            }
        } else {
            obj.insert(key.to_string(), serde_json::Value::String(rel_str));
        }
    } else {
        obj.insert(
            key.to_string(),
            serde_json::Value::String(resolved.to_string_lossy().into_owned()),
        );
    }
    true
}

/// 当同一步内较早的 `write`/`edit` 触发 `AutoBeforeWrite` 静默切走 `context.cwd` 后，
/// 在 `begin_tool` 落库之后重定位同批后续兄弟调用的执行副本，
/// 避免模型在切目录前生成的相对路径/缺省工作目录被新 `cwd` 误拼接或静默偏移。
pub(super) fn relocate_sibling_call_after_auto_switch(
    call: &mut ReadyToolCall,
    old_cwd: &Path,
    new_cwd: &Path,
) {
    if paths_same(old_cwd, new_cwd) {
        return;
    }
    if call.name == "write" || crate::chat::tools::is_edit_tool_name(&call.name) {
        if let Some(relocated) =
            relocate_write_or_edit_arguments(&call.name, &call.arguments_json, old_cwd, new_cwd)
        {
            call.arguments_json = relocated;
        }
        return;
    }
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&call.arguments_json) else {
        return;
    };
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    let changed = match call.name.as_str() {
        "exec_command" => {
            relocate_json_path_field(obj, "workdir", old_cwd, new_cwd, true, true, false)
        }
        "inspect_command" => {
            relocate_json_path_field(obj, "cwd", old_cwd, new_cwd, true, true, false)
        }
        "search" | "glob" => {
            relocate_json_path_field(obj, "path", old_cwd, new_cwd, true, false, false)
        }
        "read" => relocate_json_path_field(obj, "path", old_cwd, new_cwd, false, false, false),
        "change_directory" => {
            relocate_json_path_field(obj, "directory", old_cwd, new_cwd, false, false, true)
        }
        "hybrid_agent"
            if obj.get("action").and_then(serde_json::Value::as_str) == Some("spawn") =>
        {
            relocate_json_path_field(obj, "cwd", old_cwd, new_cwd, true, true, false)
        }
        "spawn_agent" | "send_input" => {
            let mut any = false;
            if let Some(items) = obj
                .get_mut("items")
                .and_then(serde_json::Value::as_array_mut)
            {
                for item in items {
                    if let Some(item_obj) = item.as_object_mut()
                        && item_obj.get("type").and_then(serde_json::Value::as_str)
                            == Some("local_image")
                        && relocate_json_path_field(
                            item_obj, "path", old_cwd, new_cwd, false, false, false,
                        )
                    {
                        any = true;
                    }
                }
            }
            any
        }
        _ => false,
    };
    if changed && let Ok(encoded) = serde_json::to_string(&value) {
        call.arguments_json = encoded;
    }
}

/// 执行 `write` / `edit`：先做写前工作区自动切换与相对路径重定位，再落盘执行；
/// 等待审批或切换期间被取消时返回 `ToolErrorCode::Cancelled`，由主循环统一结算中断。
pub(super) async fn execute_write_or_edit<H, E>(
    host: &mut H,
    context: &mut ModelContext,
    executor: &E,
    call: &mut ReadyToolCall,
    ticket: &crate::db::chat::ToolCallTicket,
) -> (
    ToolExecutionResult,
    Option<String>,
    Option<(PathBuf, PathBuf)>,
)
where
    H: AgentHost,
    E: ToolExecutor,
{
    let (note, switched) = match maybe_auto_switch_for_write(host, context, executor, call).await {
        PreWriteSwitchOutcome::Cancelled => {
            return (
                ToolFailure::new(ToolErrorCode::Cancelled, "cancelled").into_result(Vec::new()),
                None,
                None,
            );
        }
        PreWriteSwitchOutcome::Reject(rejected) => return (rejected, None, None),
        PreWriteSwitchOutcome::RejectAfterSwitch { result, from, to } => {
            return (
                result,
                Some(auto_switch_model_note(&from, &to, &call.name)),
                Some((from, to)),
            );
        }
        PreWriteSwitchOutcome::Proceed => (None, None),
        PreWriteSwitchOutcome::Switched { from, to } => (
            Some(auto_switch_model_note(&from, &to, &call.name)),
            Some((from, to)),
        ),
    };
    let result = executor
        .execute_tracked_sandboxed(
            context.cwd(),
            call,
            ticket,
            crate::chat::sandbox::SandboxOverride::None,
        )
        .await;
    (result, note, switched)
}
