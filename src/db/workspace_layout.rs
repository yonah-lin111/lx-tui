//! 工作区标签、窗格拓扑与在开 Agent 记录的 SQLite 持久化读写与记录类型。

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{Database, Result, now_ms};

/// 同一窗格内可并存的两个 Agent 槽位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersistedAgentSlot {
    Lx,
    Terminal,
}

impl PersistedAgentSlot {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lx => "lx",
            Self::Terminal => "terminal",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "lx" => Some(Self::Lx),
            "terminal" => Some(Self::Terminal),
            _ => None,
        }
    }
}

/// 可序列化的平铺树节点记录（叶节点以树序 0 基下标表示）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersistedTileNode {
    Pane(usize),
    Split {
        horizontal: bool,
        ratio: f32,
        first: Box<PersistedTileNode>,
        second: Box<PersistedTileNode>,
    },
}

/// 可序列化的平铺布局记录。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersistedTileLayout {
    pub root: PersistedTileNode,
    pub focus: usize,
    pub collapsed: Option<usize>,
}

/// 工作区级完整布局与在开 Agent 持久化快照。
#[derive(Debug, Clone, PartialEq)]
pub struct PersistedWorkspaceLayout {
    pub active_tab: usize,
    pub tabs: Vec<PersistedTab>,
    pub agents: Vec<PersistedAgent>,
}

/// 单个顶部标签的持久化快照。
#[derive(Debug, Clone, PartialEq)]
pub struct PersistedTab {
    pub position: usize,
    pub name: Option<String>,
    pub layout: PersistedTileLayout,
    pub panes: Vec<PersistedPane>,
}

/// 标签内单个窗格的视图与入口持久化快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedPane {
    pub pane_ordinal: usize,
    pub view: String,
    pub kind: String,
    pub lx_entry: String,
    pub ai_web_site: String,
}

/// 挂在某窗格上的单条 Agent 持久化记录（`lx-*` 或终端外部 CLI Agent）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedAgent {
    pub tab_position: usize,
    pub pane_ordinal: usize,
    pub slot: PersistedAgentSlot,
    pub lx_entry: Option<String>,
    pub ai_web_site: Option<String>,
    pub lx_session_id: Option<String>,
    pub lx_session_title: Option<String>,
    pub model_provider: Option<String>,
    pub model_id: Option<String>,
    pub model_variant: Option<String>,
    pub terminal_agent_kind: Option<String>,
    pub terminal_command: Option<String>,
    pub terminal_agent_exited: bool,
    pub terminal_session_id: Option<String>,
    pub terminal_session_title: Option<String>,
    pub worktree_path: Option<String>,
    pub worktree_branch: Option<String>,
    pub worktree_manual: bool,
    pub title: Option<String>,
    pub prompt_item_id: Option<i64>,
    pub prompt_page_id: Option<i64>,
}

fn encode_layout(layout: &PersistedTileLayout) -> std::result::Result<String, serde_json::Error> {
    serde_json::to_string(layout)
}

fn decode_layout(raw: &str) -> Option<PersistedTileLayout> {
    serde_json::from_str(raw).ok()
}

