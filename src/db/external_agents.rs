//! 外部 Agent 本地 SQLite 会话库的只读查询（OpenCode / Antigravity / lx）。
//!
//! 分层约束：全部 `rusqlite` 只读访问集中于 `db` 子模块；一律使用
//! `SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX` 与极短 `busy_timeout`，
//! 绝不建表、写入或阻塞外部 Agent。

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

/// 外部与本地会话的统一只读摘要行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalSessionRow {
    pub id: String,
    pub title: Option<String>,
    pub updated_at_ms: i64,
    pub viewed_at_ms: Option<i64>,
}

/// 外部 Agent 单条只读消息记录（供右侧全局 BTW 上下文注入）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalAgentMessageRow {
    pub role: String,
    pub text: String,
    pub timestamp_ms: Option<i64>,
}

/// 以非阻塞只读模式打开外部 SQLite 库；不存在或不可读时返回 `None`。
fn open_read_only(path: &Path) -> Option<Connection> {
    if !path.is_file() {
        return None;
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(200));
    Some(conn)
}

/// 规范化本地路径用于工作区归属比较（尽最大努力 canonicalize，已删尾段回退规范化最长存在祖先）。
pub fn normalize_fs_path(path: &Path) -> String {
    if crate::app::state::is_remote_workspace_key(path) {
        return path.to_string_lossy().into_owned();
    }
    let resolved = canonicalize_or_ancestor(path);
    let mut text = resolved.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        if let Some(rest) = text.strip_prefix("\\\\?\\UNC\\") {
            text = format!("\\\\{rest}");
        } else if let Some(stripped) = text.strip_prefix("\\\\?\\") {
            text = stripped.to_string();
        }
        text = text.replace('/', "\\").to_lowercase();
        while text.len() > 1 && text.ends_with('\\') {
            if text.len() == 3 && text.as_bytes().get(1) == Some(&b':') {
                break;
            }
            text.pop();
        }
    }
    #[cfg(not(windows))]
    {
        while text.len() > 1 && (text.ends_with('/') || text.ends_with('\\')) {
            text.pop();
        }
    }
    text
}

/// 若完整路径不存在（如已删子目录位于 `/tmp -> /private/tmp` 符号链接下），回退规范化最长存在祖先并拼回尾段。
fn canonicalize_or_ancestor(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = path;
    while let Some(name) = cursor.file_name() {
        tail.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            break;
        };
        if parent.as_os_str().is_empty() {
            break;
        }
        if let Ok(mut base) = std::fs::canonicalize(parent) {
            for seg in tail.into_iter().rev() {
                base.push(seg);
            }
            return base;
        }
        cursor = parent;
    }
    path.to_path_buf()
}

/// 判断已规范化的路径 `candidate` 是否等于 `base` 或位于其子目录下（严格校验路径分隔符边界）。
pub fn is_same_or_under_normalized_path(candidate: &str, base: &str) -> bool {
    if base.is_empty() {
        return candidate.is_empty();
    }
    if candidate == base {
        return true;
    }
    let Some(rest) = candidate.strip_prefix(base) else {
        return false;
    };
    base.ends_with('/') || base.ends_with('\\') || rest.starts_with('/') || rest.starts_with('\\')
}

/// 从本地 `lx.db` 只读列出指定工作区的 native 聊天会话。
pub fn list_lx_sessions_at(
    db_path: &Path,
    workspace_key: &Path,
    limit: usize,
) -> Vec<ExternalSessionRow> {
    let Some(conn) = open_read_only(db_path) else {
        return Vec::new();
    };
    let target_key = normalize_fs_path(workspace_key);
    let Ok(mut ws_stmt) = conn.prepare("SELECT external_id, path FROM workspace") else {
        return Vec::new();
    };
    let Ok(ws_rows) = ws_stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    }) else {
        return Vec::new();
    };
    let mut workspace_id: Option<String> = None;
    for row in ws_rows.flatten() {
        if let Some(path) = row.1
            && normalize_fs_path(Path::new(&path)) == target_key
        {
            workspace_id = Some(row.0);
            break;
        }
    }
    let Some(workspace_id) = workspace_id else {
        return Vec::new();
    };

    let limit = limit.max(1) as i64;
    let Ok(mut stmt) = conn.prepare(
        "SELECT external_id, title, first_user_message, updated_at_ms
         FROM agent_session
         WHERE workspace_id = ?1 AND source = 'native'
         ORDER BY updated_at_ms DESC, id DESC
         LIMIT ?2",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![workspace_id, limit], |row| {
        let id: String = row.get(0)?;
        let title: Option<String> = row.get(1)?;
        let preview: Option<String> = row.get(2)?;
        let updated_at_ms: i64 = row.get(3)?;
        Ok((id, title, preview, updated_at_ms))
    }) else {
        return Vec::new();
    };
    rows.flatten()
        .map(|(id, title, preview, updated_at_ms)| {
            let effective_title = non_empty_trimmed(title.as_deref())
                .or_else(|| non_empty_trimmed(preview.as_deref()));
            ExternalSessionRow {
                id,
                title: effective_title,
                updated_at_ms,
                viewed_at_ms: None,
            }
        })
        .collect()
}

