//! 窗格首页资源计数（`AGENTS.md` / `MCP` / `Skills`）聚合同步。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::{AppState, McpCatalogEntry, McpRuntimeState, StartupCount, StartupCounts};

impl AppState {
    /// 把按项目/工作区汇总的 AGENTS.md、MCP、skill 计数同步到所有窗格；新窗格、切换工作区与
    /// 状态事件都走这一条路径，避免窗格自己维护第二份真相。
    pub fn sync_lx_inventory(&mut self) -> bool {
        let workspace_meta: Vec<(Option<PathBuf>, usize, StartupCount)> = self
            .workspaces
            .iter()
            .map(|workspace| {
                let root = workspace.repo_key().map(Path::to_path_buf);
                let agents_md = self
                    .agents_md_inventory
                    .get(&workspace.cwd)
                    .or_else(|| self.agents_md_inventory.get(&root))
                    .copied()
                    .unwrap_or(0);
                let skills = self.skill_inventory.get(&root).copied().unwrap_or_default();
                (root, agents_md, skills)
            })
            .collect();
        let remote_hosts = crate::app::prompt::remote_mention_entries(&self.remote_config);
        self.prompt.set_mention_remote_hosts(remote_hosts.clone());
        let mut changed = false;
        for (workspace, (root, agents_md, skills)) in self.workspaces.iter_mut().zip(workspace_meta)
        {
            for tab in &mut workspace.tabs {
                for id in tab.layout.pane_ids() {
                    if let Some(pane) = tab.pane_mut(id) {
                        if pane.lx.set_mention_remote_hosts(remote_hosts.clone()) {
                            changed = true;
                        }
                        let (pane_root, pane_agents_md, pane_skills) = if let Some(override_root) =
                            pane.lx.session_workspace_override.as_ref()
                        {
                            let key = Some(override_root.clone());
                            let ov_agents =
                                self.agents_md_inventory.get(&key).copied().unwrap_or(0);
                            let ov_skills =
                                self.skill_inventory.get(&key).copied().unwrap_or_default();
                            (key, ov_agents, ov_skills)
                        } else {
                            (root.clone(), agents_md, skills)
                        };
                        let mcp = Self::compute_pane_mcp_count(
                            &self.mcp_catalog,
                            &self.mcp_inventory,
                            pane_root.as_deref(),
                            pane.lx.disabled_mcp_servers(),
                        );
                        let counts = StartupCounts {
                            agents_md: pane_agents_md,
                            mcp,
                            skills: pane_skills,
                        };
                        if pane.lx.startup != counts {
                            pane.lx.startup = counts;
                            changed = true;
                        }
                    }
                }
            }
        }
        changed
    }

    fn compute_pane_mcp_count(
        mcp_catalog: &BTreeMap<PathBuf, Vec<McpCatalogEntry>>,
        mcp_inventory: &BTreeMap<PathBuf, StartupCount>,
        root: Option<&Path>,
        disabled: &BTreeSet<String>,
    ) -> StartupCount {
        let Some(root) = root else {
            return StartupCount::default();
        };
        if let Some(entries) = mcp_catalog.get(root) {
            let mut total = 0usize;
            let mut ready = 0usize;
            let mut errors = 0usize;
            let mut starting = 0usize;
            for entry in entries {
                if !entry.config_enabled || disabled.contains(&entry.name) {
                    continue;
                }
                total += 1;
                match entry.runtime {
                    McpRuntimeState::Ready { .. } => ready += 1,
                    McpRuntimeState::Failed { .. } | McpRuntimeState::NeedsLogin => errors += 1,
                    McpRuntimeState::Connecting => starting += 1,
                }
            }
            let settled = ready.saturating_add(errors);
            return StartupCount {
                total,
                ready,
                errors,
                loading: starting > 0 || (total > 0 && settled < total),
            };
        }
        mcp_inventory.get(root).copied().unwrap_or_default()
    }
}
