//! 工作区布局、窗格与 Agent 记录的持久化服务：启动/开区恢复、脏位增量同步与退出兜底。

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::app::prompt::PromptPageId;
use crate::app::state::lx::{LxEntry, is_ai_web_session};
use crate::app::state::workspace_layout::{
    agent_kind_from_str, ai_web_site_from_str, lx_entry_from_str, pane_kind_from_str,
    pane_view_from_str, to_tile_layout_snapshot,
};
use crate::app::state::{
    AgentPromptRef, AgentTitleOverride, AppState, Pane, PaneKind, PendingAgentLaunch, Tab,
};
use crate::app::update;
use crate::config::ai::ModelSelection;
use crate::db::workspace_layout::{PersistedAgentSlot, PersistedWorkspaceLayout};
use crate::detect::{AgentState, PaneAgentSnapshot, launch_names};
use crate::tiling::{PaneId, TileLayout};

use super::Persistence;

/// 重启恢复终端 CLI Agent 时，等待 shell 拉起前台进程的宽限窗口。
pub(crate) const TERMINAL_AGENT_RESTORE_GRACE: Duration = Duration::from_secs(5);

pub(super) fn canonical_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn restore_title(
    title: Option<String>,
    prompt_item_id: Option<i64>,
    prompt_page_id: Option<i64>,
) -> Option<AgentTitleOverride> {
    let text = title.filter(|raw| !raw.trim().is_empty())?;
    let prompt = match (prompt_item_id, prompt_page_id) {
        (Some(item_id), Some(page_id)) => Some(AgentPromptRef {
            item_id,
            page_id: PromptPageId::Saved(page_id),
        }),
        _ => None,
    };
    Some(AgentTitleOverride { text, prompt })
}

