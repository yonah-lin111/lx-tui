//! 进程退出前对本次运行时间窗口的只读 SQLite 用量聚合查询。
//!
//! - `lx-tui` 模式（`session_filter = None`）：按启动时间戳窗口汇总全库新增的会话、轮次、工具与模型开销；
//! - 独立 `lx` 模式（`session_filter = Some(sessions)`）：仅统计触达会话及其递归子 Agent 会话树，
//!   过滤后会话列表为空时立即返回默认空快照（零 SQL 查询），防止并发进程串数。

use std::collections::HashSet;

use rusqlite::params_from_iter;
use rusqlite::types::Value as SqlValue;

use crate::app::state::{RunModelUsage, RunUsageSnapshot};
use crate::db::{Database, DbError, Result};

/// 退出卡片最多展示的模型数量。
const TOP_MODELS_LIMIT: usize = 2;

/// 预编译的会话白名单递归作用域 SQL 片段与绑定参数。
struct SessionScopeSql {
    cte_prefix: String,
    has_filter: bool,
    params: Vec<SqlValue>,
}

impl SessionScopeSql {
    fn new(started_at_ms: i64, sessions: Option<Vec<&str>>) -> Self {
        let mut params = Vec::with_capacity(1 + sessions.as_ref().map_or(0, Vec::len));
        params.push(SqlValue::Integer(started_at_ms));
        let Some(sessions) = sessions else {
            return Self {
                cte_prefix: String::new(),
                has_filter: false,
                params,
            };
        };

        let placeholders = (0..sessions.len())
            .map(|idx| format!("(?{})", idx + 2))
            .collect::<Vec<_>>()
            .join(", ");
        for sid in sessions {
            params.push(SqlValue::Text(sid.to_string()));
        }
        // 使用 `UNION`（非 `UNION ALL`）去重并在遇到环形边时自动收敛退出递归；
        // `sub_scope` 沿 `agent_subagent` 递归展开，`scope` 再并入关联的 `agent_btw_thread` 支线子会话。
        let cte_prefix = format!(
            "WITH RECURSIVE sub_scope(sid) AS (\n\
                 VALUES {placeholders}\n\
                 UNION\n\
                 SELECT s.child_session_id\n\
                 FROM agent_subagent s\n\
                 JOIN sub_scope ON s.parent_session_id = sub_scope.sid\n\
             ),\n\
             scope(sid) AS (\n\
                 SELECT sid FROM sub_scope\n\
                 UNION\n\
                 SELECT b.child_session_id\n\
                 FROM agent_btw_thread b\n\
                 JOIN sub_scope ON b.parent_session_id = sub_scope.sid\n\
             )\n"
        );
        Self {
            cte_prefix,
            has_filter: true,
            params,
        }
    }

    fn session_predicate(&self, column: &str) -> String {
        if self.has_filter {
            format!("AND {column} IN (SELECT sid FROM scope)")
        } else {
            String::new()
        }
    }
}

/// 过滤空白并去重独立模式会话白名单。
fn normalize_session_filter(session_filter: Option<&[String]>) -> Option<Vec<&str>> {
    let sessions = session_filter?;
    let mut seen = HashSet::with_capacity(sessions.len());
    let mut cleaned = Vec::with_capacity(sessions.len());
    for raw in sessions {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && seen.insert(trimmed) {
            cleaned.push(trimmed);
        }
    }
    Some(cleaned)
}

fn non_negative_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn non_negative_usize(value: i64) -> usize {
    usize::try_from(value).unwrap_or(0)
}

/// `usage_log` 汇总结果与无对话记录时的兜底会话数。
struct UsageAggSummary {
    requests: usize,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    total_cost_usd: Option<f64>,
    usage_sessions: usize,
}

impl Database {
    /// 只读聚合从 `started_at_ms` 起当前进程运行窗口内的 `lx` 用量快照。
    ///
    /// - `session_filter = None`：统计窗口内全部会话与请求（`lx-tui` 模式）；
    /// - `session_filter = Some(sessions)`：仅统计白名单会话、`agent_subagent` 派生子会话与
    ///   `agent_btw_thread` 支线子会话；若过滤空白后为空列表，立即返回默认零快照且不执行任何 SQL。
    pub fn run_exit_usage_snapshot(
        &self,
        started_at_ms: i64,
        session_filter: Option<&[String]>,
    ) -> Result<RunUsageSnapshot> {
        let normalized_sessions = normalize_session_filter(session_filter);
        if matches!(normalized_sessions.as_ref(), Some(list) if list.is_empty()) {
            return Ok(RunUsageSnapshot::default());
        }

        let scope = SessionScopeSql::new(started_at_ms, normalized_sessions);
        let usage = self.exit_usage_log_summary(&scope)?;
        let top_models = self.exit_usage_top_models(&scope)?;
        let (turns, msg_sessions) = self.exit_message_counts(&scope)?;
        let tool_calls = self.exit_tool_call_count(&scope)?;

        let sessions = msg_sessions.max(usage.usage_sessions);

        Ok(RunUsageSnapshot {
            sessions,
            turns,
            tool_calls,
            requests: usage.requests,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            total_cost_usd: usage.total_cost_usd,
            top_models,
        })
    }

