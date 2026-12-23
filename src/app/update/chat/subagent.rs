//! 子 agent 的展示态更新：增量、工具状态、列表回投、懒加载、终态与面板滚动。
//!
//! 只写 `Lx.agents` 与父消息的 `reports`；不执行 IO、不发网络请求。
//! 所有定位都以 `child_session_id` / `agent_id` 为键，找不到即忽略（窗格已关、
//! 会话已切）。

use crate::app::state::{
    AppState, ChatMessageView, CompactNoticeView, SubagentReportView, SubagentRun,
};
use crate::app::update::chat::view::view_message_of;
use crate::chat::compact::AutoCompactNotice;
use crate::chat::events::{ChatDelta, StopReason};
use crate::db::chat::{ChatMessage, SubagentRecord, Usage};
use crate::tiling::PaneId;

pub use super::subagent_cards::{
    flush_subagent_cards, refresh_subagent_cards, request_subagent_cards_refresh,
};
pub use super::subagent_page::{
    open_agent_page, scroll_agents_detail, select_task_agent, set_task_agents_scroll,
    stop_selected_subagent, toggle_agent_card,
};

/// 找到持有该子会话的窗格。
fn pane_of_session(state: &AppState, child_session: &str) -> Option<PaneId> {
    state.all_pane_ids().into_iter().find(|pane| {
        state
            .pane_anywhere(*pane)
            .is_some_and(|target| target.lx.agents.by_session(child_session).is_some())
    })
}

/// spawn 回执：把一个运行记录插入窗格。
///
/// 孙 agent 的 `parent_session_id` 指向 depth-1 run 的子会话，而不是根窗格的
/// `chat.session_id`；窗格持有该父 run 时同样视为同一棵会话树。
pub fn on_subagent_started(state: &mut AppState, pane: PaneId, mut run: SubagentRun) -> bool {
    let project_root = state.chat_project_root_for_pane(pane);
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    // 迟到的 spawn 回执不得把旧会话的 run 塞进已经切走的新会话。
    let switched_away = target
        .lx
        .chat
        .session_id
        .as_deref()
        .is_some_and(|current| current != run.parent_session_id);
    let owns_parent = target
        .lx
        .agents
        .by_session(&run.parent_session_id)
        .is_some();
    if switched_away && !owns_parent {
        return false;
    }
    let selected = current_selected_agent_id(&target.lx);
    run.chat.set_project_root(project_root);
    target.lx.agents.runs.push(run);
    restore_selected_task_agent(&mut target.lx, selected.as_deref());
    adopt_agent_selection(&mut target.lx);
    target.lx.sync_mention_subagent_runs();
    target.lx.sync_btw_composer_agents();
    refresh_status(state, pane);
    true
}

fn current_selected_agent_id(lx: &crate::app::state::Lx) -> Option<String> {
    lx.agents.selected_id.clone().or_else(|| {
        lx.task
            .as_ref()
            .and_then(|page| page.selected_agent_index(&lx.agents))
            .and_then(|index| lx.agents.runs.get(index))
            .map(|run| run.agent_id.clone())
    })
}

/// 保证 Agents 页的稳定选中有效：优先沿用当前可见高亮，其次末项/首项回退。
fn adopt_agent_selection(lx: &mut crate::app::state::Lx) {
    if !lx.is_agents_tab() {
        return;
    }
    let stale = lx
        .agents
        .selected_id
        .as_deref()
        .is_some_and(|selected| lx.agents.by_agent(selected).is_none());
    if lx.agents.selected_id.is_some() && !stale {
        return;
    }
    let visible = lx
        .task
        .as_ref()
        .and_then(|page| page.selected_agent_index(&lx.agents))
        .and_then(|index| lx.agents.runs.get(index))
        .map(|run| run.agent_id.clone());
    lx.agents.selected_id =
        visible.or_else(|| lx.agents.runs.first().map(|run| run.agent_id.clone()));
    if let Some(page) = lx.task.as_mut() {
        page.sync_agent_window(&lx.agents);
    }
}

