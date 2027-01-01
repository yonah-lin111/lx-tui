//! 工具执行层：`read` / `search` / `edit` / `write` 与进程/计划工具的参数校验入口。
//!
//! 边界：本模块只做**文件 IO、参数校验与结构化结果**，不依赖 `app`/`ui`/`event`，
//! 不持有 TUI 状态；文件工具是同步阻塞的，调用方负责放进 `spawn_blocking`。
//!
//! 契约：
//! - 相对路径一律以 [`ToolContext::cwd`]（发送时冻结的工作区）为基准，绝不读进程 cwd；
//! - 参数按白名单字段解析，不接受未定义字段，也绝不把参数拼成 shell 命令；
//! - 结果只有一种模型可见文本来源 [`format_for_model`]，UI 摘要走 [`to_summary`]，
//!   DB 落库走 [`to_result_json`]；三者在同一处生成，避免多口径漂移；
//! - 输入与输出都有硬上限：`read` 的单文件输入 16 MiB、目录条目 50 000 条、单次输出
//!   50 KiB（2000 行 / 单行 2000 字符），`search` 的遍历深度/文件数/命中数/时长亦然；
//!   任一触顶都显式标记 `truncated`，不静默省略；
//! - 写路径使用同目录临时文件 + rename 原子替换，并按规范化路径加短时锁避免并发写互相踩踏；
//! - `exec_command` / `write_stdin` 需要长期存活的进程句柄，**不在**本模块执行：
//!   这里只有它们的参数规范化（[`parse_exec_args`] / [`parse_stdin_args`]）；
//! - 不触碰 Git 索引/分支/暂存区/提交。

mod args;
pub mod ask;
pub mod cwd;
mod diff;
mod edit;
mod glob;
pub mod inspect_command;
mod lock;
pub mod mcp_policy;
mod mutation;
mod output;
pub(crate) use output::summarize_shell_verification;
pub(crate) mod patch;
mod path;
mod plan_args;
mod process_args;
mod read;
mod read_version;
mod sandbox_gate;
mod schema;
mod search;
pub mod spill;
mod subagent;
mod text;
mod types;
pub mod web_search;
mod write;

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;

pub use ask::{
    ASK_ASYNC_TOOL, ASK_TOOL, AnsweredQuestion, AskAnswers, AskOption, AskQuestion, AskResult,
    AskSubmission, answered_result, async_accepted_result, parse_arguments as parse_ask_arguments,
    parse_async_arguments,
};
pub use diff::{
    DiffCounts, DiffHunk, DiffLine, DiffLineKind, DiffUnavailableReason, FileDiff, MAX_DIFF_LINES,
    diff_lines,
};
pub use inspect_command::{
    INSPECT_COMMAND_TOOL, InspectArgError, InspectCommandArgs, InspectCommandResult,
    InspectProgram, execute_inspect_command, execute_inspect_command_with_allowed,
    format_inspect_for_model, parse_inspect_args, parse_inspect_args_in_workspace,
    parse_inspect_args_typed, parse_inspect_args_with_allowed,
};
pub use mcp_policy::{
    is_mcp_tool_allowed_in_plan, is_mcp_tool_read_only, is_read_only_mcp_arguments,
};
pub use mutation::{
    MutationError, MutationOperation, MutationRecorder, MutationRecorderFactory, MutationTicket,
    ObservedMutation, ObservedPath, PathMutation, PreparedMutation,
};
pub use output::{format_change_directory_for_model, format_for_model, to_result_json, to_summary};
pub use plan_args::build_plan_result;
pub(crate) use process_args::is_banned_prefix;
pub use process_args::{
    EscalationKind, SandboxEscalation, parse_exec_args, parse_exec_request, parse_stdin_args,
    process_failure,
};
pub use read_version::{
    ReadRegistry, ReadVersion, canonical_key as read_canonical_key, drop_registry as drop_reads,
    registry as read_registry, require_missing as require_new_target,
    require_read_version as require_version,
};
pub use schema::{
    apply_patch_spec, available_tools, builtin_tools, builtin_tools_for_model,
    builtin_tools_with_subagents, edit_replace_spec, ensure_plan_bound_write_tools,
    filter_tools_for_work_mode, filter_tools_for_work_mode_with_config, mcp_call_decl,
    mcp_search_decl, resource_tools, tools_for, turn_tools, turn_tools_for_btw,
    turn_tools_for_subagent, turn_tools_for_subagent_model, turn_tools_with_hybrid,
    turn_tools_with_hybrid_for_model, turn_tools_with_subagents,
    turn_tools_with_subagents_for_model, uses_patch_edit_surface,
};
pub(crate) use subagent::responses_tool_override;
pub use subagent::{build_spawn_role_guidance, enrich_spawn_tool_decl};
pub use types::{
    APPLY_PATCH_TOOL, ArchivedImage, FileChange, FileChangeKind, MCP_CALL_TOOL, MCP_SEARCH_TOOL,
    McpToolResult, PARALLEL_SAFE_TOOL_NAMES, ReadKind, SUBAGENT_TOOL_NAMES, SearchMatch,
    TOOL_NAMES, ToolContext, ToolDecl, ToolErrorCode, ToolExecutionResult, ToolFailure,
    ToolResultPublic, ToolSpec, ToolSummary, is_edit_tool_name, is_parallel_safe,
};
pub use web_search::{
    SearchDepth, WEB_SEARCH_TOOL, WebSearchArgs, WebSearchProvider, WebSearchToolResult,
};

