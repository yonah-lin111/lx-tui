//! Hybrid 外部 ACP Agent 展示状态（纯内存，事件层投递更新，渲染层只读）。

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

/// 单个外部 ACP Agent 实例的运行视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalAgentRunView {
    pub agent_id: String,
    pub provider: String,
    pub acp_session_id: String,
    pub title: String,
    pub cwd: String,
    pub model: Option<String>,
    pub status: ExternalAgentStatus,
    pub started_at_ms: i64,
    pub completed_at_ms: Option<i64>,
    pub live_activity: Option<String>,
    pub last_report: Option<String>,
    pub error_message: Option<String>,
    pub transcript: Vec<ExternalTranscriptItem>,
    /// 外部 Agent 上报的可选模型列表（模型选择器数据源）。
    pub available_models: Vec<AcpModelOption>,
}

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
            completed_at_ms: record.completed_at_ms,
            live_activity: None,
            last_report: record.last_report.clone(),
            error_message: record.error_message.clone(),
            transcript,
            available_models: Vec::new(),
        }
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

    /// 已运行时长（毫秒）；终态按 `completed_at_ms` 冻结。
    pub fn elapsed_ms(&self, now_ms: i64) -> i64 {
        let end = self.completed_at_ms.unwrap_or(now_ms);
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
        }
    }
}

/// `@` 面板 `External` Tab 使用的活跃外部实例轻量快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalAgentMentionEntry {
    pub agent_id: String,
    pub provider: String,
    pub title: String,
    pub status: ExternalAgentStatus,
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

    /// 插入或原地更新一条外部实例记录，并标记卡片待刷新。
    ///
    /// 流式更新与 DB 重载携带的空模型列表不得覆盖内存中已解析的非空列表
    /// （否则模型选择器会在下一次增量刷新后失去选项）。
    pub fn upsert_run(&mut self, mut run: ExternalAgentRunView) {
        if let Some(existing) = self.by_agent_mut(&run.agent_id) {
            if run.available_models.is_empty() && !existing.available_models.is_empty() {
                run.available_models = std::mem::take(&mut existing.available_models);
            }
            *existing = run;
        } else {
            self.runs.push(run);
        }
        self.cards_dirty = true;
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
