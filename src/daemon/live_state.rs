//! Daemon 运行中轮次的内存实时投影（`LiveTurnBuffer`）。
//!
//! 职责：
//! - 缓存尚未 `finish()` 落库的流式 `text`/`reasoning` 增量、在途工具卡片、loading 阶段、
//!   输出 token 统计与待处理的沙箱审批/`ask` 请求；
//! - 为新挂载终端或重连终端提供 `GET /api/sessions/:id/snapshot` 零丢失还原快照；
//! - 派生 `/resume` 列表展示所需的 [`SessionActivitySummary`] 与 [`SessionRunStatus`] 优先级。

use std::collections::BTreeMap;

use crate::config::ai::ModelSelection;

use super::protocol::{
    AttentionPrompt, LiveContextInjectionSnapshot, LivePartSnapshot, LiveToolSnapshot,
    LiveTurnSnapshot, SessionActivitySummary, SessionRunStatus,
};

/// 轮次登记时随 `LiveTurnBuffer` 一并初始化的权威工作模式快照，避免 `active.insert`
/// 与 `SessionExecutionStarted` 发布之间暴露默认的 `Build/0` 占位窗口。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveWorkModeSnapshot {
    pub work_mode: crate::chat::work_mode::WorkMode,
    pub work_mode_epoch: u64,
    pub plan_bound_docs: Vec<String>,
    pub pending_build_review: Option<crate::chat::work_mode::BuildReviewRequest>,
}

/// 单个正在运行的会话在 Daemon 内存中的实时状态投影。
#[derive(Debug, Clone)]
pub struct LiveTurnBuffer {
    pub session_id: String,
    pub workspace: String,
    pub title: String,
    pub generation: u64,
    pub assistant_message_id: String,
    pub assistant_sequence: i64,
    pub user_message_id: String,
    pub user_text: String,
    pub user_attachments: Vec<crate::db::chat::MessageAttachmentMeta>,
    pub subagent_report_json: Option<String>,
    pub turn_context: Option<String>,
    pub model_switch: Option<crate::db::chat::ModelSwitchRecord>,
    pub is_steered: bool,
    pub model: Option<ModelSelection>,
    pub started_at_ms: i64,
    pub phase_label: String,
    pub output_tokens: u64,
    pub context_tokens: Option<u64>,
    pub context_usage: Option<crate::db::chat::ContextUsageView>,
    pub parts: Vec<LivePartSnapshot>,
    pub tools: Vec<LiveToolSnapshot>,
    pub context_injections: Vec<LiveContextInjectionSnapshot>,
    pub pending_attentions: BTreeMap<String, AttentionPrompt>,
    pub work_mode: crate::chat::work_mode::WorkMode,
    pub work_mode_epoch: u64,
    pub plan_bound_docs: Vec<String>,
    pub pending_build_review: Option<crate::chat::work_mode::BuildReviewRequest>,
    pub trim_notices: Vec<crate::app::state::CompactNoticeView>,
}

