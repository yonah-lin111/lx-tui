//! 子 agent 卡片状态回填：`spawn_agent` 跟随 run 状态，`wait_agent` 目标实时结算。
//!
//! 主会话与每个 run 自己的消息流都要刷新：depth-1 子 agent 的消息里可能嵌着
//! 孙 agent 的 `spawn_agent` / `wait_agent` 卡片。

use crate::app::state::{
    AppState, AssistantStepView, ChatMessageView, SubagentReportView, ToolDetailView, ToolStatus,
};
use crate::chat::agent::{AgentRole, AgentStatusView};
use crate::tiling::PaneId;

/// 刷新时使用的 run 元数据快照（借用期内不再读 `AgentsState`）。
struct RunCardSnapshot {
    agent_id: String,
    nickname: Option<String>,
    agent_path: String,
    role: AgentRole,
    title: String,
    model_label: Option<String>,
    status: String,
    queued_count: usize,
    has_undelivered_report: bool,
    report: Option<SubagentReportView>,
    live_activity: Option<String>,
}

impl RunCardSnapshot {
    /// 空 `targets` `wait_agent` 新补入卡片的判定：
    /// 仅纳入正在运行、有排队输入或存在尚未投递给当前调用者报告的严格后代。
    fn is_wait_all_candidate(&self, caller_path: &str) -> bool {
        if self.status == "stopped" {
            return false;
        }
        let is_running = self.status == "running";
        let is_direct_child = crate::chat::agent::path_depth(&self.agent_path)
            == crate::chat::agent::path_depth(caller_path).saturating_add(1);
        is_running || self.queued_count > 0 || (is_direct_child && self.has_undelivered_report)
    }

    /// 由当前 run 快照生成 wait/list 共用的结算视图。
    fn status_view(&self, reports: &[SubagentReportView]) -> AgentStatusView {
        AgentStatusView {
            agent_id: self.agent_id.clone(),
            nickname: self.nickname.clone(),
            agent_path: Some(self.agent_path.clone()),
            title: self.title.clone(),
            role: self.role,
            status: self.status.clone(),
            // 实时刷新同样保留“用户停止”语义，等待标题才能在结算前就显示 stopped。
            stopped_by_user: self.status == "stopped",
            report: self
                .report
                .as_ref()
                .map(|report| report.body.clone())
                .or_else(|| {
                    reports
                        .iter()
                        .find(|report| report.agent_id == self.agent_id)
                        .map(|report| report.body.clone())
                }),
            progress: None,
        }
    }
}

/// 子 agent 卡片状态回填：
/// - `spawn_agent` 标题状态跟对应 run 的 running/completed 走；
/// - 运行中的 `wait_agent` 目标状态用当前 run 快照实时填充。
///
/// spawn 的工具调用在子 agent 启动时就已经返回，不能拿工具状态冒充运行状态。
///
/// **delta 路径不要直接调用**：先用 [`request_subagent_cards_refresh`] 置位，
/// 由事件循环每帧绘制前调用 [`flush_subagent_cards`] 对账一次。
pub fn refresh_subagent_cards(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let runs: Vec<RunCardSnapshot> = target
        .lx
        .agents
        .runs
        .iter()
        .map(|run| RunCardSnapshot {
            agent_id: run.agent_id.clone(),
            nickname: run.nickname.clone(),
            agent_path: run.agent_path.clone(),
            role: run.role,
            title: run.title.clone(),
            model_label: run.model_label.clone(),
            // 用户主动停止立即投影为 `stopped`，不等子轮结算完成。
            status: run.display_status().to_string(),
            queued_count: run.queued_count,
            has_undelivered_report: run.has_undelivered_report,
            report: run.report.clone(),
            live_activity: run.live_activity(),
        })
        .collect();
    let mut changed = refresh_messages_with_runs(
        &mut target.lx.chat.messages,
        &runs,
        crate::chat::agent::ROOT_AGENT_PATH,
    );
    // 子 agent 的消息流里还有更下一层的工具卡片；相对路径按该 run 的位置解析。
    for run in &mut target.lx.agents.runs {
        if refresh_messages_with_runs(&mut run.chat.messages, &runs, &run.agent_path) {
            // 嵌套卡片的状态变了，详情总行数也要失效。
            run.rows_dirty = true;
            changed = true;
        }
    }
    changed
}