impl Database {
    /// 保存工作区的完整标签、窗格与 Agent 记录快照（单事务全量覆盖，保证删减标签/Agent 无残留）。
    pub fn save_workspace_layout(
        &self,
        workspace_path: &Path,
        layout: &PersistedWorkspaceLayout,
    ) -> Result<()> {
        self.ensure_workspace(workspace_path)?;
        let Some(workspace_id) = self.workspace_external_id(workspace_path)? else {
            return Ok(());
        };
        let encoded_tabs: Vec<(usize, Option<&str>, String)> = layout
            .tabs
            .iter()
            .filter_map(|tab| match encode_layout(&tab.layout) {
                Ok(json) => Some((tab.position, tab.name.as_deref(), json)),
                Err(error) => {
                    tracing::warn!(%error, tab = tab.position, "serializing tab layout failed");
                    None
                }
            })
            .collect();
        let valid_tab_positions: HashSet<usize> =
            encoded_tabs.iter().map(|(pos, _, _)| *pos).collect();

        let now = now_ms();
        let active_tab = i64::try_from(layout.active_tab).unwrap_or(0);
        let transaction = self.write_transaction()?;
        transaction.execute(
            r#"INSERT INTO workspace_layout_state (workspace_id, active_tab, updated_at_ms)
               VALUES (?1, ?2, ?3)
               ON CONFLICT(workspace_id) DO UPDATE SET
                   active_tab = excluded.active_tab,
                   updated_at_ms = excluded.updated_at_ms"#,
            params![workspace_id, active_tab, now],
        )?;
        transaction.execute(
            "DELETE FROM workspace_agent WHERE workspace_id = ?1",
            params![workspace_id],
        )?;
        transaction.execute(
            "DELETE FROM workspace_pane WHERE workspace_id = ?1",
            params![workspace_id],
        )?;
        transaction.execute(
            "DELETE FROM workspace_tab WHERE workspace_id = ?1",
            params![workspace_id],
        )?;

        for (position, name, layout_json) in &encoded_tabs {
            let pos = i64::try_from(*position).unwrap_or(0);
            transaction.execute(
                "INSERT INTO workspace_tab (workspace_id, position, name, layout_json)
                 VALUES (?1, ?2, ?3, ?4)",
                params![workspace_id, pos, name, layout_json],
            )?;
        }

        for tab in &layout.tabs {
            if !valid_tab_positions.contains(&tab.position) {
                continue;
            }
            let tab_pos = i64::try_from(tab.position).unwrap_or(0);
            for pane in &tab.panes {
                let pane_ord = i64::try_from(pane.pane_ordinal).unwrap_or(0);
                transaction.execute(
                    r#"INSERT INTO workspace_pane
                           (workspace_id, tab_position, pane_ordinal, view, kind, lx_entry, ai_web_site)
                       VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"#,
                    params![
                        workspace_id,
                        tab_pos,
                        pane_ord,
                        pane.view,
                        pane.kind,
                        pane.lx_entry,
                        pane.ai_web_site
                    ],
                )?;
            }
        }

        for agent in &layout.agents {
            if !valid_tab_positions.contains(&agent.tab_position) {
                continue;
            }
            let tab_pos = i64::try_from(agent.tab_position).unwrap_or(0);
            let pane_ord = i64::try_from(agent.pane_ordinal).unwrap_or(0);
            transaction.execute(
                r#"INSERT INTO workspace_agent
                       (workspace_id, tab_position, pane_ordinal, slot,
                        lx_entry, ai_web_site, lx_session_id, lx_session_title,
                        model_provider, model_id, model_variant,
                        terminal_agent_kind, terminal_command, terminal_agent_exited,
                        terminal_session_id, terminal_session_title,
                        worktree_path, worktree_branch, worktree_manual,
                        title, prompt_item_id, prompt_page_id, updated_at_ms)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)"#,
                params![
                    workspace_id,
                    tab_pos,
                    pane_ord,
                    agent.slot.as_str(),
                    agent.lx_entry,
                    agent.ai_web_site,
                    agent.lx_session_id,
                    agent.lx_session_title,
                    agent.model_provider,
                    agent.model_id,
                    agent.model_variant,
                    agent.terminal_agent_kind,
                    agent.terminal_command,
                    i64::from(agent.terminal_agent_exited),
                    agent.terminal_session_id,
                    agent.terminal_session_title,
                    agent.worktree_path,
                    agent.worktree_branch,
                    i64::from(agent.worktree_manual),
                    agent.title,
                    agent.prompt_item_id,
                    agent.prompt_page_id,
                    now,
                ],
            )?;
        }