/// 从 OpenCode `~/.local/share/opencode/opencode.db` 只读查询当前工作区会话。
pub fn list_opencode_sessions_at(
    db_path: &Path,
    workspace_cwd: &Path,
    limit: usize,
) -> Vec<ExternalSessionRow> {
    list_opencode_sessions_in_scope(db_path, workspace_cwd, &[], limit)
}

/// 从 OpenCode `~/.local/share/opencode/opencode.db` 只读查询当前工作区及附加 linked worktree 的会话。
///
/// 主目录按精确匹配，附加的 `linked_worktrees` 匹配其自身及子目录，
/// 避免在主仓库启动后经 `session.move` 迁入 linked worktree 的会话从候选池消失。
pub fn list_opencode_sessions_in_scope(
    db_path: &Path,
    workspace_cwd: &Path,
    linked_worktrees: &[PathBuf],
    limit: usize,
) -> Vec<ExternalSessionRow> {
    if limit == 0 {
        return Vec::new();
    }
    let Some(conn) = open_read_only(db_path) else {
        return Vec::new();
    };
    let has_v2 = table_exists(&conn, "session_v2");
    let has_v1 = !has_v2 && table_exists(&conn, "session");
    if !has_v2 && !has_v1 {
        return Vec::new();
    }

    let target_dir = normalize_fs_path(workspace_cwd);
    let linked_dirs: Vec<String> = linked_worktrees
        .iter()
        .map(|path| normalize_fs_path(path))
        .filter(|dir| !dir.is_empty() && *dir != target_dir)
        .collect();
    let sql = if has_v2 {
        "SELECT id, directory, title, time_updated, time_viewed
         FROM session_v2
         WHERE parent_id IS NULL AND time_archived IS NULL
         ORDER BY MAX(time_updated, COALESCE(time_viewed, 0)) DESC"
    } else {
        "SELECT id, directory, title, time_updated, NULL
         FROM session
         WHERE parent_id IS NULL AND time_archived IS NULL
         ORDER BY time_updated DESC"
    };
    let Ok(mut stmt) = conn.prepare(sql) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, Option<i64>>(4)?,
        ))
    }) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for row in rows.flatten() {
        let (id, directory, title, updated_at_ms, viewed_at_ms) = row;
        let dir_norm = normalize_fs_path(Path::new(&directory));
        let matched = dir_norm == target_dir
            || linked_dirs
                .iter()
                .any(|wt| is_same_or_under_normalized_path(&dir_norm, wt));
        if !matched {
            continue;
        }
        out.push(ExternalSessionRow {
            id,
            title: non_empty_trimmed(title.as_deref()),
            updated_at_ms,
            viewed_at_ms,
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// 读取 `lx.db` 中指定会话的当前生效目录覆盖 `agent_session.cwd`。
pub fn lx_session_cwd_at(db_path: &Path, session_id: &str) -> Option<PathBuf> {
    let conn = open_read_only(db_path)?;
    let cwd: Option<String> = conn
        .query_row(
            "SELECT cwd FROM agent_session WHERE external_id = ?1",
            rusqlite::params![session_id],
            |row| row.get(0),
        )
        .ok()
        .flatten();
    cwd.map(|raw| raw.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// 读取 `opencode.db` 中指定会话的 `directory` 字段。
pub fn opencode_session_directory_at(db_path: &Path, session_id: &str) -> Option<PathBuf> {
    let conn = open_read_only(db_path)?;
    let table = if table_exists(&conn, "session_v2") {
        "session_v2"
    } else if table_exists(&conn, "session") {
        "session"
    } else {
        return None;
    };
    let sql = format!("SELECT directory FROM {table} WHERE id = ?1 LIMIT 1");
    let dir: Option<String> = conn
        .query_row(&sql, rusqlite::params![session_id], |row| row.get(0))
        .ok();
    dir.map(|raw| raw.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// 从 Antigravity (`agy`) `conversation_summaries.db` 只读查询当前工作区会话。
pub fn list_agy_sessions_at(
    db_path: &Path,
    workspace_cwd: &Path,
    limit: usize,
) -> Vec<ExternalSessionRow> {
    list_agy_sessions_in_scope(db_path, workspace_cwd, &[], limit)
}

/// 从 Antigravity (`agy`) `conversation_summaries.db` 只读查询当前工作区及附加 linked worktree 的会话。
pub fn list_agy_sessions_in_scope(
    db_path: &Path,
    workspace_cwd: &Path,
    linked_worktrees: &[PathBuf],
    limit: usize,
) -> Vec<ExternalSessionRow> {
    if limit == 0 {
        return Vec::new();
    }
    let Some(conn) = open_read_only(db_path) else {
        return Vec::new();
    };
    if !table_exists(&conn, "conversation_summaries") {
        return Vec::new();
    }
    let target_dir = normalize_fs_path(workspace_cwd);
    let linked_dirs: Vec<String> = linked_worktrees
        .iter()
        .map(|path| normalize_fs_path(path))
        .filter(|dir| !dir.is_empty() && *dir != target_dir)
        .collect();
    let Ok(mut stmt) = conn.prepare(
        "SELECT conversation_id, title, preview, last_modified_time, workspace_uris
         FROM conversation_summaries
         WHERE parent_conversation_id = ''
         ORDER BY last_modified_time DESC",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
        ))
    }) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for row in rows.flatten() {
        let (id, title, preview, modified, workspace_uris) = row;
        if !agy_uris_match_scope(&workspace_uris, &target_dir, &linked_dirs) {
            continue;
        }
        let updated_at_ms = parse_utc_datetime_ms(&modified).unwrap_or(0);
        let effective_title = non_empty_trimmed(Some(&title)).or_else(|| {
            preview
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .map(str::to_string)
        });
        out.push(ExternalSessionRow {
            id,
            title: effective_title,
            updated_at_ms,
            viewed_at_ms: None,
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// 从 OpenCode `opencode.db` 只读读取指定会话的最近若干条消息（兼容 `message`/`part` 与 `data` JSON 结构）。
pub fn read_opencode_messages_at(
    db_path: &Path,
    session_id: &str,
    limit: usize,
) -> Vec<ExternalAgentMessageRow> {
    if limit == 0 || session_id.trim().is_empty() {
        return Vec::new();
    }
    let Some(conn) = open_read_only(db_path) else {
        return Vec::new();
    };
    if !table_exists(&conn, "message") {
        return Vec::new();
    }
    let has_part = table_exists(&conn, "part");
    let sql = if has_part {
        "SELECT m.id, m.data, m.time_created,
                (SELECT GROUP_CONCAT(p.data, '\n') FROM part p WHERE p.message_id = m.id)
         FROM message m
         WHERE m.session_id = ?1
         ORDER BY m.time_created DESC
         LIMIT ?2"
    } else {
        "SELECT m.id, m.data, m.time_created, NULL
         FROM message m
         WHERE m.session_id = ?1
         ORDER BY m.time_created DESC
         LIMIT ?2"
    };
    let Ok(mut stmt) = conn.prepare(sql) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![session_id, limit as i64], |row| {
        Ok((
            row.get::<_, String>(1).unwrap_or_default(),
            row.get::<_, Option<i64>>(2).ok().flatten(),
            row.get::<_, Option<String>>(3).ok().flatten(),
        ))
    }) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for (msg_data, ts, parts_blob) in rows.flatten() {
        let parsed = serde_json::from_str::<serde_json::Value>(&msg_data).ok();
        let role = parsed
            .as_ref()
            .and_then(|v| v.get("role").and_then(serde_json::Value::as_str))
            .unwrap_or("assistant")
            .to_string();
        let mut text_parts = Vec::new();
        if let Some(blob) = parts_blob {
            for line in blob.lines() {
                if let Ok(pv) = serde_json::from_str::<serde_json::Value>(line) {
                    if let Some(t) = pv.get("text").and_then(serde_json::Value::as_str)
                        && !t.trim().is_empty()
                    {
                        text_parts.push(t.trim().to_string());
                    } else if let Some(tool) = pv.get("tool").and_then(serde_json::Value::as_str) {
                        text_parts.push(format!("[tool: {tool}]"));
                    }
                }
            }
        }
        if text_parts.is_empty()
            && let Some(content) = parsed
                .as_ref()
                .and_then(|v| v.get("content").and_then(serde_json::Value::as_str))
            && !content.trim().is_empty()
        {
            text_parts.push(content.trim().to_string());
        }
        if !text_parts.is_empty() {
            out.push(ExternalAgentMessageRow {
                role,
                text: text_parts.join("\n"),
                timestamp_ms: ts,
            });
        }
    }
    out.reverse();
    out
}

/// 从 Antigravity `conversation_summaries.db` 只读读取指定会话的标题与摘要正文。
pub fn read_antigravity_summary_at(
    db_path: &Path,
    conversation_id: &str,
) -> Option<(Option<String>, String, Option<i64>)> {
    if conversation_id.trim().is_empty() {
        return None;
    }
    let conn = open_read_only(db_path)?;
    if !table_exists(&conn, "conversation_summaries") {
        return None;
    }
    let (title, preview, modified): (String, String, String) = conn
        .query_row(
            "SELECT title, preview, last_modified_time
             FROM conversation_summaries
             WHERE conversation_id = ?1
             LIMIT 1",
            params![conversation_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .ok()??;
    let ts = parse_utc_datetime_ms(&modified);
    let title = non_empty_trimmed(Some(&title));
    let preview = preview.trim().to_string();
    if title.is_none() && preview.is_empty() {
        return None;
    }
    Some((title, preview, ts))
}

fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1",
        params![table],
        |_| Ok(1i64),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

fn non_empty_trimmed(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out = String::new();
    for ch in trimmed.chars().take(120) {
        out.push(ch);
    }
    Some(out)
}

fn agy_uris_match_scope(
    workspace_uris_json: &str,
    normalized_target: &str,
    linked_dirs: &[String],
) -> bool {
    let Ok(uris) = serde_json::from_str::<Vec<String>>(workspace_uris_json) else {
        return false;
    };
    uris.into_iter().any(|uri| {
        file_uri_to_path(&uri).is_some_and(|path| {
            let norm = normalize_fs_path(&path);
            norm == normalized_target
                || linked_dirs
                    .iter()
                    .any(|wt| is_same_or_under_normalized_path(&norm, wt))
        })
    })
}

fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let raw = uri.strip_prefix("file://")?;
    let has_localhost = raw.starts_with("localhost/");
    let raw = raw.strip_prefix("localhost/").unwrap_or(raw);
    let decoded = percent_decode(raw);
    #[cfg(windows)]
    let decoded = decoded.trim_start_matches('/').to_string();
    #[cfg(not(windows))]
    let decoded = if has_localhost && !decoded.starts_with('/') {
        format!("/{decoded}")
    } else {
        decoded
    };
    #[cfg(windows)]
    let _ = has_localhost;
    Some(PathBuf::from(decoded))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 解析带时区后缀的日期时间字符串（`2026-10-14 09:51:52.782448+00:00` / `+08:00` / `Z`）为 UTC Unix 毫秒。
pub fn parse_utc_datetime_ms(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.len() < 19 {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: i64 = s.get(5..7)?.parse().ok()?;
    let day: i64 = s.get(8..10)?.parse().ok()?;
    let hour: i64 = s.get(11..13)?.parse().ok()?;
    let min: i64 = s.get(14..16)?.parse().ok()?;
    let sec: i64 = s.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        return None;
    }
    let rest = &s[19..];
    let (millis, tz_tail) = if let Some(after_dot) = rest.strip_prefix('.') {
        let digit_len = after_dot.bytes().take_while(|b| b.is_ascii_digit()).count();
        let digits = &after_dot[..digit_len.min(3)];
        let ms = match digits.len() {
            0 => 0,
            1 => digits.parse::<i64>().ok()? * 100,
            2 => digits.parse::<i64>().ok()? * 10,
            _ => digits.parse::<i64>().ok()?,
        };
        (ms, &after_dot[digit_len..])
    } else {
        (0, rest)
    };
    let offset_secs = parse_tz_offset_secs(tz_tail.trim())?;
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + hour * 3_600 + min * 60 + sec - offset_secs;
    Some(secs * 1_000 + millis)
}

fn parse_tz_offset_secs(tz: &str) -> Option<i64> {
    if tz.is_empty() || tz.eq_ignore_ascii_case("z") {
        return Some(0);
    }
    let sign = if tz.starts_with('+') {
        1i64
    } else if tz.starts_with('-') {
        -1i64
    } else {
        return None;
    };
    let rest = &tz[1..];
    let (hh, mm) = if let Some((h, m)) = rest.split_once(':') {
        (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?)
    } else if rest.len() == 4 {
        (
            rest[0..2].parse::<i64>().ok()?,
            rest[2..4].parse::<i64>().ok()?,
        )
    } else if rest.len() == 2 {
        (rest.parse::<i64>().ok()?, 0)
    } else {
        return None;
    };
    if hh > 23 || mm > 59 {
        return None;
    }
    Some(sign * (hh * 3_600 + mm * 60))
}

/// Howard Hinnant 算法：公历 `(y, m, d)` → 自 1970-01-01 起的 UTC 天数。
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}