impl Persistence {
    /// 启动或打开工作区后恢复该工作区保存的 Tabs / Panes / Agents（不加载 `lx-native` 消息列表）。
    ///
    /// 若同一 canonical 目录已存在其它已打开工作区，为防止重复拉起 CLI Agent 或争抢会话，跳过恢复。
    pub fn restore_workspace_layout(
        &mut self,
        state: &mut AppState,
        workspace_index: usize,
    ) -> bool {
        let Some(ws) = state.workspaces.get(workspace_index) else {
            return false;
        };
        let Some(cwd) = ws.cwd.clone() else {
            return false;
        };
        let canon = canonical_path(&cwd);
        let has_duplicate_open = state.workspaces.iter().enumerate().any(|(i, other)| {
            i != workspace_index
                && other
                    .cwd
                    .as_deref()
                    .is_some_and(|other_cwd| canonical_path(other_cwd) == canon)
        });
        if has_duplicate_open {
            return false;
        }
        let Some(persisted) = self.with_db(|db| db.load_workspace_layout(&cwd)).flatten() else {
            return false;
        };
        if persisted.tabs.is_empty() {
            return false;
        }

        let startup = state.workspaces[workspace_index]
            .tabs
            .first()
            .and_then(|tab| tab.root_pane().and_then(|id| tab.pane(id)))
            .map(|pane| pane.lx.startup)
            .unwrap_or_default();

        let mut restored_tabs = Vec::with_capacity(persisted.tabs.len());
        let now = Instant::now();
        for tab_rec in &persisted.tabs {
            let snap = to_tile_layout_snapshot(&tab_rec.layout);
            let Some((tile_layout, ids)) = TileLayout::from_snapshot(&snap) else {
                continue;
            };
            let mut panes_map: BTreeMap<PaneId, Pane> = BTreeMap::new();
            for (ordinal, pane_id) in ids.into_iter().enumerate() {
                let mut pane = Pane::new();
                pane.lx.startup = startup;
                if let Some(pane_rec) = tab_rec
                    .panes
                    .iter()
                    .find(|item| item.pane_ordinal == ordinal)
                {
                    pane.view = pane_view_from_str(&pane_rec.view);
                    pane.kind = pane_kind_from_str(&pane_rec.kind);
                    pane.lx.entry = lx_entry_from_str(&pane_rec.lx_entry);
                    pane.lx.ai_web_site = ai_web_site_from_str(&pane_rec.ai_web_site);
                }
                for agent in persisted.agents.iter().filter(|item| {
                    item.tab_position == tab_rec.position && item.pane_ordinal == ordinal
                }) {
                    let title_override = restore_title(
                        agent.title.clone(),
                        agent.prompt_item_id,
                        agent.prompt_page_id,
                    );
                    match agent.slot {
                        PersistedAgentSlot::Lx => {
                            let Some(session_id) = agent
                                .lx_session_id
                                .as_deref()
                                .filter(|sid| !sid.trim().is_empty())
                            else {
                                continue;
                            };
                            if let Some(entry_str) = agent.lx_entry.as_deref() {
                                pane.lx.entry = lx_entry_from_str(entry_str);
                            }
                            if let Some(site_str) = agent.ai_web_site.as_deref() {
                                pane.lx.ai_web_site = ai_web_site_from_str(site_str);
                            }
                            if is_ai_web_session(session_id) != (pane.lx.entry == LxEntry::AiWeb) {
                                tracing::warn!(
                                    session = %session_id,
                                    "skipping mismatched lx_entry and session_id during restore"
                                );
                                continue;
                            }
                            pane.lx.chat.session_id = Some(session_id.to_string());
                            pane.lx
                                .chat
                                .set_session_title(agent.lx_session_title.clone());
                            if let (Some(provider), Some(model)) =
                                (agent.model_provider.as_ref(), agent.model_id.as_ref())
                            {
                                pane.lx.chat.selection = Some(ModelSelection {
                                    provider: provider.clone(),
                                    model: model.clone(),
                                    variant: agent.model_variant.clone(),
                                });
                            }
                            pane.lx.chat.agent_title_override = title_override;
                            // 仅 lx-native 具备本地 SQLite 消息表需要按需懒加载。
                            pane.lx.chat.pending_lazy_load = pane.lx.entry == LxEntry::Native;
                        }
                        PersistedAgentSlot::Terminal => {
                            let Some(kind) = agent
                                .terminal_agent_kind
                                .as_deref()
                                .and_then(agent_kind_from_str)
                            else {
                                continue;
                            };
                            let command = agent
                                .terminal_command
                                .as_deref()
                                .map(str::trim)
                                .filter(|cmd| !cmd.is_empty())
                                .map(str::to_string)
                                .unwrap_or_else(|| launch_names(kind)[0].to_string());
                            pane.kind = PaneKind::Terminal;
                            pane.terminal_agent_command = Some(command.clone());
                            pane.terminal_agent_title = title_override.map(|ov| (kind, ov));
                            if agent.terminal_agent_exited {
                                if pane.terminal_agent_title.is_some() {
                                    pane.terminal_agent_exited = true;
                                } else {
                                    pane.terminal_agent_exited = false;
                                    pane.terminal_agent_command = None;
                                }
                                pane.agent = None;
                                pane.pending_launch = None;
                                pane.restoring_agent = None;
                            } else {
                                pane.terminal_agent_exited = false;
                                pane.agent = Some(PaneAgentSnapshot {
                                    kind,
                                    state: AgentState::Idle,
                                    title: None,
                                });
                                pane.pending_launch = Some(PendingAgentLaunch {
                                    command,
                                    at: now + update::AGENT_LAUNCH_DELAY,
                                });
                                pane.restoring_agent =
                                    Some((kind, now + TERMINAL_AGENT_RESTORE_GRACE));
                            }
                        }
                    }
                }
                panes_map.insert(pane_id, pane);
            }
            restored_tabs.push(Tab::from_restored_parts(
                tab_rec.name.clone(),
                tile_layout,
                panes_map,
            ));
        }

        if restored_tabs.is_empty() {
            return false;
        }

        let snapshot = {
            let ws = &mut state.workspaces[workspace_index];
            let last_tab = restored_tabs.len().saturating_sub(1);
            ws.tabs = restored_tabs;
            ws.active_tab = persisted.active_tab.min(last_tab);
            ws.layout_dirty = false;
            ws.to_persisted_layout()
        };
        self.cached_layouts.insert(canon, snapshot);
        let pane_ids: Vec<PaneId> = state.workspaces[workspace_index]
            .tabs
            .iter()
            .flat_map(|tab| tab.layout.pane_ids())
            .collect();
        for pane_id in pane_ids {
            update::refresh_lx_status(state, pane_id);
        }
        true
    }