        transaction.commit()?;
        Ok(())
    }

    /// 读取指定工作区上次保存的布局与 Agent 记录；尚未保存过返回 None。
    pub fn load_workspace_layout(
        &self,
        workspace_path: &Path,
    ) -> Result<Option<PersistedWorkspaceLayout>> {
        let Some(workspace_id) = self.workspace_external_id(workspace_path)? else {
            return Ok(None);
        };
        let active_tab_opt: Option<i64> = self
            .conn
            .query_row(
                "SELECT active_tab FROM workspace_layout_state WHERE workspace_id = ?1",
                params![workspace_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(active_tab_raw) = active_tab_opt else {
            return Ok(None);
        };

        let mut tab_stmt = self.conn.prepare(
            "SELECT position, name, layout_json
             FROM workspace_tab
             WHERE workspace_id = ?1
             ORDER BY position ASC",
        )?;
        let tab_rows = tab_stmt
            .query_map(params![workspace_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut pane_stmt = self.conn.prepare(
            "SELECT tab_position, pane_ordinal, view, kind, lx_entry, ai_web_site
             FROM workspace_pane
             WHERE workspace_id = ?1
             ORDER BY tab_position ASC, pane_ordinal ASC",
        )?;
        let pane_rows = pane_stmt
            .query_map(params![workspace_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut panes_by_tab: BTreeMap<usize, Vec<PersistedPane>> = BTreeMap::new();
        for (tab_pos_raw, pane_ord_raw, view, kind, lx_entry, ai_web_site) in pane_rows {
            let Ok(tab_pos) = usize::try_from(tab_pos_raw) else {
                continue;
            };
            let Ok(pane_ordinal) = usize::try_from(pane_ord_raw) else {
                continue;
            };
            panes_by_tab
                .entry(tab_pos)
                .or_default()
                .push(PersistedPane {
                    pane_ordinal,
                    view,
                    kind,
                    lx_entry,
                    ai_web_site,
                });
        }

        let mut tabs = Vec::with_capacity(tab_rows.len());
        for (pos_raw, name, layout_json) in tab_rows {
            let Ok(position) = usize::try_from(pos_raw) else {
                continue;
            };
            let Some(layout) = decode_layout(&layout_json) else {
                tracing::warn!(
                    tab = position,
                    "corrupt workspace tab layout json; skipping"
                );
                continue;
            };
            let panes = panes_by_tab.remove(&position).unwrap_or_default();
            tabs.push(PersistedTab {
                position,
                name,
                layout,
                panes,
            });
        }

        let mut agent_stmt = self.conn.prepare(
            "SELECT tab_position, pane_ordinal, slot,
                    lx_entry, ai_web_site, lx_session_id, lx_session_title,
                    model_provider, model_id, model_variant,
                    terminal_agent_kind, terminal_command, terminal_agent_exited,
                    terminal_session_id, terminal_session_title,
                    worktree_path, worktree_branch, worktree_manual,
                    title, prompt_item_id, prompt_page_id
             FROM workspace_agent
             WHERE workspace_id = ?1
             ORDER BY tab_position ASC, pane_ordinal ASC, slot ASC",
        )?;
        let agents = agent_stmt
            .query_map(params![workspace_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, Option<String>>(9)?,
                    row.get::<_, Option<String>>(10)?,
                    row.get::<_, Option<String>>(11)?,
                    row.get::<_, i64>(12)?,
                    row.get::<_, Option<String>>(13)?,
                    row.get::<_, Option<String>>(14)?,
                    row.get::<_, Option<String>>(15)?,
                    row.get::<_, Option<String>>(16)?,
                    row.get::<_, i64>(17)?,
                    row.get::<_, Option<String>>(18)?,
                    row.get::<_, Option<i64>>(19)?,
                    row.get::<_, Option<i64>>(20)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(
                |(
                    tab_pos_raw,
                    pane_ord_raw,
                    slot_raw,
                    lx_entry,
                    ai_web_site,
                    lx_session_id,
                    lx_session_title,
                    model_provider,
                    model_id,
                    model_variant,
                    terminal_agent_kind,
                    terminal_command,
                    terminal_agent_exited,
                    terminal_session_id,
                    terminal_session_title,
                    worktree_path,
                    worktree_branch,
                    worktree_manual,
                    title,
                    prompt_item_id,
                    prompt_page_id,
                )| {
                    Some(PersistedAgent {
                        tab_position: usize::try_from(tab_pos_raw).ok()?,
                        pane_ordinal: usize::try_from(pane_ord_raw).ok()?,
                        slot: PersistedAgentSlot::parse(&slot_raw)?,
                        lx_entry,
                        ai_web_site,
                        lx_session_id,
                        lx_session_title,
                        model_provider,
                        model_id,
                        model_variant,
                        terminal_agent_kind,
                        terminal_command,
                        terminal_agent_exited: terminal_agent_exited != 0,
                        terminal_session_id,
                        terminal_session_title,
                        worktree_path,
                        worktree_branch,
                        worktree_manual: worktree_manual != 0,
                        title,
                        prompt_item_id,
                        prompt_page_id,
                    })
                },
            )
            .collect();

        Ok(Some(PersistedWorkspaceLayout {
            active_tab: usize::try_from(active_tab_raw).unwrap_or(0),
            tabs,
            agents,
        }))
    }
}

#[cfg(test)]
mod tests;
