//! 会话 fork：从源会话的某条用户消息之前复制出一个独立新会话。
//!
//! 复制范围：消息、parts、工具调用、附件元数据、回顾、边界内仍生效的 compact 检查点、
//! 边界前的模型切换记录；图片目录一并复制并改写受管路径。
//!
//! 刻意**不复制**文件撤销状态（`agent_turn_file_scope` / `agent_file_mutation` /
//! `agent_file_image` / `agent_rewind_operation` / `agent_session_notice`）：fork 出来的
//! 旧轮次只能删对话，不能恢复文件；fork 之后的新轮次仍正常建立自己的撤销 scope。
//! 后台进程、子 agent 运行树也不复制，它们仍归源会话所有。

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use super::{Database, DbError, Result, new_external_id, now_ms};

mod recap;
mod rows;

use self::rows::{
    copy_attachments, copy_checkpoints, copy_hook_events, copy_parts, copy_tools, copy_usage_cards,
    copy_work_mode_switches, load_messages,
};

/// fork 结果：新会话 id 与被选中消息的原始正文（`Full session` 为 None）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkedChatSession {
    pub session_id: String,
    pub restore_text: Option<String>,
}

impl Database {
    /// 从 `session_id` 的 `before` 消息之前分叉新会话。
    ///
    /// `before = None` 复制全部消息；`Some` 时该消息本身不复制，其正文作为回填文本。
    /// 整个写入在单个事务内完成；图片目录在事务外复制，失败只告警、不阻塞 fork。
    pub fn fork_chat_session(
        &self,
        workspace: &Path,
        session_id: &str,
        before: Option<&str>,
    ) -> Result<ForkedChatSession> {
        self.ensure_workspace(workspace)?;
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let Some((
            parent_title,
            model_provider,
            model_id,
            variant,
            sandbox_mode,
            entry_mode,
            cwd,
        )) = self
            .conn
            .query_row(
                r#"SELECT title, model_provider, model_id, variant, sandbox_mode, entry_mode, cwd
                       FROM agent_session
                       WHERE external_id = ?1 AND workspace_id = ?2 AND source = 'native'"#,
                params![session_id, workspace_external],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, Option<String>>(6)?,
                    ))
                },
            )
            .optional()?
        else {
            return Err(DbError::SessionMissing);
        };
        ensure_no_streaming(&self.conn, session_id)?;

        let (boundary, restore_text) = match before {
            Some(message_id) => {
                let Some((sequence, role, kind)) = self
                    .conn
                    .query_row(
                        "SELECT sequence, role, kind FROM agent_message \
                         WHERE session_id = ?1 AND external_id = ?2",
                        params![session_id, message_id],
                        |row| {
                            Ok((
                                row.get::<_, i64>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                            ))
                        },
                    )
                    .optional()?
                else {
                    return Err(DbError::ForkBoundaryMissing);
                };
                if role != "user" || kind != "chat" {
                    return Err(DbError::ForkBoundaryMissing);
                }
                let text = self
                    .conn
                    .query_row(
                        "SELECT content FROM agent_message_part \
                         WHERE message_id = ?1 AND kind = 'text' \
                         ORDER BY position LIMIT 1",
                        params![message_id],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?
                    .unwrap_or_default();
                (sequence, Some(text))
            }
            None => (i64::MAX, None),
        };

        let new_session_id = new_external_id("sess");
        let image_rewrite = copy_referenced_images_before_boundary(
            &self.conn,
            session_id,
            &new_session_id,
            boundary,
        )?;
        let result = self.copy_fork_rows(
            workspace_external,
            session_id,
            &new_session_id,
            &parent_title,
            model_provider,
            model_id,
            variant,
            sandbox_mode,
            cwd,
            &entry_mode,
            boundary,
            &image_rewrite,
        );
        match result {
            Ok(()) => Ok(ForkedChatSession {
                session_id: new_session_id,
                restore_text,
            }),
            Err(error) => {
                crate::platform::remove_session_images(&new_session_id);
                Err(error)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn copy_fork_rows(
        &self,
        workspace_external: String,
        source_session: &str,
        new_session_id: &str,
        parent_title: &str,
        model_provider: Option<String>,
        model_id: Option<String>,
        variant: Option<String>,
        sandbox_mode: Option<String>,
        cwd: Option<String>,
        entry_mode: &str,
        boundary: i64,
        image_rewrite: &Option<(String, String)>,
    ) -> Result<()> {
        let transaction = self.write_transaction()?;
        // 事务内再检查一次：应用层忙判定与跨进程写入之间仍有窗口。
        ensure_no_streaming(&transaction, source_session)?;
        let owned: Option<i64> = transaction
            .query_row(
                "SELECT id FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
                params![source_session, workspace_external],
                |row| row.get(0),
            )
            .optional()?;
        if owned.is_none() {
            return Err(DbError::SessionMissing);
        }
        let now = now_ms();
        let title = fork_title(parent_title);
        let first_user_message: Option<String> = transaction
            .query_row(
                r#"SELECT p.content
                   FROM agent_message m
                   JOIN agent_message_part p ON p.message_id = m.external_id
                   WHERE m.session_id = ?1 AND m.sequence < ?2
                     AND m.role = 'user' AND m.kind = 'chat' AND p.kind = 'text'
                   ORDER BY m.sequence, p.position LIMIT 1"#,
                params![source_session, boundary],
                |row| row.get(0),
            )
            .optional()?;
        let first_user_message = super::single_line_preview(
            first_user_message.as_deref().unwrap_or(""),
            super::PREVIEW_CHARS,
        );
        let (total_input, total_output): (i64, i64) = transaction.query_row(
            "SELECT COALESCE(SUM(input_tokens), 0), COALESCE(SUM(output_tokens), 0) \
             FROM agent_message WHERE session_id = ?1 AND sequence < ?2",
            params![source_session, boundary],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let last_message_at_ms: Option<i64> = transaction.query_row(
            "SELECT MAX(created_at_ms) FROM agent_message WHERE session_id = ?1 AND sequence < ?2",
            params![source_session, boundary],
            |row| row.get(0),
        )?;
        // 按边界推算该节点生效的沙箱模式：优先取边界之前最后一次切换后的 `to_mode`，
        // 其次取边界及之后首次切换前的 `from_mode`，都没有切换记录再沿用源会话当前值。
        let effective_sandbox_mode = if boundary < i64::MAX {
            let prior_to: Option<String> = transaction
                .query_row(
                    r#"SELECT to_mode
                       FROM agent_permission_switch
                       WHERE session_id = ?1 AND sequence < ?2
                       ORDER BY sequence DESC, id DESC
                       LIMIT 1"#,
                    params![source_session, boundary],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(mode) = prior_to {
                Some(mode)
            } else {
                let next_from: Option<String> = transaction
                    .query_row(
                        r#"SELECT from_mode
                           FROM agent_permission_switch
                           WHERE session_id = ?1 AND sequence >= ?2
                           ORDER BY sequence ASC, id ASC
                           LIMIT 1"#,
                        params![source_session, boundary],
                        |row| row.get(0),
                    )
                    .optional()?;
                next_from.or(sandbox_mode)
            }
        } else {
            sandbox_mode
        };
        let effective_cwd = crate::db::cwd_switch::resolve_effective_cwd_for_fork(
            &transaction,
            source_session,
            cwd,
            boundary,
        )?;
        // 按边界推算该节点生效的模型三列，而非无条件沿用源会话末态模型。
        let (effective_provider, effective_model_id, effective_variant) = if boundary < i64::MAX {
            let prior_to: Option<(String, String, Option<String>)> = transaction
                .query_row(
                    r#"SELECT to_provider, to_model, to_variant
                       FROM agent_model_switch
                       WHERE session_id = ?1 AND COALESCE(after_user_sequence, sequence) < ?2
                       ORDER BY COALESCE(after_user_sequence, sequence) DESC, sequence DESC, id DESC
                       LIMIT 1"#,
                    params![source_session, boundary],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            if let Some((p, m, v)) = prior_to {
                (Some(p), Some(m), v)
            } else {
                let next_from: Option<(String, String, Option<String>)> = transaction
                    .query_row(
                        r#"SELECT from_provider, from_model, from_variant
                           FROM agent_model_switch
                           WHERE session_id = ?1 AND COALESCE(after_user_sequence, sequence) >= ?2
                           ORDER BY COALESCE(after_user_sequence, sequence) ASC, sequence ASC, id ASC
                           LIMIT 1"#,
                        params![source_session, boundary],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?;
                if let Some((p, m, v)) = next_from {
                    (Some(p), Some(m), v)
                } else {
                    (model_provider, model_id, variant)
                }
            }
        } else {
            (model_provider, model_id, variant)
        };
        // 按边界推算该节点生效的工作模式（Plan 源或边界尚在 Plan 时新分支维持 Plan，且不复制审批/绑定文档）。
        let effective_work_mode = resolve_effective_work_mode_for_fork(
            &transaction,
            source_session,
            if boundary < i64::MAX {
                Some(boundary)
            } else {
                None
            },
        )?;
        let source_cd_project_cwd: Option<String> = transaction
            .query_row(
                "SELECT cd_project_cwd FROM agent_session WHERE external_id = ?1",
                params![source_session],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
            .filter(|s| !s.trim().is_empty());
        transaction.execute(
            r#"INSERT INTO agent_session
                   (external_id, workspace_id, source, entry_mode, title, first_user_message,
                    model_provider, model_id, variant, sandbox_mode, cwd, cd_project_cwd,
                    work_mode, work_mode_epoch, plan_bound_docs_json, status, archived,
                    created_at_ms, updated_at_ms, last_message_at_ms,
                    total_input_tokens, total_output_tokens, revision)
               VALUES (?1, ?2, 'native', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12,
                       0, NULL, 'active', 0,
                       ?13, ?13, ?14, ?15, ?16, 0)"#,
            params![
                new_session_id,
                workspace_external,
                entry_mode,
                title,
                first_user_message,
                effective_provider,
                effective_model_id,
                effective_variant,
                effective_sandbox_mode,
                effective_cwd,
                source_cd_project_cwd,
                effective_work_mode.as_str(),
                now,
                last_message_at_ms.unwrap_or(now),
                total_input,
                total_output,
            ],
        )?;

        let messages = load_messages(&transaction, source_session, 0, boundary)?;
        let mut message_ids: HashMap<String, String> = HashMap::new();
        for message in &messages {
            let new_id = new_external_id("msg");
            transaction.execute(
                r#"INSERT INTO agent_message
                       (external_id, session_id, sequence, turn_index, role, status,
                        model_provider, model_id, variant, stop_reason, error_code,
                        input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                        created_at_ms, completed_at_ms, kind, user_shell_json, subagent_report_json,
                        turn_output_tokens, decode_ms, turn_duration_ms, turn_context, is_prompt_turn)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                           ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)"#,
                params![
                    new_id,
                    new_session_id,
                    message.sequence,
                    message.turn_index,
                    message.role,
                    message.status,
                    message.model_provider,
                    message.model_id,
                    message.variant,
                    message.stop_reason,
                    message.error_code,
                    message.input_tokens,
                    message.output_tokens,
                    message.cache_read_tokens,
                    message.cache_write_tokens,
                    message.created_at_ms,
                    message.completed_at_ms,
                    message.kind,
                    message.user_shell_json,
                    message.subagent_report_json,
                    message.turn_output_tokens,
                    message.decode_ms,
                    message.turn_duration_ms,
                    message.turn_context,
                    message.is_prompt_turn,
                ],
            )?;
            message_ids.insert(message.external_id.clone(), new_id);
        }

        copy_parts(
            &transaction,
            &message_ids,
            source_session,
            0,
            boundary,
            false,
        )?;
        copy_tools(
            &transaction,
            new_session_id,
            &message_ids,
            source_session,
            boundary,
            image_rewrite,
        )?;
        copy_attachments(
            &transaction,
            &message_ids,
            source_session,
            boundary,
            image_rewrite,
        )?;
        recap::copy_recaps(&transaction, new_session_id, &message_ids, source_session)?;
        copy_checkpoints(&transaction, new_session_id, source_session, 0, boundary)?;
        super::model_switch::copy_model_switches_for_fork(
            &transaction,
            new_session_id,
            source_session,
            0,
            boundary,
        )?;
        crate::db::sandbox::copy_permission_switches_for_fork(
            &transaction,
            source_session,
            new_session_id,
            0,
            boundary,
        )?;
        crate::db::cwd_switch::copy_cwd_switches_for_fork(
            &transaction,
            source_session,
            new_session_id,
            0,
            boundary,
        )?;
        super::context_injection::copy_context_injections_for_fork(
            &transaction,
            new_session_id,
            source_session,
            &message_ids,
            0,
            boundary,
        )?;
        copy_hook_events(
            &transaction,
            new_session_id,
            source_session,
            &message_ids,
            0,
            boundary,
        )?;
        copy_usage_cards(
            &transaction,
            new_session_id,
            source_session,
            &message_ids,
            boundary,
        )?;
        copy_work_mode_switches(&transaction, new_session_id, source_session, 0, boundary)?;
        transaction.commit()?;
        Ok(())
    }
}

/// 校验源会话没有未结算消息（assistant 流式或本地命令运行中）。
fn ensure_no_streaming(conn: &Connection, session_id: &str) -> Result<()> {
    let streaming: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM agent_message WHERE session_id = ?1 AND status = 'streaming' LIMIT 1",
            params![session_id],
            |row| row.get(0),
        )
        .optional()?;
    if streaming.is_some() {
        return Err(DbError::SessionBusy);
    }
    Ok(())
}

/// 复制源会话图片目录；返回旧/新受管路径前缀（未复制时为 None）。
pub fn copy_session_images(source_session: &str, new_session_id: &str) -> Option<(String, String)> {
    copy_images(source_session, new_session_id)
}

/// 计算父会话已完成历史消息的 `sequence` 上界（不含正在 `streaming` 的当前轮次）。
pub(super) fn completed_boundary_sequence(conn: &Connection, session_id: &str) -> Result<i64> {
    let streaming_turn: Option<i64> = conn
        .query_row(
            "SELECT MIN(turn_index) FROM agent_message WHERE session_id = ?1 AND status = 'streaming'",
            params![session_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    if let Some(turn_idx) = streaming_turn {
        let turn_start_seq: Option<i64> = conn
            .query_row(
                "SELECT MIN(sequence) FROM agent_message WHERE session_id = ?1 AND turn_index = ?2",
                params![session_id, turn_idx],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        if let Some(seq) = turn_start_seq {
            return Ok(seq);
        }
    }
    Ok(i64::MAX)
}

/// 计算子会话分叉要克隆的已完成历史窗口 `[start_sequence, boundary_sequence)`。
///
/// - `fork_turns = None`：全部已完成轮次；
/// - `fork_turns = Some(0)`：空窗口；
/// - `fork_turns = Some(n)`：最近 `n` 个已完成的 `turn_index`，起点为该轮最小 `sequence`。
pub(super) fn completed_fork_window(
    conn: &Connection,
    session_id: &str,
    fork_turns: Option<u32>,
) -> Result<(i64, i64)> {
    let boundary = completed_boundary_sequence(conn, session_id)?;
    let Some(turns) = fork_turns else {
        return Ok((0, boundary));
    };
    if turns == 0 {
        return Ok((boundary, boundary));
    }
    let mut statement = conn.prepare(
        r#"SELECT DISTINCT turn_index
           FROM agent_message
           WHERE session_id = ?1 AND sequence < ?2 AND status <> 'streaming'
           ORDER BY turn_index DESC
           LIMIT ?3"#,
    )?;
    let turn_indices: Vec<i64> = statement
        .query_map(params![session_id, boundary, i64::from(turns)], |row| {
            row.get(0)
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let Some(&min_turn) = turn_indices.last() else {
        return Ok((boundary, boundary));
    };
    let start_seq: i64 = conn.query_row(
        r#"SELECT COALESCE(MIN(sequence), 0)
           FROM agent_message
           WHERE session_id = ?1 AND turn_index >= ?2 AND sequence < ?3"#,
        params![session_id, min_turn, boundary],
        |row| row.get(0),
    )?;
    Ok((start_seq, boundary))
}

/// 将源会话 `sequence < boundary` 的已完成历史轮次克隆到子会话，返回子会话下一轮可用的 `(next_sequence, next_turn_index)`。
pub(super) fn copy_completed_history_to_child(
    transaction: &Connection,
    source_session: &str,
    child_session_id: &str,
    boundary: i64,
    image_rewrite: &Option<(String, String)>,
) -> Result<(i64, i64)> {
    copy_completed_history_window_to_child(
        transaction,
        source_session,
        child_session_id,
        0,
        boundary,
        image_rewrite,
    )
}

/// 将源会话 `sequence ∈ [start_seq, boundary)` 的已完成历史克隆到子会话。
///
/// 子 agent 分叉的强制清洗：克隆消息的 token 计费字段全部置 NULL、不复制
/// `reasoning`/`thinking` 思考块、清除父级子 agent 汇报标记。
pub(super) fn copy_completed_history_window_to_child(
    transaction: &Connection,
    source_session: &str,
    child_session_id: &str,
    start_seq: i64,
    boundary: i64,
    image_rewrite: &Option<(String, String)>,
) -> Result<(i64, i64)> {
    let messages = load_messages(transaction, source_session, start_seq, boundary)?;
    let mut message_ids: HashMap<String, String> = HashMap::new();
    let mut max_turn: Option<i64> = None;
    for message in &messages {
        if message.status == "streaming" {
            continue;
        }
        // 父会话的子 agent 汇报卡片不属于子会话：只保留正文，清掉报告标记。
        // `agent_message.kind` 的合法值为 `chat` / `user_shell`，汇报行本身就是 `chat`。
        let is_subagent_report =
            message.kind == "subagent_report" || message.subagent_report_json.is_some();
        let kind = if message.kind == "subagent_report" {
            "chat"
        } else {
            message.kind.as_str()
        };
        let subagent_report_json = if is_subagent_report {
            None
        } else {
            message.subagent_report_json.as_deref()
        };
        let new_id = new_external_id("msg");
        transaction.execute(
            r#"INSERT INTO agent_message
                   (external_id, session_id, sequence, turn_index, role, status,
                    model_provider, model_id, variant, stop_reason, error_code,
                    input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                    created_at_ms, completed_at_ms, kind, user_shell_json, subagent_report_json,
                    turn_output_tokens, decode_ms, turn_duration_ms, turn_context, is_prompt_turn)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                       ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)"#,
            params![
                new_id,
                child_session_id,
                message.sequence,
                message.turn_index,
                message.role,
                message.status,
                message.model_provider,
                message.model_id,
                message.variant,
                message.stop_reason,
                message.error_code,
                None::<i64>,
                None::<i64>,
                None::<i64>,
                None::<i64>,
                message.created_at_ms,
                message.completed_at_ms,
                kind,
                message.user_shell_json,
                subagent_report_json,
                None::<i64>,
                None::<i64>,
                None::<i64>,
                message.turn_context,
                message.is_prompt_turn,
            ],
        )?;
        max_turn = Some(max_turn.map_or(message.turn_index, |cur| cur.max(message.turn_index)));
        message_ids.insert(message.external_id.clone(), new_id);
    }

    if !message_ids.is_empty() {
        copy_parts(
            transaction,
            &message_ids,
            source_session,
            start_seq,
            boundary,
            true,
        )?;
        copy_tools(
            transaction,
            child_session_id,
            &message_ids,
            source_session,
            boundary,
            image_rewrite,
        )?;
        copy_attachments(
            transaction,
            &message_ids,
            source_session,
            boundary,
            image_rewrite,
        )?;
        recap::copy_recaps(transaction, child_session_id, &message_ids, source_session)?;
        copy_checkpoints(
            transaction,
            child_session_id,
            source_session,
            start_seq,
            boundary,
        )?;
        super::model_switch::copy_model_switches_for_fork(
            transaction,
            child_session_id,
            source_session,
            start_seq,
            boundary,
        )?;
        crate::db::sandbox::copy_permission_switches_for_fork(
            transaction,
            source_session,
            child_session_id,
            start_seq,
            boundary,
        )?;
        crate::db::cwd_switch::copy_cwd_switches_for_fork(
            transaction,
            source_session,
            child_session_id,
            start_seq,
            boundary,
        )?;
        super::context_injection::copy_context_injections_for_fork(
            transaction,
            child_session_id,
            source_session,
            &message_ids,
            start_seq,
            boundary,
        )?;
    }

    let next_seq = super::next_session_sequence(transaction, child_session_id)?;
    let next_turn = max_turn.map_or(0, |t| t.saturating_add(1));
    Ok((next_seq, next_turn))
}

/// 复制源会话图片目录；返回旧/新受管路径前缀（未复制时为 None）。
fn copy_images(source_session: &str, new_session_id: &str) -> Option<(String, String)> {
    let root = crate::platform::sessions_root_dir().ok()?;
    match crate::platform::fork_session_images_in(&root, source_session, new_session_id) {
        Ok(true) => Some((
            crate::platform::session_image_dir(&root, source_session)
                .to_string_lossy()
                .into_owned(),
            crate::platform::session_image_dir(&root, new_session_id)
                .to_string_lossy()
                .into_owned(),
        )),
        Ok(false) => None,
        Err(error) => {
            tracing::warn!(%error, "fork image copy failed");
            None
        }
    }
}

/// 严格按分叉边界提取实际引用到的受管图片并复制：
/// - 分叉点前无受管图片引用时零复制并返回 `Ok(None)`；
/// - 存在受管图片引用但文件缺失或复制失败时回滚并返回 `Err(DbError::AttachmentMissing)`，
///   绝不静默保留指向源会话图片目录的路径。
fn copy_referenced_images_before_boundary(
    conn: &Connection,
    source_session: &str,
    new_session_id: &str,
    boundary: i64,
) -> Result<Option<(String, String)>> {
    let root = match crate::platform::sessions_root_dir() {
        Ok(root) => root,
        Err(error) => {
            // 仅当分叉点前确实无图片附件引用时允许静默跳过；存在受管图片引用但根目录不可用必须报错。
            let has_image_attachment: bool = conn.query_row(
                r#"SELECT EXISTS(
                       SELECT 1 FROM agent_message_attachment a
                       JOIN agent_message m ON m.external_id = a.message_id
                       WHERE m.session_id = ?1 AND m.sequence < ?2
                         AND a.kind = 'image' AND a.source_path IS NOT NULL
                   )"#,
                params![source_session, boundary],
                |r| r.get(0),
            )?;
            if has_image_attachment {
                tracing::warn!(%error, source_session, "sessions_root_dir unavailable for image fork");
                return Err(DbError::AttachmentMissing);
            }
            return Ok(None);
        }
    };
    let source_dir = crate::platform::session_image_dir(&root, source_session);
    let source_prefix = source_dir.to_string_lossy().into_owned();
    let filenames =
        collect_managed_image_filenames(conn, source_session, boundary, &source_prefix)?;
    if filenames.is_empty() {
        return Ok(None);
    }
    match crate::platform::fork_selected_session_images_in(
        &root,
        source_session,
        new_session_id,
        &filenames,
    ) {
        Ok(true) => Ok(Some((
            source_prefix,
            crate::platform::session_image_dir(&root, new_session_id)
                .to_string_lossy()
                .into_owned(),
        ))),
        Ok(false) => Ok(None),
        Err(error) => {
            tracing::warn!(%error, source_session, "fork managed image copy failed");
            Err(DbError::AttachmentMissing)
        }
    }
}

/// 从结构化路径字符串提取位于 `source_prefix` 下的受管图片文件名（支持含空格文件名，拒绝非受管日志纯文本误判）。
fn extract_managed_filename(path_str: &str, source_prefix: &str) -> Option<String> {
    let norm_prefix = source_prefix
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string();
    if norm_prefix.is_empty() {
        return None;
    }
    let norm_path = path_str.trim().replace('\\', "/");
    let rest = norm_path.strip_prefix(&norm_prefix)?;
    let rest = rest.strip_prefix('/')?;
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    Some(rest.to_string())
}

fn collect_managed_from_json(
    value: &serde_json::Value,
    source_prefix: &str,
    found: &mut Vec<String>,
) {
    match value {
        serde_json::Value::String(s) => {
            if let Some(name) = extract_managed_filename(s, source_prefix)
                && !found.contains(&name)
            {
                found.push(name);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_managed_from_json(item, source_prefix, found);
            }
        }
        serde_json::Value::Object(map) => {
            for v in map.values() {
                collect_managed_from_json(v, source_prefix, found);
            }
        }
        _ => {}
    }
}

fn collect_managed_image_filenames(
    conn: &Connection,
    source_session: &str,
    boundary: i64,
    source_prefix: &str,
) -> Result<Vec<String>> {
    let mut found = Vec::new();
    let mut att_stmt = conn.prepare(
        r#"SELECT a.source_path
           FROM agent_message_attachment a
           JOIN agent_message m ON m.external_id = a.message_id
           WHERE m.session_id = ?1 AND m.sequence < ?2 AND a.source_path IS NOT NULL"#,
    )?;
    for path in att_stmt.query_map(params![source_session, boundary], |r| r.get::<_, String>(0))? {
        if let Some(name) = extract_managed_filename(&path?, source_prefix)
            && !found.contains(&name)
        {
            found.push(name);
        }
    }
    // 仅解析结构化 `result_json` 字符串字段（如 read 图片归档路径），
    // 不扫描自由文本 `model_output`，防止 `ls`/报错日志里的非受管路径引发误报。
    let mut tool_stmt = conn.prepare(
        r#"SELECT t.result_json
           FROM agent_tool_call t
           JOIN agent_message m ON m.external_id = t.message_id
           WHERE m.session_id = ?1 AND m.sequence < ?2 AND t.result_json IS NOT NULL"#,
    )?;
    for res in tool_stmt.query_map(params![source_session, boundary], |r| r.get::<_, String>(0))? {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&res?) {
            collect_managed_from_json(&json, source_prefix, &mut found);
        }
    }
    Ok(found)
}

fn resolve_effective_work_mode_for_fork(
    conn: &Connection,
    source_session: &str,
    boundary: Option<i64>,
) -> Result<crate::chat::work_mode::WorkMode> {
    if let Some(bound) = boundary {
        let last_before: Option<String> = conn
            .query_row(
                "SELECT to_mode FROM agent_work_mode_switch \
                 WHERE session_id = ?1 AND sequence < ?2 \
                 ORDER BY sequence DESC, id DESC LIMIT 1",
                params![source_session, bound],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw) = last_before {
            return crate::chat::work_mode::WorkMode::parse(&raw).ok_or_else(|| {
                DbError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("unknown work_mode_switch to_mode: {raw}"),
                ))
            });
        }
        let first_after: Option<String> = conn
            .query_row(
                "SELECT from_mode FROM agent_work_mode_switch \
                 WHERE session_id = ?1 AND sequence >= ?2 \
                 ORDER BY sequence ASC, id ASC LIMIT 1",
                params![source_session, bound],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw) = first_after {
            return crate::chat::work_mode::WorkMode::parse(&raw).ok_or_else(|| {
                DbError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("unknown work_mode_switch from_mode: {raw}"),
                ))
            });
        }
    }
    let current: String = conn.query_row(
        "SELECT work_mode FROM agent_session WHERE external_id = ?1",
        params![source_session],
        |r| r.get(0),
    )?;
    crate::chat::work_mode::WorkMode::parse(&current).ok_or_else(|| {
        DbError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("unknown agent_session work_mode: {current}"),
        ))
    })
}

/// 受管图片路径前缀替换；兼容裸路径与 JSON 转义形式；没有复制图片目录时原样返回。
pub(super) fn rewrite(value: &str, image_rewrite: &Option<(String, String)>) -> String {
    match image_rewrite {
        Some((from, to)) => {
            let replaced = value.replace(from, to);
            let from_escaped = from.replace('\\', "\\\\");
            let to_escaped = to.replace('\\', "\\\\");
            if from_escaped != *from {
                replaced.replace(&from_escaped, &to_escaped)
            } else {
                replaced
            }
        }
        None => value.to_string(),
    }
}

/// `源标题 (fork #N)`；父标题已是该后缀时递增。
fn fork_title(parent: &str) -> String {
    const MARK: &str = " (fork #";
    let parent = if parent.trim().is_empty() {
        "Session"
    } else {
        parent
    };
    if let Some(start) = parent.rfind(MARK)
        && parent.ends_with(')')
        && let Ok(number) = parent[start + MARK.len()..parent.len() - 1].parse::<u32>()
    {
        return format!("{}{}{})", &parent[..start], MARK, number.saturating_add(1));
    }
    format!("{parent} (fork #1)")
}

#[cfg(test)]
mod tests;
