//! Hybrid 外部 ACP Agent 展示状态（纯内存，事件层投递更新，渲染层只读）。

use crate::app::state::{
    AssistantStepView, ChatMessageView, ChatPartView, ExternalToolDetailView, LxChat, ToolCallView,
    ToolDetailView, ToolStatus,
};
use crate::chat::events::PartKind;
use crate::chat::hybrid::{AcpModelOption, ExternalAgentStatus, ExternalTranscriptItem};
use crate::db::chat::ExternalRunRecord;

use super::task::age_label;

/// 短 ID 显示长度上限（与主历史/提及卡片一致）。
const SHORT_ID_CHARS: usize = 12;

/// 截取稳定短 ID（安全按 UTF-8 字符切分）。
pub(crate) fn short_agent_id(agent_id: &str) -> &str {
    let trimmed = agent_id.trim();
    match trimmed.char_indices().nth(SHORT_ID_CHARS) {
        Some((idx, _)) => &trimmed[..idx],
        None => trimmed,
    }
}

/// 外部实例当前挂起的人工交互类型（权限审批 / 提问）。
///
/// 存在值即表示该实例正等待用户操作：列表与主卡片显示 `waiting`，
/// `hybrid_agent(action="wait")` 的倒计时同时冻结。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalWaitingKind {
    Permission,
    Question,
}

/// 单个外部 ACP Agent 实例的运行视图。
#[derive(Debug, Clone)]
pub struct ExternalAgentRunView {
    pub agent_id: String,
    pub provider: String,
    pub acp_session_id: String,
    pub title: String,
    pub cwd: String,
    pub model: Option<String>,
    pub status: ExternalAgentStatus,
    pub started_at_ms: i64,
    pub last_active_at_ms: Option<i64>,
    pub completed_at_ms: Option<i64>,
    pub live_activity: Option<String>,
    pub last_report: Option<String>,
    pub error_message: Option<String>,
    /// 由 transcript 合成的历史视图：与主历史共用渲染、折叠与量行。
    pub chat: LxChat,
    /// 外部 Agent 上报的可选模型列表（模型选择器数据源）。
    pub available_models: Vec<AcpModelOption>,
    /// 当前挂起的人工交互（有值即等待用户操作，`wait` 超时冻结）。
    pub waiting_interaction: Option<ExternalWaitingKind>,
    /// 本轮结果是否待 `hybrid_agent(action="wait")` 交付一次（纯内存只读投影，不落库）。
    /// 运行期空 `targets` `wait` 卡片据此纳入刚结束但尚未交付的实例，过滤已交付的旧 `Idle`/终态实例。
    pub wait_pending_delivery: bool,
}

impl PartialEq for ExternalAgentRunView {
    fn eq(&self, other: &Self) -> bool {
        self.agent_id == other.agent_id
            && self.provider == other.provider
            && self.acp_session_id == other.acp_session_id
            && self.title == other.title
            && self.cwd == other.cwd
            && self.model == other.model
            && self.status == other.status
            && self.started_at_ms == other.started_at_ms
            && self.last_active_at_ms == other.last_active_at_ms
            && self.completed_at_ms == other.completed_at_ms
            && self.live_activity == other.live_activity
            && self.last_report == other.last_report
            && self.error_message == other.error_message
            && self.available_models == other.available_models
            && self.waiting_interaction == other.waiting_interaction
            && self.wait_pending_delivery == other.wait_pending_delivery
            && self.chat.messages == other.chat.messages
            && self.chat.detail_expanded == other.chat.detail_expanded
            && self.chat.thinking_toggled == other.chat.thinking_toggled
            && self.chat.expanded_user_messages == other.chat.expanded_user_messages
            && self.chat.status.streaming == other.chat.status.streaming
            && self.chat.loading_frame == other.chat.loading_frame
    }
}

impl Eq for ExternalAgentRunView {}

