//! `/usage` 会话用量聚合与 `agent_message_usage` 卡片持久化。
//!
//! 聚合覆盖整棵会话树（Main chat + 递归 Subagents + BTW + Hybrid External ACP），
//! 卡片作为旁路系统事件持久化，不进模型上下文、不占时间线 sequence。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};
use serde::{Deserialize, Serialize};

use super::{Database, DbError, Result, new_external_id, now_ms};

/// Top 工具明细上限。
const TOP_TOOLS_LIMIT: usize = 8;
/// SQLite `IN (...)` 占位符分片上限（低于参数上限 999，保留安全余量）。
const IN_CHUNK_SIZE: usize = 500;

/// 单个维度（模型 / 范围 / 总计）的 Token 与花费汇总。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageBreakdownRow {
    pub label: String,
    pub requests: i64,
    pub input_tokens: i64,
    pub fresh_input_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub output_tokens: i64,
    pub total_cost_usd: Option<f64>,
    pub priced_requests: i64,
    pub duration_ms: i64,
}

/// `usage_log` 聚合查询单行（避免长参数列表）。
struct UsageLogAggRow {
    requests: i64,
    input_tokens: i64,
    fresh_input_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
    output_tokens: i64,
    cost_usd: Option<f64>,
    priced_requests: i64,
    duration_ms: i64,
}

impl UsageBreakdownRow {
    /// 构建指定标签的空统计行。
    pub fn with_label(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            ..Self::default()
        }
    }

    /// 输入 + 输出总 token 数（用于排序与紧凑展示）。
    pub fn total_tokens(&self) -> i64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }

    fn accumulate(&mut self, row: &UsageLogAggRow) {
        self.requests = self.requests.saturating_add(row.requests);
        self.input_tokens = self.input_tokens.saturating_add(row.input_tokens);
        self.fresh_input_tokens = self
            .fresh_input_tokens
            .saturating_add(row.fresh_input_tokens);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(row.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(row.cache_write_tokens);
        self.output_tokens = self.output_tokens.saturating_add(row.output_tokens);
        self.priced_requests = self.priced_requests.saturating_add(row.priced_requests);
        self.duration_ms = self.duration_ms.saturating_add(row.duration_ms);
        if row.priced_requests > 0
            && let Some(cost) = row.cost_usd
        {
            self.total_cost_usd = Some(self.total_cost_usd.unwrap_or(0.0) + cost);
        }
    }
}

/// Top 工具调用统计行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolUsageRow {
    pub name: String,
    pub total: i64,
    pub failed: i64,
    pub duration_ms: i64,
}

/// Subagents 子代理树统计汇总。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SubagentUsageSummary {
    pub total_agents: i64,
    pub running: i64,
    pub completed: i64,
    pub failed: i64,
    pub cancelled: i64,
    pub tool_calls: i64,
    pub failed_tool_calls: i64,
    pub usage: UsageBreakdownRow,
}

/// BTW 支线问答统计汇总。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BtwUsageSummary {
    pub threads: i64,
    pub batches: i64,
    pub recipients: i64,
    pub failed_recipients: i64,
    pub usage: UsageBreakdownRow,
}

/// 单个外部 ACP Provider 的运行统计行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalProviderRow {
    pub provider: String,
    pub total: i64,
    pub running: i64,
    #[serde(default)]
    pub idle: i64,
    pub completed: i64,
    pub failed: i64,
    #[serde(default)]
    pub interrupted: i64,
    pub cancelled: i64,
    pub duration_ms: i64,
}

/// External（Hybrid ACP 外部 Agent）运行统计汇总。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalUsageSummary {
    pub total_runs: i64,
    pub running: i64,
    #[serde(default)]
    pub idle: i64,
    pub completed: i64,
    pub failed: i64,
    #[serde(default)]
    pub interrupted: i64,
    pub cancelled: i64,
    pub duration_ms: i64,
    pub by_provider: Vec<ExternalProviderRow>,
}