use types::ToolResult;

/// `update_todo` 的限额常量（与 schema 同源）。
pub use crate::chat::plan::{MAX_EXPLANATION_CHARS, MAX_PLAN_STEPS, MAX_STEP_CHARS};
/// 进程工具的参数与限额常量（与 schema 同源）。
pub use crate::chat::process::{
    DEFAULT_STDIN_YIELD_MS, DEFAULT_YIELD_MS, MAX_OUTPUT_TOKENS, MAX_STDIN_BYTES, MAX_TIMEOUT_MS,
    MAX_YIELD_MS,
};

/// `read` 单次结果体的内容预算（50 KiB，对齐 opencode）：按落库 JSON 转义后的
/// 字节计（普通文本近似 UTF-8 字节），并为路径/元数据预留空间；超出按行截断并给出
/// `next_offset`。
pub const MAX_READ_BYTES: usize = 50 * 1024;

/// `read` 单次返回行数上限（也是 `limit` 的默认值）。
pub const MAX_READ_LINES: usize = 2000;

/// `read` 单行输出字符上限（2000，对齐 opencode）：超长行截断并显式标记。
pub const MAX_READ_LINE_CHARS: usize = 2000;

/// `read` **输入**单文件字节上限（16 MiB）：超过直接返回 `TooLarge`，不做部分读取。
///
/// 这是**输入**上限（愿意读进内存多少字节），与 [`MAX_READ_BYTES`] 的**输出**上限是两件
/// 不同的事。codex 的对应值是 512 MiB（`exec-server/src/local_file_system_read.rs`），
/// 我们取更保守的 16 MiB：超过此体积的文本文件几乎只能靠 `search` 定位后分段读，
/// 全量读入既无意义也会挤占内存。
pub const MAX_READ_FILE_INPUT_BYTES: u64 = 16 * 1024 * 1024;

/// `read` 单次列目录的条目上限（对齐 codex 的 50 000）：
/// 当还存在未收集条目时停止并置 `entries_truncated`，`total_lines` 退化为「已列出条目数」。
pub const MAX_READ_DIR_ENTRIES: usize = 50_000;

/// `search` 单次返回命中条数上限（也是 `limit` 参数的默认值）。
pub const MAX_SEARCH_RESULTS: usize = 200;

/// `search` 单次遍历文件数上限：到达后返回已收集结果并置 `truncated`。
pub const MAX_SEARCH_FILES: usize = 20_000;

/// `search` 遍历总时长上限：超时返回已收集结果并置 `truncated`。
pub const SEARCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// `glob` 默认返回文件数上限。
pub const MAX_GLOB_RESULTS: usize = 200;

/// `glob` 单次调用可请求的 `limit` 硬上限。
pub const MAX_GLOB_RESULTS_CAP: usize = 500;

/// `glob` 单次遍历扫描文件数上限。
pub const MAX_GLOB_FILES_SCANNED: usize = 50_000;

/// `search` 单个文件读取上限：更大的文件跳过，避免误读巨型二进制/日志。
pub const MAX_SEARCH_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// `search` 命中行输出字符上限（单行截断并显式标记）。
pub const MAX_SEARCH_LINE_CHARS: usize = 400;

/// 单次工具结果 JSON 落库上限（复用 DB 侧 1 MiB 约定）：超限截断并置 `truncated`。
pub const MAX_TOOL_RESULT_BYTES: usize = crate::db::chat::MAX_TOOL_RESULT_BYTES;

