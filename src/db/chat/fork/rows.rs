//! fork 时行级复制辅助：加载源消息并按序列边界复制消息块、工具调用、附件与 compact 检查点。

use std::collections::HashMap;

use rusqlite::{Connection, params};

use super::{DbError, Result, new_external_id, rewrite};

pub(super) struct MessageRow {
    pub(super) external_id: String,
    pub(super) sequence: i64,
    pub(super) turn_index: i64,
    pub(super) role: String,
    pub(super) status: String,
    pub(super) model_provider: Option<String>,
    pub(super) model_id: Option<String>,
    pub(super) variant: Option<String>,
    pub(super) stop_reason: Option<String>,
    pub(super) error_code: Option<String>,
    pub(super) input_tokens: Option<i64>,
    pub(super) output_tokens: Option<i64>,
    pub(super) cache_read_tokens: Option<i64>,
    pub(super) cache_write_tokens: Option<i64>,
    pub(super) created_at_ms: i64,
    pub(super) completed_at_ms: Option<i64>,
    pub(super) kind: String,
    pub(super) user_shell_json: Option<String>,
    pub(super) subagent_report_json: Option<String>,
    pub(super) turn_output_tokens: Option<i64>,
    pub(super) decode_ms: Option<i64>,
    pub(super) turn_duration_ms: Option<i64>,
    pub(super) turn_context: Option<String>,
}

struct PartRow {
    message_id: String,
    position: i64,
    kind: String,
    content: String,
    provider_metadata_json: Option<String>,
    created_at_ms: i64,
    started_at_ms: Option<i64>,
    ended_at_ms: Option<i64>,
    completed_at_ms: Option<i64>,
}

struct ToolRow {
    message_id: String,
    call_id: String,
    namespace: Option<String>,
    name: String,
    arguments_json: String,
    position: i64,
    status: String,
    result_json: Option<String>,
    error_text: Option<String>,
    started_at_ms: i64,
    completed_at_ms: Option<i64>,
    duration_ms: Option<i64>,
    model_output: Option<String>,
}

struct AttachmentRow {
    message_id: String,
    position: i64,
    kind: String,
    label: String,
    marker_start: Option<i64>,
    marker_end: Option<i64>,
    source_path: Option<String>,
    mime: Option<String>,
    width: Option<i64>,
    height: Option<i64>,
}

struct CheckpointRow {
    external_id: String,
    sequence: i64,
    base_checkpoint_id: Option<String>,
    start_sequence: i64,
    end_sequence: i64,
    summary_text: String,
    model_label: String,
    kind: String,
    created_at_ms: i64,
}