/// 按树形前序重排 run，并让筛选后的列表高亮继续指向修改前捕获的 `selected_agent_id`；
/// 若目标已被当前筛选隐藏则钳制到合法范围。
pub fn restore_selected_task_agent(
    lx: &mut crate::app::state::Lx,
    selected_agent_id: Option<&str>,
) {
    lx.agents.sort_runs_tree_order();
    let Some(page) = lx.task.as_mut() else {
        return;
    };
    let filtered = lx
        .agents
        .visible_indices(page.agent_filter, page.agents_search.text());
    if let Some(selected) = selected_agent_id
        && let Some(index) = lx
            .agents
            .runs
            .iter()
            .position(|run| run.agent_id == selected)
        && let Some(position) = filtered.iter().position(|real| *real == index)
    {
        page.agents_window.active = position;
        page.agents_window.anchor = position;
    }
    crate::app::state::lx::task::clamp_task_window_visible(
        &mut page.agents_window,
        filtered.len(),
        crate::ui::main_content::lx::task::LIST_MAX_SEARCH,
    );
}

/// 同步底部状态行的 blocked 计数（子 agent 状态变化后调用）。
fn refresh_status(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let blocked = target.lx.agents.blocked_count();
    if target.lx.chat.status.blocked_subagents == blocked {
        return false;
    }
    target.lx.chat.status.blocked_subagents = blocked;
    true
}

/// 子会话增量 → 对应 run.chat（找不到即忽略）。
pub fn on_subagent_delta(state: &mut AppState, child_session: &str, deltas: &[ChatDelta]) -> bool {
    let Some(pane) = pane_of_session(state, child_session) else {
        return false;
    };
    let project_root = state.chat_project_root_for_pane(pane);
    let (changed, main_session_id) = {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        let main_session_id = target.lx.chat.session_id.clone();
        let Some(run) = target.lx.agents.by_session_mut(child_session) else {
            return false;
        };
        if project_root.is_some() {
            run.chat.project_root.clone_from(&project_root);
        }
        let changed = apply_deltas(&mut run.chat, deltas);
        if changed {
            run.rows_dirty = true;
        }
        (changed, main_session_id)
    };
    if changed {
        // 子 agent 的实时动作（在途工具 / 思考 / 正文）挂在父消息的 spawn 卡片上：
        // 只置调度位，事件循环每帧对账一次，避免每条 delta 都全量扫描。
        request_subagent_cards_refresh(state, pane);
    }
    let mut cost_changed = false;
    for delta in deltas {
        if let ChatDelta::StepCost(cost) = delta {
            if let Some(session_id) = main_session_id.as_deref() {
                cost_changed |= super::add_session_cost_usd_for_session(state, session_id, *cost);
            } else if let Some(target) = state.pane_mut_anywhere(pane) {
                cost_changed |= target.lx.chat.add_session_cost_usd(*cost);
            }
        }
    }
    changed || cost_changed
}

/// 把一批增量应用到子 agent 的消息模型（与主聊天同一套方法）。
pub fn apply_deltas(chat: &mut crate::app::state::LxChat, deltas: &[ChatDelta]) -> bool {
    let mut changed = false;
    for delta in deltas {
        match delta {
            ChatDelta::Part(part) => {
                changed |= chat.append_stream_delta(part.kind, &part.text, part.metadata.clone());
            }
            ChatDelta::ReasoningEnded { item_id } => {
                changed |= chat.reasoning_ended(item_id.as_deref());
            }
            ChatDelta::ToolInputStarted {
                call_id,
                name,
                ordinal,
            } => {
                changed |= chat.start_tool_input(call_id, name, *ordinal);
            }
            ChatDelta::ToolInputDelta { call_id, chunk } => {
                changed |= chat.append_tool_input(call_id, chunk);
            }
            ChatDelta::ToolInputEnded {
                call_id,
                arguments_json,
                ..
            } => {
                changed |= chat.end_tool_input(call_id, arguments_json);
            }
            ChatDelta::ResponseFinished { stop } => {
                changed |= chat.finish_response(*stop);
            }
            ChatDelta::Retrying {
                attempt,
                max_attempts,
                code,
                delay_ms,
            } => {
                changed |= chat.set_retrying(*attempt, *max_attempts, code, *delay_ms);
            }
            ChatDelta::Finished { .. } => {
                changed |= chat.clear_retry();
            }
            ChatDelta::Usage(_) => {
                changed |= chat.clear_retry();
            }
            ChatDelta::StepCost(_) => {}
        }
    }
    changed
}

