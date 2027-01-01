//! 聊天会话持久化：会话列表、轮次写入、流式 checkpoint 与终态提交。
//!
//! 所有读写以 `workspace + session` 双条件校验；`sequence` 只在写事务内递增，
//! `checkpoint`/`finish` 以 `status='streaming'` 更新，迟到事件不能覆盖终态。

pub mod attachment;
pub mod btw;
mod compact;
mod context_injection;
mod favorite;
mod finish;
mod fork;
mod hooks;
mod hybrid;
mod model_switch;
mod process;
mod recap;
pub mod rewind;
mod steer;
mod subagent;
mod tools;
mod usage;
mod usage_card;
mod user_shell;
mod view_map;

pub use attachment::{MessageAttachmentInput, MessageAttachmentKind, MessageAttachmentMeta};
pub use btw::{
    BtwAccepted, BtwBatchRecord, BtwRecipientCompletion, BtwRecipientRecord, BtwRecipientStart,
    BtwTargetSpec, BtwThreadRecord, BtwThreadSummary, BtwThreadView, QaAnchor,
};

pub use super::cwd_switch::{CwdSwitchCommit, CwdSwitchRecord, CwdSwitchSource};
pub use super::sandbox::{PermissionSwitchCommit, PermissionSwitchRecord};
pub use compact::{
    COMPACT_ACTIVE, COMPACT_REVERTED, CompactCheckpoint, CompactCommit, CompactCommitted,
    CompactKind, CompactRevert, CompletedPrefixCompactCommit,
};
pub use context_injection::{ContextInjectionRecord, StandaloneContextInjectionRecord};
pub use favorite::SessionFavoriteState;
pub use fork::{ForkedChatSession, copy_session_images};
pub use hooks::{HookContextRecord, HookEventDetail, HookEventInsert, HookEventRecord};
pub use hybrid::ExternalRunRecord;
pub use model_switch::{ModelSwitchCommit, ModelSwitchRecord};
pub use process::{NewProcess, OutputSnapshot, ProcessFinish, ProcessRecord};
pub use recap::{MessageRecap, RecapCommit};
pub use rewind::{
    FileAvailability, ImageRecord, ImageWrite, LatestTurn, NoticeRecord, ObservedWrite,
    OperationRecord, PathMutationWrite, PreparedTicket, RestorePath, RestorePlan, RewindCommit,
    RewindCommitted, TakeBackCommitted, TakeBackUnansweredTurn, TurnScopeRecord,
};
pub use steer::SteerSealStats;
pub use subagent::{
    ClaimedSubagentTurn, EnqueuedInput, PersistedInputItem, ReportPayload, SubagentCommitted,
    SubagentInputRecord, SubagentQueueState, SubagentRecord, SubagentReportRecord,
    SubagentTurnEnvelopeMeta, parse_input_dedupe_meta,
};
pub use tools::{
    INTERRUPTED_ERROR_CODE, MAX_TOOL_ARGUMENT_BYTES, MAX_TOOL_RESULT_BYTES, ToolCallRecord,
    ToolCallResult, ToolCallTicket, ToolTerminalStatus,
};
pub use usage::{
    CONTEXT_INPUT_ESTIMATE_VERSION, ContextInputEstimate, ContextUsageView, TrimAnchor, Usage,
};
pub use usage_card::*;
pub use user_shell::{MAX_USER_SHELL_OUTPUT_BYTES, UserShellCommitted, UserShellRecord};
pub use view_map::{
    chat_message_part_views, chat_message_tool_views, chat_message_views_to_db, chat_part_views,
};

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use super::{Database, DbError, Result, new_external_id, now_ms};

/// 会话列表条目（历史浮层展示用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub external_id: String,
    pub title: String,
    /// 首条用户消息的单行截断预览。
    pub first_user_message: String,
    /// 当前模型；纯本地命令会话没有模型（NULL，不是空串）。
    pub model_provider: Option<String>,
    pub model_id: Option<String>,
    pub variant: Option<String>,
    /// `active` / `closed`。
    pub status: String,
    /// 会话入口模式：`native` / `hybrid`（仅主对话有效）。
    pub entry_mode: String,
    pub updated_at_ms: i64,
    pub last_message_at_ms: i64,
    pub total_input_tokens: i64,
    pub total_output_tokens: i64,
    /// 是否收藏（DB v49；列表置顶排序）。
    pub is_favorite: bool,
    /// 收藏时刻（UTC 毫秒）；未收藏为 None。
    pub favorited_at_ms: Option<i64>,
}

/// 一轮消息的吞吐与墙钟快照（DB v34；旧库升级后为全 None）。
///
/// `output_tokens` 是整轮全部模型步的累计输出（含思考），与消息行
/// `output_tokens`（最后一步上下文占用口径）职责不同。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TurnStats {
    pub output_tokens: Option<i64>,
    pub decode_ms: Option<i64>,
    pub duration_ms: Option<i64>,
}

impl TurnStats {
    /// 三项全空（旧库行或未采集）。
    pub fn is_empty(&self) -> bool {
        self.output_tokens.is_none() && self.decode_ms.is_none() && self.duration_ms.is_none()
    }
}