impl ExternalAgentRunView {
    /// 由 SQLite 持久化记录构建内存展示视图（启动恢复或历史加载时调用）。
    pub fn from_record(record: &ExternalRunRecord) -> Self {
        let status =
            ExternalAgentStatus::parse(&record.status).unwrap_or(ExternalAgentStatus::Interrupted);
        let transcript =
            serde_json::from_str::<Vec<ExternalTranscriptItem>>(&record.transcript_json)
                .unwrap_or_default();
        Self {
            agent_id: record.agent_id.clone(),
            provider: record.provider.clone(),
            acp_session_id: record.acp_session_id.clone(),
            title: record.title.clone(),
            cwd: record.cwd.clone(),
            model: record.model.clone(),
            status,
            started_at_ms: record.created_at_ms,
            last_active_at_ms: Some(record.updated_at_ms),
            completed_at_ms: record.completed_at_ms,
            live_activity: None,
            last_report: record.last_report.clone(),
            error_message: record.error_message.clone(),
            chat: external_chat(&record.agent_id, &transcript, status),
            available_models: Vec::new(),
            waiting_interaction: None,
            wait_pending_delivery: false,
        }
    }

    /// 替换原始 ACP transcript 并重建历史视图；保留已有折叠状态。
    pub fn set_transcript(&mut self, transcript: &[ExternalTranscriptItem]) {
        let folds = (
            std::mem::take(&mut self.chat.detail_expanded),
            std::mem::take(&mut self.chat.thinking_toggled),
            std::mem::take(&mut self.chat.expanded_user_messages),
            self.chat.suppressed_prompt_header.take(),
        );
        self.chat = external_chat(&self.agent_id, transcript, self.status);
        self.chat.detail_expanded = folds.0;
        self.chat.thinking_toggled = folds.1;
        self.chat.expanded_user_messages = folds.2;
        self.chat.suppressed_prompt_header = folds.3;
    }

    /// 是否正在执行轮次。
    pub const fn is_running(&self) -> bool {
        self.status.is_running()
    }

    /// 是否仍持有活跃上下文（`running` 或 `idle`）。
    pub const fn is_active(&self) -> bool {
        self.status.is_active()
    }

    /// 短 ID（至多 12 字符）。
    pub fn short_id(&self) -> &str {
        short_agent_id(&self.agent_id)
    }

    /// 已运行时长（毫秒）；终态按 `completed_at_ms` 冻结，`Idle` 态按 `last_active_at_ms` 冻结，
    /// 仅 `Running` 态随 `now_ms` 实时推进，避免保活等待期把发呆时间算成运行耗时。
    pub fn elapsed_ms(&self, now_ms: i64) -> i64 {
        let end = match self.status {
            ExternalAgentStatus::Running => self.completed_at_ms.unwrap_or(now_ms),
            _ => self
                .completed_at_ms
                .or(self.last_active_at_ms)
                .unwrap_or(now_ms),
        };
        end.saturating_sub(self.started_at_ms).max(0)
    }

    /// 运行时长标签：`12s` / `1m 30s` / `2h 05m`。
    pub fn age_label(&self, now_ms: i64) -> String {
        age_label(self.elapsed_ms(now_ms))
    }

    /// 投影为 `@` 面板 `External` Tab 使用的轻量存活快照。
    pub fn to_mention_entry(&self) -> ExternalAgentMentionEntry {
        ExternalAgentMentionEntry {
            agent_id: self.agent_id.clone(),
            provider: self.provider.clone(),
            title: self.title.clone(),
            status: self.status,
            model: self.model.clone(),
            available_models: self.available_models.clone(),
        }
    }
}

