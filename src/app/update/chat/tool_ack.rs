//! agent loop 工具步骤的 DB ack 状态推进（`Pending` / `Running` / `Settled`）。
//!
//! 只作用于**在途**轮次（`(pane, session, generation)` 与当前 `RequestState::Streaming` 一致）；
//! 会话切换、窗格关闭或旧 generation 一律忽略，不执行任何 IO。

use crate::app::state::{AppState, RequestKey, RequestState, ToolStatus, ToolSummary};
use crate::chat::agent_loop::ReadyToolCall;

use super::refresh_lx_status;

/// agent loop 的 BeginTool ack 第 ② 步：把该工具步骤推进到 `Pending`（DB 已提交）。
///
/// 只作用于**在途**轮次（`(pane, session, generation)` 与当前 `RequestState::Streaming`
/// 一致）；会话切换/窗格关闭/旧 generation 一律忽略，调用方据此拒绝执行文件 IO。
/// 返回是否产生状态变化（供事件层安排下一帧渲染）。
pub fn on_tool_pending(state: &mut AppState, key: &RequestKey, call_id: &str) -> bool {
    let project_root = state.chat_project_root_for_pane(key.pane);
    let Some(target) = state.pane_mut_anywhere(key.pane) else {
        return false;
    };
    if project_root.is_some() {
        target.lx.chat.project_root.clone_from(&project_root);
    }
    if !matches!(
        &target.lx.chat.request,
        RequestState::Streaming { key: active, .. } if active == key
    ) {
        return false;
    }
    let changed = target.lx.chat.mark_tool_pending(call_id);
    if changed {
        refresh_lx_status(state, key.pane);
    }
    changed
}

/// 运行时自动插入的工具步骤（如写前自动切目录 `auto-cd:<cid>`）：DB pending 已提交后立即入列并刷新。
pub fn on_auto_tool_pending(
    state: &mut AppState,
    key: &RequestKey,
    call: &ReadyToolCall,
    position: i64,
) -> bool {
    let project_root = state.chat_project_root_for_pane(key.pane);
    let Some(target) = state.pane_mut_anywhere(key.pane) else {
        return false;
    };
    if project_root.is_some() {
        target.lx.chat.project_root.clone_from(&project_root);
    }
    if !matches!(
        &target.lx.chat.request,
        RequestState::Streaming { key: active, .. } if active == key
    ) {
        return false;
    }
    let changed = target.lx.chat.start_auto_tool_pending(
        &call.call_id,
        &call.name,
        &call.arguments_json,
        position,
    );
    if changed {
        refresh_lx_status(state, key.pane);
    }
    changed
}

/// 同步修正内存中工具步骤的持久化 position（`preferred_position` 冲突降级顺延后调用）。
pub fn sync_tool_position(
    state: &mut AppState,
    key: &RequestKey,
    call_id: &str,
    position: i64,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(key.pane) else {
        return false;
    };
    if !matches!(
        &target.lx.chat.request,
        RequestState::Streaming { key: active, .. } if active == key
    ) {
        return false;
    }
    target.lx.chat.sync_tool_position(call_id, position)
}

/// agent loop 的 BeginTool ack 第 ③ 步：`Pending -> Running`（DB running 已推进）。
///
/// 只有 pending 可推进；ack 顺序保证先 pending 后 running，此处的失败只表示状态已变，
/// 事件层据此拒绝执行文件 IO。
pub fn on_tool_running(state: &mut AppState, key: &RequestKey, call_id: &str) -> bool {
    let Some(target) = state.pane_mut_anywhere(key.pane) else {
        return false;
    };
    if !matches!(
        &target.lx.chat.request,
        RequestState::Streaming { key: active, .. } if active == key
    ) {
        return false;
    }
    let changed = target.lx.chat.mark_tool_running(call_id);
    if changed {
        refresh_lx_status(state, key.pane);
    }
    changed
}

/// agent loop 的 FinishTool ack 第 ② 步：把工具步骤结算为终态并写入摘要/错误码。
///
/// 摘要已由事件层从 `chat::tools::to_summary` 映射成纯数据；本函数不执行 IO。
/// `result_json` 是刚落库的规范化结果体（上下文回放用，UI 不铺开全文）。
/// 迟到/重复结果（已终态）不覆盖真实结果。
pub fn on_tool_settled(
    state: &mut AppState,
    key: &RequestKey,
    call_id: &str,
    status: ToolStatus,
    summary: Option<ToolSummary>,
    result_json: Option<String>,
    error: Option<String>,
) -> bool {
    let project_root = state.chat_project_root_for_pane(key.pane);
    let Some(target) = state.pane_mut_anywhere(key.pane) else {
        return false;
    };
    if project_root.is_some() {
        target.lx.chat.project_root.clone_from(&project_root);
    }
    if !matches!(
        &target.lx.chat.request,
        RequestState::Streaming { key: active, .. } if active == key
    ) {
        return false;
    }
    let changed = target
        .lx
        .chat
        .settle_tool_result(call_id, status, summary, result_json, error);
    if changed {
        refresh_lx_status(state, key.pane);
    }
    changed
}