pub(super) fn load_messages(
    conn: &Connection,
    session_id: &str,
    start_seq: i64,
    boundary: i64,
) -> Result<Vec<MessageRow>> {
    let mut statement = conn.prepare(
        r#"SELECT external_id, sequence, turn_index, role, status, model_provider, model_id,
                  variant, stop_reason, error_code, input_tokens, output_tokens,
                  cache_read_tokens, cache_write_tokens, created_at_ms, completed_at_ms,
                  kind, user_shell_json, subagent_report_json,
                  turn_output_tokens, decode_ms, turn_duration_ms, turn_context
           FROM agent_message
           WHERE session_id = ?1 AND sequence >= ?2 AND sequence < ?3
           ORDER BY sequence"#,
    )?;
    let rows = statement.query_map(params![session_id, start_seq, boundary], |row| {
        Ok(MessageRow {
            external_id: row.get(0)?,
            sequence: row.get(1)?,
            turn_index: row.get(2)?,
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
            kind: row.get(16)?,
            user_shell_json: row.get(17)?,
            subagent_report_json: row.get(18)?,
            turn_output_tokens: row.get(19)?,
            decode_ms: row.get(20)?,
            turn_duration_ms: row.get(21)?,
            turn_context: row.get(22)?,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(DbError::from)
}

pub(super) fn copy_parts(
    conn: &Connection,
    message_ids: &HashMap<String, String>,
    source_session: &str,
    start_seq: i64,
    boundary: i64,
    sanitize_for_subagent: bool,
) -> Result<()> {
    let mut statement = conn.prepare(
        r#"SELECT p.message_id, p.position, p.kind, p.content,
                  p.provider_metadata_json, p.created_at_ms, p.started_at_ms,
                  p.ended_at_ms, p.completed_at_ms
           FROM agent_message_part p
           JOIN agent_message m ON m.external_id = p.message_id
           WHERE m.session_id = ?1 AND m.sequence >= ?2 AND m.sequence < ?3
           ORDER BY p.message_id, p.position"#,
    )?;
    let rows = statement
        .query_map(params![source_session, start_seq, boundary], |row| {
            Ok(PartRow {
                message_id: row.get(0)?,
                position: row.get(1)?,
                kind: row.get(2)?,
                content: row.get(3)?,
                provider_metadata_json: row.get(4)?,
                created_at_ms: row.get(5)?,
                started_at_ms: row.get(6)?,
                ended_at_ms: row.get(7)?,
                completed_at_ms: row.get(8)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for row in rows {
        if sanitize_for_subagent && matches!(row.kind.as_str(), "reasoning" | "thinking") {
            continue;
        }
        let Some(message_id) = message_ids.get(&row.message_id) else {
            continue;
        };
        conn.execute(
            r#"INSERT INTO agent_message_part
                   (external_id, message_id, position, kind, content, provider_metadata_json,
                    created_at_ms, started_at_ms, ended_at_ms, completed_at_ms)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"#,
            params![
                new_external_id("part"),
                message_id,
                row.position,
                row.kind,
                row.content,
                row.provider_metadata_json,
                row.created_at_ms,
                row.started_at_ms,
                row.ended_at_ms,
                row.completed_at_ms,
            ],
        )?;
    }
    Ok(())
}

pub(super) fn copy_tools(
    conn: &Connection,
    new_session_id: &str,
    message_ids: &HashMap<String, String>,
    source_session: &str,
    boundary: i64,
    image_rewrite: &Option<(String, String)>,
) -> Result<()> {
    let mut statement = conn.prepare(
        r#"SELECT t.message_id, t.call_id, t.namespace, t.name,
                  t.arguments_json, t.position, t.status, t.result_json, t.error_text,
                  t.started_at_ms, t.completed_at_ms, t.duration_ms, t.model_output
           FROM agent_tool_call t
           JOIN agent_message m ON m.external_id = t.message_id
           WHERE m.session_id = ?1 AND m.sequence < ?2
           ORDER BY t.message_id, t.position"#,
    )?;
    let rows = statement
        .query_map(params![source_session, boundary], |row| {
            Ok(ToolRow {
                message_id: row.get(0)?,
                call_id: row.get(1)?,
                namespace: row.get(2)?,
                name: row.get(3)?,
                arguments_json: row.get(4)?,
                position: row.get(5)?,
                status: row.get(6)?,
                result_json: row.get(7)?,
                error_text: row.get(8)?,
                started_at_ms: row.get(9)?,
                completed_at_ms: row.get(10)?,
                duration_ms: row.get(11)?,
                model_output: row.get(12)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for row in rows {
        let Some(message_id) = message_ids.get(&row.message_id) else {
            continue;
        };
        conn.execute(
            r#"INSERT INTO agent_tool_call
                   (external_id, session_id, message_id, call_id, namespace, name, arguments_json,
                    position, status, result_json, error_text, started_at_ms, completed_at_ms,
                    duration_ms, model_output)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)"#,
            params![
                new_external_id("tool"),
                new_session_id,
                message_id,
                row.call_id,
                row.namespace,
                row.name,
                row.arguments_json,
                row.position,
                row.status,
                row.result_json
                    .as_deref()
                    .map(|value| rewrite(value, image_rewrite)),
                row.error_text,
                row.started_at_ms,
                row.completed_at_ms,
                row.duration_ms,
                row.model_output
                    .as_deref()
                    .map(|value| rewrite(value, image_rewrite)),
            ],
        )?;
    }
    Ok(())
}

pub(super) fn copy_attachments(
    conn: &Connection,
    message_ids: &HashMap<String, String>,
    source_session: &str,
    boundary: i64,
    image_rewrite: &Option<(String, String)>,
) -> Result<()> {
    let mut statement = conn.prepare(
        r#"SELECT a.message_id, a.position, a.kind, a.label,
                  a.marker_start, a.marker_end, a.source_path, a.mime, a.width, a.height
           FROM agent_message_attachment a
           JOIN agent_message m ON m.external_id = a.message_id
           WHERE m.session_id = ?1 AND m.sequence < ?2
           ORDER BY a.message_id, a.position"#,
    )?;
    let rows = statement
        .query_map(params![source_session, boundary], |row| {
            Ok(AttachmentRow {
                message_id: row.get(0)?,
                position: row.get(1)?,
                kind: row.get(2)?,
                label: row.get(3)?,
                marker_start: row.get(4)?,
                marker_end: row.get(5)?,
                source_path: row.get(6)?,
                mime: row.get(7)?,
                width: row.get(8)?,
                height: row.get(9)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for row in rows {
        let Some(message_id) = message_ids.get(&row.message_id) else {
            continue;
        };
        conn.execute(
            r#"INSERT INTO agent_message_attachment
                   (external_id, message_id, position, kind, label, marker_start, marker_end,
                    source_path, mime, width, height)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"#,
            params![
                new_external_id("att"),
                message_id,
                row.position,
                row.kind,
                row.label,
                row.marker_start,
                row.marker_end,
                row.source_path
                    .as_deref()
                    .map(|value| rewrite(value, image_rewrite)),
                row.mime,
                row.width,
                row.height,
            ],
        )?;
    }
    Ok(())
}

pub(super) fn copy_checkpoints(
    conn: &Connection,
    new_session_id: &str,
    source_session: &str,
    start_seq: i64,
    boundary: i64,
) -> Result<()> {
    let mut statement = conn.prepare(
        r#"SELECT external_id, sequence, base_checkpoint_id, start_sequence, end_sequence,
                  summary_text, model_label, kind, created_at_ms
           FROM agent_compact_checkpoint
           WHERE session_id = ?1 AND state = 'active'
             AND end_sequence >= ?2 AND end_sequence < ?3
           ORDER BY sequence"#,
    )?;
    let rows = statement
        .query_map(params![source_session, start_seq, boundary], |row| {
            Ok(CheckpointRow {
                external_id: row.get(0)?,
                sequence: row.get(1)?,
                base_checkpoint_id: row.get(2)?,
                start_sequence: row.get(3)?,
                end_sequence: row.get(4)?,
                summary_text: row.get(5)?,
                model_label: row.get(6)?,
                kind: row.get(7)?,
                created_at_ms: row.get(8)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut ids: HashMap<String, String> = HashMap::new();
    for row in &rows {
        let new_id = new_external_id("compact");
        conn.execute(
            r#"INSERT INTO agent_compact_checkpoint
                   (external_id, session_id, sequence, operation_id, base_checkpoint_id,
                    start_sequence, end_sequence, summary_text, model_label, kind, state,
                    reverted_by_operation_id, created_at_ms)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'active', NULL, ?11)"#,
            params![
                new_id,
                new_session_id,
                row.sequence,
                new_external_id("cop"),
                row.base_checkpoint_id
                    .as_ref()
                    .and_then(|id| ids.get(id))
                    .cloned(),
                row.start_sequence,
                row.end_sequence,
                row.summary_text,
                row.model_label,
                row.kind,
                row.created_at_ms,
            ],
        )?;
        ids.insert(row.external_id.clone(), new_id);
    }
    Ok(())
}