    /// 按路径定位刚打开的未修改空白工作区并恢复其布局；已有重复同路径工作区、已产生改动或未找到时跳过。
    pub fn restore_workspace_layout_for_path(&mut self, state: &mut AppState, path: &Path) -> bool {
        let target = canonical_path(path);
        let Some(index) = state.workspaces.iter().rposition(|ws| {
            ws.cwd
                .as_deref()
                .is_some_and(|cwd| canonical_path(cwd) == target)
                && !ws.layout_dirty
                && ws.tabs.len() == 1
                && ws.tabs[0].layout.pane_ids().len() == 1
                && ws.tabs[0]
                    .root_pane()
                    .and_then(|id| ws.tabs[0].pane(id))
                    .is_some_and(|pane| {
                        !pane.lx.has_active_session()
                            && pane.agent.is_none()
                            && !pane.terminal_agent_exited
                            && pane.terminal_agent_title.is_none()
                    })
        }) else {
            return false;
        };
        self.restore_workspace_layout(state, index)
    }

    /// 持久化指定工作区快照（先与内存缓存比对去重，无变化不写盘）。
    pub(super) fn save_workspace_layout_snapshot(
        &mut self,
        path: &Path,
        layout: &PersistedWorkspaceLayout,
    ) {
        let canon = canonical_path(path);
        if self.cached_layouts.get(&canon) == Some(layout) {
            return;
        }
        if self
            .with_db(|db| db.save_workspace_layout(path, layout))
            .is_some()
        {
            self.cached_layouts.insert(canon, layout.clone());
        }
    }

    /// 将当前标脏的工作区布局增量写回 SQLite（按 canonical 路径去重，重复工作区副本不覆盖主记录）。
    pub(super) fn sync_dirty_workspace_layouts(&mut self, state: &mut AppState) {
        self.sync_layouts_filtered(state, false);
    }

    /// 退出前兜底同步所有在开工作区的布局（捕获如分割线比例拖拽等未单独标脏的改动）。
    pub fn sync_all_open_layouts(&mut self, state: &mut AppState) {
        self.sync_layouts_filtered(state, true);
    }

    fn sync_layouts_filtered(&mut self, state: &mut AppState, include_clean: bool) {
        let mut seen_paths: HashSet<PathBuf> = HashSet::new();
        for ws in &mut state.workspaces {
            let Some(cwd) = ws.cwd.clone() else {
                ws.layout_dirty = false;
                continue;
            };
            let canon = canonical_path(&cwd);
            // 同一目录开多个工作区副本时，只以首个工作区为准持久化。
            if !seen_paths.insert(canon.clone()) {
                ws.layout_dirty = false;
                continue;
            }
            if !include_clean && !ws.layout_dirty {
                continue;
            }
            let snapshot = ws.to_persisted_layout();
            if self.cached_layouts.get(&canon) != Some(&snapshot)
                && self
                    .with_db(|db| db.save_workspace_layout(&cwd, &snapshot))
                    .is_some()
            {
                self.cached_layouts.insert(canon, snapshot);
            }
            ws.layout_dirty = false;
        }
    }
}

#[cfg(test)]
mod tests;
