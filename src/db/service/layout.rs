//! 工作区布局、窗格与 Agent 记录的持久化服务：启动/开区恢复、脏位增量同步与退出兜底。

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::app::prompt::PromptPageId;
use crate::app::state::workspace_layout::{
    agent_kind_from_str, pane_kind_from_str, to_tile_layout_snapshot,
};
use crate::app::state::{
    AgentPromptRef, AgentSessionBinding, AgentTitleOverride, AgentWorktreeBinding, AppState, Pane,
    PaneKind, PendingAgentLaunch, Tab, is_remote_workspace_key,
};
use crate::app::update;
use crate::db::workspace_layout::{PersistedAgentSlot, PersistedWorkspaceLayout};
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot, launch_names};
use crate::tiling::{PaneId, TileLayout};

use super::Persistence;

/// 重启恢复终端 CLI Agent 时，等待 shell 拉起前台进程的宽限窗口。
pub(crate) const TERMINAL_AGENT_RESTORE_GRACE: Duration = Duration::from_secs(5);

pub(super) fn canonical_path(path: &Path) -> PathBuf {
    if is_remote_workspace_key(path) {
        return path.to_path_buf();
    }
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
        let is_remote = ws.is_remote();
        let Some(key) = ws.persistence_key().map(Path::to_path_buf) else {
            return false;
        };
        let canon = canonical_path(&key);
        let has_duplicate_open = state.workspaces.iter().enumerate().any(|(i, other)| {
            i < workspace_index
                && other
                    .persistence_key()
                    .is_some_and(|other_key| canonical_path(other_key) == canon)
        });
        if has_duplicate_open {
            return false;
        }
        let Some(persisted) = self.with_db(|db| db.load_workspace_layout(&key)).flatten() else {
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
                    pane.kind = pane_kind_from_str(&pane_rec.kind);
                }
                for agent in persisted.agents.iter().filter(|item| {
                    !is_remote
                        && item.tab_position == tab_rec.position
                        && item.pane_ordinal == ordinal
                }) {
                    let title_override = restore_title(
                        agent.title.clone(),
                        agent.prompt_item_id,
                        agent.prompt_page_id,
                    );
                    match agent.slot {
                        // 旧版本把内置 lx 会话单独存成 `Lx` 槽；窗格已纯终端化，
                        // 该记录不再对应任何可恢复状态，静默跳过。
                        PersistedAgentSlot::Lx => continue,
                        PersistedAgentSlot::Terminal => {
                            let Some(kind) = agent
                                .terminal_agent_kind
                                .as_deref()
                                .and_then(agent_kind_from_str)
                            else {
                                continue;
                            };
                            let raw_command = agent
                                .terminal_command
                                .as_deref()
                                .map(str::trim)
                                .filter(|cmd| !cmd.is_empty())
                                .map(str::to_string)
                                .unwrap_or_else(|| launch_names(kind)[0].to_string());
                            let stripped =
                                crate::agent_session::strip_resume_args(kind, &raw_command);
                            let mut base_command = if stripped.is_empty() {
                                launch_names(kind)[0].to_string()
                            } else {
                                stripped
                            };
                            // 旧库遗留的裸 `lx` / `lx-tui`（及无额外参数的 `chat`/`agent` 形式）
                            // 在恢复时统一升级为当前宿主的内置启动命令（`'<host_exe>' chat`，兜底 PTY shim `lxc`），保留带自定义路径或额外参数的命令不覆写。
                            if kind == AgentKind::Lx
                                && matches!(
                                    base_command.as_str(),
                                    "lx" | "lx-tui"
                                        | "lx chat"
                                        | "lx-tui chat"
                                        | "lx agent"
                                        | "lx-tui agent"
                                )
                            {
                                base_command = crate::detect::resolve_builtin_lx_command()
                                    .unwrap_or_else(|| "lxc".to_string());
                            }
                            let session_binding = agent
                                .terminal_session_id
                                .as_deref()
                                .and_then(crate::agent_session::sanitize_session_id)
                                .map(|session_id| AgentSessionBinding {
                                    session_id,
                                    title: agent
                                        .terminal_session_title
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                        .map(str::to_string),
                                    manual: false,
                                });
                            let worktree_binding = agent
                                .worktree_path
                                .as_deref()
                                .map(str::trim)
                                .filter(|raw| !raw.is_empty())
                                .map(PathBuf::from)
                                .filter(|path| path.is_dir())
                                .map(|path| AgentWorktreeBinding {
                                    path: canonical_path(&path),
                                    branch: agent
                                        .worktree_branch
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|b| !b.is_empty())
                                        .map(str::to_string),
                                    manual: agent.worktree_manual,
                                });
                            pane.kind = PaneKind::Terminal;
                            pane.terminal_agent_command = Some(base_command.clone());
                            pane.terminal_agent_title = title_override.map(|ov| (kind, ov));
                            pane.terminal_agent_session =
                                session_binding.map(|binding| (kind, binding));
                            pane.terminal_agent_worktree =
                                worktree_binding.map(|binding| (kind, binding));
                            if agent.terminal_agent_exited {
                                // 退出保留态绝不携带旧标题/recent 绑定、旧会话或旧命令（兼容旧库残留脏记录，
                                // 防止显示为 `exited` 却残留内容绑定或被左键隐式拉起旧 Agent）。
                                pane.terminal_agent_title = None;
                                pane.terminal_agent_session = None;
                                pane.terminal_agent_command = None;
                                pane.terminal_agent_exited = pane.has_retained_agent_metadata(None);
                                pane.agent = None;
                                pane.pending_launch = None;
                                pane.restoring_agent = None;
                            } else {
                                let launch_command = crate::agent_session::build_resume_command(
                                    kind,
                                    &base_command,
                                    pane.bound_session_id(kind),
                                );
                                pane.terminal_agent_exited = false;
                                pane.agent = Some(PaneAgentSnapshot {
                                    kind,
                                    state: AgentState::Idle,
                                    title: None,
                                });
                                pane.pending_launch = Some(PendingAgentLaunch {
                                    command: launch_command,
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
        true
    }

    /// 按路径或远程作用域键定位刚打开的未修改空白工作区并恢复其布局；已有重复工作区、已产生改动或未找到时跳过。
    pub fn restore_workspace_layout_for_path(&mut self, state: &mut AppState, path: &Path) -> bool {
        let target = canonical_path(path);
        let Some(index) = state.workspaces.iter().rposition(|ws| {
            ws.persistence_key()
                .is_some_and(|key| canonical_path(key) == target)
                && !ws.layout_dirty
                && ws.tabs.len() == 1
                && ws.tabs[0].layout.pane_ids().len() == 1
                && ws.tabs[0]
                    .root_pane()
                    .and_then(|id| ws.tabs[0].pane(id))
                    .is_some_and(|pane| {
                        pane.agent.is_none()
                            && !pane.terminal_agent_exited
                            && !pane.has_retained_agent_metadata(None)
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
        // 独立 lx 窗口只有占位窗格：绝不把单窗格快照写回真实工作区布局。
        if state.standalone_lx {
            for ws in &mut state.workspaces {
                ws.layout_dirty = false;
            }
            return;
        }
        let mut seen_paths: HashSet<PathBuf> = HashSet::new();
        for ws in &mut state.workspaces {
            let Some(key) = ws.persistence_key().map(Path::to_path_buf) else {
                ws.layout_dirty = false;
                continue;
            };
            let canon = canonical_path(&key);
            // 同一目录/远程主机开多个工作区副本时，只以首个工作区为准持久化。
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
                    .with_db(|db| db.save_workspace_layout(&key, &snapshot))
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
