//! 应用效应携带的请求参数结构体（从 `effects.rs` 按职责拆出）。

use std::path::PathBuf;

/// 被关闭窗格的资源释放快照（在 `Pane` 从 `AppState` 移除前采集）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasedPane {
    pub pane: crate::tiling::PaneId,
    pub session_id: Option<String>,
    pub workspace_cwd: Option<PathBuf>,
}

/// 撤销执行请求：目标身份、动作与回填所需的原文全部在发起时冻结。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindRequest {
    pub pane: crate::tiling::PaneId,
    pub session_id: String,
    pub target_user_message_id: String,
    pub expected_revision: u64,
    pub action: crate::app::state::RewindAction,
    /// 会话所属工作区键（DB 归属校验；不是执行 cwd）。
    pub workspace: PathBuf,
    pub input_at_open: String,
    pub user_text: String,
    pub operation_id: String,
}

/// 详情 composer 的撤销请求：在共享 `RewindRequest` 之外携带回投目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailRewindRequest {
    pub pane: crate::tiling::PaneId,
    pub target: crate::app::state::DetailTarget,
    pub operation_id: String,
    pub request: RewindRequest,
}

/// 一次压缩/报告请求：会话、冻结的 revision 与当前模型全部在发起时确定。
///
/// 请求是**独立请求**（不带工具、不落普通消息）；事件层用它装配请求并执行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactRequest {
    pub pane: crate::tiling::PaneId,
    /// 会话所属工作区键（DB 归属校验）。
    pub workspace: PathBuf,
    pub session_id: String,
    /// 发起时冻结的会话 revision（成功后提交时核对）。
    pub expected_revision: u64,
    /// 上一个生效检查点（增量范围起点）。
    pub base_checkpoint_id: Option<String>,
    /// 本次使用的模型快照（摘要请求与展示标签同源）。
    pub model: crate::db::chat::ModelSnapshot,
    /// 模型显示名（写入检查点的 `model_label`，UI 原样展示）。
    pub model_label: String,
    /// 独立摘要请求拼装与路由参数（复用同一套适配器与凭证，避免在事件层读盘覆盖）。
    pub transport: String,
    pub base_url: String,
    pub api_key: String,
    pub variant_params: Option<serde_json::Value>,
    pub idle_timeout_ms: u64,
    /// 幂等键（同一次压缩/报告的重复回执只写一次）。
    pub operation_id: String,
    /// 用途：上下文压缩或面板 `/report` 总结。
    pub kind: crate::db::chat::CompactKind,
    /// 报告备注（compact 为空）。
    pub note: String,
    /// 报告来源头（仅 `kind = Report`；提交时拼进持久化正文）。
    pub report_header: Option<String>,
    /// 报告发起时已提交的变更文件（最多展示 8 条）。
    pub report_changed_paths: Vec<String>,
    /// 变更文件总数（可能大于 `report_changed_paths.len()`）。
    pub report_changed_total: usize,
}

/// 一次 compact 撤销请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactRevertRequest {
    pub pane: crate::tiling::PaneId,
    pub workspace: PathBuf,
    pub session_id: String,
    pub checkpoint_id: String,
    /// 发起时冻结的会话 revision。
    pub expected_revision: u64,
    pub operation_id: String,
}

/// 一次模型切换撤销请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSwitchRevertRequest {
    pub pane: crate::tiling::PaneId,
    pub workspace: PathBuf,
    pub session_id: String,
    pub switch_id: String,
    pub expected_revision: u64,
    pub operation_id: String,
}

/// 一次 recap 删除请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecapDeleteRequest {
    pub pane: crate::tiling::PaneId,
    pub workspace: PathBuf,
    pub session_id: String,
    /// 被删 recap 挂接的 assistant 消息 id（表内唯一）。
    pub message_id: String,
    pub expected_revision: u64,
    pub operation_id: String,
}

/// 一次 `/usage` 快照生成/刷新请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageSnapshotRequest {
    pub pane: crate::tiling::PaneId,
    pub workspace: PathBuf,
    pub session_id: String,
    /// 挂接的最新已落库消息 id（表内唯一）。
    pub message_id: String,
    pub end_turn: i64,
    pub end_sequence: i64,
    pub context_tokens: Option<u64>,
    pub context_limit: Option<u64>,
}

/// 一次 `/usage` 卡片删除请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageDeleteRequest {
    pub pane: crate::tiling::PaneId,
    pub workspace: PathBuf,
    pub session_id: String,
    pub message_id: String,
    pub expected_revision: u64,
    pub operation_id: String,
}

/// 一次 `You run command`（用户 `!cmd`）记录删除请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserShellDeleteRequest {
    pub pane: crate::tiling::PaneId,
    pub workspace: PathBuf,
    pub session_id: String,
    pub message_id: String,
    pub expected_revision: u64,
    pub operation_id: String,
}
