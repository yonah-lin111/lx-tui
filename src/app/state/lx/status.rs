//! lx 页只读状态查询：历史内容判定、首页态与运行状态（`Idle` / `Working` / `Blocked`）映射。

use crate::detect::AgentState;

use super::{Lx, RequestState, task};

impl Lx {
    /// 当前会话是否存在可滚动的历史内容（对齐渲染层的 `HistorySource::has_history`）。
    pub fn has_history_content(&self) -> bool {
        !self.chat.messages.is_empty()
            || !self.chat.notices.is_empty()
            || !self.compact.is_empty()
            || self.compact.is_running()
            || !self.model_switch.is_empty()
            || !self.permission_switch.is_empty()
            || self.cwd_switch.switches.iter().any(|sw| {
                sw.source == crate::db::chat::CwdSwitchSource::Move
                    || (sw.source == crate::db::chat::CwdSwitchSource::User
                        && !sw.injected_prompt.trim().is_empty())
            })
            || !self.recap.is_empty()
            || !self.usage_cards.is_empty()
            || !self.hooks.is_empty()
    }

    /// 是否有挂起的 `ask` 面板或待答异步题（输入分支、标签页标记与 sweep 共用）。
    pub fn has_pending_ask(&self) -> bool {
        self.ask.is_some() || !self.async_asks.is_empty()
    }

    /// 是否停留在 lx 首页（未绑定会话、无历史记录、非加载中且无任务/审批/ask 接管）。
    pub fn is_home(&self) -> bool {
        self.chat.session_id.is_none()
            && self.chat.messages.is_empty()
            && self.chat.notices.is_empty()
            && self.compact.checkpoints.is_empty()
            && !self.compact.is_running()
            && !self.chat.loading_session
            && self.task.is_none()
            && self.approvals.is_empty()
            && self.ask.is_none()
    }

    /// 映射当前 lx 会话的运行状态（阻塞优先于运行，其余为空闲）。
    ///
    /// 与 `AppState::has_streaming_lx` / `advance_lx_loading` 保持同一活跃源集合：
    /// 主流式请求、加载中会话、本地 shell、主/详情 `/compact`、Web `/report`、
    /// `/recap`、主/详情 `/rewind`、后台任务、BTW 工作态、未停止时的运行中子代理、
    /// 外部 ACP 实例以及已显露的同步 Hook 均视为 `Working`。
    pub fn agent_state(&self) -> AgentState {
        let chat = &self.chat;
        let request_busy = chat.request.is_busy_for_session(chat.session_id.as_deref());
        let idle_streaming = matches!(chat.request, RequestState::Idle) && chat.status.streaming;
        let build_review_open = matches!(
            self.slash,
            Some(super::SlashPanel::BuildReview(ref panel)) if panel.request.is_some()
        );
        if self.has_pending_ask()
            || !self.approvals.is_empty()
            || build_review_open
            || self.agents.blocked_count() > 0
            || chat.status.blocked_subagents > 0
        {
            AgentState::Blocked
        } else if request_busy
            || idle_streaming
            || chat.loading_session
            || chat.has_running_shell()
            || self.compact.is_running()
            || self.web_report.is_some()
            || self.recap.pending.is_some()
            || self.rewind.is_executing()
            || self.detail_rewind.is_executing()
            || self.any_detail_compacting()
            || self.background_tasks > 0
            || self.btw.has_active_work()
            || (!chat.main_stopped && self.agents.running_count() > 0)
            || self.external_agents.running_count() > 0
            || self.hooks.has_visible_live_runs()
        {
            AgentState::Working
        } else {
            AgentState::Idle
        }
    }

    /// 后台面板当前是否停在 BTW 标签页。
    pub fn is_btw_tab(&self) -> bool {
        self.task
            .as_ref()
            .is_some_and(|page| page.tab == task::TaskTab::Btw)
    }

    /// 后台面板当前是否停在 Agents 标签页。
    pub fn is_agents_tab(&self) -> bool {
        self.task
            .as_ref()
            .is_some_and(|page| page.tab == task::TaskTab::Agents)
    }

    /// 后台面板当前是否停在 External 标签页。
    pub fn is_external_tab(&self) -> bool {
        self.task
            .as_ref()
            .is_some_and(|page| page.tab == task::TaskTab::External)
    }
}