/// 把 ACP transcript 合成为主历史可渲染的消息时间线。
///
/// 每个 `User` 项开启新一轮；其后的 `Thought` / `Text` / `ToolCall` / `Notice`
/// 进入同一 assistant 消息。消息 ID 只依赖 `agent_id + turn`，transcript 追加时
/// 折叠状态（按 message_id / call_id 记录）不会失效。
pub fn external_chat(
    agent_id: &str,
    transcript: &[ExternalTranscriptItem],
    status: ExternalAgentStatus,
) -> LxChat {
    let mut chat = LxChat::new();
    let running = status.is_running();
    let mut turn: i64 = 0;
    let mut users: usize = 0;

    for (item_index, item) in transcript.iter().enumerate() {
        let is_last = item_index.saturating_add(1) == transcript.len();
        match item {
            ExternalTranscriptItem::User { text } => {
                if users > 0 {
                    turn = turn.saturating_add(1);
                }
                users = users.saturating_add(1);
                let id = format!("ext:{agent_id}:u:{turn}");
                chat.messages.push(external_message(
                    id,
                    "user",
                    "complete",
                    turn,
                    vec![external_text_step(text)],
                ));
            }
            ExternalTranscriptItem::Thought {
                text,
                started_at_ms,
                ended_at_ms,
            } => {
                let index =
                    ensure_external_assistant(&mut chat, agent_id, turn, !is_last || !running);
                let completed =
                    (!is_last || !running).then(|| (*ended_at_ms).or(*started_at_ms).unwrap_or(0));
                let mut part = external_text_step(text);
                if let AssistantStepView::Part { part: view, .. } = &mut part {
                    view.kind = PartKind::Reasoning;
                    view.started_at_ms = *started_at_ms;
                    view.ended_at_ms = *ended_at_ms;
                    view.completed_at_ms = completed;
                }
                push_external_step(&mut chat, index, part);
            }
            ExternalTranscriptItem::Text { text } => {
                let index = ensure_external_assistant(&mut chat, agent_id, turn, false);
                push_external_step(&mut chat, index, external_text_step(text));
            }
            ExternalTranscriptItem::ToolCall {
                tool_call_id,
                title,
                kind,
                status,
                output,
            } => {
                let index = ensure_external_assistant(&mut chat, agent_id, turn, false);
                push_external_step(
                    &mut chat,
                    index,
                    AssistantStepView::Tool {
                        position: 0,
                        call: external_tool_call(
                            tool_call_id,
                            title,
                            kind.as_deref(),
                            status,
                            output.as_deref(),
                        ),
                    },
                );
            }
            ExternalTranscriptItem::Notice { text } => {
                let index = ensure_external_assistant(&mut chat, agent_id, turn, false);
                push_external_step(&mut chat, index, external_text_step(text));
            }
        }
    }

    // 最后一条 assistant 仍在运行则保持 streaming，其余一律完成。
    let last_assistant = chat
        .messages
        .iter()
        .rposition(|message| message.role == "assistant");
    for (index, message) in chat.messages.iter_mut().enumerate() {
        if message.role == "assistant" {
            message.status = if running && Some(index) == last_assistant {
                "streaming".to_string()
            } else {
                "complete".to_string()
            };
        }
    }
    chat.status.streaming = running;
    chat.follow_bottom = true;
    chat
}

fn ensure_external_assistant(
    chat: &mut LxChat,
    agent_id: &str,
    turn: i64,
    _completed: bool,
) -> usize {
    if let Some(index) = chat
        .messages
        .iter()
        .rposition(|message| message.role == "assistant")
        .filter(|index| {
            chat.messages
                .get(*index)
                .is_some_and(|m| m.turn_index == turn)
        })
    {
        return index;
    }
    let id = format!("ext:{agent_id}:a:{turn}");
    chat.messages.push(external_message(
        id,
        "assistant",
        "complete",
        turn,
        Vec::new(),
    ));
    chat.messages.len().saturating_sub(1)
}

fn push_external_step(chat: &mut LxChat, message_index: usize, mut step: AssistantStepView) {
    let Some(message) = chat.messages.get_mut(message_index) else {
        return;
    };
    let position = message.next_position();
    match &mut step {
        AssistantStepView::Part { position: slot, .. }
        | AssistantStepView::Tool { position: slot, .. }
        | AssistantStepView::Hook { position: slot, .. }
        | AssistantStepView::ContextInjection { position: slot, .. } => *slot = position,
    }
    message.steps.push(step);
}

fn external_message(
    id: String,
    role: &str,
    status: &str,
    turn: i64,
    steps: Vec<AssistantStepView>,
) -> ChatMessageView {
    ChatMessageView {
        id,
        sequence: turn.saturating_mul(2),
        kind: "chat".to_string(),
        role: role.to_string(),
        status: status.to_string(),
        turn_index: turn,
        shell: None,
        steps,
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        turn_output_tokens: None,
        decode_ms: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_context: None,
    }
}

