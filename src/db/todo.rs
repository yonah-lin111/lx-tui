//! 作用域化 todo 日程列表的持久化：按 `(workspace_key, entry_date)` 读取、UPSERT 写入、
//! 删除、重排、跨日顺延、跨作用域移动与撤销恢复。
//!
//! 表结构见 `migration::SCHEMA_V15_TODO`、`SCHEMA_V21_TODO_INDEXES` 与
//! `v38_todo_workspace::SCHEMA_V38_TODO_WORKSPACE_INDEXES`。
//! `workspace_key` 为 `""`（[`GLOBAL_WORKSPACE_KEY`]）表示全局 Todo，非空为工作区 `repo_key` 路径；
//! 各作用域内按本地日期 `entry_date`（`YYYY-MM-DD`）分区组织。
//!
//! `position` 是各 `(workspace_key, entry_date)` 分区内的密集递增排序位（0 基、无空洞），
//! 由写操作在单事务内维护；`id` 是稳定业务键，UPSERT 与删除都以它为准。

pub mod date;
pub mod query;
mod scope;

use std::collections::{BTreeMap, BTreeSet, HashMap};

pub use date::*;
pub use query::{
    TodoDailyRow, TodoFilter, TodoGroupRow, TodoHome, TodoItemRow, TodoPage, TodoSummary,
};
use rusqlite::{OptionalExtension, params};

use super::{Database, DbError, Result, new_external_id, now_ms};

/// 数据库中表示「全局 Todo（不属于任何工作区）」的哨兵值。
///
/// 刻意使用空串 `""` 而非 `NULL`，因为 SQLite 唯一索引将多个 `NULL` 视为互不相等，
/// 无法约束 `UNIQUE(workspace_key, entry_date, position)`。
pub const GLOBAL_WORKSPACE_KEY: &str = "";

/// 单条 todo 文本的字符上限；与 lx-agent 的 `content: 1..500` 一致。
///
/// 按**字符**而非字节计数：500 个汉字是 1500 字节，按字节判定会把中文拦在 167 字。
pub const MAX_TODO_TEXT_CHARS: usize = 500;

/// 重排位置时使用的临时偏移；所有行先移进该区间，再落回 `0..n`，
/// 避免中途撞 `idx_todo_scope_date_position` 唯一索引。
pub(super) const RENUMBER_OFFSET: i64 = 1_000_000;
/// 恢复撤销与跨作用域迁移插入行的临时区间（与 [`RENUMBER_OFFSET`] 不重叠）。
pub(super) const RESTORE_OFFSET: i64 = 2_000_000;

/// todo 条目状态；库内以 TEXT 存储并对齐 CHECK 约束。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TodoStatus {
    Todo,
    InProgress,
    Done,
}

impl TodoStatus {
    /// 库内文本值。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::InProgress => "in_progress",
            Self::Done => "done",
        }
    }

    /// 由库内文本解析；未知值视为 `Todo`（一条脏数据不该让整张列表读不出来）。
    pub fn from_db(value: &str) -> Self {
        match value {
            "in_progress" => Self::InProgress,
            "done" => Self::Done,
            _ => Self::Todo,
        }
    }

    /// `Space` 循环：todo → in_progress → done → todo。
    pub fn cycle(self) -> Self {
        match self {
            Self::Todo => Self::InProgress,
            Self::InProgress => Self::Done,
            Self::Done => Self::Todo,
        }
    }

    /// 状态排序权重：`InProgress` → `Todo` → `Done`（数值越小越靠前）。
    ///
    /// 面板显式排序、`/addTodo` 候选与 Home 摘要卡共用这一语义。
    pub fn sort_rank(self) -> u8 {
        match self {
            Self::InProgress => 0,
            Self::Todo => 1,
            Self::Done => 2,
        }
    }
}

/// 日程优先级（四档，P0 最高），对齐 lx-agent 的 `SchedulePriority`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum TodoPriority {
    P0,
    #[default]
    P1,
    P2,
    P3,
}

impl TodoPriority {
    /// 全部四档序列（从高到低）。
    pub const ALL: [Self; 4] = [Self::P0, Self::P1, Self::P2, Self::P3];