/// 工具 pending（子会话）。
pub fn on_subagent_tool_pending(state: &mut AppState, child_session: &str, call_id: &str) -> bool {
    let Some(pane) = pane_of_session(state, child_session) else {
        return false;
    };
    let Some(run) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.agents.by_session_mut(child_session))
    else {
        return false;
    };
    let changed = run.chat.mark_tool_pending(call_id);
    if changed {
        request_subagent_cards_refresh(state, pane);
    }
    changed
}

/// 工具 running（子会话）。
pub fn on_subagent_tool_running(state: &mut AppState, child_session: &str, call_id: &str) -> bool {
    let Some(pane) = pane_of_session(state, child_session) else {
        return false;
    };
    let Some(run) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.agents.by_session_mut(child_session))
    else {
        return false;
    };
    let changed = run.chat.mark_tool_running(call_id);
    if changed {
        request_subagent_cards_refresh(state, pane);
    }
    changed
}

/// 工具结算（子会话）：写终态、摘要、结果体与类型化详情。
pub fn on_subagent_tool_settled(
    state: &mut AppState,
    child_session: &str,
    call_id: &str,
    status: crate::app::state::ToolStatus,
    summary: Option<crate::app::state::ToolSummary>,
    result_json: Option<String>,
    error: Option<String>,
    detail: Option<crate::app::state::ToolDetailView>,
) -> bool {
    let Some(pane) = pane_of_session(state, child_session) else {
        return false;
    };
    let project_root = state.chat_project_root_for_pane(pane);
    let Some(run) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.agents.by_session_mut(child_session))
    else {
        return false;
    };
    if project_root.is_some() {
        run.chat.project_root.clone_from(&project_root);
    }
    let root = run.chat.project_root.clone();
    let mut changed = run
        .chat
        .settle_tool_result(call_id, status, summary, result_json, error);
    if let Some(call) = run
        .chat
        .messages
        .iter_mut()
        .rev()
        .find(|message| message.role == "assistant")
        .and_then(|message| message.tool_mut(call_id))
        && !(detail.is_none()
            && call
                .detail
                .as_deref()
                .is_some_and(crate::app::state::ToolDetailView::preserves_on_empty_settle))
        && call.detail.as_deref() != detail.as_ref()
    {
        call.detail = detail.map(Box::new);
        if let Some(root) = root.as_deref() {
            call.relativize_paths(root);
        }
        changed = true;
    }
    if changed {
        // 终态已结算后迟到的 detail 也会改变卡片行数；任何 changed 都必须重新量行，
        // 否则 run.total_rows/滚动条/选区仍停在旧几何。
        run.rows_dirty = true;
        request_subagent_cards_refresh(state, pane);
    }
    changed
}

