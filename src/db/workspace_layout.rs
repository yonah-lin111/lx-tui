//! 工作区标签、窗格拓扑与在开 Agent 记录的 SQLite 持久化读写。

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::app::state::workspace_layout::{
    PersistedAgent, PersistedAgentSlot, PersistedPane, PersistedTab, PersistedWorkspaceLayout,
};
use crate::tiling::{TileLayoutSnapshot, TileNodeSnapshot};

use super::{Database, Result, now_ms};

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SerTileNode {
    Pane(usize),
    Split {
        horizontal: bool,
        ratio: f32,
        first: Box<SerTileNode>,
        second: Box<SerTileNode>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
struct SerTileLayout {
    root: SerTileNode,
    focus: usize,
    collapsed: Option<usize>,
}

fn ser_node(node: &TileNodeSnapshot) -> SerTileNode {
    match node {
        TileNodeSnapshot::Pane(ordinal) => SerTileNode::Pane(*ordinal),
        TileNodeSnapshot::Split {
            horizontal,
            ratio,
            first,
            second,
        } => SerTileNode::Split {
            horizontal: *horizontal,
            ratio: *ratio,
            first: Box::new(ser_node(first)),
            second: Box::new(ser_node(second)),
        },
    }
}

fn deser_node(node: SerTileNode) -> TileNodeSnapshot {
    match node {
        SerTileNode::Pane(ordinal) => TileNodeSnapshot::Pane(ordinal),
        SerTileNode::Split {
            horizontal,
            ratio,
            first,
            second,
        } => TileNodeSnapshot::Split {
            horizontal,
            ratio,
            first: Box::new(deser_node(*first)),
            second: Box::new(deser_node(*second)),
        },
    }
}

fn encode_layout(layout: &TileLayoutSnapshot) -> std::result::Result<String, serde_json::Error> {
    serde_json::to_string(&SerTileLayout {
        root: ser_node(&layout.root),
        focus: layout.focus,
        collapsed: layout.collapsed,
    })
}

fn decode_layout(raw: &str) -> Option<TileLayoutSnapshot> {
    let parsed: SerTileLayout = serde_json::from_str(raw).ok()?;
    Some(TileLayoutSnapshot {
        root: deser_node(parsed.root),
        focus: parsed.focus,
        collapsed: parsed.collapsed,
    })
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
            let tab_pos = i64::try_from(agent.tab_position).unwrap_or(0);
            let pane_ord = i64::try_from(agent.pane_ordinal).unwrap_or(0);
            transaction.execute(
                r#"INSERT INTO workspace_agent
                       (workspace_id, tab_position, pane_ordinal, slot,
                        lx_entry, ai_web_site, lx_session_id, lx_session_title,
                        model_provider, model_id, model_variant,
                        terminal_agent_kind, terminal_command,
                        title, prompt_item_id, prompt_page_id, updated_at_ms)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)"#,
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
                    terminal_agent_kind, terminal_command,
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
                    row.get::<_, Option<String>>(12)?,
                    row.get::<_, Option<i64>>(13)?,
                    row.get::<_, Option<i64>>(14)?,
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
