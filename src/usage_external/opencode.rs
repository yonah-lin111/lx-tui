//! OpenCode 本地 SQLite (`opencode.db`) 只读扫描器（对齐 `cc-switch/src-tauri/src/services/session_usage_opencode.rs`）。
//!
//! 关键规则：
//! - 路径优先级：`OPENCODE_DB` > `$XDG_DATA_HOME/opencode/opencode.db` > `~/.local/share/opencode/opencode.db`（全平台一致）；
//! - 严格只读打开（`SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX` + `PRAGMA query_only = ON`）；
//! - 同时兼容 V1 (`session`/`message`)、V2 (`session_v2`/`session_message`) 及混合库（按 `message_id` 去重，V2 优先）；
//! - `output_with_reasoning = output + reasoning`；`input_tokens` 换算为 `fresh + cache_read + cache_write`；
//! - 实报 `cost > 0` 优先直接采用，否则按内置目录单价计算。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::db::{
    ExternalSyncCursor, ExternalUsageRow, UsageAgent, UsageLogInsert, UsagePurpose, UsageRates,
    UsageStatus, UsageTokens,
};

use super::{ScanOutput, WorkspaceMatcher, file_mtime_and_size, pricing};

/// 按 `cc-switch` 规则解析 OpenCode DB 路径。
pub(crate) fn resolve_opencode_db_path(home: &Path) -> PathBuf {
    let data_dir = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local").join("share"))
        .join("opencode");
    if let Some(raw) = std::env::var_os("OPENCODE_DB").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(raw);
        return if p.is_absolute() { p } else { data_dir.join(p) };
    }
    data_dir.join("opencode.db")
}

/// 扫描默认路径的 OpenCode SQLite。
pub(crate) fn scan(
    home: &Path,
    existing_cursors: &HashMap<String, ExternalSyncCursor>,
    workspaces: &WorkspaceMatcher,
) -> ScanOutput {
    let db_path = resolve_opencode_db_path(home);
    scan_from_db_path(&db_path, existing_cursors, workspaces)
}

/// 扫描指定路径的 `opencode.db`（供测试直接传入临时 SQLite）。
pub(crate) fn scan_from_db_path(
    db_path: &Path,
    existing_cursors: &HashMap<String, ExternalSyncCursor>,
    workspaces: &WorkspaceMatcher,
) -> ScanOutput {
    let mut out = ScanOutput::default();
    if !db_path.is_file() {
        return out;
    }

    // 同时检测主文件与 `-wal` 的 mtime 与大小，防止 WAL 模式下主文件 mtime 未变导致漏同步。
    let Some((db_mtime, db_size)) = file_mtime_and_size(db_path) else {
        return out;
    };
    let wal_path = PathBuf::from(format!("{}-wal", db_path.to_string_lossy()));
    let (wal_mtime, wal_size) = file_mtime_and_size(&wal_path).unwrap_or((0, 0));
    let effective_mtime = db_mtime.max(wal_mtime);
    let effective_size = db_size.saturating_add(wal_size);

    let path_key = db_path.to_string_lossy().into_owned();
    let prev_watermark = if let Some(prev) = existing_cursors.get(&path_key) {
        if prev.mtime_ms == effective_mtime && prev.file_size == effective_size {
            return out;
        }
        parse_watermark(&prev.cursor_text).unwrap_or(0)
    } else {
        0
    };

    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = Connection::open_with_flags(db_path, flags) else {
        return out;
    };
    let _ = conn.busy_timeout(Duration::from_millis(500));
    if conn.execute_batch("PRAGMA query_only = ON;").is_err() {
        return out;
    }

    let has_v1 = table_exists(&conn, "session") && table_exists(&conn, "message");
    let has_v2 = table_exists(&conn, "session_v2") && table_exists(&conn, "session_message");
    if !has_v1 && !has_v2 {
        return out;
    }

    let mut seen_msg_ids: HashSet<String> = HashSet::new();
    let mut max_completed = prev_watermark;
    let mut min_incomplete: Option<i64> = None;
    // V2 优先，再扫 V1，实现混合库无漏扫且 V2 优先去重；带完成态安全水位增量过滤避免整表重扫。
    if has_v2 {
        scan_table_pair(
            &conn,
            true,
            prev_watermark,
            effective_mtime,
            &mut max_completed,
            &mut min_incomplete,
            workspaces,
            &mut seen_msg_ids,
            &mut out.rows,
        );
    }
    if has_v1 {
        scan_table_pair(
            &conn,
            false,
            prev_watermark,
            effective_mtime,
            &mut max_completed,
            &mut min_incomplete,
            workspaces,
            &mut seen_msg_ids,
            &mut out.rows,
        );
    }

    // 若本轮存在未完成消息，水位不得越过最小未完成消息时间，避免其后续完成时被永久跳过。
    let next_watermark = match min_incomplete {
        Some(inc) => max_completed.min(inc.saturating_sub(1)).max(0),
        None => max_completed,
    };

    out.cursors.push(ExternalSyncCursor {
        agent: UsageAgent::Opencode,
        source_path: path_key,
        mtime_ms: effective_mtime,
        file_size: effective_size,
        cursor_text: format!("watermark:{next_watermark}"),
    });
    out
}