/// 列表元数据回投（幂等：内容相同返回 false）。
pub fn set_subagent_list(
    state: &mut AppState,
    pane: PaneId,
    parent_session: &str,
    records: &[SubagentRecord],
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    // 列表请求在途时用户可能已经 /resume 到别的会话；旧列表不能污染新会话。
    if target
        .lx
        .chat
        .session_id
        .as_deref()
        .is_some_and(|current| current != parent_session)
    {
        return false;
    }
    if let Some(page) = target.lx.task.as_mut() {
        page.agents_loading = false;
    }
    let selected = current_selected_agent_id(&target.lx);
    let mut changed = false;
    for record in records {
        match target.lx.agents.by_agent_mut(&record.agent_id) {
            Some(run) => {
                // 只同步元数据；消息模型与滚动状态归本地。
                if run.nickname != record.nickname && record.nickname.is_some() {
                    run.nickname = record.nickname.clone();
                    changed = true;
                }
                if run.status != record.status {
                    run.status = record.status.clone();
                    changed = true;
                }
                if run.completed_at_ms != record.completed_at_ms {
                    run.completed_at_ms = record.completed_at_ms;
                    changed = true;
                }
                if let Some(report) = record
                    .report_json
                    .as_deref()
                    .and_then(SubagentReportView::from_json)
                    && run.report.as_ref() != Some(&report)
                {
                    run.report = Some(report);
                    changed = true;
                }
                let has_undelivered = record.report_json.is_some() && !record.report_delivered;
                if run.has_undelivered_report != has_undelivered {
                    run.has_undelivered_report = has_undelivered;
                    changed = true;
                }
            }
            None => {
                target.lx.agents.runs.push(SubagentRun::from_record(record));
                changed = true;
            }
        }
    }
    if changed {
        restore_selected_task_agent(&mut target.lx, selected.as_deref());
    }
    adopt_agent_selection(&mut target.lx);
    target.lx.sync_mention_subagent_runs();
    target.lx.sync_btw_composer_agents();
    let focused = super::subagent_page::consume_agent_focus(&mut target.lx);
    // 历史主消息里的 spawn 卡片也要拿 run 状态；仅在列表元数据真的变化时置调度位。
    if changed {
        request_subagent_cards_refresh(state, pane);
    }
    let status_changed = refresh_status(state, pane);
    changed || focused || status_changed
}

/// 子 agent 运行时自动压缩：把摘要挂成 compact 检查点，详情区复用现有组件。
///
/// 自动压缩与手动 `/compact` 共用检查点表，但不写真实的消息 sequence 范围；
/// `from_auto` 用 `auto · this run` 替代范围行。事件层已经把检查点提交到数据库，
/// 这里只追加即时 UI 投影；`/rewind` 会按 `operation_id` 前缀跳过自动检查点。
pub fn on_subagent_auto_compact(
    state: &mut AppState,
    child_session: &str,
    notice: &AutoCompactNotice,
) -> bool {
    let Some(pane) = pane_of_session(state, child_session) else {
        return false;
    };
    let Some(run) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.agents.by_session_mut(child_session))
    else {
        return false;
    };
    let sequence = run
        .chat
        .messages
        .iter()
        .map(|message| message.sequence)
        .chain(run.compact.checkpoints.iter().map(|item| item.sequence))
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let id = format!("auto-{}-{}", run.agent_id, run.compact.checkpoints.len());
    run.compact.checkpoints.push(CompactNoticeView::from_auto(
        id,
        sequence,
        notice.model_label.clone(),
        notice.summary.clone(),
        crate::db::now_ms(),
    ));
    run.rows_dirty = true;
    true
}

/// 懒加载回投：把历史消息流填进对应 run（只在 `!loaded` 时覆盖，保留 live 数据）。
pub fn on_subagent_loaded(
    state: &mut AppState,
    pane: PaneId,
    agent_id: &str,
    messages: &[ChatMessage],
) -> bool {
    let models = state.models.clone();
    let project_root = state.chat_project_root_for_pane(pane);
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(run) = target.lx.agents.by_agent_mut(agent_id) else {
        return false;
    };
    if run.loaded {
        return false;
    }
    run.chat.messages = messages
        .iter()
        .map(|message| view_message_of(message, &models))
        .collect();
    run.chat.rebuild_steered_user_messages(messages);
    run.chat.set_project_root(project_root);
    run.loaded = true;
    run.rows_dirty = true;
    run.touch_access();
    target.lx.agents.evict_excess_idle_chats(Some(agent_id));
    true
}