/// `/usage` 卡片完整快照数据（序列化写入 `agent_message_usage.payload_json`）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionUsageSnapshot {
    pub turns: i64,
    pub messages: i64,
    pub total_tool_calls: i64,
    pub failed_tool_calls: i64,
    pub total: UsageBreakdownRow,
    pub context_tokens: Option<u64>,
    pub context_limit: Option<u64>,
    pub main: UsageBreakdownRow,
    pub subagents: SubagentUsageSummary,
    pub btw: BtwUsageSummary,
    pub external: ExternalUsageSummary,
    pub by_model: Vec<UsageBreakdownRow>,
    pub by_scope: Vec<UsageBreakdownRow>,
    pub top_tools: Vec<ToolUsageRow>,
}

/// 一条已持久化的 `/usage` 内联卡片记录。
#[derive(Debug, Clone, PartialEq)]
pub struct MessageUsageCard {
    pub id: String,
    pub message_id: String,
    pub snapshot: SessionUsageSnapshot,
    pub end_turn: i64,
    pub end_sequence: i64,
    pub created_at_ms: i64,
}

/// 写入或刷新一条 `/usage` 卡片的参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageCardCommit {
    pub session_id: String,
    pub message_id: String,
    pub end_turn: i64,
    pub end_sequence: i64,
    pub context_tokens: Option<u64>,
    pub context_limit: Option<u64>,
}

/// 与 Web 看板一致的缓存命中率口径（`cache_read / input * 100`，钳位到 `0..=100`）。
pub fn cache_hit_percent(input_tokens: i64, cache_read_tokens: i64) -> Option<f64> {
    if input_tokens <= 0 {
        return None;
    }
    let pct = (cache_read_tokens.max(0) as f64 / input_tokens as f64) * 100.0;
    Some(pct.clamp(0.0, 100.0))
}

/// 会话族累计费用与定价覆盖率（区分无数据、全部未定价、部分定价与全量定价）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionFamilyCostCoverage {
    pub total_cost_usd: f64,
    pub total_requests: u64,
    pub priced_requests: u64,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
}

/// 会话族按来源拆分的费用与覆盖率快照（Main / Subagents / BTW；总计由此三组派生）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionCostBreakdown {
    pub main: SessionFamilyCostCoverage,
    pub subagents: SessionFamilyCostCoverage,
    pub btw: SessionFamilyCostCoverage,
}

impl SessionCostBreakdown {
    /// 由三组聚合派生总计（保持与单查询完全一致，绝不对显示字符串求和）。
    pub fn total(self) -> SessionFamilyCostCoverage {
        SessionFamilyCostCoverage {
            total_cost_usd: self.main.total_cost_usd
                + self.subagents.total_cost_usd
                + self.btw.total_cost_usd,
            total_requests: self
                .main
                .total_requests
                .saturating_add(self.subagents.total_requests)
                .saturating_add(self.btw.total_requests),
            priced_requests: self
                .main
                .priced_requests
                .saturating_add(self.subagents.priced_requests)
                .saturating_add(self.btw.priced_requests),
            input_tokens: self
                .main
                .input_tokens
                .saturating_add(self.subagents.input_tokens)
                .saturating_add(self.btw.input_tokens),
            cache_read_tokens: self
                .main
                .cache_read_tokens
                .saturating_add(self.subagents.cache_read_tokens)
                .saturating_add(self.btw.cache_read_tokens),
        }
    }
}