/// 一条聊天消息的展示记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub external_id: String,
    pub sequence: i64,
    pub turn_index: i64,
    /// `chat` / `user_shell`。
    pub kind: String,
    /// `user` / `assistant`。
    pub role: String,
    /// `complete` / `streaming` / `interrupted` / `failed`。
    pub status: String,
    pub model_provider: Option<String>,
    pub model_id: Option<String>,
    pub variant: Option<String>,
    pub stop_reason: Option<String>,
    /// 失败原因码（如 `http 503`、`timeout`）；仅失败时有值。
    pub error_code: Option<String>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    pub cache_write_tokens: Option<i64>,
    pub created_at_ms: i64,
    pub completed_at_ms: Option<i64>,
    /// 整轮吞吐与墙钟快照（DB v34；旧库行为空）。
    pub turn_stats: TurnStats,
    /// 本用户轮冻结的增量运行上下文（DB v34；None 表示该轮无需重复环境）。
    pub turn_context: Option<String>,
    /// 本地命令的完整执行事实（仅 `kind == "user_shell"`）。
    pub user_shell: Option<UserShellRecord>,
    /// 子 agent 汇报（仅报告行非空）；原始 `subagent_report_json`。
    pub subagent_reports: Option<String>,
    /// 有序内容块（text / reasoning 交错保持原始顺序）。
    pub parts: Vec<ChatPart>,
    /// 该消息的工具调用（按 `(message_id, position)` 有序）；用户消息恒为空。
    pub tools: Vec<ToolCallRecord>,
    /// 该消息的附件元数据（按 `(message_id, position)` 有序；仅用户消息非空）。
    pub attachments: Vec<MessageAttachmentMeta>,
    /// 该消息的轮中工具边界上下文注入记录（按 `(message_id, position)` 有序；仅助手消息非空）。
    pub context_injections: Vec<ContextInjectionRecord>,
    /// 该助手消息最后有效模型步的输入构成估算（v59 新增；旧行或未采集为 None）。
    pub context_input_estimate: Option<ContextInputEstimate>,
}

/// 一条消息内的一个内容块。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatPart {
    pub position: i64,
    /// `text` / `reasoning`。
    pub kind: String,
    pub content: String,
    /// 供应商专属元数据（如 Anthropic thinking signature），原样往返。
    pub provider_metadata_json: Option<String>,
    /// 该 part 首个增量到达时刻（毫秒）；非流式写入（用户消息）为 None。
    pub started_at_ms: Option<i64>,
    /// 该 part 最后一个增量到达时刻（毫秒）；None 表示未知（老库/非流式）。
    pub ended_at_ms: Option<i64>,
    /// 该 part 显式完成时刻（毫秒）；仅 reasoning 使用，None 表示尚未完成或非思考块。
    pub completed_at_ms: Option<i64>,
}

/// `begin_turn` 的提交结果：一轮的完整落库标识。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnCommitted {
    pub session_id: String,
    pub user_message_id: String,
    pub assistant_message_id: String,
    pub turn_index: i64,
    /// user / assistant 在会话时间线上的显示序号（与提示共用编号空间）。
    pub user_sequence: i64,
    pub assistant_sequence: i64,
    /// 本轮提交后的会话 revision。
    pub revision: i64,
    /// 本轮落库时刻（两个消息与 session 共用），用于在线计算本轮耗时。
    pub created_at_ms: i64,
    /// 用户消息写入的附件元数据列表。
    pub attachments: Vec<MessageAttachmentMeta>,
    /// 本轮事务内因净模型/思考等级变化原子生成的锚定更新记录（仅真人独立提示词且相对基线有变化时为 `Some`）。
    pub model_switch: Option<ModelSwitchRecord>,
}

/// 开轮事务内用于原子计算模型更新与写入精确项目起点的上下文参数（design §5.3）。
#[derive(Debug, Clone)]
pub struct BeginTurnContext<'a> {
    /// 是否为真实独立用户提示词（仅 `true` 时比较基线并生成模型更新，且推进基线）。
    pub is_prompt_turn: bool,
    /// 新建会话时写入 `agent_session.cd_project_cwd` 的精确项目起点。
    pub cd_project_cwd: Option<&'a Path>,
    /// 本轮冻结目标模型身份（含展示名与 variant）；提供时事务内按净变化原子生成锚定模型更新。
    pub to_identity: Option<&'a crate::chat::agent::ModelIdentity>,
    /// 本轮有效目录与信任下预先加载的可信指令文件来源标签列表（事务外完成 IO）。
    pub instruction_sources: &'a [String],
    /// 基线模型 `(provider, model) -> display_name` 查找表（用于展示友好旧名，缺失时退回原始 `model_id`）。
    pub model_display_names: &'a std::collections::HashMap<(String, String), String>,
}

/// 发送一轮时的模型快照（写入 assistant message 与 session 选择三列）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSnapshot {
    pub provider: String,
    pub model: String,
    pub variant: Option<String>,
}

/// 一轮的最终结局；`finish` 据此写终态与 usage。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    Complete {
        stop_reason: Option<String>,
    },
    Interrupted,
    Failed {
        /// 裁剪后的稳定错误码；不含密钥或原始响应体。
        error_code: String,
    },
}

/// 历史列表分页大小。
pub const SESSION_PAGE_SIZE: usize = 50;

/// 单条消息正文最大字节数（防止异常响应撑爆库）。
pub(crate) const MAX_MESSAGE_BYTES: usize = 2 * 1024 * 1024;