fn parse_watermark(cursor_text: &str) -> Option<i64> {
    cursor_text
        .trim()
        .strip_prefix("watermark:")?
        .parse::<i64>()
        .ok()
}

fn table_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1",
        [name],
        |_| Ok(true),
    )
    .unwrap_or(false)
}

fn has_column(conn: &Connection, table: &str, column: &str) -> bool {
    let sql = format!("SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name = ?1");
    conn.query_row(&sql, [column], |row| row.get::<_, i64>(0))
        .unwrap_or(0)
        > 0
}

#[allow(clippy::too_many_arguments)]
fn scan_table_pair(
    conn: &Connection,
    is_v2: bool,
    since_watermark: i64,
    fallback_mtime_ms: i64,
    max_completed: &mut i64,
    min_incomplete: &mut Option<i64>,
    workspaces: &WorkspaceMatcher,
    seen_msg_ids: &mut HashSet<String>,
    out_rows: &mut Vec<ExternalUsageRow>,
) {
    let (session_table, msg_table) = if is_v2 {
        ("session_v2", "session_message")
    } else {
        ("session", "message")
    };
    let dir_expr = if has_column(conn, session_table, "directory") {
        "s.directory"
    } else {
        "NULL"
    };
    let has_updated = has_column(conn, msg_table, "time_updated");
    let updated_expr = if has_updated {
        "COALESCE(m.time_updated, 0)"
    } else {
        "0"
    };
    let use_watermark = has_updated && since_watermark > 0;
    let sql = if is_v2 {
        let wm = if use_watermark {
            " AND COALESCE(m.time_updated, 0) >= ?1"
        } else {
            ""
        };
        format!(
            "SELECT m.id, m.session_id, m.data, m.type, {dir_expr}, {updated_expr}
             FROM {msg_table} m
             LEFT JOIN {session_table} s ON s.id = m.session_id
             WHERE m.type IN ('assistant', 'compaction'){wm}
             ORDER BY m.time_created ASC"
        )
    } else {
        let where_clause = if use_watermark {
            "WHERE COALESCE(m.time_updated, 0) >= ?1"
        } else {
            ""
        };
        format!(
            "SELECT m.id, m.session_id, m.data, NULL, {dir_expr}, {updated_expr}
             FROM {msg_table} m
             LEFT JOIN {session_table} s ON s.id = m.session_id
             {where_clause}
             ORDER BY m.time_created ASC"
        )
    };

    let Ok(mut stmt) = conn.prepare(&sql) else {
        return;
    };
    let mapper = |row: &rusqlite::Row<'_>| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, i64>(5)?,
        ))
    };
    let rows_collected: Vec<_> = if use_watermark {
        let Ok(iter) = stmt.query_map(rusqlite::params![since_watermark], mapper) else {
            return;
        };
        iter.flatten().collect()
    } else {
        let Ok(iter) = stmt.query_map([], mapper) else {
            return;
        };
        iter.flatten().collect()
    };

    for (msg_id, session_id, data_json, msg_type, directory, row_updated) in rows_collected {
        if seen_msg_ids.contains(&msg_id) {
            continue;
        }
        let Ok(data) = serde_json::from_str::<Value>(&data_json) else {
            continue;
        };

        // V1 无 type 列时要求 data.role == "assistant"。
        if msg_type.is_none() && data.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let Some(tokens) = data.get("tokens") else {
            continue;
        };

        // 完成态校验（对齐 cc-switch）：compaction 查 status，其余查 time.completed。
        let is_compaction = msg_type.as_deref() == Some("compaction");
        let completed = if is_compaction {
            matches!(
                data.get("status").and_then(Value::as_str),
                Some("completed" | "failed")
            )
        } else {
            data.pointer("/time/completed")
                .and_then(Value::as_i64)
                .is_some()
        };
        if !completed {
            if row_updated > 0 {
                *min_incomplete = Some(min_incomplete.map_or(row_updated, |m| m.min(row_updated)));
            }
            continue;
        }

        // 仅在完成态校验通过后登记去重与推进完成水位，避免未完成 V2 遮蔽已完成 V1。
        seen_msg_ids.insert(msg_id.clone());
        if row_updated > *max_completed {
            *max_completed = row_updated;
        }

        let fresh_input = tokens
            .get("input")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let raw_output = tokens
            .get("output")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let reasoning = tokens
            .get("reasoning")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let cache_read = tokens
            .pointer("/cache/read")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let cache_write = tokens
            .pointer("/cache/write")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);

        if fresh_input == 0
            && raw_output == 0
            && reasoning == 0
            && cache_read == 0
            && cache_write == 0
        {
            continue;
        }

        // 对齐 cc-switch：output 加 reasoning，input 换算为 usage_log 总输入口径。
        let output_with_reasoning = raw_output.saturating_add(reasoning);
        let stored_input = fresh_input
            .saturating_add(cache_read)
            .saturating_add(cache_write);

        let model = data
            .get("modelID")
            .and_then(Value::as_str)
            .or_else(|| data.get("model").and_then(Value::as_str))
            .or_else(|| data.pointer("/model/id").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown")
            .to_string();
        let provider = data
            .get("providerID")
            .and_then(Value::as_str)
            .or_else(|| data.pointer("/model/providerID").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("opencode")
            .to_string();

        let reported_cost = data.get("cost").and_then(Value::as_f64).unwrap_or(0.0);
        let rates = if reported_cost.is_finite() && reported_cost > 0.0 {
            UsageRates {
                input_cost_usd: Some(0.0),
                output_cost_usd: Some(0.0),
                cache_read_cost_usd: Some(0.0),
                cache_write_cost_usd: Some(0.0),
                total_cost_usd: Some(reported_cost),
            }
        } else {
            pricing::calculate_fresh_cost(
                &model,
                fresh_input,
                output_with_reasoning,
                cache_read,
                cache_write,
                false,
            )
        };

        let created_ms = data
            .pointer("/time/created")
            .and_then(Value::as_i64)
            .filter(|&ts| ts > 0)
            .unwrap_or(fallback_mtime_ms);
        let end_ms = data
            .pointer("/time/streamed")
            .and_then(Value::as_i64)
            .filter(|&end| created_ms > 0 && end > created_ms)
            .or_else(|| {
                data.pointer("/time/completed")
                    .and_then(Value::as_i64)
                    .filter(|&end| created_ms > 0 && end > created_ms)
            });
        let duration_ms = end_ms.map(|end| end.saturating_sub(created_ms));
        let workspace_id = directory
            .as_deref()
            .and_then(|dir| workspaces.match_workspace(dir));

        out_rows.push(ExternalUsageRow {
            agent: UsageAgent::Opencode,
            insert: UsageLogInsert {
                external_id: format!("ext:opencode:{session_id}:{msg_id}"),
                session_id: Some(session_id),
                workspace_id,
                purpose: if is_compaction {
                    UsagePurpose::Compaction
                } else {
                    UsagePurpose::Chat
                },
                provider,
                model,
                tokens: UsageTokens {
                    input: stored_input,
                    output: output_with_reasoning,
                    cache_read,
                    cache_write,
                },
                rates,
                duration_ms,
                status: UsageStatus::Success,
                error_message: None,
                created_at_ms: created_ms,
            },
        });
    }
}