impl Database {
    /// 只读聚合整棵会话树（Main + Subagents + BTW + External）的用量与工具统计。
    pub fn aggregate_session_usage(
        &self,
        workspace: &Path,
        session_id: &str,
        context_tokens: Option<u64>,
        context_limit: Option<u64>,
    ) -> Result<SessionUsageSnapshot> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        aggregate_in_conn(
            &self.conn,
            &workspace_external,
            session_id,
            context_tokens,
            context_limit,
        )
    }

    /// 查询当前会话（含递归 Subagent 与 BTW 线程）按来源拆分的累计费用与定价覆盖率。
    ///
    /// 同一条 `usage_log` 行只归属一个来源（优先级：Main > Subagents > BTW），总计由三组求和派生。
    pub fn session_family_cost_breakdown(&self, session_id: &str) -> Result<SessionCostBreakdown> {
        let (_, sub_ids) = load_subagent_tree(&self.conn, session_id)?;
        let (_, btw_ids) = load_btw_summary(&self.conn, session_id)?;
        let sub_set: HashSet<&str> = sub_ids.iter().map(String::as_str).collect();
        let mut all_ids: Vec<&str> = Vec::with_capacity(1 + sub_ids.len() + btw_ids.len());
        let mut seen: HashSet<&str> = HashSet::with_capacity(1 + sub_ids.len() + btw_ids.len());
        push_unique_session(&mut all_ids, &mut seen, session_id);
        for id in &sub_ids {
            push_unique_session(&mut all_ids, &mut seen, id.as_str());
        }
        for id in &btw_ids {
            push_unique_session(&mut all_ids, &mut seen, id.as_str());
        }
        let mut breakdown = SessionCostBreakdown::default();
        for chunk in all_ids.chunks(IN_CHUNK_SIZE) {
            let placeholders = sql_placeholders(chunk.len());
            let sql = format!(
                "SELECT session_id, \
                        COALESCE(SUM(total_cost_usd), 0.0), \
                        COUNT(*), \
                        COUNT(total_cost_usd), \
                        COALESCE(SUM(input_tokens), 0), \
                        COALESCE(SUM(cache_read_tokens), 0) \
                 FROM usage_log \
                 WHERE session_id IN ({placeholders}) \
                 GROUP BY session_id"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(chunk.iter().copied()), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, f64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                ))
            })?;
            for row in rows {
                let (row_sid, sum, reqs, priced, input_toks, cache_read_toks) = row?;
                let bucket = if row_sid == session_id {
                    &mut breakdown.main
                } else if sub_set.contains(row_sid.as_str()) {
                    &mut breakdown.subagents
                } else {
                    &mut breakdown.btw
                };
                if sum.is_finite() && sum > 0.0 {
                    bucket.total_cost_usd += sum;
                }
                bucket.total_requests = bucket
                    .total_requests
                    .saturating_add(u64::try_from(reqs).unwrap_or(0));
                bucket.priced_requests = bucket
                    .priced_requests
                    .saturating_add(u64::try_from(priced).unwrap_or(0));
                bucket.input_tokens = bucket
                    .input_tokens
                    .saturating_add(u64::try_from(input_toks).unwrap_or(0));
                bucket.cache_read_tokens = bucket
                    .cache_read_tokens
                    .saturating_add(u64::try_from(cache_read_toks).unwrap_or(0));
            }
        }
        Ok(breakdown)
    }

    /// 给定一条 `usage_log.session_id`，向上反查所有费用受其影响的会话 ID（含自身、祖先子代理父会话与直接 BTW 父会话）。
    pub fn affected_root_sessions_for_usage(&self, session_id: &str) -> Result<Vec<String>> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut queue = std::collections::VecDeque::new();
        if seen.insert(session_id.to_string()) {
            out.push(session_id.to_string());
            queue.push_back((session_id.to_string(), 0usize));
        }

        // 先检查直接 BTW 父会话（与正向 `load_btw_summary` 单层语义对齐，若父会话也是子代理再继续向上）。
        {
            let mut btw_stmt = self.conn.prepare(
                "SELECT parent_session_id FROM agent_btw_thread WHERE child_session_id = ?1",
            )?;
            let btw_parents =
                btw_stmt.query_map(params![session_id], |row| row.get::<_, String>(0))?;
            for parent in btw_parents {
                let parent = parent?;
                if seen.insert(parent.clone()) {
                    out.push(parent.clone());
                    queue.push_back((parent, 0));
                }
            }
        }

        // 递归沿 `agent_subagent.parent_session_id` 向上追溯，防环且深度上限 32（与 `load_subagent_tree` 一致）。
        let mut sub_stmt = self
            .conn
            .prepare("SELECT parent_session_id FROM agent_subagent WHERE child_session_id = ?1")?;
        while let Some((cur, depth)) = queue.pop_front() {
            if depth >= 32 {
                continue;
            }
            let parents = sub_stmt.query_map(params![cur], |row| row.get::<_, String>(0))?;
            for parent in parents {
                let parent = parent?;
                if seen.insert(parent.clone()) {
                    out.push(parent.clone());
                    queue.push_back((parent, depth + 1));
                }
            }
        }
        Ok(out)
    }

    /// 查询当前会话（含递归 Subagent 与 BTW 线程）的累计总费用与定价覆盖率。
    pub fn session_family_cost_coverage(
        &self,
        session_id: &str,
    ) -> Result<SessionFamilyCostCoverage> {
        Ok(self.session_family_cost_breakdown(session_id)?.total())
    }

    /// 查询当前会话（含递归 Subagent 与 BTW 线程）的累计总费用（USD）。
    ///
    /// 复用 `/usage` 卡片的会话族收集逻辑，保持状态栏 `$n.mm` 与 `/usage` 卡片 100% 同口径。
    pub fn session_family_cost_usd(&self, session_id: &str) -> Result<f64> {
        Ok(self
            .session_family_cost_coverage(session_id)?
            .total_cost_usd)
    }

    /// 聚合当前用量并写入或原地刷新指定消息上的 `/usage` 卡片（同 `message_id` UPSERT）。
    pub fn commit_usage_card(
        &self,
        workspace: &Path,
        commit: &UsageCardCommit,
    ) -> Result<MessageUsageCard> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let transaction = self.write_transaction()?;
        ensure_session_owned(&transaction, &commit.session_id, &workspace_external)?;
        let message_exists: Option<i64> = transaction
            .query_row(
                "SELECT id FROM agent_message WHERE external_id = ?1 AND session_id = ?2",
                params![commit.message_id, commit.session_id],
                |row| row.get(0),
            )
            .optional()?;
        if message_exists.is_none() {
            return Err(DbError::RecapMessageMissing);
        }

        let snapshot = aggregate_in_conn(
            &transaction,
            &workspace_external,
            &commit.session_id,
            commit.context_tokens,
            commit.context_limit,
        )?;
        let payload_json = serde_json::to_string(&snapshot)
            .map_err(|err| DbError::Io(std::io::Error::other(err)))?;
        let now = now_ms();
        let external_id = new_external_id("usage");
        transaction.execute(
            r#"INSERT INTO agent_message_usage
                   (external_id, session_id, message_id, payload_json,
                    end_turn, end_sequence, created_at_ms)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
               ON CONFLICT(message_id) DO UPDATE SET
                   payload_json = excluded.payload_json,
                   end_turn = excluded.end_turn,
                   end_sequence = excluded.end_sequence,
                   created_at_ms = excluded.created_at_ms"#,
            params![
                external_id,
                commit.session_id,
                commit.message_id,
                payload_json,
                commit.end_turn,
                commit.end_sequence,
                now,
            ],
        )?;
        let card = transaction.query_row(
            r#"SELECT external_id, message_id, payload_json, end_turn, end_sequence, created_at_ms
               FROM agent_message_usage
               WHERE message_id = ?1"#,
            params![commit.message_id],
            read_usage_card,
        )?;
        transaction.commit()?;
        Ok(card)
    }

    /// 撤回删除一条 `/usage` 卡片，递增会话 revision 并写入审计记录。
    pub fn delete_usage_card(
        &self,
        workspace: &Path,
        session_id: &str,
        message_id: &str,
        expected_revision: i64,
        operation_id: &str,
    ) -> Result<()> {
        let workspace_external = self
            .workspace_external_id(workspace)?
            .ok_or(DbError::WorkspaceMissing)?;
        let transaction = self.write_transaction()?;
        ensure_session_owned(&transaction, session_id, &workspace_external)?;
        let revision: i64 = transaction.query_row(
            "SELECT revision FROM agent_session WHERE external_id = ?1",
            params![session_id],
            |row| row.get(0),
        )?;
        if revision != expected_revision {
            return Err(DbError::RewindTargetChanged);
        }
        let deleted = transaction.execute(
            "DELETE FROM agent_message_usage WHERE session_id = ?1 AND message_id = ?2",
            params![session_id, message_id],
        )?;
        if deleted == 0 {
            return Err(DbError::RewindTargetChanged);
        }
        let now = now_ms();
        transaction.execute(
            "UPDATE agent_session SET revision = revision + 1, updated_at_ms = ?1 WHERE external_id = ?2",
            params![now, session_id],
        )?;
        transaction.execute(
            r#"INSERT INTO agent_rewind_operation
                   (external_id, operation_id, session_id, action, target_user_message_id,
                    expected_revision, phase, user_text, created_at_ms, updated_at_ms)
               VALUES (?1, ?2, ?3, 'delete_usage', ?4, ?5, 'committed', '', ?6, ?6)"#,
            params![
                new_external_id("op"),
                operation_id,
                session_id,
                message_id,
                expected_revision,
                now,
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// 按会话批量加载全部 `/usage` 卡片（双条件校验工作区归属）。
    pub fn load_usage_cards(
        &self,
        workspace: &Path,
        session_id: &str,
    ) -> Result<Vec<MessageUsageCard>> {
        let Some(workspace_external) = self.workspace_external_id(workspace)? else {
            return Ok(Vec::new());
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
            return Ok(Vec::new());
        }
        let mut statement = self.conn.prepare(
            r#"SELECT external_id, message_id, payload_json, end_turn, end_sequence, created_at_ms
               FROM agent_message_usage
               WHERE session_id = ?1
               ORDER BY end_sequence ASC, created_at_ms ASC, id ASC"#,
        )?;
        let rows = statement.query_map(params![session_id], read_usage_card)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(DbError::from)
    }
}

fn ensure_session_owned(
    conn: &Connection,
    session_id: &str,
    workspace_external: &str,
) -> Result<()> {
    let owned: Option<i64> = conn
        .query_row(
            "SELECT id FROM agent_session WHERE external_id = ?1 AND workspace_id = ?2",
            params![session_id, workspace_external],
            |row| row.get(0),
        )
        .optional()?;
    if owned.is_none() {
        return Err(DbError::SessionMissing);
    }
    Ok(())
}

fn read_usage_card(row: &Row<'_>) -> rusqlite::Result<MessageUsageCard> {
    let payload_json: String = row.get(2)?;
    let snapshot = serde_json::from_str(&payload_json).unwrap_or_default();
    Ok(MessageUsageCard {
        id: row.get(0)?,
        message_id: row.get(1)?,
        snapshot,
        end_turn: row.get(3)?,
        end_sequence: row.get(4)?,
        created_at_ms: row.get(5)?,
    })
}

fn aggregate_in_conn(
    conn: &Connection,
    workspace_external: &str,
    session_id: &str,
    context_tokens: Option<u64>,
    context_limit: Option<u64>,
) -> Result<SessionUsageSnapshot> {
    ensure_session_owned(conn, session_id, workspace_external)?;

    let (turns, messages): (i64, i64) = conn.query_row(
        r#"SELECT COUNT(DISTINCT turn_index), COUNT(*)
           FROM agent_message
           WHERE session_id = ?1"#,
        params![session_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;

    let (subagents_meta, sub_ids) = load_subagent_tree(conn, session_id)?;
    let (btw_meta, btw_ids) = load_btw_summary(conn, session_id)?;
    let external = load_external_summary(conn, workspace_external, session_id)?;

    let sub_set: HashSet<&str> = sub_ids.iter().map(String::as_str).collect();
    let btw_set: HashSet<&str> = btw_ids.iter().map(String::as_str).collect();

    let mut all_usage_sessions: Vec<&str> = Vec::with_capacity(1 + sub_ids.len() + btw_ids.len());
    let mut usage_seen: HashSet<&str> = HashSet::with_capacity(1 + sub_ids.len() + btw_ids.len());
    push_unique_session(&mut all_usage_sessions, &mut usage_seen, session_id);
    for id in &sub_ids {
        push_unique_session(&mut all_usage_sessions, &mut usage_seen, id.as_str());
    }
    for id in &btw_ids {
        push_unique_session(&mut all_usage_sessions, &mut usage_seen, id.as_str());
    }

    let mut total = UsageBreakdownRow::with_label("total");
    let mut main = UsageBreakdownRow::with_label("main");
    let mut sub_usage = UsageBreakdownRow::with_label("subagents");
    let mut btw_usage = UsageBreakdownRow::with_label("btw");
    let mut by_model_map: BTreeMap<String, UsageBreakdownRow> = BTreeMap::new();
    let mut by_scope_map: BTreeMap<String, UsageBreakdownRow> = BTreeMap::new();

    for chunk in all_usage_sessions.chunks(IN_CHUNK_SIZE) {
        let placeholders = sql_placeholders(chunk.len());
        let sql = format!(
            r#"SELECT session_id, purpose, model,
                      COUNT(*) AS requests,
                      COALESCE(SUM(input_tokens), 0) AS input_tokens,
                      COALESCE(SUM(MAX(0, input_tokens - cache_read_tokens - cache_write_tokens)), 0) AS fresh_input_tokens,
                      COALESCE(SUM(output_tokens), 0) AS output_tokens,
                      COALESCE(SUM(cache_read_tokens), 0) AS cache_read_tokens,
                      COALESCE(SUM(cache_write_tokens), 0) AS cache_write_tokens,
                      SUM(total_cost_usd) AS total_cost_usd,
                      SUM(CASE WHEN total_cost_usd IS NOT NULL THEN 1 ELSE 0 END) AS priced_requests,
                      COALESCE(SUM(COALESCE(duration_ms, 0)), 0) AS duration_ms
               FROM usage_log
               WHERE session_id IN ({placeholders})
               GROUP BY session_id, purpose, model"#
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().copied()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, Option<f64>>(9)?,
                row.get::<_, i64>(10)?,
                row.get::<_, i64>(11)?,
            ))
        })?;
        for row in rows {
            let (
                row_session,
                purpose,
                model,
                requests,
                input_tokens,
                fresh_input,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
                total_cost_usd,
                priced_requests,
                duration_ms,
            ) = row?;
            let agg = UsageLogAggRow {
                requests,
                input_tokens,
                fresh_input_tokens: fresh_input,
                cache_read_tokens,
                cache_write_tokens,
                output_tokens,
                cost_usd: total_cost_usd,
                priced_requests,
                duration_ms,
            };
            total.accumulate(&agg);
            if row_session == session_id {
                main.accumulate(&agg);
            } else if sub_set.contains(row_session.as_str()) {
                sub_usage.accumulate(&agg);
            } else if btw_set.contains(row_session.as_str()) {
                btw_usage.accumulate(&agg);
            }
            by_model_map
                .entry(model.clone())
                .or_insert_with(|| UsageBreakdownRow::with_label(model))
                .accumulate(&agg);
            let scope = if sub_set.contains(row_session.as_str()) {
                "subagent"
            } else if btw_set.contains(row_session.as_str()) {
                "btw"
            } else {
                purpose.as_str()
            };
            by_scope_map
                .entry(scope.to_string())
                .or_insert_with(|| UsageBreakdownRow::with_label(scope))
                .accumulate(&agg);
        }
    }

    let mut tool_sessions: Vec<&str> = Vec::with_capacity(1 + sub_ids.len() + btw_ids.len());
    let mut tool_seen: HashSet<&str> = HashSet::with_capacity(1 + sub_ids.len() + btw_ids.len());
    push_unique_session(&mut tool_sessions, &mut tool_seen, session_id);
    for id in &sub_ids {
        push_unique_session(&mut tool_sessions, &mut tool_seen, id.as_str());
    }
    for id in &btw_ids {
        push_unique_session(&mut tool_sessions, &mut tool_seen, id.as_str());
    }
    let mut total_tool_calls = 0i64;
    let mut failed_tool_calls = 0i64;
    let mut sub_tool_calls = 0i64;
    let mut sub_failed_tool_calls = 0i64;
    let mut tool_map: HashMap<String, ToolUsageRow> = HashMap::new();
    for chunk in tool_sessions.chunks(IN_CHUNK_SIZE) {
        let placeholders = sql_placeholders(chunk.len());
        let sql = format!(
            r#"SELECT session_id, name,
                      COUNT(*) AS total,
                      SUM(CASE WHEN status = 'failed' THEN 1 ELSE 0 END) AS failed,
                      COALESCE(SUM(COALESCE(duration_ms, 0)), 0) AS duration_ms
               FROM agent_tool_call
               WHERE session_id IN ({placeholders})
               GROUP BY session_id, name"#
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().copied()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;
        for row in rows {
            let (row_session, name, count, failed, duration_ms) = row?;
            total_tool_calls = total_tool_calls.saturating_add(count);
            failed_tool_calls = failed_tool_calls.saturating_add(failed);
            if sub_set.contains(row_session.as_str()) {
                sub_tool_calls = sub_tool_calls.saturating_add(count);
                sub_failed_tool_calls = sub_failed_tool_calls.saturating_add(failed);
            }
            let entry = tool_map
                .entry(name.clone())
                .or_insert_with(|| ToolUsageRow {
                    name,
                    ..ToolUsageRow::default()
                });
            entry.total = entry.total.saturating_add(count);
            entry.failed = entry.failed.saturating_add(failed);
            entry.duration_ms = entry.duration_ms.saturating_add(duration_ms);
        }
    }

    let mut by_model: Vec<UsageBreakdownRow> = by_model_map.into_values().collect();
    by_model.sort_by(|a, b| {
        b.total_cost_usd
            .unwrap_or(-1.0)
            .total_cmp(&a.total_cost_usd.unwrap_or(-1.0))
            .then_with(|| b.total_tokens().cmp(&a.total_tokens()))
            .then_with(|| a.label.cmp(&b.label))
    });

    let mut by_scope: Vec<UsageBreakdownRow> = by_scope_map.into_values().collect();
    by_scope.sort_by(|a, b| {
        scope_order(&a.label)
            .cmp(&scope_order(&b.label))
            .then_with(|| b.total_tokens().cmp(&a.total_tokens()))
    });

    let mut top_tools: Vec<ToolUsageRow> = tool_map.into_values().collect();
    top_tools.sort_by(|a, b| b.total.cmp(&a.total).then_with(|| a.name.cmp(&b.name)));
    top_tools.truncate(TOP_TOOLS_LIMIT);

    Ok(SessionUsageSnapshot {
        turns,
        messages,
        total_tool_calls,
        failed_tool_calls,
        total,
        context_tokens,
        context_limit,
        main,
        subagents: SubagentUsageSummary {
            tool_calls: sub_tool_calls,
            failed_tool_calls: sub_failed_tool_calls,
            usage: sub_usage,
            ..subagents_meta
        },
        btw: BtwUsageSummary {
            usage: btw_usage,
            ..btw_meta
        },
        external,
        by_model,
        by_scope,
        top_tools,
    })
}

fn load_subagent_tree(
    conn: &Connection,
    session_id: &str,
) -> Result<(SubagentUsageSummary, Vec<String>)> {
    let mut stmt = conn.prepare(
        r#"WITH RECURSIVE sub_tree(child_session_id, status, depth) AS (
               SELECT child_session_id, status, 1
               FROM agent_subagent
               WHERE parent_session_id = ?1
               UNION
               SELECT a.child_session_id, a.status, t.depth + 1
               FROM agent_subagent a
               JOIN sub_tree t ON a.parent_session_id = t.child_session_id
               WHERE t.depth < 32
           )
           SELECT child_session_id, status FROM sub_tree"#,
    )?;
    let rows = stmt.query_map(params![session_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut summary = SubagentUsageSummary::default();
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    for row in rows {
        let (child_id, status) = row?;
        if child_id == session_id || !seen.insert(child_id.clone()) {
            continue;
        }
        ids.push(child_id);
        summary.total_agents += 1;
        match status.as_str() {
            "pending" | "running" | "blocked" => summary.running += 1,
            "completed" => summary.completed += 1,
            "failed" => summary.failed += 1,
            "cancelled" => summary.cancelled += 1,
            _ => {}
        }
    }
    Ok((summary, ids))
}

fn load_btw_summary(conn: &Connection, session_id: &str) -> Result<(BtwUsageSummary, Vec<String>)> {
    let mut stmt = conn.prepare(
        r#"SELECT t.child_session_id,
                  (SELECT COUNT(*) FROM agent_btw_batch b WHERE b.thread_id = t.external_id) AS batches,
                  (SELECT COUNT(*) FROM agent_btw_recipient r
                   JOIN agent_btw_batch b ON b.external_id = r.batch_id
                   WHERE b.thread_id = t.external_id) AS recipients,
                  (SELECT COUNT(*) FROM agent_btw_recipient r
                   JOIN agent_btw_batch b ON b.external_id = r.batch_id
                   WHERE b.thread_id = t.external_id AND r.status = 'failed') AS failed_recipients
           FROM agent_btw_thread t
           WHERE t.parent_session_id = ?1"#,
    )?;
    let rows = stmt.query_map(params![session_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })?;
    let mut summary = BtwUsageSummary::default();
    let mut ids = Vec::new();
    for row in rows {
        let (child_id, batches, recipients, failed) = row?;
        ids.push(child_id);
        summary.threads += 1;
        summary.batches = summary.batches.saturating_add(batches);
        summary.recipients = summary.recipients.saturating_add(recipients);
        summary.failed_recipients = summary.failed_recipients.saturating_add(failed);
    }
    Ok((summary, ids))
}

fn load_external_summary(
    conn: &Connection,
    workspace_external: &str,
    session_id: &str,
) -> Result<ExternalUsageSummary> {
    let mut stmt = conn.prepare(
        r#"SELECT provider, status,
                  MAX(0, COALESCE(completed_at_ms, updated_at_ms) - created_at_ms) AS dur_ms
           FROM agent_external_run
           WHERE workspace_id = ?1 AND parent_session_id = ?2"#,
    )?;
    let rows = stmt.query_map(params![workspace_external, session_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
        ))
    })?;
    let mut summary = ExternalUsageSummary::default();
    let mut by_provider: BTreeMap<String, ExternalProviderRow> = BTreeMap::new();
    for row in rows {
        let (provider, status, dur_ms) = row?;
        summary.total_runs += 1;
        summary.duration_ms = summary.duration_ms.saturating_add(dur_ms);
        let entry = by_provider
            .entry(provider.clone())
            .or_insert_with(|| ExternalProviderRow {
                provider,
                ..ExternalProviderRow::default()
            });
        entry.total += 1;
        entry.duration_ms = entry.duration_ms.saturating_add(dur_ms);
        match status.as_str() {
            "starting" | "running" | "waiting_input" | "waiting_approval" => {
                summary.running += 1;
                entry.running += 1;
            }
            "idle" => {
                summary.idle += 1;
                entry.idle += 1;
            }
            "completed" => {
                summary.completed += 1;
                entry.completed += 1;
            }
            "failed" => {
                summary.failed += 1;
                entry.failed += 1;
            }
            "interrupted" => {
                summary.interrupted += 1;
                entry.interrupted += 1;
            }
            "cancelled" => {
                summary.cancelled += 1;
                entry.cancelled += 1;
            }
            _ => {}
        }
    }
    let mut list: Vec<ExternalProviderRow> = by_provider.into_values().collect();
    list.sort_by(|a, b| {
        b.total
            .cmp(&a.total)
            .then_with(|| a.provider.cmp(&b.provider))
    });
    summary.by_provider = list;
    Ok(summary)
}

fn push_unique_session<'a>(
    out: &mut Vec<&'a str>,
    seen: &mut HashSet<&'a str>,
    session_id: &'a str,
) {
    if seen.insert(session_id) {
        out.push(session_id);
    }
}

fn sql_placeholders(count: usize) -> String {
    (1..=count)
        .map(|idx| format!("?{idx}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn scope_order(scope: &str) -> u8 {
    match scope {
        "chat" => 0,
        "subagent" => 1,
        "btw" => 2,
        "compaction" => 3,
        "recap" => 4,
        "title" => 5,
        _ => 6,
    }
}

#[cfg(test)]
mod tests;