    /// 库内与界面显示文本值。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::P0 => "P0",
            Self::P1 => "P1",
            Self::P2 => "P2",
            Self::P3 => "P3",
        }
    }

    /// 由库内文本解析；未知值回落 `P1`。
    pub fn from_db(value: &str) -> Self {
        match value {
            "P0" => Self::P0,
            "P2" => Self::P2,
            "P3" => Self::P3,
            _ => Self::P1,
        }
    }

    /// 循环切换：P0 → P1 → P2 → P3 → P0。
    pub fn cycle(self) -> Self {
        match self {
            Self::P0 => Self::P1,
            Self::P1 => Self::P2,
            Self::P2 => Self::P3,
            Self::P3 => Self::P0,
        }
    }
}

/// 单日待办统计：计划总数与已完成数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoDayStats {
    pub date: String,
    pub planned_count: usize,
    pub completed_count: usize,
}

/// 生成一个新的聚合组稳定 ID（`tgrp-<nanos>-<seq>`）。
pub fn new_todo_group_id() -> String {
    new_external_id("tgrp")
}

/// 为跨作用域迁移发生碰撞或部分拆组的 `group_id` 生成确定性无冲突新 ID，
/// 确保内存状态与数据库写入在无需额外同步的前提下产出完全一致的 `group_id`。
pub fn resolve_collision_group_id(gid: &str, occupied: &mut BTreeSet<String>) -> String {
    let mut seq = 1usize;
    loop {
        let candidate = format!("{gid}~{seq}");
        if occupied.insert(candidate.clone()) {
            return candidate;
        }
        seq += 1;
    }
}

/// 一条 todo；内存视图与库记录同构。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoRecord {
    /// 稳定 id（`todo-<nanos>-<seq>`），用于 UPSERT 与删除。
    pub id: String,
    /// 所属作用域键：`""`（[`GLOBAL_WORKSPACE_KEY`]）为全局 Todo，非空为规范化工作区 `repo_key` 路径。
    pub workspace_key: String,
    /// 归属日期（本地日期 `YYYY-MM-DD`）。
    pub entry_date: String,
    pub text: String,
    pub status: TodoStatus,
    pub priority: TodoPriority,
    /// 完成发生的本地日期；未完成时为 None。
    pub completed_date: Option<String>,
    /// 同作用域当日密集递增排序位（0 基）。
    pub position: i64,
    /// 所属聚合组稳定 ID（`tgrp-<nanos>-<seq>`）；独立条目为 `None`。
    pub group_id: Option<String>,
}

impl TodoRecord {
    /// 新建一条默认归属全局作用域、今日、优先级 `P1` 的待办；`position` 由调用方按插入点给出。
    pub fn new(text: impl Into<String>, status: TodoStatus, position: i64) -> Self {
        let entry_date = today_date();
        Self::new_on(entry_date, text, status, TodoPriority::P1, position)
    }

    /// 在指定日期与优先级下新建一条默认归属全局作用域的待办。
    pub fn new_on(
        entry_date: impl Into<String>,
        text: impl Into<String>,
        status: TodoStatus,
        priority: TodoPriority,
        position: i64,
    ) -> Self {
        let entry_date = entry_date.into();
        let completed_date = (status == TodoStatus::Done).then(|| entry_date.clone());
        Self {
            id: new_external_id("todo"),
            workspace_key: String::new(),
            entry_date,
            text: text.into(),
            status,
            priority,
            completed_date,
            position,
            group_id: None,
        }
    }

    /// 链式设定所属工作区作用域键（`""` 为全局）。
    pub fn with_workspace_key(mut self, key: impl Into<String>) -> Self {
        self.workspace_key = key.into();
        self
    }

    /// 链式设定归属日期。
    pub fn with_date(mut self, entry_date: impl Into<String>) -> Self {
        let date = entry_date.into();
        if self.status == TodoStatus::Done && self.completed_date.is_none() {
            self.completed_date = Some(date.clone());
        }
        self.entry_date = date;
        self
    }