impl LiveTurnBuffer {
    /// 创建一轮新的活跃内存投影。
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        session_id: String,
        workspace: String,
        title: String,
        generation: u64,
        user_message_id: String,
        user_text: String,
        assistant_message_id: String,
        assistant_sequence: i64,
        model: Option<ModelSelection>,
        started_at_ms: i64,
    ) -> Self {
        Self {
            session_id,
            workspace,
            title,
            generation,
            assistant_message_id,
            assistant_sequence,
            user_message_id,
            user_text,
            user_attachments: Vec::new(),
            subagent_report_json: None,
            turn_context: None,
            model_switch: None,
            is_steered: false,
            model,
            started_at_ms,
            phase_label: crate::ui::text::chat::LOADING_LABEL.to_string(),
            output_tokens: 0,
            context_tokens: None,
            context_usage: None,
            parts: Vec::new(),
            tools: Vec::new(),
            context_injections: Vec::new(),
            pending_attentions: BTreeMap::new(),
            work_mode: crate::chat::work_mode::WorkMode::Build,
            work_mode_epoch: 0,
            plan_bound_docs: Vec::new(),
            pending_build_review: None,
            trim_notices: Vec::new(),
        }
    }

    /// 按 ID 幂等记录本执行期已提交的锚定清理卡片。
    pub fn upsert_trim_notice(&mut self, notice: crate::app::state::CompactNoticeView) {
        if let Some(existing) = self.trim_notices.iter_mut().find(|n| n.id == notice.id) {
            *existing = notice;
        } else {
            self.trim_notices.push(notice);
        }
    }

    /// 合并一段流式正文或思考增量；同一 `(position, kind)` 追加拼接，不产生碎片块。
    pub fn apply_part_delta(
        &mut self,
        position: i64,
        kind: &str,
        delta: &str,
        now_ms: i64,
        completed_at_ms: Option<i64>,
    ) {
        if let Some(existing) = self
            .parts
            .iter_mut()
            .find(|p| p.position == position && p.kind == kind)
        {
            existing.content.push_str(delta);
            existing.ended_at_ms = Some(now_ms);
            if completed_at_ms.is_some() {
                existing.completed_at_ms = completed_at_ms;
            }
            return;
        }
        self.parts.push(LivePartSnapshot {
            position,
            kind: kind.to_string(),
            content: delta.to_string(),
            started_at_ms: Some(now_ms),
            ended_at_ms: Some(now_ms),
            completed_at_ms,
        });
        self.parts.sort_by_key(|p| p.position);
    }

    /// 插入或更新工具调用状态（按 `call_id` 去重，保持 `position` 有序）。
    pub fn upsert_tool(&mut self, tool: LiveToolSnapshot) {
        if let Some(existing) = self.tools.iter_mut().find(|t| t.call_id == tool.call_id) {
            *existing = tool;
        } else {
            self.tools.push(tool);
        }
        self.tools.sort_by_key(|t| t.position);
    }

    /// 更新当前轮次的阶段文案与输出 token 统计。
    pub fn set_phase(&mut self, phase_label: String, output_tokens: u64) {
        self.phase_label = phase_label;
        self.output_tokens = output_tokens;
    }

    /// 更新当前轮次最新一步的上下文占用与分项估算（总数或内容任一变化均返回 `true`）。
    pub fn set_context_usage(
        &mut self,
        context_tokens: u64,
        context_usage: Option<crate::db::chat::ContextUsageView>,
    ) -> bool {
        if self.context_tokens == Some(context_tokens) && self.context_usage == context_usage {
            return false;
        }
        self.context_tokens = Some(context_tokens);
        self.context_usage = context_usage;
        true
    }

    /// 登记一条待处理人工交互请求。
    pub fn raise_attention(&mut self, request_id: String, prompt: AttentionPrompt) {
        self.pending_attentions.insert(request_id, prompt);
    }

    /// 消解一条已处理的人工交互请求。
    pub fn resolve_attention(&mut self, request_id: &str) -> bool {
        self.pending_attentions.remove(request_id).is_some()
    }

    /// 推导 `/resume` 状态槽应展示的最高优先级状态：`NeedsApproval > NeedsInput > Running`。
    pub fn effective_status(&self) -> SessionRunStatus {
        let mut best = SessionRunStatus::Running;
        for prompt in self.pending_attentions.values() {
            let candidate = match prompt {
                AttentionPrompt::SandboxApproval { .. } => SessionRunStatus::NeedsApproval,
                AttentionPrompt::AskUser { .. } => SessionRunStatus::NeedsInput,
            };
            if candidate.priority() > best.priority() {
                best = candidate;
            }
        }
        best
    }

    /// 导出供 `GET /api/sessions/active` 与 `/resume` 列表展示的摘要。
    pub fn to_activity_summary(&self) -> SessionActivitySummary {
        SessionActivitySummary {
            session_id: self.session_id.clone(),
            workspace: self.workspace.clone(),
            title: self.title.clone(),
            status: self.effective_status(),
            generation: self.generation,
            started_at_ms: self.started_at_ms,
            phase_label: self.phase_label.clone(),
        }
    }

    /// 流中 steer / 后台汇报分段切换：将当前内存投影轮转到新的 user + assistant 片段，清空旧片段的 parts/tools。
    #[allow(clippy::too_many_arguments)]
    pub fn rotate_segment(
        &mut self,
        user_message_id: String,
        user_text: String,
        user_attachments: Vec<crate::db::chat::MessageAttachmentMeta>,
        subagent_report_json: Option<String>,
        is_steered: bool,
        assistant_message_id: String,
        assistant_sequence: i64,
        model: Option<ModelSelection>,
    ) {
        self.user_message_id = user_message_id;
        self.user_text = user_text;
        self.user_attachments = user_attachments;
        self.subagent_report_json = subagent_report_json;
        self.is_steered = is_steered;
        self.assistant_message_id = assistant_message_id;
        self.assistant_sequence = assistant_sequence;
        if model.is_some() {
            self.model = model;
        }
        self.turn_context = None;
        self.model_switch = None;
        self.parts.clear();
        self.tools.clear();
        self.context_injections.clear();
    }

    /// 记录一条轮中工具边界上下文注入（按 `id` 幂等覆盖并按 `position` 有序）。
    pub fn apply_context_injection(&mut self, item: LiveContextInjectionSnapshot) {
        if let Some(existing) = self
            .context_injections
            .iter_mut()
            .find(|current| current.id == item.id)
        {
            *existing = item;
        } else {
            self.context_injections.push(item);
            self.context_injections.sort_by_key(|entry| entry.position);
        }
    }

    /// 导出供中途挂载终端完整水合的内存快照。
    pub fn to_snapshot(&self) -> LiveTurnSnapshot {
        LiveTurnSnapshot {
            session_id: self.session_id.clone(),
            workspace: self.workspace.clone(),
            generation: self.generation,
            assistant_message_id: self.assistant_message_id.clone(),
            assistant_sequence: self.assistant_sequence,
            user_message_id: self.user_message_id.clone(),
            user_text: self.user_text.clone(),
            user_attachments: self.user_attachments.clone(),
            subagent_report_json: self.subagent_report_json.clone(),
            turn_context: self.turn_context.clone(),
            model_switch: self.model_switch.clone(),
            is_steered: self.is_steered,
            title: self.title.clone(),
            model: self.model.clone(),
            started_at_ms: self.started_at_ms,
            phase_label: self.phase_label.clone(),
            output_tokens: self.output_tokens,
            context_tokens: self.context_tokens,
            context_usage: self.context_usage,
            parts: self.parts.clone(),
            tools: self.tools.clone(),
            context_injections: self.context_injections.clone(),
            pending_attentions: self.pending_attentions.clone(),
            work_mode: self.work_mode,
            work_mode_epoch: self.work_mode_epoch,
            plan_bound_docs: self.plan_bound_docs.clone(),
            pending_build_review: self.pending_build_review.clone(),
            trim_notices: self.trim_notices.clone(),
        }
    }
}

#[cfg(test)]
mod tests;