/// 标记本窗格委派卡片待刷新。
///
/// 这是**调度信号**，不是内容变更信号：调用方不得把它的返回值并入 `changed`。
/// 真正的全量对账由事件循环每帧绘制前调用 [`flush_subagent_cards`] 执行一次。
pub fn request_subagent_cards_refresh(state: &mut AppState, pane: PaneId) {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return;
    };
    target.lx.agents.cards_dirty = true;
}

/// 每帧绘制前执行一次：把本帧 delta 产生的卡片状态变化统一回填。
pub fn flush_subagent_cards(state: &mut AppState) -> bool {
    let panes: Vec<PaneId> = state
        .all_pane_ids()
        .into_iter()
        .filter(|pane| {
            state
                .pane_anywhere(*pane)
                .is_some_and(|target| target.lx.agents.cards_dirty)
        })
        .collect();
    let mut changed = false;
    for pane in panes {
        // 先落回 false 再对账，避免 `refresh_subagent_cards` 的 `&mut state` 重借。
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.agents.cards_dirty = false;
        }
        changed |= refresh_subagent_cards(state, pane);
    }
    changed
}

/// 刷新一组消息里的委派卡片；`caller_path` 是该消息流所属 agent 的路径。
fn refresh_messages_with_runs(
    messages: &mut [ChatMessageView],
    runs: &[RunCardSnapshot],
    caller_path: &str,
) -> bool {
    // 历史会话不一定回投了 Agents 列表；父消息里的汇报同样带终态。
    let reports: Vec<SubagentReportView> = messages
        .iter()
        .flat_map(|message| &message.reports)
        .cloned()
        .collect();
    let mut changed = false;
    for message in messages {
        for step in &mut message.steps {
            let AssistantStepView::Tool { call, .. } = step else {
                continue;
            };
            let Some(ToolDetailView::Subagent(view)) = call.detail.as_deref_mut() else {
                continue;
            };
            if call.name == "spawn_agent"
                && let Some(agent_id) = view.agent_id.as_deref()
            {
                if let Some(run) = runs.iter().find(|r| r.agent_id == agent_id) {
                    if view.agent_status.as_deref() != Some(run.status.as_str()) {
                        view.agent_status = Some(run.status.clone());
                        changed = true;
                    }
                    if view.nickname.is_none() && run.nickname.is_some() {
                        view.nickname = run.nickname.clone();
                        changed = true;
                    }
                    if view.agent_path.is_none() {
                        view.agent_path = Some(run.agent_path.clone());
                        changed = true;
                    }
                    if view.title.as_deref().unwrap_or("").is_empty() && !run.title.is_empty() {
                        view.title = Some(run.title.clone());
                        changed = true;
                    }
                    if let Some(model_label) = run.model_label.as_deref()
                        && view.model_label.as_deref() != Some(model_label)
                    {
                        view.model_label = Some(model_label.to_string());
                        changed = true;
                    }
                    if view.report != run.report {
                        view.report = run.report.clone();
                        changed = true;
                    }
                    if view.live_activity != run.live_activity {
                        // `spawn_agent` 卡片已精简不展示 `live_activity`：仅同步状态字段，不单独置脏触发无效重绘。
                        view.live_activity = run.live_activity.clone();
                    }
                } else if let Some(report) =
                    reports.iter().find(|report| report.agent_id == agent_id)
                {
                    if view.agent_status.as_deref() != Some(report.status.as_str()) {
                        view.agent_status = Some(report.status.clone());
                        changed = true;
                    }
                    if view.nickname.is_none() && report.nickname.is_some() {
                        view.nickname = report.nickname.clone();
                        changed = true;
                    }
                    if view.title.as_deref().unwrap_or("").is_empty() && !report.title.is_empty() {
                        view.title = Some(report.title.clone());
                        changed = true;
                    }
                    if view.report.as_ref() != Some(report) {
                        view.report = Some(report.clone());
                        changed = true;
                    }
                }
            }
            if matches!(
                call.name.as_str(),
                "send_input" | "interrupt_agent" | "resume_agent" | "close_agent"
            ) && let Some(target_key) = view.agent_id.as_deref()
                && let Some(matched) = runs.iter().find(|r| {
                    crate::chat::agent::matches_agent_target(
                        &r.agent_id,
                        r.nickname.as_deref(),
                        Some(r.agent_path.as_str()),
                        caller_path,
                        target_key,
                    )
                })
            {
                if view.nickname != matched.nickname {
                    view.nickname = matched.nickname.clone();
                    changed = true;
                }
                if view.role != Some(matched.role) {
                    view.role = Some(matched.role);
                    changed = true;
                }
            }
            if call.name != "wait_agent"
                || !matches!(call.status, ToolStatus::Pending | ToolStatus::Running)
            {
                continue;
            }
            let mut agents: Vec<AgentStatusView> = Vec::new();
            if view.all || view.targets.is_empty() {
                // 全量等待只覆盖调用者的严格后代：子 agent 自己的 `wait_for=all`
                // 不能把兄弟/叔伯甚至自己列进卡片；主 agent（/root）则天然覆盖全部 run。
                let scoped: Vec<&RunCardSnapshot> = runs
                    .iter()
                    .filter(|run| {
                        crate::chat::agent::is_strict_descendant_path(caller_path, &run.agent_path)
                    })
                    .collect();
                // 先刷新已有条目，再补上等待期间新派发的 run。
                for existing in &view.agents {
                    if let Some(run) = scoped.iter().find(|run| run.agent_id == existing.agent_id) {
                        agents.push(run.status_view(&reports));
                    } else {
                        agents.push(existing.clone());
                    }
                }
                for run in scoped {
                    if run.is_wait_all_candidate(caller_path)
                        && !agents.iter().any(|agent| agent.agent_id == run.agent_id)
                    {
                        agents.push(run.status_view(&reports));
                    }
                }
            } else {
                for target_key in &view.targets {
                    if let Some(run) = runs.iter().find(|run| {
                        crate::chat::agent::matches_agent_target(
                            &run.agent_id,
                            run.nickname.as_deref(),
                            Some(run.agent_path.as_str()),
                            caller_path,
                            target_key,
                        )
                    }) {
                        agents.push(run.status_view(&reports));
                        continue;
                    }
                    // 目标已结束且不在活动列表里：保留上一次结算的快照。
                    if let Some(existing) = view.agents.iter().find(|agent| {
                        crate::chat::agent::matches_agent_target(
                            &agent.agent_id,
                            agent.nickname.as_deref(),
                            agent.agent_path.as_deref(),
                            caller_path,
                            target_key,
                        )
                    }) {
                        agents.push(existing.clone());
                    }
                }
            }
            if view.agents != agents {
                view.agents = agents;
                changed = true;
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use crate::app::state::lx::agent::SubagentRun;
    use crate::app::state::{
        AppState, AssistantStepView, ChatMessageView, SubagentDetailView, ToolCallView,
        ToolDetailView, ToolStatus,
    };
    use crate::app::update;
    use crate::chat::agent::AgentRole;
    use crate::db::chat::SubagentRecord;
    use crate::tiling::PaneId;

    fn make_run(
        agent_id: &str,
        child_session: &str,
        parent_session: &str,
        agent_path: &str,
        status: &str,
        queued_count: usize,
        has_undelivered_report: bool,
    ) -> SubagentRun {
        let mut run = SubagentRun::from_record(&SubagentRecord {
            agent_id: agent_id.into(),
            nickname: None,
            agent_path: agent_path.into(),
            child_session_id: child_session.into(),
            parent_session_id: parent_session.into(),
            spawn_message_id: None,
            role: AgentRole::Explorer,
            model_provider: String::new(),
            model_id: String::new(),
            model_variant: None,
            status: status.into(),
            title: agent_id.into(),
            created_at_ms: 1_000,
            completed_at_ms: (status != "running").then_some(2_000),
            report_json: None,
            report_delivered: !has_undelivered_report,
        });
        run.queued_count = queued_count;
        run.has_undelivered_report = has_undelivered_report;
        run
    }

    fn wait_all_message() -> ChatMessageView {
        let detail = SubagentDetailView::from_arguments("wait_agent", "{}").expect("wait detail");
        ChatMessageView {
            id: "parent-wait".into(),
            sequence: 0,
            kind: "chat".into(),
            role: "assistant".into(),
            status: "complete".into(),
            turn_index: 0,
            shell: None,
            steps: vec![AssistantStepView::Tool {
                position: 0,
                call: ToolCallView {
                    call_id: "call-wait".into(),
                    name: "wait_agent".into(),
                    position: 0,
                    arguments_json: "{}".into(),
                    status: ToolStatus::Running,
                    summary: None,
                    error: None,
                    result_json: None,
                    detail: Some(Box::new(ToolDetailView::Subagent(detail))),
                    model_output: None,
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
        }
    }

    fn wait_view(state: &AppState, pane: PaneId) -> SubagentDetailView {
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .messages
            .iter()
            .flat_map(|message| &message.steps)
            .find_map(|step| match step {
                AssistantStepView::Tool { call, .. } => match call.detail.as_deref() {
                    Some(ToolDetailView::Subagent(view)) => Some(view.clone()),
                    _ => None,
                },
                _ => None,
            })
            .expect("wait detail")
    }

    /// 运行期空 `targets` `wait_agent` 卡片过滤：
    /// - 已完成且报告已交付的旧 run、仅 resume 停在 idle 的 run、孙 agent 归属 depth-1 的未交付报告均不闪现进新卡片；
    /// - 正在运行、有排队输入、直接子 agent 有未交付报告的 run 正常纳入；
    /// - 本轮等待期间刚跑完的 run 已在 `view.agents` 中，刷新后保留在卡片上显示 `completed`，绝不中途消失。
    #[test]
    fn wait_all_card_filters_old_completed_runs_and_keeps_targets_that_finish_during_wait() {
        let mut state = AppState::demo_lx();
        let pane = state.active_tab().layout.focus();
        {
            let target = state.pane_mut_anywhere(pane).expect("pane");
            target.lx.chat.session_id = Some("sess-root".into());
        }
        let old_done = make_run(
            "sub-old",
            "s-old",
            "sess-root",
            "/root/old",
            "completed",
            0,
            false,
        );
        let idle_only = make_run(
            "sub-idle",
            "s-idle",
            "sess-root",
            "/root/idle",
            "idle",
            0,
            false,
        );
        let running = make_run(
            "sub-run",
            "s-run",
            "sess-root",
            "/root/run",
            "running",
            0,
            false,
        );
        let queued = make_run(
            "sub-queued",
            "s-q",
            "sess-root",
            "/root/queued",
            "idle",
            1,
            false,
        );
        let pending_child = make_run(
            "sub-pending",
            "s-pending",
            "sess-root",
            "/root/pending",
            "completed",
            0,
            true,
        );
        let pending_grand = make_run(
            "sub-grand",
            "s-grand",
            "s-old",
            "/root/old/grand",
            "completed",
            0,
            true,
        );
        for item in [
            old_done,
            idle_only,
            running,
            queued,
            pending_child,
            pending_grand,
        ] {
            assert!(update::on_subagent_started(&mut state, pane, item));
        }
        state
            .pane_mut_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .messages
            .push(wait_all_message());

        assert!(update::refresh_subagent_cards(&mut state, pane));
        let view = wait_view(&state, pane);
        let ids: Vec<&str> = view.agents.iter().map(|a| a.agent_id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["sub-run", "sub-queued", "sub-pending"],
            "新 wait_agent 卡片不得包含已交付旧 run、空转 idle 或孙 agent 未交付报告"
        );

        // 等待期间 sub-run 跑完并把未交付标记清掉（模拟完成且已交付边界）：
        // 因它已经在 view.agents 里，必须保留并原地刷新为 completed，绝不从卡片消失。
        {
            let target = state.pane_mut_anywhere(pane).expect("pane");
            let run = target.lx.agents.by_agent_mut("sub-run").expect("sub-run");
            run.status = "completed".into();
            run.has_undelivered_report = false;
        }
        assert!(update::refresh_subagent_cards(&mut state, pane));
        let view_after = wait_view(&state, pane);
        let ids_after: Vec<&str> = view_after
            .agents
            .iter()
            .map(|a| a.agent_id.as_str())
            .collect();
        assert_eq!(ids_after, vec!["sub-run", "sub-queued", "sub-pending"]);
        assert_eq!(view_after.agents[0].status, "completed");
    }
}