    fn exit_usage_log_summary(&self, scope: &SessionScopeSql) -> Result<UsageAggSummary> {
        let sql = format!(
            r#"{cte}SELECT
                   COUNT(*) AS requests,
                   COALESCE(SUM(u.input_tokens), 0) AS input_tokens,
                   COALESCE(SUM(u.output_tokens), 0) AS output_tokens,
                   COALESCE(SUM(u.cache_read_tokens), 0) AS cache_read_tokens,
                   COALESCE(SUM(u.cache_write_tokens), 0) AS cache_write_tokens,
                   COALESCE(SUM(CASE WHEN u.total_cost_usd IS NOT NULL THEN 1 ELSE 0 END), 0) AS priced_count,
                   SUM(u.total_cost_usd) AS total_cost_usd,
                   COUNT(DISTINCT CASE
                       WHEN COALESCE(s.source, 'native') = 'native'
                       THEN NULLIF(TRIM(u.session_id), '')
                   END) AS usage_sessions
               FROM usage_log u
               LEFT JOIN agent_session s ON s.external_id = u.session_id
               WHERE u.created_at_ms >= ?1
                 {pred}"#,
            cte = scope.cte_prefix,
            pred = scope.session_predicate("u.session_id"),
        );
        self.conn
            .query_row(&sql, params_from_iter(scope.params.iter()), |row| {
                let requests: i64 = row.get(0)?;
                let input_tokens: i64 = row.get(1)?;
                let output_tokens: i64 = row.get(2)?;
                let cache_read_tokens: i64 = row.get(3)?;
                let cache_write_tokens: i64 = row.get(4)?;
                let priced_count: i64 = row.get(5)?;
                let raw_total_cost: Option<f64> = row.get(6)?;
                let usage_sessions: i64 = row.get(7)?;
                let total_cost_usd = if priced_count > 0 {
                    Some(raw_total_cost.filter(|v| v.is_finite()).unwrap_or(0.0))
                } else {
                    None
                };
                Ok(UsageAggSummary {
                    requests: non_negative_usize(requests),
                    input_tokens: non_negative_u64(input_tokens),
                    output_tokens: non_negative_u64(output_tokens),
                    cache_read_tokens: non_negative_u64(cache_read_tokens),
                    cache_write_tokens: non_negative_u64(cache_write_tokens),
                    total_cost_usd,
                    usage_sessions: non_negative_usize(usage_sessions),
                })
            })
            .map_err(DbError::from)
    }

    fn exit_usage_top_models(&self, scope: &SessionScopeSql) -> Result<Vec<RunModelUsage>> {
        let sql = format!(
            r#"{cte}SELECT
                   model,
                   COUNT(*) AS request_count,
                   COALESCE(SUM(CASE WHEN total_cost_usd IS NOT NULL THEN 1 ELSE 0 END), 0) AS priced_count,
                   SUM(total_cost_usd) AS total_cost_usd
               FROM usage_log
               WHERE created_at_ms >= ?1
                 AND TRIM(model) != ''
                 {pred}
               GROUP BY model
               ORDER BY (SUM(total_cost_usd) IS NULL) ASC,
                        SUM(total_cost_usd) DESC,
                        COUNT(*) DESC,
                        model ASC
               LIMIT {limit}"#,
            cte = scope.cte_prefix,
            pred = scope.session_predicate("session_id"),
            limit = TOP_MODELS_LIMIT,
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(scope.params.iter()), |row| {
            let model: String = row.get(0)?;
            let request_count: i64 = row.get(1)?;
            let priced_count: i64 = row.get(2)?;
            let raw_cost: Option<f64> = row.get(3)?;
            let total_cost_usd = if priced_count > 0 {
                Some(raw_cost.filter(|v| v.is_finite()).unwrap_or(0.0))
            } else {
                None
            };
            Ok(RunModelUsage {
                model,
                requests: non_negative_usize(request_count),
                total_cost_usd,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }

    fn exit_message_counts(&self, scope: &SessionScopeSql) -> Result<(usize, usize)> {
        let sql = format!(
            r#"{cte}SELECT
                   COUNT(*) AS turns,
                   COUNT(DISTINCT NULLIF(TRIM(m.session_id), '')) AS sessions
               FROM agent_message m
               JOIN agent_session s ON s.external_id = m.session_id
               WHERE m.created_at_ms >= ?1
                 AND m.role = 'user'
                 AND COALESCE(m.kind, 'chat') = 'chat'
                 AND m.subagent_report_json IS NULL
                 AND s.source = 'native'
                 {pred}"#,
            cte = scope.cte_prefix,
            pred = scope.session_predicate("m.session_id"),
        );
        self.conn
            .query_row(&sql, params_from_iter(scope.params.iter()), |row| {
                let turns: i64 = row.get(0)?;
                let sessions: i64 = row.get(1)?;
                Ok((non_negative_usize(turns), non_negative_usize(sessions)))
            })
            .map_err(DbError::from)
    }

    fn exit_tool_call_count(&self, scope: &SessionScopeSql) -> Result<usize> {
        let sql = format!(
            r#"{cte}SELECT COUNT(*) AS tool_calls
               FROM agent_tool_call
               WHERE started_at_ms >= ?1
                 {pred}"#,
            cte = scope.cte_prefix,
            pred = scope.session_predicate("session_id"),
        );
        self.conn
            .query_row(&sql, params_from_iter(scope.params.iter()), |row| {
                let count: i64 = row.get(0)?;
                Ok(non_negative_usize(count))
            })
            .map_err(DbError::from)
    }
}

#[cfg(test)]
mod tests;