/// 执行一次**文件**工具调用。
///
/// 参数 JSON 先按字段白名单校验（不信任模型遵守 schema）；未知工具名返回
/// `Failed{UnknownTool}`；任何失败都不会产生文件副作用（校验先于 IO）。
/// 执行本身同步阻塞，调用方应在后台线程调用。
///
/// 进程工具（`exec_command` / `write_stdin`）与 `update_todo` 不经过本函数：
/// 它们需要跨轮存活的会话句柄，由生产执行器直接分派（见
/// [`crate::chat::agent_loop::AgentTools`]）；此处的同名分支只做参数校验失败，
/// 保证“走错入口”也不会产生副作用。
pub fn execute(ctx: &ToolContext, name: &str, arguments_json: &str) -> ToolExecutionResult {
    execute_with(ctx, name, arguments_json, None)
}

/// 带 mutation recorder 的版本：生产执行器必须注入 recorder（写工具据此快照）。
pub fn execute_with(
    ctx: &ToolContext,
    name: &str,
    arguments_json: &str,
    recorder: Option<&dyn MutationRecorder>,
) -> ToolExecutionResult {
    if arguments_json.len() > crate::chat::events::MAX_TOOL_ARGUMENTS_BYTES {
        return ToolFailure::new(
            ToolErrorCode::TooLarge,
            format!(
                "arguments exceed the {} byte limit",
                crate::chat::events::MAX_TOOL_ARGUMENTS_BYTES
            ),
        )
        .into_result(Vec::new());
    }
    match name {
        "read" => wrap(read::run(ctx, arguments_json)),
        "search" => wrap(search::run(ctx, arguments_json)),
        "glob" => wrap(glob::run(ctx, arguments_json)),
        // `edit` / `apply_patch` 自带已提交变更累积，失败时需把部分成功一并返回。
        "edit" => edit::run_with(ctx, arguments_json, recorder),
        "apply_patch" => edit::run_patch(ctx, arguments_json, recorder),
        "write" => write::run_with(ctx, arguments_json, recorder),
        "curr_time" => wrap(run_curr_time(ctx, arguments_json)),
        // 需要长期进程句柄/会话状态或经 agent loop host 分派（与控制工具同口径）：
        // 本入口不执行，返回明确的错误而不是静默成功。
        "exec_command"
        | "write_stdin"
        | crate::chat::plan::UPDATE_TODO_TOOL
        | crate::chat::plan::LEGACY_UPDATE_PLAN_TOOL
        | ASK_TOOL
        | ask::ASK_ASYNC_TOOL
        | web_search::WEB_SEARCH_TOOL
        | "change_directory"
        | crate::chat::hybrid::HYBRID_TOOL_NAME => ToolFailure::new(
            ToolErrorCode::UnknownTool,
            format!("tool '{name}' must be executed by the agent loop, not the file executor"),
        )
        .into_result(Vec::new()),
        other => {
            // 只回显截断后的名字：模型可能塞入超长内容，错误消息不得被撑爆。
            let shown: String = other.chars().take(64).collect();
            ToolFailure::new(
                ToolErrorCode::UnknownTool,
                format!(
                    "unknown tool '{shown}'; available tools: {}",
                    TOOL_NAMES.join(", ")
                ),
            )
            .into_result(Vec::new())
        }
    }
}

/// 把内部 `Result` 收敛成对外结果（无已提交变更）。
fn wrap(result: ToolResult<ToolExecutionResult>) -> ToolExecutionResult {
    match result {
        Ok(value) => value,
        Err(failure) => failure.into_result(Vec::new()),
    }
}

/// 执行 `curr_time`：参数必须严格为空对象 `{}`，取实时 UTC 时钟（或测试注入时钟）。
fn run_curr_time(ctx: &ToolContext, arguments_json: &str) -> ToolResult<ToolExecutionResult> {
    let _ = args::Args::parse(arguments_json, &[])?;
    let current_time = match ctx.clock_override_secs {
        Some(secs) => Some(crate::platform::format_utc_timestamp_secs(secs)),
        None => crate::platform::current_utc_timestamp(),
    }
    .ok_or_else(|| ToolFailure::new(ToolErrorCode::Io, "system clock unavailable"))?;
    Ok(ToolExecutionResult::CurrentTime { current_time })
}
