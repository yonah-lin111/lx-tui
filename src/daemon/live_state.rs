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
    pub is_steered: bool,
    pub model: Option<ModelSelection>,
    pub started_at_ms: i64,
    pub phase_label: String,
    pub output_tokens: u64,
    pub context_tokens: Option<u64>,
    pub parts: Vec<LivePartSnapshot>,
    pub tools: Vec<LiveToolSnapshot>,
    pub context_injections: Vec<LiveContextInjectionSnapshot>,
    pub pending_attentions: BTreeMap<String, AttentionPrompt>,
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
            is_steered: false,
            model,
            started_at_ms,
            phase_label: crate::ui::text::chat::LOADING_LABEL.to_string(),
            output_tokens: 0,
            context_tokens: None,
            parts: Vec::new(),
            tools: Vec::new(),
            context_injections: Vec::new(),
            pending_attentions: BTreeMap::new(),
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

    /// 更新当前轮次最新一步的上下文占用（仅在值变化时返回 `true`）。
    pub fn set_context_tokens(&mut self, context_tokens: u64) -> bool {
        if self.context_tokens == Some(context_tokens) {
            return false;
        }
        self.context_tokens = Some(context_tokens);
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
                AttentionPrompt::AskUser { .. } | AttentionPrompt::Preview { .. } => {
                    SessionRunStatus::NeedsInput
                }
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
            is_steered: self.is_steered,
            title: self.title.clone(),
            model: self.model.clone(),
            started_at_ms: self.started_at_ms,
            phase_label: self.phase_label.clone(),
            output_tokens: self.output_tokens,
            context_tokens: self.context_tokens,
            parts: self.parts.clone(),
            tools: self.tools.clone(),
            context_injections: self.context_injections.clone(),
            pending_attentions: self.pending_attentions.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_buffer_merges_parts_tracks_tools_and_ranks_attention_priority() {
        let mut buf = LiveTurnBuffer::new(
            "sess-1".into(),
            "/ws".into(),
            "Fix bug".into(),
            1,
            "u-1".into(),
            "please fix".into(),
            "a-1".into(),
            1,
            None,
            1_000,
        );
        assert_eq!(buf.effective_status(), SessionRunStatus::Running);

        buf.apply_part_delta(0, "reasoning", "think ", 1_010, None);
        buf.apply_part_delta(0, "reasoning", "more", 1_020, Some(1_020));
        buf.apply_part_delta(2, "text", "hello ", 1_050, None);
        buf.apply_part_delta(2, "text", "world", 1_060, None);
        assert_eq!(buf.parts.len(), 2);
        assert_eq!(buf.parts[0].content, "think more");
        assert_eq!(buf.parts[0].completed_at_ms, Some(1_020));
        assert_eq!(buf.parts[1].content, "hello world");

        buf.upsert_tool(LiveToolSnapshot {
            call_id: "call-1".into(),
            name: "read".into(),
            position: 1,
            arguments_json: "{\"path\":\"a.rs\"}".into(),
            status: "running".into(),
            summary_json: None,
            error: None,
            result_json: None,
        });
        buf.upsert_tool(LiveToolSnapshot {
            call_id: "call-1".into(),
            name: "read".into(),
            position: 1,
            arguments_json: "{\"path\":\"a.rs\"}".into(),
            status: "completed".into(),
            summary_json: Some("{\"lines\":10}".into()),
            error: None,
            result_json: Some("{\"ok\":true}".into()),
        });
        assert_eq!(buf.tools.len(), 1);
        assert_eq!(buf.tools[0].status, "completed");

        // AskUser -> NeedsInput；叠加 SandboxApproval -> 提升为 NeedsApproval。
        buf.raise_attention(
            "req-ask".into(),
            AttentionPrompt::AskUser {
                question: "Which env?".into(),
                options: vec!["dev".into(), "prod".into()],
                allow_custom: true,
            },
        );
        assert_eq!(buf.effective_status(), SessionRunStatus::NeedsInput);

        buf.raise_attention(
            "req-apr".into(),
            AttentionPrompt::SandboxApproval {
                command_preview: "rm -rf build".into(),
                reason: "outside sandbox".into(),
                cwd: "/ws".into(),
            },
        );
        assert_eq!(buf.effective_status(), SessionRunStatus::NeedsApproval);

        assert!(buf.resolve_attention("req-apr"));
        assert!(
            !buf.resolve_attention("req-apr"),
            "重复 resolve 应幂等返回 false"
        );
        assert_eq!(buf.effective_status(), SessionRunStatus::NeedsInput);

        assert!(buf.resolve_attention("req-ask"));
        assert_eq!(buf.effective_status(), SessionRunStatus::Running);

        // Preview -> NeedsInput，直到客户端提交或取消回执才恢复 Running。
        buf.raise_attention(
            "req-preview".into(),
            AttentionPrompt::Preview {
                round_index: 1,
                payload_json: r#"{"format":"grill_me","title":"R1","questions":[]}"#.into(),
            },
        );
        assert_eq!(buf.effective_status(), SessionRunStatus::NeedsInput);
        assert!(buf.resolve_attention("req-preview"));
        assert_eq!(buf.effective_status(), SessionRunStatus::Running);
    }
}