/// 首条用户消息预览的最大字符数。
const PREVIEW_CHARS: usize = 120;

impl Database {
    /// 该会话是否为普通 native 会话（BTW/子会话不能当主会话打开）。
    pub fn is_native_session(&self, workspace: &Path, session_id: &str) -> Result<bool> {
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Ok(false);
        };
        let source: Option<String> = self
            .conn
            .query_row(
                "SELECT source FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![session_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?;
        Ok(source.as_deref() == Some("native"))
    }

    /// 该会话是否为旁路问答（`source='btw'`）：不能当主会话展示/恢复。
    pub fn is_btw_session(&self, workspace: &Path, session_id: &str) -> Result<bool> {
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Ok(false);
        };
        let source: Option<String> = self
            .conn
            .query_row(
                "SELECT source FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![session_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?;
        Ok(source.as_deref() == Some("btw"))
    }

    /// 加载单个会话及全部有序消息（含 parts 与工具调用）；跨工作区或不存在返回 None。
    /// 消息、parts、tools 各一次批量查询（不逐消息 N+1），按 `position` 关联到所属消息。
    pub fn load_chat_session(
        &self,
        workspace: &Path,
        session_id: &str,
    ) -> Result<Option<Vec<ChatMessage>>> {
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Ok(None);
        };
        let owned: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![session_id, workspace_external],
                |row| row.get(0),
            )
            .optional()?;
        if owned.is_none() {
            return Ok(None);
        }
        let mut statement = self.conn.prepare(
            r#"SELECT external_id, sequence, turn_index, role, status, model_provider, model_id,
                      variant, stop_reason, error_code, input_tokens, output_tokens,
                      cache_read_tokens, cache_write_tokens, created_at_ms, completed_at_ms,
                      kind, user_shell_json, subagent_report_json,
                      turn_output_tokens, decode_ms, turn_duration_ms, turn_context,
                      context_input_estimate_json
               FROM agent_message WHERE session_id = ?1 ORDER BY sequence"#,
        )?;
        let mut messages: Vec<ChatMessage> = statement
            .query_map(params![session_id], |row| {
                let json: Option<String> = row.get(17)?;
                let subagent_reports: Option<String> = row.get(18)?;
                let estimate_json: Option<String> = row.get(23)?;
                Ok(ChatMessage {
                    external_id: row.get(0)?,
                    sequence: row.get(1)?,
                    turn_index: row.get(2)?,
                    kind: row.get(16)?,
                    role: row.get(3)?,
                    status: row.get(4)?,
                    model_provider: row.get(5)?,
                    model_id: row.get(6)?,
                    variant: row.get(7)?,
                    stop_reason: row.get(8)?,
                    error_code: row.get(9)?,
                    input_tokens: row.get(10)?,
                    output_tokens: row.get(11)?,
                    cache_read_tokens: row.get(12)?,
                    cache_write_tokens: row.get(13)?,
                    created_at_ms: row.get(14)?,
                    completed_at_ms: row.get(15)?,
                    turn_stats: TurnStats {
                        output_tokens: row.get(19)?,
                        decode_ms: row.get(20)?,
                        duration_ms: row.get(21)?,
                    },
                    turn_context: row.get(22)?,
                    user_shell: json.as_deref().and_then(UserShellRecord::from_json),
                    subagent_reports,
                    parts: Vec::new(),
                    tools: Vec::new(),
                    attachments: Vec::new(),
                    context_injections: Vec::new(),
                    context_input_estimate: estimate_json
                        .as_deref()
                        .and_then(ContextInputEstimate::from_json),
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut parts_statement = self.conn.prepare(
            r#"SELECT message_id, position, kind, content, provider_metadata_json,
                      started_at_ms, ended_at_ms, completed_at_ms
               FROM agent_message_part WHERE message_id IN (
                   SELECT external_id FROM agent_message WHERE session_id = ?1
               ) ORDER BY message_id, position"#,
        )?;
        let mut by_message: std::collections::HashMap<String, Vec<ChatPart>> =
            std::collections::HashMap::new();
        let rows = parts_statement.query_map(params![session_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                ChatPart {
                    position: row.get(1)?,
                    kind: row.get(2)?,
                    content: row.get(3)?,
                    provider_metadata_json: row.get(4)?,
                    started_at_ms: row.get(5)?,
                    ended_at_ms: row.get(6)?,
                    completed_at_ms: row.get(7)?,
                },
            ))
        })?;
        for row in rows {
            let (message, part) = row?;
            by_message.entry(message).or_default().push(part);
        }
        // 工具调用同样一次批量读取，避免逐消息查询。
        let mut tools_statement = self.conn.prepare(
            r#"SELECT call_id, message_id, name, arguments_json, position, status,
                      result_json, error_text, started_at_ms, completed_at_ms, duration_ms,
                      model_output, provider_metadata_json, context_cleared_at_ms,
                      context_trim_anchor_json
               FROM agent_tool_call WHERE session_id = ?1
               ORDER BY message_id, position"#,
        )?;
        let mut tools_by_message: std::collections::HashMap<String, Vec<ToolCallRecord>> =
            std::collections::HashMap::new();
        let rows = tools_statement.query_map(params![session_id], tools::read_tool_call_record)?;
        for row in rows {
            let tool = row?;
            tools_by_message
                .entry(tool.message_id.clone())
                .or_default()
                .push(tool);
        }
        let mut attachments_by_message =
            attachment::load_attachments_by_session(&self.conn, session_id)?;
        let mut injections_by_message =
            context_injection::load_context_injections_by_session(&self.conn, session_id)?;
        for message in &mut messages {
            if let Some(parts) = by_message.remove(&message.external_id) {
                message.parts = parts;
            }
            if let Some(tools) = tools_by_message.remove(&message.external_id) {
                message.tools = tools;
            }
            if let Some(attachments) = attachments_by_message.remove(&message.external_id) {
                message.attachments = attachments;
            }
            if let Some(injections) = injections_by_message.remove(&message.external_id) {
                message.context_injections = injections;
            }
        }
        Ok(Some(messages))
    }

    /// 开启一轮：同事务写入 user message（含 text part）与 streaming assistant message；
    /// 首轮先建 session；失败整事务回滚，空草稿由应用层拦截。
    pub fn begin_turn(
        &self,
        workspace: &Path,
        existing_session: Option<&str>,
        user_text: &str,
        model: &ModelSnapshot,
    ) -> Result<TurnCommitted> {
        self.begin_turn_with_attachments(workspace, existing_session, user_text, &[], model)
    }

    /// 开启一轮（支持附件，默认 `native` 模式）。
    pub fn begin_turn_with_attachments(
        &self,
        workspace: &Path,
        existing_session: Option<&str>,
        user_text: &str,
        attachments: &[MessageAttachmentInput],
        model: &ModelSnapshot,
    ) -> Result<TurnCommitted> {
        self.begin_turn_with_attachments_and_mode(
            workspace,
            existing_session,
            user_text,
            attachments,
            model,
            "native",
        )
    }

    /// 开启一轮（支持附件与入口模式）：同事务写入 user message、attachments、text part 与 streaming assistant；
    /// 首轮先建 session 并落盘 `entry_mode`（`native` / `hybrid`）；文本与附件均为空才拒绝。
    pub fn begin_turn_with_attachments_and_mode(
        &self,
        workspace: &Path,
        existing_session: Option<&str>,
        user_text: &str,
        attachments: &[MessageAttachmentInput],
        model: &ModelSnapshot,
        entry_mode: &str,
    ) -> Result<TurnCommitted> {
        let empty_names = std::collections::HashMap::new();
        self.begin_turn_with_context(
            workspace,
            existing_session,
            user_text,
            attachments,
            model,
            entry_mode,
            &BeginTurnContext {
                is_prompt_turn: true,
                cd_project_cwd: None,
                to_identity: None,
                instruction_sources: &[],
                model_display_names: &empty_names,
            },
        )
    }

    /// 开启一轮（完整契约）：单事务内写入 `cd_project_cwd`、`is_prompt_turn`、user(`N`)、assistant(`N+1`)，
    /// 并在真人独立提示词相对上次真人轮基线发生净变化时原子写入锚定 `agent_model_switch`(`N+2`, `after_user_sequence = N`)。
    #[allow(clippy::too_many_arguments)]
    pub fn begin_turn_with_context(
        &self,
        workspace: &Path,
        existing_session: Option<&str>,
        user_text: &str,
        attachments: &[MessageAttachmentInput],
        model: &ModelSnapshot,
        entry_mode: &str,
        ctx: &BeginTurnContext<'_>,
    ) -> Result<TurnCommitted> {
        let entry_mode = if entry_mode == "hybrid" {
            "hybrid"
        } else {
            "native"
        };
        if user_text.trim().is_empty() && attachments.is_empty() {
            return Err(DbError::InvalidDraft);
        }
        if user_text.len() > MAX_MESSAGE_BYTES {
            return Err(DbError::MessageTooLarge);
        }
        self.ensure_workspace(workspace)?;
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let now = now_ms();
        let transaction = self.write_transaction()?;
        // 校验 session 归属并读取下一个 sequence/turn。sequence 与独立提示共用编号空间，
        // 必须联合取号；轮次身份仍以稳定 user message id 为准，不依赖可复用的 turn_index。
        let (session_id, next_sequence, turn_index, revision) = match existing_session {
            Some(session_id) => {
                let row: Option<(i64, i64)> = transaction
                    .query_row(
                        r#"SELECT
                               COALESCE(MAX(turn_index) + 1, 0),
                               COALESCE((SELECT revision FROM agent_session WHERE external_id = ?1), 0)
                           FROM agent_message WHERE session_id = ?1"#,
                        params![session_id],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                let Some((turn_index, revision)) = row else {
                    return Err(DbError::SessionMissing);
                };
                let next_sequence = next_session_sequence(&transaction, session_id)?;
                // 双条件归属校验：session 必须属于该 workspace。
                let owned: Option<i64> = transaction
                    .query_row(
                        "SELECT id FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                        params![session_id, workspace_external],
                        |row| row.get(0),
                    )
                    .optional()?;
                if owned.is_none() {
                    return Err(DbError::SessionMissing);
                }
                (session_id.to_string(), next_sequence, turn_index, revision)
            }
            None => {
                let session_id = new_external_id("sess");
                let display_text =
                    crate::chat::strip_references_from_inputs(user_text, attachments);
                let image_count = attachments
                    .iter()
                    .filter(|att| att.kind == MessageAttachmentKind::Image)
                    .count();
                let first_label = attachments.first().map(|att| att.label.as_str());
                let title =
                    compute_initial_title(&display_text, user_text, image_count, first_label, 60);
                let preview = compute_initial_title(
                    &display_text,
                    user_text,
                    image_count,
                    first_label,
                    PREVIEW_CHARS,
                );
                let cd_project_str = ctx
                    .cd_project_cwd
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(super::path_string);
                transaction.execute(
                    r#"INSERT INTO agent_session
                           (external_id, workspace_id, source, entry_mode, title, first_user_message,
                            model_provider, model_id, variant, cd_project_cwd, status, archived,
                            created_at_ms, updated_at_ms, last_message_at_ms)
                       VALUES (?1, ?2, 'native', ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'active', 0,
                               ?10, ?10, ?10)"#,
                    params![
                        session_id,
                        workspace_external,
                        entry_mode,
                        title,
                        preview,
                        model.provider,
                        model.model,
                        model.variant,
                        cd_project_str,
                        now,
                    ],
                )?;
                (session_id, 0, 0, 0)
            }
        };
        // 在插入本轮消息之前读取上一独立真人轮基线（避免读到自己）。
        let baseline = if existing_session.is_some() && ctx.is_prompt_turn {
            model_switch::last_prompt_model_in_session(&transaction, &session_id)?
        } else {
            None
        };
        let user_message_id = new_external_id("msg");
        let is_prompt_int: i64 = i64::from(ctx.is_prompt_turn);
        transaction.execute(
            r#"INSERT INTO agent_message
                   (external_id, session_id, sequence, turn_index, role, status,
                    is_prompt_turn, created_at_ms)
               VALUES (?1, ?2, ?3, ?4, 'user', 'complete', ?5, ?6)"#,
            params![
                user_message_id,
                session_id,
                next_sequence,
                turn_index,
                is_prompt_int,
                now
            ],
        )?;
        transaction.execute(
            r#"INSERT INTO agent_message_part
                   (external_id, message_id, position, kind, content, created_at_ms)
               VALUES (?1, ?2, 0, 'text', ?3, ?4)"#,
            params![new_external_id("part"), user_message_id, user_text, now],
        )?;
        let attachment_metas = attachment::insert_attachments(
            &transaction,
            &session_id,
            &user_message_id,
            attachments,
        )?;
        let assistant_message_id = new_external_id("msg");
        transaction.execute(
            r#"INSERT INTO agent_message
                   (external_id, session_id, sequence, turn_index, role, status,
                    model_provider, model_id, variant, created_at_ms)
               VALUES (?1, ?2, ?3, ?4, 'assistant', 'streaming', ?5, ?6, ?7, ?8)"#,
            params![
                assistant_message_id,
                session_id,
                next_sequence + 1,
                turn_index,
                model.provider,
                model.model,
                model.variant,
                now,
            ],
        )?;
        // 真人独立提示词且相对基线存在稳定身份净变化时，同事务在 N+2 原子写入锚定更新（after_user_sequence = N）。
        let committed_switch = if ctx.is_prompt_turn
            && let Some(before) = baseline.as_ref()
            && before != model
            && let Some(to_identity) = ctx.to_identity
        {
            let from_name = ctx
                .model_display_names
                .get(&(before.provider.clone(), before.model.clone()))
                .cloned()
                .unwrap_or_else(|| before.model.clone());
            let from_label = match before.variant.as_deref().filter(|v| !v.is_empty()) {
                Some(v) => format!("{from_name} ({v})"),
                None => from_name,
            };
            let updated_sources = crate::chat::agent::compute_updated_sources(
                Some(before),
                model,
                !ctx.instruction_sources.is_empty(),
            );
            let injected_prompt = crate::chat::agent::render_anchored_model_update(
                before,
                Some(&from_label),
                to_identity,
                &updated_sources,
                ctx.instruction_sources,
            );
            Some(model_switch::insert_anchored_model_switch_in_tx(
                &transaction,
                &session_id,
                next_sequence + 2,
                next_sequence,
                before,
                model,
                Some(from_label),
                to_identity.display_name.clone(),
                updated_sources,
                injected_prompt,
                now,
            )?)
        } else {
            None
        };
        // 首轮把 session 的当前选择同步为该轮模型（后续 /model 覆盖这三列）。
        if existing_session.is_some() {
            update_session_selection(&transaction, &session_id, &workspace_external, model, now)?;
        }
        // 新一轮在 BeginChatTurn 事务内建立文件 scope：只有它完整封口才允许文件恢复。
        rewind::begin_turn_scope(&transaction, &session_id, &user_message_id, now)?;
        let revision = revision.saturating_add(1);
        transaction.execute(
            "UPDATE agent_session SET updated_at_ms = ?1, last_message_at_ms = ?1, revision = ?2 WHERE external_id = ?3",
            params![now, revision, session_id],
        )?;
        transaction.commit()?;
        Ok(TurnCommitted {
            session_id,
            user_message_id,
            assistant_message_id,
            turn_index,
            user_sequence: next_sequence,
            assistant_sequence: next_sequence + 1,
            revision,
            created_at_ms: now,
            attachments: attachment_metas,
            model_switch: committed_switch,
        })
    }

    /// 读取指定会话中的图片附件真实字节（从本地存储路径加载处理）。
    pub fn load_image_payloads(
        &self,
        workspace: &Path,
        session_id: &str,
        attachment_ids: &[&str],
    ) -> Result<std::collections::HashMap<String, Vec<u8>>> {
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Err(DbError::WorkspaceMissing);
        };
        attachment::load_image_payloads(&self.conn, &workspace_external, session_id, attachment_ids)
    }

    /// 读取所有仍被数据库附件引用的本地文件路径集合。
    pub fn referenced_attachment_paths(&self) -> Result<std::collections::HashSet<String>> {
        attachment::load_referenced_attachment_paths(&self.conn)
    }

    /// 流式 checkpoint：用完整 parts 快照幂等覆盖 streaming assistant 的内容。
    ///
    /// 只在 `status='streaming'` 时生效；迟到 checkpoint 不能覆盖终态。
    /// 快照保留 app 传入的 position 与 `completed_at_ms`，且不删除也不覆盖
    /// `agent_tool_call` 行（工具行另有自己的事务）。
    pub fn checkpoint(
        &self,
        workspace: &Path,
        assistant_message_id: &str,
        parts: &[ChatPart],
    ) -> Result<()> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let now = now_ms();
        let transaction = self.write_transaction()?;
        let session_id =
            ensure_streaming_message(&transaction, &workspace_external, assistant_message_id)?;
        replace_parts(&transaction, assistant_message_id, parts, now)?;
        transaction.execute(
            "UPDATE agent_session SET updated_at_ms = ?1 WHERE external_id = ?2",
            params![now, session_id],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// 更新已保存会话的当前模型选择（`/model` 在已有 session 上生效）。
    pub fn set_chat_session_model(
        &self,
        workspace: &Path,
        session_id: &str,
        model: &ModelSnapshot,
    ) -> Result<()> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let transaction = self.write_transaction()?;
        update_session_selection(
            &transaction,
            session_id,
            &workspace_external,
            model,
            now_ms(),
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// 重命名会话（双条件校验）。
    pub fn rename_chat_session(
        &self,
        workspace: &Path,
        session_id: &str,
        title: &str,
    ) -> Result<()> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let title = single_line_preview(title, 200);
        // 改名只改标题，不动 `updated_at_ms`：改备注不是对话活动，不该把该会话
        // 顶到"最近活动"列表最前（opencode 同款：备注名不影响排序）。
        let updated = self.conn.execute(
            "UPDATE agent_session SET title = ?1 WHERE external_id = ?2 AND workspace_id = ?3",
            params![title, session_id, workspace_external],
        )?;
        if updated == 0 {
            return Err(DbError::SessionMissing);
        }
        Ok(())
    }

    /// 条件重命名会话：仅当数据库中的当前 `title` 仍等于 `expected_title` 时更新为 `new_title`
    /// （供后台自动标题生成使用，防止覆盖用户在生成期间执行的手动 `/rename`）。
    pub fn rename_chat_session_if_title_matches(
        &self,
        workspace: &Path,
        session_id: &str,
        expected_title: &str,
        new_title: &str,
    ) -> Result<bool> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let new_title = single_line_preview(new_title, 200);
        if new_title.is_empty() {
            return Ok(false);
        }
        let updated = self.conn.execute(
            "UPDATE agent_session SET title = ?1 WHERE external_id = ?2 AND workspace_id = ?3 AND title = ?4",
            params![new_title, session_id, workspace_external, expected_title],
        )?;
        Ok(updated > 0)
    }

    /// 递归收集全部后代子会话 ID（广度优先，父先子后；最多 8 层防环）。
    pub fn descendant_session_ids(&self, session_id: &str) -> Result<Vec<String>> {
        let mut statement = self.conn.prepare(
            "WITH RECURSIVE tree(child, depth) AS (SELECT child_session_id, 1 FROM agent_subagent WHERE parent_session_id = ?1 UNION ALL SELECT a.child_session_id, t.depth + 1 FROM agent_subagent a JOIN tree t ON a.parent_session_id = t.child WHERE t.depth < 8) SELECT child FROM tree",
        )?;
        let rows = statement.query_map(params![session_id], |row| row.get(0))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }

    /// 删除会话：双条件校验后级联删除全部后代子会话（连带消息/parts/工具/关系行）。
    pub fn delete_chat_session(&self, workspace: &Path, session_id: &str) -> Result<()> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let descendants = self.descendant_session_ids(session_id)?;
        let transaction = self.write_transaction()?;
        for child in descendants.iter().rev() {
            transaction.execute(
                "DELETE FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![child, workspace_external],
            )?;
        }
        let updated = transaction.execute(
            "DELETE FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
            params![session_id, workspace_external],
        )?;
        if updated == 0 {
            return Err(DbError::SessionMissing);
        }
        transaction.commit()?;
        for child in std::iter::once(session_id.to_string()).chain(descendants) {
            crate::platform::remove_session_images(&child);
            crate::platform::remove_session_tool_outputs(&child);
        }
        Ok(())
    }

    /// 会话的最近模型选择（恢复会话时回填窗格状态）。
    pub fn chat_session_model(
        &self,
        workspace: &Path,
        session_id: &str,
    ) -> Result<Option<ModelSnapshot>> {
        let Some(external) = self.workspace_external_id(workspace)? else {
            return Ok(None);
        };
        // 模型列可为 NULL（纯本地命令会话）；只有 provider 与 model 都存在才算有效选择。
        user_shell::session_model(&self.conn, &external, session_id)
    }

    /// 读取指定会话当前的标题（恢复会话时回填输入框顶边框标题胶囊）。
    pub fn chat_session_title(&self, workspace: &Path, session_id: &str) -> Result<Option<String>> {
        let Some(external) = self.workspace_external_id(workspace)? else {
            return Ok(None);
        };
        Ok(self
            .conn
            .query_row(
                "SELECT title FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![session_id, external],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .filter(|title| !title.trim().is_empty()))
    }

    /// 为尚未发起首轮对话的空白窗格创建一个根会话（供 `/review` 等后台子代理入口挂靠）。
    pub fn create_empty_chat_session(
        &self,
        workspace_path: &Path,
        entry_mode: &str,
        title: &str,
        model: Option<&ModelSnapshot>,
    ) -> Result<String> {
        let now = now_ms();
        let transaction = self.write_transaction()?;
        let preferred_name = workspace_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace");
        let workspace_external = super::workspace_active::ensure_workspace_id_in_tx(
            &transaction,
            workspace_path,
            preferred_name,
        )?;
        let session_id = new_external_id("sess");
        let clean_title = single_line_preview(title, 60);
        let provider = model.map(|m| m.provider.as_str());
        let model_id = model.map(|m| m.model.as_str());
        let variant = model.and_then(|m| m.variant.as_deref());
        transaction.execute(
            r#"INSERT INTO agent_session
                   (external_id, workspace_id, source, entry_mode, title, first_user_message,
                    model_provider, model_id, variant, status, archived,
                    created_at_ms, updated_at_ms, last_message_at_ms)
               VALUES (?1, ?2, 'native', ?3, ?4, ?4, ?5, ?6, ?7, 'active', 0,
                       ?8, ?8, ?8)"#,
            params![
                session_id,
                workspace_external,
                entry_mode,
                clean_title,
                provider,
                model_id,
                variant,
                now,
            ],
        )?;
        transaction.commit()?;
        Ok(session_id)
    }

    /// 异常重启恢复：把遗留 `streaming` assistant 标记为 `interrupted`，
    /// 同事务补齐 reasoning part 的完成时刻；保留最后 checkpoint 的 parts。
    /// 幂等：第二次调用不再改动任何行，返回 0。
    pub fn recover_interrupted_streams(&self, sessions: &[String]) -> Result<usize> {
        if sessions.is_empty() {
            return Ok(0);
        }
        let now = now_ms();
        let transaction = self.write_transaction()?;
        let mut updated = 0usize;
        for session in sessions {
            updated += transaction.execute(
                "UPDATE agent_message
                 SET status = 'interrupted',
                     error_code = COALESCE(error_code, 'process_exited'),
                     completed_at_ms = ?1
                 WHERE status = 'streaming' AND session_id = ?2",
                params![now, session],
            )?;
            // 遗留 streaming 消息的思考块按 `COALESCE(ended_at_ms, now)` 封闭。
            transaction.execute(
                r#"UPDATE agent_message_part
                   SET completed_at_ms = COALESCE(ended_at_ms, ?1)
                   WHERE kind = 'reasoning' AND completed_at_ms IS NULL
                     AND message_id IN (
                         SELECT external_id FROM agent_message
                         WHERE status = 'interrupted' AND session_id = ?2
                     )"#,
                params![now, session],
            )?;
            // 崩溃/重启恢复后清理遗留的活跃轮临时压缩游标，重载时从完整原始记录重新装配。
            transaction.execute(
                "DELETE FROM agent_turn_compact_cursor WHERE session_id = ?1",
                params![session],
            )?;
        }
        transaction.commit()?;
        Ok(updated)
    }

    /// 供检查读取的连接引用（仅 db 模块内部与测试使用）。
    #[cfg(test)]
    pub(crate) fn connection(&self) -> &Connection {
        &self.conn
    }
}

/// 校验目标消息仍为 streaming 且属于该 workspace；返回 session external id。
fn ensure_streaming_message(
    transaction: &Connection,
    workspace_external: &str,
    assistant_message_id: &str,
) -> Result<String> {
    let row: Option<(String, String)> = transaction
        .query_row(
            r#"SELECT m.session_id, m.status FROM agent_message m
               JOIN agent_session s ON s.external_id = m.session_id
               WHERE m.external_id = ?1 AND s.workspace_id = ?2"#,
            params![assistant_message_id, workspace_external],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match row {
        Some((session_id, status)) if status == "streaming" => Ok(session_id),
        Some(_) => Err(DbError::MessageNotStreaming),
        None => Err(DbError::SessionMissing),
    }
}

/// 用完整快照替换消息 parts：先删旧再按传入 position 插入，保留时间线位置。
///
/// 位置由调用方（app 步骤时间线）分配，写入前逐条校验该消息内不重复；
/// 重复或负值返回 `PositionConflict`，事务整体回滚，不产生半行。
/// 本函数不触碰 `agent_tool_call`：工具行与 parts 各占自己的位置区间。
fn replace_parts(
    transaction: &Connection,
    assistant_message_id: &str,
    parts: &[ChatPart],
    now: i64,
) -> Result<()> {
    transaction.execute(
        "DELETE FROM agent_message_part WHERE message_id = ?1",
        params![assistant_message_id],
    )?;
    let mut positions: std::collections::HashSet<i64> = std::collections::HashSet::new();
    for part in parts {
        if part.content.len() > MAX_MESSAGE_BYTES {
            return Err(DbError::MessageTooLarge);
        }
        if part.position < 0 || !positions.insert(part.position) {
            return Err(DbError::PositionConflict);
        }
        // 同一位置已被工具调用、内联 Hook 或轮中上下文注入占用时同样拒绝：共用消息内时间线编号。
        let taken: Option<i64> = transaction
            .query_row(
                r#"SELECT 1 FROM agent_tool_call WHERE message_id = ?1 AND position = ?2
                   UNION ALL
                   SELECT 1 FROM agent_hook_event WHERE message_id = ?1 AND step_position = ?2
                   UNION ALL
                   SELECT 1 FROM agent_context_injection WHERE message_id = ?1 AND position = ?2"#,
                params![assistant_message_id, part.position],
                |row| row.get(0),
            )
            .optional()?;
        if taken.is_some() {
            return Err(DbError::PositionConflict);
        }
        transaction.execute(
            r#"INSERT INTO agent_message_part
                   (external_id, message_id, position, kind, content, provider_metadata_json,
                    created_at_ms, started_at_ms, ended_at_ms, completed_at_ms)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"#,
            params![
                new_external_id("part"),
                assistant_message_id,
                part.position,
                part.kind,
                part.content,
                part.provider_metadata_json,
                now,
                part.started_at_ms,
                part.ended_at_ms,
                part.completed_at_ms,
            ],
        )?;
    }
    Ok(())
}

/// 更新 session 的模型选择三列（双条件校验）。
fn update_session_selection(
    transaction: &Connection,
    session_id: &str,
    workspace_external: &str,
    model: &ModelSnapshot,
    now: i64,
) -> Result<()> {
    let updated = transaction.execute(
        r#"UPDATE agent_session
           SET model_provider = ?1, model_id = ?2, variant = ?3, updated_at_ms = ?4
           WHERE external_id = ?5 AND workspace_id = ?6"#,
        params![
            model.provider,
            model.model,
            model.variant,
            now,
            session_id,
            workspace_external
        ],
    )?;
    if updated == 0 {
        return Err(DbError::SessionMissing);
    }
    Ok(())
}

/// 单行化并按字符数截断预览文本。
fn single_line_preview(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if out.chars().count() >= max_chars {
            break;
        }
        match ch {
            '\n' | '\r' => out.push(' '),
            ch if (ch as u32) < 0x20 || ch == '\u{7f}' => {}
            ch => out.push(ch),
        }
    }
    out.trim().to_string()
}

fn compute_initial_title(
    display_text: &str,
    user_text: &str,
    image_count: usize,
    first_label: Option<&str>,
    max_chars: usize,
) -> String {
    if display_text.is_empty() {
        if image_count > 0 {
            crate::ui::text::chat::image_message_preview(image_count).to_string()
        } else {
            first_label.map_or_else(|| single_line_preview(user_text, max_chars), str::to_string)
        }
    } else {
        single_line_preview(display_text, max_chars)
    }
}

/// 计算首轮入库时的初始会话兜底标题（与 `begin_turn_with_attachments` 同口径）。
pub fn initial_session_title_for_meta(
    user_text: &str,
    attachments: &[MessageAttachmentMeta],
) -> String {
    let stripped = crate::chat::strip_references_for_display(user_text, attachments);
    let display_text = crate::app::paste::Projection::new(
        &stripped,
        &crate::app::paste::ExpandedPastes::default(),
    )
    .text()
    .to_string();
    let image_count = attachments
        .iter()
        .filter(|att| att.kind == MessageAttachmentKind::Image)
        .count();
    let first_label = attachments.first().map(|att| att.label.as_str());
    compute_initial_title(&display_text, user_text, image_count, first_label, 60)
}

/// 联合分配会话内下一个单调递增 `sequence`（消息、撤销提示、compact 检查点、模型/权限/目录切换共用编号空间）。
pub(crate) fn next_session_sequence(transaction: &Connection, session_id: &str) -> Result<i64> {
    const SQL: &str = "SELECT COALESCE(MAX(sequence) + 1, 0) FROM (\
        SELECT sequence FROM agent_message WHERE session_id = ?1 UNION ALL \
        SELECT sequence FROM agent_session_notice WHERE session_id = ?1 UNION ALL \
        SELECT sequence FROM agent_compact_checkpoint WHERE session_id = ?1 UNION ALL \
        SELECT sequence FROM agent_model_switch WHERE session_id = ?1 UNION ALL \
        SELECT sequence FROM agent_permission_switch WHERE session_id = ?1 UNION ALL \
        SELECT sequence FROM agent_cwd_switch WHERE session_id = ?1 UNION ALL \
        SELECT sequence FROM agent_work_mode_switch WHERE session_id = ?1 UNION ALL \
        SELECT sequence FROM agent_hook_event WHERE session_id = ?1 UNION ALL \
        SELECT sequence FROM agent_context_injection WHERE session_id = ?1 AND sequence IS NOT NULL)";
    transaction
        .query_row(SQL, params![session_id], |row| row.get(0))
        .map_err(DbError::from)
}

#[cfg(test)]
mod tests;