fn external_text_step(text: &str) -> AssistantStepView {
    AssistantStepView::Part {
        position: 0,
        part: ChatPartView {
            kind: PartKind::Text,
            content: text.to_string(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        },
    }
}

/// 将外部 ACP 工具的 `(kind, title)` 归一化为主历史摘要组识别的工具名。
///
/// - `edit` / `write` 保留原生名字，按主 agent 规则不纳入 `» ...` 摘要组；
/// - `read` / `search` / `execute` / `fetch` 映射到对应摘要桶（`read N files` /
///   `searched for N patterns` / `ran N shell commands` / `searched the web`）；
/// - 其余回退到可读短名，纳入 `called <name>` 摘要桶。
fn external_summary_tool_name(kind: Option<&str>, title: &str) -> String {
    let raw_kind = kind.map(str::trim).unwrap_or("").to_ascii_lowercase();
    match raw_kind.as_str() {
        "edit" | "delete" | "move" => return "edit".to_string(),
        "write" => return "write".to_string(),
        "read" => return "read".to_string(),
        "search" => return "search".to_string(),
        "execute" => return "exec_command".to_string(),
        "fetch" => return "web_search".to_string(),
        _ => {}
    }
    let lower_title = title.trim().to_ascii_lowercase();
    let first_token = lower_title
        .split(|ch: char| ch.is_whitespace() || matches!(ch, ':' | '/' | '('))
        .find(|token| !token.is_empty())
        .unwrap_or("");
    match first_token {
        "edit" | "apply_patch" | "patch" | "delete" | "move" => "edit".to_string(),
        "write" | "create" => "write".to_string(),
        "read" | "view" | "cat" => "read".to_string(),
        "search" | "grep" | "glob" | "find" | "rg" | "list" | "ls" => "search".to_string(),
        "bash" | "sh" | "zsh" | "shell" | "exec" | "execute" | "run" | "command" | "terminal" => {
            "exec_command".to_string()
        }
        "web" | "fetch" | "webfetch" | "websearch" | "web_search" => "web_search".to_string(),
        _ => {
            if !raw_kind.is_empty() && raw_kind != "other" {
                raw_kind
            } else if !first_token.is_empty() {
                first_token.to_string()
            } else {
                "external_tool".to_string()
            }
        }
    }
}

fn external_tool_call(
    tool_call_id: &str,
    title: &str,
    kind: Option<&str>,
    status: &str,
    output: Option<&str>,
) -> ToolCallView {
    let name = external_summary_tool_name(kind, title);
    let mut call = ToolCallView::new(tool_call_id.to_string(), name, 0);
    call.status = match status.trim() {
        "pending" => ToolStatus::Pending,
        "running" | "in_progress" => ToolStatus::Running,
        "failed" => ToolStatus::Failed,
        "cancelled" | "canceled" => ToolStatus::Cancelled,
        "interrupted" => ToolStatus::Interrupted,
        _ => ToolStatus::Completed,
    };
    call.detail = Some(Box::new(ToolDetailView::External(ExternalToolDetailView {
        title: title.to_string(),
        kind: kind.map(str::to_string),
        status: status.to_string(),
        output: output.map(str::to_string),
    })));
    call
}

/// `@` 面板 `External` Tab 使用的活跃外部实例轻量快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalAgentMentionEntry {
    pub agent_id: String,
    pub provider: String,
    pub title: String,
    pub status: ExternalAgentStatus,
    /// 当前模型值（模型二级面板的圆点标记）。
    pub model: Option<String>,
    /// ACP 上报的模型列表（空表示未上报）。
    pub available_models: Vec<AcpModelOption>,
}

impl ExternalAgentMentionEntry {
    /// 短 ID（至多 12 字符）。
    pub fn short_id(&self) -> &str {
        short_agent_id(&self.agent_id)
    }

    /// 首行展示标签：`<short_id> [<provider>]`。
    pub fn display_label(&self) -> String {
        format!("{} [{}]", self.short_id(), self.provider)
    }

    /// 确认插入时写入 `@[refer-external](...)` 的目标串：`<agent_id>:<provider>`。
    pub fn reference_target(&self) -> String {
        format!("{}:{}", self.agent_id, self.provider)
    }
}

/// 当前窗格会话的外部 ACP Agent 集合。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalAgentsState {
    pub runs: Vec<ExternalAgentRunView>,
    /// 父消息里的 `hybrid_agent` 工具卡片待按运行态回填。
    pub cards_dirty: bool,
    /// `TaskPage::External` 稳定选中的 `agent_id`。
    pub selected_id: Option<String>,
}

impl ExternalAgentsState {
    /// 按精确 `agent_id` 查找。
    pub fn by_agent(&self, agent_id: &str) -> Option<&ExternalAgentRunView> {
        self.runs.iter().find(|run| run.agent_id == agent_id)
    }