    /// 链式设定优先级。
    pub fn with_priority(mut self, priority: TodoPriority) -> Self {
        self.priority = priority;
        self
    }

    /// 链式设定聚合组 ID。
    pub fn with_group_id(mut self, group_id: Option<String>) -> Self {
        self.group_id = group_id;
        self
    }
}

pub(super) fn map_todo_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TodoRecord> {
    Ok(TodoRecord {
        id: row.get(0)?,
        workspace_key: row.get(1)?,
        entry_date: row.get(2)?,
        text: row.get(3)?,
        status: TodoStatus::from_db(&row.get::<_, String>(4)?),
        priority: TodoPriority::from_db(&row.get::<_, String>(5)?),
        completed_date: row.get(6)?,
        position: row.get(7)?,
        group_id: row.get(8)?,
    })
}

impl Database {
    /// 读取全表，按 `(workspace_key, entry_date, position, id)` 升序。
    pub fn list_todos(&self) -> Result<Vec<TodoRecord>> {
        let mut statement = self.conn.prepare(
            "SELECT id, workspace_key, entry_date, text, status, priority, completed_date, position, group_id
             FROM todo
             ORDER BY workspace_key ASC, entry_date ASC, position ASC, id ASC",
        )?;
        Ok(statement
            .query_map([], map_todo_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// 按作用域与日期读取该日全部条目，按 `(position, id)` 升序。
    pub fn list_todos_by_scope_date(
        &self,
        workspace_key: &str,
        entry_date: &str,
    ) -> Result<Vec<TodoRecord>> {
        let mut statement = self.conn.prepare(
            "SELECT id, workspace_key, entry_date, text, status, priority, completed_date, position, group_id
             FROM todo
             WHERE workspace_key = ?1 AND entry_date = ?2
             ORDER BY position ASC, id ASC",
        )?;
        Ok(statement
            .query_map(params![workspace_key, entry_date], map_todo_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// 按日期读取全局作用域（[`GLOBAL_WORKSPACE_KEY`]）的条目，按 `position` 升序。
    pub fn list_todos_by_date(&self, entry_date: &str) -> Result<Vec<TodoRecord>> {
        self.list_todos_by_scope_date(GLOBAL_WORKSPACE_KEY, entry_date)
    }

    /// 查询指定作用域下所有历史日期（`< before_date`）且未完成的待办条目。
    pub fn list_past_incomplete_todos_in_scope(
        &self,
        workspace_key: &str,
        before_date: &str,
    ) -> Result<Vec<TodoRecord>> {
        let mut statement = self.conn.prepare(
            "SELECT id, workspace_key, entry_date, text, status, priority, completed_date, position, group_id
             FROM todo
             WHERE workspace_key = ?1 AND entry_date < ?2 AND status != 'done'
             ORDER BY entry_date ASC, position ASC, id ASC",
        )?;
        Ok(statement
            .query_map(params![workspace_key, before_date], map_todo_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// 查询所有作用域下历史日期（`< today`）且未完成的待办条目。
    pub fn list_past_incomplete_todos(&self, today: &str) -> Result<Vec<TodoRecord>> {
        let mut statement = self.conn.prepare(
            "SELECT id, workspace_key, entry_date, text, status, priority, completed_date, position, group_id
             FROM todo
             WHERE entry_date < ?1 AND status != 'done'
             ORDER BY entry_date ASC, workspace_key ASC, position ASC, id ASC",
        )?;
        Ok(statement
            .query_map(params![today], map_todo_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// 写入一条（UPSERT 语义）。
    ///
    /// - 行已存在且 `(workspace_key, entry_date)` 未变：更新 `text`/`status`/`priority`/`completed_date`/`group_id`/`updated_at_ms`，**不动 `position`**；
    /// - 行已存在但 `workspace_key` 或 `entry_date` 改变：移入目标 `(workspace_key, entry_date)` 的 `record.position`，并重排/清理源与目标双方；
    /// - 行不存在：在目标 `(workspace_key, entry_date)` 的 `record.position` 处插入，并把同区同日 `position >= at` 的行顺移 +1。
    pub fn save_todo(&self, record: &TodoRecord) -> Result<()> {
        let text = normalize_text(&record.text)?;
        let workspace_key = record.workspace_key.as_str();
        let entry_date = if record.entry_date.is_empty() {
            today_date()
        } else {
            record.entry_date.clone()
        };
        let completed_date = if record.status == TodoStatus::Done {
            Some(
                record
                    .completed_date
                    .clone()
                    .unwrap_or_else(|| entry_date.clone()),
            )
        } else {
            None
        };
        let transaction = self.write_transaction()?;
        let existing_scope_date: Option<(String, String)> = transaction
            .query_row(
                "SELECT workspace_key, entry_date FROM todo WHERE id = ?1",
                params![record.id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match existing_scope_date {
            Some((old_ws, old_date)) if old_ws == workspace_key && old_date == entry_date => {
                transaction.execute(
                    "UPDATE todo
                     SET text = ?1, status = ?2, priority = ?3, completed_date = ?4,
                         group_id = ?5, updated_at_ms = ?6
                     WHERE id = ?7",
                    params![
                        text,
                        record.status.as_str(),
                        record.priority.as_str(),
                        completed_date,
                        record.group_id.as_deref(),
                        now_ms(),
                        record.id.as_str()
                    ],
                )?;
                cleanup_singleton_groups(&transaction, workspace_key, &entry_date)?;
            }
            Some((old_ws, old_date)) => {
                let workspace_id = resolve_todo_workspace_id(&transaction, workspace_key)?;
                let at = record.position.max(0);
                shift_positions_from(&transaction, workspace_key, &entry_date, at)?;
                transaction.execute(
                    "UPDATE todo
                     SET workspace_key = ?1, workspace_id = ?2, entry_date = ?3, text = ?4, status = ?5, priority = ?6,
                         completed_date = ?7, position = ?8, group_id = ?9, updated_at_ms = ?10
                     WHERE id = ?11",
                    params![
                        workspace_key,
                        workspace_id,
                        entry_date.as_str(),
                        text,
                        record.status.as_str(),
                        record.priority.as_str(),
                        completed_date,
                        at,
                        record.group_id.as_deref(),
                        now_ms(),
                        record.id.as_str()
                    ],
                )?;
                renumber_scope_date(&transaction, &old_ws, &old_date)?;
                cleanup_singleton_groups(&transaction, &old_ws, &old_date)?;
                renumber_scope_date(&transaction, workspace_key, &entry_date)?;
                cleanup_singleton_groups(&transaction, workspace_key, &entry_date)?;
            }
            None => {
                let workspace_id = resolve_todo_workspace_id(&transaction, workspace_key)?;
                let at = record.position.max(0);
                shift_positions_from(&transaction, workspace_key, &entry_date, at)?;
                transaction.execute(
                    "INSERT INTO todo
                         (id, workspace_key, workspace_id, entry_date, text, status, priority, completed_date, position, group_id, created_at_ms, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
                    params![
                        record.id.as_str(),
                        workspace_key,
                        workspace_id,
                        entry_date.as_str(),
                        text,
                        record.status.as_str(),
                        record.priority.as_str(),
                        completed_date,
                        at,
                        record.group_id.as_deref(),
                        now_ms()
                    ],
                )?;
                renumber_scope_date(&transaction, workspace_key, &entry_date)?;
                cleanup_singleton_groups(&transaction, workspace_key, &entry_date)?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// 删除单条；记录不存在时返回 `Ok(false)`（幂等）。删除后把所属 `(workspace_key, entry_date)`
    /// 剩余位置重排为 `0..n`，并将该区该日因删除而只剩 1 条成员的聚合组自动退化为独立条目。
    pub fn delete_todo(&self, id: &str) -> Result<bool> {
        let transaction = self.write_transaction()?;
        let scope_date: Option<(String, String)> = transaction
            .query_row(
                "SELECT workspace_key, entry_date FROM todo WHERE id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let affected = transaction.execute("DELETE FROM todo WHERE id = ?1", params![id])?;
        if let Some((workspace_key, date)) = scope_date {
            renumber_scope_date(&transaction, &workspace_key, &date)?;
            cleanup_singleton_groups(&transaction, &workspace_key, &date)?;
        }
        transaction.commit()?;
        Ok(affected > 0)
    }

    /// 单事务同步指定作用域与日期下全部条目的顺序、聚合组归属、状态与优先级。
    pub fn sync_date_todos(
        &self,
        workspace_key: &str,
        entry_date: &str,
        records: &[TodoRecord],
    ) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute(
            "UPDATE todo SET position = position + ?1
             WHERE workspace_key = ?2 AND entry_date = ?3",
            params![RESTORE_OFFSET, workspace_key, entry_date],
        )?;
        let now = now_ms();
        for (index, record) in records.iter().enumerate() {
            let completed_date = if record.status == TodoStatus::Done {
                Some(
                    record
                        .completed_date
                        .clone()
                        .unwrap_or_else(|| entry_date.to_string()),
                )
            } else {
                None
            };
            transaction.execute(
                "UPDATE todo
                 SET workspace_key = ?1, status = ?2, priority = ?3, completed_date = ?4,
                     group_id = ?5, position = ?6, updated_at_ms = ?7
                 WHERE id = ?8 AND workspace_key = ?1 AND entry_date = ?9",
                params![
                    workspace_key,
                    record.status.as_str(),
                    record.priority.as_str(),
                    completed_date,
                    record.group_id.as_deref(),
                    index as i64,
                    now,
                    record.id.as_str(),
                    entry_date,
                ],
            )?;
        }
        renumber_scope_date(&transaction, workspace_key, entry_date)?;
        cleanup_singleton_groups(&transaction, workspace_key, entry_date)?;
        transaction.commit()?;
        Ok(())
    }

    /// 批量恢复被删记录（撤销）：按各自 `(workspace_key, entry_date)` 分桶并按原 `position` 插回、重排为 `0..n`。
    pub fn restore_todos(&self, records: &[TodoRecord]) -> Result<()> {
        if records.is_empty() {
            return Ok(());
        }
        let fallback_date = today_date();
        let mut buckets: BTreeMap<(String, String), Vec<&TodoRecord>> = BTreeMap::new();
        for record in records {
            let date = if record.entry_date.is_empty() {
                fallback_date.clone()
            } else {
                record.entry_date.clone()
            };
            buckets
                .entry((record.workspace_key.clone(), date))
                .or_default()
                .push(record);
        }
        let transaction = self.write_transaction()?;
        let mut old_partitions: BTreeSet<(String, String)> = BTreeSet::new();
        for ((workspace_key, date), mut restored) in buckets {
            restored.sort_by_key(|record| record.position);
            transaction.execute(
                "UPDATE todo SET position = position + ?1
                 WHERE workspace_key = ?2 AND entry_date = ?3",
                params![RENUMBER_OFFSET, workspace_key.as_str(), date.as_str()],
            )?;
            for (index, record) in restored.iter().enumerate() {
                let text = normalize_text(&record.text)?;
                let completed_date = if record.status == TodoStatus::Done {
                    Some(
                        record
                            .completed_date
                            .clone()
                            .unwrap_or_else(|| date.clone()),
                    )
                } else {
                    None
                };
                // 若同 ID 记录已存在于其它 `(workspace_key, entry_date)` 分区，
                // `INSERT OR REPLACE` 会静默删除旧行；记录受影响旧分区以便事务末尾重排与清理孤儿组。
                let existing_partition: Option<(String, String)> = transaction
                    .query_row(
                        "SELECT workspace_key, entry_date FROM todo WHERE id = ?1",
                        params![record.id.as_str()],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                if let Some((old_ws, old_date)) = existing_partition
                    && (old_ws.as_str(), old_date.as_str())
                        != (workspace_key.as_str(), date.as_str())
                {
                    old_partitions.insert((old_ws, old_date));
                }
                let workspace_id = resolve_todo_workspace_id(&transaction, &workspace_key)?;
                transaction.execute(
                    "INSERT OR REPLACE INTO todo
                         (id, workspace_key, workspace_id, entry_date, text, status, priority, completed_date, position, group_id, created_at_ms, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
                    params![
                        record.id.as_str(),
                        workspace_key.as_str(),
                        workspace_id,
                        date.as_str(),
                        text,
                        record.status.as_str(),
                        record.priority.as_str(),
                        completed_date,
                        RESTORE_OFFSET + index as i64,
                        record.group_id.as_deref(),
                        now_ms()
                    ],
                )?;
            }
            let mut existing: Vec<(i64, String)> = Vec::new();
            let mut statement = transaction.prepare(
                "SELECT id, position FROM todo
                 WHERE workspace_key = ?1 AND entry_date = ?2
                   AND position >= ?3 AND position < ?4",
            )?;
            let rows = statement.query_map(
                params![
                    workspace_key.as_str(),
                    date.as_str(),
                    RENUMBER_OFFSET,
                    RESTORE_OFFSET
                ],
                |row| Ok((row.get::<_, i64>(1)?, row.get::<_, String>(0)?)),
            )?;
            for row in rows {
                existing.push(row?);
            }
            drop(statement);
            existing.sort_by_key(|(position, _)| *position);
            let mut ordered: Vec<String> = existing.into_iter().map(|(_, id)| id).collect();
            for record in &restored {
                let at = usize::try_from(record.position.max(0))
                    .unwrap_or(usize::MAX)
                    .min(ordered.len());
                ordered.insert(at, record.id.clone());
            }
            let ordered = compact_grouped_ids(&transaction, &workspace_key, &date, ordered)?;
            apply_positions(&transaction, &ordered)?;
            cleanup_singleton_groups(&transaction, &workspace_key, &date)?;
        }
        for (old_ws, old_date) in old_partitions {
            renumber_scope_date(&transaction, &old_ws, &old_date)?;
            cleanup_singleton_groups(&transaction, &old_ws, &old_date)?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// 按指定 ID 顺序重排某作用域与日期下的条目位置。
    pub fn reorder_todos(
        &self,
        workspace_key: &str,
        entry_date: &str,
        ordered_ids: &[String],
    ) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute(
            "UPDATE todo SET position = position + ?1
             WHERE workspace_key = ?2 AND entry_date = ?3",
            params![RENUMBER_OFFSET, workspace_key, entry_date],
        )?;
        let mut statement = transaction.prepare(
            "SELECT id FROM todo
             WHERE workspace_key = ?1 AND entry_date = ?2
             ORDER BY position ASC",
        )?;
        let rows = statement.query_map(params![workspace_key, entry_date], |row| {
            row.get::<_, String>(0)
        })?;
        let existing: Vec<String> = rows.collect::<rusqlite::Result<_>>()?;
        drop(statement);
        let mut final_order: Vec<String> = Vec::with_capacity(existing.len());
        for id in ordered_ids {
            if existing.iter().any(|item| item == id) && !final_order.contains(id) {
                final_order.push(id.clone());
            }
        }
        for id in existing {
            if !final_order.contains(&id) {
                final_order.push(id);
            }
        }
        let final_order =
            compact_grouped_ids(&transaction, workspace_key, entry_date, final_order)?;
        apply_positions(&transaction, &final_order)?;
        transaction.commit()?;
        Ok(())
    }

    /// 将指定作用域下的一批待办顺延移动到目标日期末尾，并重排源日期与目标日期的位置；返回实际移动条数。
    pub fn rollover_todos_to_date(
        &self,
        workspace_key: &str,
        ids: &[String],
        target_date: &str,
    ) -> Result<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        let now = now_ms();
        let transaction = self.write_transaction()?;
        let mut source_dates = BTreeSet::new();
        let mut moved = 0usize;
        for (offset, id) in ids.iter().enumerate() {
            let old_date: Option<String> = transaction
                .query_row(
                    "SELECT entry_date FROM todo WHERE id = ?1 AND workspace_key = ?2",
                    params![id.as_str(), workspace_key],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(old) = old_date
                && old != target_date
            {
                source_dates.insert(old);
                moved += transaction.execute(
                    "UPDATE todo
                     SET entry_date = ?1, position = ?2, updated_at_ms = ?3
                     WHERE id = ?4 AND workspace_key = ?5",
                    params![
                        target_date,
                        RESTORE_OFFSET + offset as i64,
                        now,
                        id.as_str(),
                        workspace_key,
                    ],
                )?;
            }
        }
        if !source_dates.is_empty() {
            for old_date in source_dates {
                renumber_scope_date(&transaction, workspace_key, &old_date)?;
                cleanup_singleton_groups(&transaction, workspace_key, &old_date)?;
            }
            renumber_scope_date(&transaction, workspace_key, target_date)?;
            cleanup_singleton_groups(&transaction, workspace_key, target_date)?;
        }
        transaction.commit()?;
        Ok(moved)
    }

    /// 查询闭区间 `[start_date, end_date]` 内每日的计划数与已完成数。
    pub fn query_range_stats(&self, start_date: &str, end_date: &str) -> Result<Vec<TodoDayStats>> {
        let mut statement = self.conn.prepare(
            "SELECT entry_date,
                    COUNT(*),
                    SUM(CASE WHEN status = 'done' THEN 1 ELSE 0 END)
             FROM todo
             WHERE entry_date >= ?1 AND entry_date <= ?2
             GROUP BY entry_date
             ORDER BY entry_date ASC",
        )?;
        let rows = statement.query_map(params![start_date, end_date], |row| {
            let planned: i64 = row.get(1)?;
            let completed: i64 = row.get(2)?;
            Ok(TodoDayStats {
                date: row.get(0)?,
                planned_count: usize::try_from(planned.max(0)).unwrap_or(0),
                completed_count: usize::try_from(completed.max(0)).unwrap_or(0),
            })
        })?;
        let mut stats = Vec::new();
        for row in rows {
            stats.push(row?);
        }
        Ok(stats)
    }

    /// 条目总数（测试与诊断用）。
    pub fn todo_count(&self) -> Result<usize> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM todo", [], |row| row.get(0))?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// 读取某条 todo（测试与诊断用）。
    pub fn todo_by_id(&self, id: &str) -> Result<Option<TodoRecord>> {
        let mut statement = self.conn.prepare(
            "SELECT id, workspace_key, entry_date, text, status, priority, completed_date, position, group_id
             FROM todo
             WHERE id = ?1",
        )?;
        let mut rows = statement.query_map(params![id], map_todo_row)?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    }
}

/// 文本入库前校验并规范化：trim 后为空拒绝，超过上限拒绝；返回 trim 后的文本。
fn normalize_text(text: &str) -> Result<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(DbError::InvalidDraft);
    }
    if trimmed.chars().count() > MAX_TODO_TEXT_CHARS {
        return Err(DbError::MessageTooLarge);
    }
    Ok(trimmed.to_string())
}

/// 解析 Todo 所属工作区外键：全局作用域（`""`）返回 `None`，工作区作用域对齐 Prompt 确保 `workspace` 行存在。
fn resolve_todo_workspace_id(
    transaction: &rusqlite::Transaction<'_>,
    workspace_key: &str,
) -> Result<Option<String>> {
    if workspace_key.is_empty() {
        return Ok(None);
    }
    let id = super::workspace_active::ensure_workspace_id_in_tx(
        transaction,
        std::path::Path::new(workspace_key),
        "",
    )?;
    Ok(Some(id))
}

/// 把指定 `(workspace_key, entry_date)` 下 `position >= at` 的行整体顺移 +1（**从大到小**逐条更新）。
pub(super) fn shift_positions_from(
    transaction: &rusqlite::Transaction<'_>,
    workspace_key: &str,
    entry_date: &str,
    at: i64,
) -> Result<()> {
    let mut statement = transaction.prepare(
        "SELECT id FROM todo
         WHERE workspace_key = ?1 AND entry_date = ?2 AND position >= ?3
         ORDER BY position DESC",
    )?;
    let rows = statement.query_map(params![workspace_key, entry_date, at], |row| {
        row.get::<_, String>(0)
    })?;
    let ids: Vec<String> = rows.collect::<rusqlite::Result<_>>()?;
    drop(statement);
    for id in ids {
        transaction.execute(
            "UPDATE todo SET position = position + 1 WHERE id = ?1",
            params![id],
        )?;
    }
    Ok(())
}

/// 把某 `(workspace_key, entry_date)` 下的位置重排为 `0..n`（保持现有相对顺序，并将同 `group_id` 成员归拢连续）。
pub(super) fn renumber_scope_date(
    transaction: &rusqlite::Transaction<'_>,
    workspace_key: &str,
    entry_date: &str,
) -> Result<()> {
    transaction.execute(
        "UPDATE todo SET position = position + ?1
         WHERE workspace_key = ?2 AND entry_date = ?3 AND position < ?1",
        params![RENUMBER_OFFSET, workspace_key, entry_date],
    )?;
    let mut statement = transaction.prepare(
        "SELECT id FROM todo
         WHERE workspace_key = ?1 AND entry_date = ?2
         ORDER BY position ASC",
    )?;
    let rows = statement.query_map(params![workspace_key, entry_date], |row| {
        row.get::<_, String>(0)
    })?;
    let ordered: Vec<String> = rows.collect::<rusqlite::Result<_>>()?;
    drop(statement);
    let ordered = compact_grouped_ids(transaction, workspace_key, entry_date, ordered)?;
    apply_positions(transaction, &ordered)
}

/// 将指定 `(workspace_key, entry_date)` 下的 ID 序列按首次出现顺序把同 `group_id` 成员归拢为连续区间。
pub(super) fn compact_grouped_ids(
    transaction: &rusqlite::Transaction<'_>,
    workspace_key: &str,
    entry_date: &str,
    ordered_ids: Vec<String>,
) -> Result<Vec<String>> {
    let mut statement = transaction
        .prepare("SELECT id, group_id FROM todo WHERE workspace_key = ?1 AND entry_date = ?2")?;
    let rows = statement.query_map(params![workspace_key, entry_date], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    })?;
    let mut group_by_id: HashMap<String, Option<String>> = HashMap::new();
    for row in rows {
        let (id, group_id) = row?;
        group_by_id.insert(id, group_id.filter(|gid| !gid.is_empty()));
    }
    drop(statement);

    let mut compacted: Vec<String> = Vec::with_capacity(ordered_ids.len());
    let mut visited = vec![false; ordered_ids.len()];
    for i in 0..ordered_ids.len() {
        if visited[i] {
            continue;
        }
        visited[i] = true;
        let gid = group_by_id.get(&ordered_ids[i]).and_then(Option::as_deref);
        compacted.push(ordered_ids[i].clone());
        if let Some(group_id) = gid {
            for j in (i + 1)..ordered_ids.len() {
                if !visited[j]
                    && group_by_id.get(&ordered_ids[j]).and_then(Option::as_deref) == Some(group_id)
                {
                    visited[j] = true;
                    compacted.push(ordered_ids[j].clone());
                }
            }
        }
    }
    Ok(compacted)
}

/// 按给定顺序写入 0 基位置。
pub(super) fn apply_positions(
    transaction: &rusqlite::Transaction<'_>,
    ordered: &[String],
) -> Result<()> {
    for (index, id) in ordered.iter().enumerate() {
        transaction.execute(
            "UPDATE todo SET position = ?1 WHERE id = ?2",
            params![index as i64, id.as_str()],
        )?;
    }
    Ok(())
}

/// 将指定 `(workspace_key, entry_date)` 下成员数不足 2 条的孤儿聚合组清空 `group_id = NULL`。
pub(super) fn cleanup_singleton_groups(
    transaction: &rusqlite::Transaction<'_>,
    workspace_key: &str,
    entry_date: &str,
) -> Result<()> {
    transaction.execute(
        "UPDATE todo
         SET group_id = NULL
         WHERE workspace_key = ?1
           AND entry_date = ?2
           AND group_id IS NOT NULL
           AND group_id IN (
               SELECT group_id FROM todo
               WHERE workspace_key = ?1 AND entry_date = ?2 AND group_id IS NOT NULL
               GROUP BY group_id
               HAVING COUNT(*) < 2
           )",
        params![workspace_key, entry_date],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