/// 子 turn 终态 + 报告 → run 状态与 report。
pub fn on_subagent_finished(
    state: &mut AppState,
    child_session: &str,
    status: &str,
    report: Option<SubagentReportView>,
    usage: Usage,
    throughput: crate::chat::agent_loop::TurnThroughput,
    settled_duration_ms: Option<i64>,
) -> bool {
    let Some(pane) = pane_of_session(state, child_session) else {
        return false;
    };
    let protected = state
        .pane_anywhere(pane)
        .and_then(|target| {
            target.lx.task.as_ref().and_then(|page| {
                page.detail_agent_index(&target.lx.agents)
                    .and_then(|index| target.lx.agents.runs.get(index))
            })
        })
        .map(|run| run.agent_id.clone());
    let Some(run) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.agents.by_session_mut(child_session))
    else {
        return false;
    };
    let reason = match status {
        "completed" => StopReason::Complete,
        "cancelled" => StopReason::Cancelled,
        _ => StopReason::Failed {
            code: "subagent failed".into(),
        },
    };
    run.chat.close_stream(&reason);
    run.chat.status.streaming = false;
    // 终态必须归还请求状态机：`is_animating()` 会把残留的 Streaming 当成在跑，
    // 让已完成的历史永远按动画帧取相位。
    run.chat.request = crate::app::state::RequestState::Idle;
    run.chat.reset_loading_display();
    run.rows_dirty = true;
    run.status = status.to_string();
    run.completed_at_ms = Some(crate::db::now_ms());
    run.input_tokens = usage.input;
    run.output_tokens = usage.output;
    // 详情的统计行只在终态消息上出现；usage 从事件层回投到这里，补进消息本身。
    let message_status = match status {
        "completed" => "complete",
        "cancelled" => "cancelled",
        _ => "failed",
    };
    let duration_ms = settled_duration_ms.or_else(|| {
        run.completed_at_ms
            .map(|completed| completed.saturating_sub(run.started_at_ms).max(0))
    });
    if let Some(message) = run
        .chat
        .messages
        .iter_mut()
        .rev()
        .find(|message| message.role == "assistant")
    {
        message.status = message_status.to_string();
        message.input_tokens = usage.input;
        message.output_tokens = usage.output;
        message.cache_read_tokens = usage.cache_read;
        message.turn_output_tokens =
            (throughput.output_tokens > 0).then_some(throughput.output_tokens);
        message.decode_ms = (throughput.decode_ms > 0).then_some(throughput.decode_ms);
        message.duration_ms = duration_ms;
    }
    if let Some(report) = report {
        run.report = Some(report);
        run.has_undelivered_report = true;
    }
    run.touch_access();
    let _ = run;
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target
            .lx
            .agents
            .evict_excess_idle_chats(protected.as_deref());
        restore_selected_task_agent(&mut target.lx, protected.as_deref());
        target.lx.sync_mention_subagent_runs();
        target.lx.sync_btw_composer_agents();
    }
    refresh_status(state, pane);
    true
}

/// 异步提问答案作为合成 user 消息提交：加入消息 + assistant 流式占位并启动网络流。
///
/// 不消费用户草稿、不写 `prompt_history`（文本在 `<user_answer>` 包裹内）。
pub fn on_async_answer_committed(
    state: &mut AppState,
    pane: PaneId,
    committed: &crate::db::chat::TurnCommitted,
    envelope: String,
) -> bool {
    let models = state.models.clone();
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.chat.turn_started_at_ms = Some(committed.created_at_ms);
    target.lx.chat.turn_elapsed_ms = None;
    target.lx.chat.reset_loading_display();
    target.lx.chat.revision = u64::try_from(committed.revision).unwrap_or(0);
    target.lx.chat.messages.push(ChatMessageView {
        id: committed.user_message_id.clone(),
        sequence: committed.user_sequence,
        kind: "chat".into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index: committed.turn_index,
        shell: None,
        steps: vec![crate::app::state::AssistantStepView::Part {
            position: 0,
            part: crate::app::state::ChatPartView {
                kind: crate::chat::events::PartKind::Text,
                content: envelope,
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            },
        }],
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    });
    let model_label = target
        .lx
        .chat
        .effective_selection(&models)
        .map(|selection| models.model_display_name(&selection.provider, &selection.model));
    target.lx.chat.messages.push(ChatMessageView {
        id: committed.assistant_message_id.clone(),
        sequence: committed.assistant_sequence,
        kind: "chat".into(),
        role: "assistant".into(),
        status: "streaming".into(),
        turn_index: committed.turn_index,
        shell: None,
        steps: Vec::new(),
        model_label,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    });
    target.lx.chat.follow_bottom = true;
    target.lx.chat.clear_retry();
    target.lx.chat.generation_counter = target.lx.chat.generation_counter.wrapping_add(1);
    let key = crate::app::state::RequestKey {
        pane,
        session: committed.session_id.clone(),
        generation: target.lx.chat.generation_counter,
    };
    target.lx.chat.main_stopped = false;
    target.lx.chat.request = crate::app::state::RequestState::Streaming {
        key: key.clone(),
        assistant_id: committed.assistant_message_id.clone(),
    };
    target.lx.chat.status.streaming = true;
    state
        .effects
        .push(crate::app::effects::Effect::StartChatStream {
            key,
            assistant_id: committed.assistant_message_id.clone(),
        });
    true
}