    /// 按精确 `agent_id` 查找可变引用。
    pub fn by_agent_mut(&mut self, agent_id: &str) -> Option<&mut ExternalAgentRunView> {
        self.runs.iter_mut().find(|run| run.agent_id == agent_id)
    }

    /// 从旧运行视图迁回内存中保留的 UI 折叠/视图状态与已解析模型列表，
    /// 避免流式增量更新或全量重载把用户已展开的工具大折叠/思考/卡片重置收起。
    fn preserve_run_view_state(
        existing: &mut ExternalAgentRunView,
        next: &mut ExternalAgentRunView,
    ) {
        if next.available_models.is_empty() && !existing.available_models.is_empty() {
            next.available_models = std::mem::take(&mut existing.available_models);
        }
        next.chat.detail_expanded = std::mem::take(&mut existing.chat.detail_expanded);
        next.chat.thinking_toggled = std::mem::take(&mut existing.chat.thinking_toggled);
        next.chat.expanded_user_messages =
            std::mem::take(&mut existing.chat.expanded_user_messages);
        next.chat.suppressed_prompt_header = existing.chat.suppressed_prompt_header.take();
        next.chat.report_expand_steps = std::mem::take(&mut existing.chat.report_expand_steps);
    }

    /// 批量替换当前会话的外部实例列表，同时按 `agent_id` 迁移既有折叠/视图状态与模型列表。
    pub fn replace_runs(&mut self, mut runs: Vec<ExternalAgentRunView>) {
        let mut existing_by_id: std::collections::HashMap<String, ExternalAgentRunView> =
            std::mem::take(&mut self.runs)
                .into_iter()
                .map(|run| (run.agent_id.clone(), run))
                .collect();
        for run in &mut runs {
            if let Some(mut existing) = existing_by_id.remove(&run.agent_id) {
                Self::preserve_run_view_state(&mut existing, run);
            }
        }
        self.runs = runs;
        self.cards_dirty = true;
    }

    /// 插入或原地更新一条外部实例记录，并标记卡片待刷新。
    ///
    /// 流式更新与 DB 重载携带的空模型列表不得覆盖内存中已解析的非空列表
    /// （否则模型选择器会在下一次增量刷新后失去选项）。
    pub fn upsert_run(&mut self, mut run: ExternalAgentRunView) {
        if let Some(existing) = self.by_agent_mut(&run.agent_id) {
            Self::preserve_run_view_state(existing, &mut run);
            *existing = run;
        } else {
            self.runs.push(run);
        }
        self.cards_dirty = true;
    }

    /// 按状态筛选与查询词过滤后的真实下标序列。
    pub fn visible_indices(
        &self,
        filter: crate::app::state::AgentFilter,
        query: &str,
    ) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        self.runs
            .iter()
            .enumerate()
            .filter(|(_, run)| {
                filter.matches_external(run.status)
                    && (query.is_empty()
                        || run.agent_id.to_lowercase().contains(&query)
                        || run.short_id().to_lowercase().contains(&query)
                        || run.provider.to_lowercase().contains(&query)
                        || run.title.to_lowercase().contains(&query)
                        || run.status.as_str().contains(&query)
                        || run
                            .model
                            .as_deref()
                            .is_some_and(|model| model.to_lowercase().contains(&query)))
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// 当前正在执行轮次的外部实例数量。
    pub fn running_count(&self) -> usize {
        self.runs.iter().filter(|run| run.is_running()).count()
    }

    /// 当前仍处于活跃态（`running` / `idle`）的外部实例列表（按创建顺序）。
    pub fn active_runs(&self) -> Vec<&ExternalAgentRunView> {
        self.runs.iter().filter(|run| run.is_active()).collect()
    }

    /// 生成 `@` 面板 `External` Tab 的活跃实例快照（按创建顺序，过滤非活跃态）。
    pub fn mention_entries(&self) -> Vec<ExternalAgentMentionEntry> {
        self.runs
            .iter()
            .filter(|run| run.is_active())
            .map(ExternalAgentRunView::to_mention_entry)
            .collect()
    }

    /// 清空全部运行记录、脏标记与选中 ID。
    pub fn clear(&mut self) {
        self.runs.clear();
        self.cards_dirty = false;
        self.selected_id = None;
    }

    /// 是否没有任何外部运行记录。
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }
}