/// 报告批次已提交：加入报告消息 + assistant 流式占位，并启动网络流。
///
/// 报告消息只在后台自动轮出现；`wait_agent` 已消费的报告不会走到这里。
pub fn on_report_batch_committed(
    state: &mut AppState,
    pane: PaneId,
    committed: &crate::db::chat::TurnCommitted,
    envelope: String,
    reports: Vec<SubagentReportView>,
) -> bool {
    if reports.is_empty() {
        return false;
    }
    let models = state.models.clone();
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    for report in &reports {
        if let Some(run) = target.lx.agents.by_agent_mut(&report.agent_id) {
            run.has_undelivered_report = false;
        }
    }
    target.lx.chat.turn_started_at_ms = Some(committed.created_at_ms);
    target.lx.chat.turn_elapsed_ms = None;
    target.lx.chat.reset_loading_display();
    target.lx.chat.revision = u64::try_from(committed.revision).unwrap_or(0);
    target.lx.chat.messages.push(ChatMessageView {
        id: committed.user_message_id.clone(),
        sequence: committed.user_sequence,
        kind: "chat".into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index: committed.turn_index,
        shell: None,
        steps: vec![crate::app::state::AssistantStepView::Part {
            position: 0,
            part: crate::app::state::ChatPartView {
                kind: crate::chat::events::PartKind::Text,
                content: envelope,
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            },
        }],
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        reports,
        attachments: Vec::new(),
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    });
    let model_label = target
        .lx
        .chat
        .effective_selection(&models)
        .map(|selection| models.model_display_name(&selection.provider, &selection.model));
    target.lx.chat.messages.push(ChatMessageView {
        id: committed.assistant_message_id.clone(),
        sequence: committed.assistant_sequence,
        kind: "chat".into(),
        role: "assistant".into(),
        status: "streaming".into(),
        turn_index: committed.turn_index,
        shell: None,
        steps: Vec::new(),
        model_label,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    });
    target.lx.chat.follow_bottom = true;
    target.lx.chat.clear_retry();
    // 报告轮也需要独立代次：迟到增量/取消按 key 精确匹配。
    target.lx.chat.generation_counter = target.lx.chat.generation_counter.wrapping_add(1);
    let key = crate::app::state::RequestKey {
        pane,
        session: committed.session_id.clone(),
        generation: target.lx.chat.generation_counter,
    };
    target.lx.chat.main_stopped = false;
    target.lx.chat.request = crate::app::state::RequestState::Streaming {
        key: key.clone(),
        assistant_id: committed.assistant_message_id.clone(),
    };
    // 自动报告轮没有用户 Enter 的 `on_turn_committed`，这里主动点亮 loading；
    // 后续 delta/finish 的 refresh_lx_status 会继续维护。
    target.lx.chat.status.streaming = true;
    state
        .effects
        .push(crate::app::effects::Effect::StartChatStream {
            key,
            assistant_id: committed.assistant_message_id.clone(),
        });
    // 报告轮不消费用户草稿。
    true
}
