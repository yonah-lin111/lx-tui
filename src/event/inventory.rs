//! 首页 AGENTS.md / MCP / skill 资源计数的启动装载与状态汇总。
//!
//! MCP 与 skill 计数按项目根（`repo_key`）集中存放，AGENTS.md 计数按工作区实际执行目录（`cwd`）
//! 存放，窗格只读取同步后的快照；这样新分割的窗格、切换工作区与 linked worktree 不会互相覆盖。

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::app::state::AppState;
use crate::app::state::lx::StartupCount;
use crate::app::toast::Toast;
use crate::app::update;
use crate::config::Config;
use crate::db::service::Persistence;
use crate::mcp::{McpEvent, ServerStatus};
use crate::settings::service::{McpStatusView, SettingsEvent, SettingsService};
use crate::tiling::PaneId;
use crate::ui::text;

use super::AppEvent;

/// 某个项目根下的全部 lx 窗格（MCP 反馈按项目落到对应窗格）。
pub(crate) fn panes_for_project(state: &AppState, project: &Path) -> Vec<PaneId> {
    let mut panes = Vec::new();
    for workspace in &state.workspaces {
        if workspace.repo_key().is_none_or(|root| root != project) {
            continue;
        }
        for tab in &workspace.tabs {
            panes.extend(tab.layout.pane_ids());
        }
    }
    panes
}

/// 当前所有打开工作区的 skill 作用域根（去重、保持稳定顺序）。
pub(crate) fn skill_roots(state: &AppState) -> Vec<Option<PathBuf>> {
    let mut roots: Vec<Option<PathBuf>> = Vec::new();
    for workspace in &state.workspaces {
        let root = workspace.repo_key().map(Path::to_path_buf);
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    roots
}

/// 处理设置页事件：保存的配置、命令、模型、MCP、Skills 与 OpenClaw 变更在事件循环内应用。
#[allow(clippy::too_many_arguments)]
pub(crate) fn drain_settings_events(
    receiver: &mut UnboundedReceiver<SettingsEvent>,
    state: &mut AppState,
    persistence: &Persistence,
    config: &mut Config,
    commands_reload: &mut bool,
    skills_reload: &mut bool,
    agents_reload: &mut bool,
    mcp_statuses: &mut BTreeMap<(PathBuf, String), McpStatusView>,
    openclaw_bridge: Option<&super::chat::openclaw::OpenClawBridge>,
) -> bool {
    let mut changed = false;
    while let Ok(event) = receiver.try_recv() {
        match event {
            SettingsEvent::ConfigChanged(updated) => {
                crate::logging::apply(&updated);
                state.paste_config = updated.paste_config();
                *config = updated;
            }
            SettingsEvent::CommandsChanged => *commands_reload = true,
            SettingsEvent::DocsCommandsChanged => {
                let _ = super::commands::reload_docs_commands(state, true);
            }
            SettingsEvent::ModelsChanged(settings) => {
                // 模型配置已落盘：更新快照；在途请求继续持有旧快照到结束，
                // 下一轮发送才用新配置。
                update::apply_models_changed(state, &settings);
                // 设置页可能同时改动了 connect.json：同步连接快照与 `$ENV` 探测结果。
                if let Ok(path) = crate::config::ai::ai_config_path() {
                    let connect_path = crate::config::ai::connect::connect_path_for_ai_path(&path);
                    match crate::config::ai::connect::load_connect(&connect_path) {
                        Ok(settings) => state.connect = settings.unwrap_or_default(),
                        Err(error) => tracing::warn!(%error, "connect config reload failed"),
                    }
                }
                state.connect_env = crate::config::ai::collect_preset_env_snapshot();
                if let Some(crate::app::overlay::Overlay::Connect(panel)) = &mut state.overlay {
                    panel.refresh_entries(&state.connect, &state.connect_env);
                }
                // 模型单价保存可能已触发历史 backfill：重查所有存活会话窗格的累计费用。
                let mut refreshed_sessions = std::collections::BTreeSet::new();
                for pane in state.all_pane_ids() {
                    if let Some(sid) = state
                        .pane_anywhere(pane)
                        .and_then(|target| target.lx.chat.session_id.clone())
                    {
                        refreshed_sessions.insert(sid);
                    }
                }
                for sid in refreshed_sessions {
                    if let Some(breakdown) = persistence
                        .database()
                        .and_then(|db| db.session_family_cost_breakdown(&sid).ok())
                    {
                        update::set_session_cost_breakdown_for_session(state, &sid, breakdown);
                    }
                }
            }
            SettingsEvent::McpChanged => {
                let roots = super::chat::mcp::project_roots(state);
                prune_mcp_statuses(persistence, &roots, mcp_statuses);
                refresh_mcp(state, persistence, &roots, mcp_statuses);
            }
            SettingsEvent::McpRestart { server } => {
                let roots = super::chat::mcp::project_roots(state);
                super::chat::mcp::restart_projects(persistence, &roots, Some(&server));
            }
            SettingsEvent::McpCredentialsChanged => {
                crate::mcp::global_manager().bump_credentials();
                let roots = super::chat::mcp::project_roots(state);
                super::chat::mcp::prewarm_projects(persistence, &roots);
            }
            SettingsEvent::SkillsChanged => {
                super::chat::skills::invalidate_skill_cache();
                *skills_reload = true;
            }
            SettingsEvent::SubagentsChanged(subagents) => {
                state.subagents_config = *subagents;
                refresh_subagent_mentions(state, persistence);
            }
            // 沙箱配置热更新到 `AppState` 并刷新已打开 `/permission` 面板 `[Default]` 标记。
            SettingsEvent::SandboxChanged(sandbox) => {
                update::apply_sandbox_changed(state, *sandbox);
            }
            // Todo 类型配置热更新：列表前缀、`/` 面板候选与 Prompt 底栏共用同一份快照。
            SettingsEvent::TodoTypesUpdated(types) => {
                state.todo.set_types(types);
            }
            SettingsEvent::OpenClawChanged(updated) => {
                state.openclaw_config = *updated;
                let (_, _, used_auto_detect) =
                    crate::config::openclaw::effective_connection_params(&state.openclaw_config);
                state.openclaw.used_auto_detect = used_auto_detect;
                state
                    .openclaw
                    .prune_unconfigured_gateways(&state.openclaw_config);
                update::reconcile_removed_openclaw_gateways(state);
                update::refresh_all_lx_status(state);
                if let Some(bridge) = openclaw_bridge {
                    bridge.reconfigure(state.openclaw_config.clone());
                }
            }
            SettingsEvent::HooksChanged => {
                state.hooks_catalog.clear();
                state
                    .effects
                    .push(crate::app::effects::Effect::ReloadAllHooks);
            }
            SettingsEvent::AiWebPromptsChanged(updated) => {
                state.ai_web_prompts = *updated;
            }
            SettingsEvent::PlanModeConfigChanged(updated) => {
                state.plan_mode_config = *updated;
            }
            SettingsEvent::RemoteChanged(updated) => {
                state.remote_config = *updated;
                crate::app::update::sync_remote_workspaces_with_config(state);
                crate::app::update::sync_mention_root(state);
                state.sync_lx_inventory();
                if let Some(crate::app::overlay::Overlay::RemoteConnect(dialog)) =
                    state.overlay.as_ref()
                {
                    let connected_host_id = state
                        .pane_anywhere(dialog.pane)
                        .and_then(|pane| pane.remote.as_ref())
                        .filter(|remote| {
                            remote.status == crate::app::state::PaneRemoteStatus::Connected
                        })
                        .map(|remote| remote.host_id.clone());
                    if let Some(crate::app::overlay::Overlay::RemoteConnect(dialog)) =
                        state.overlay.as_mut()
                    {
                        dialog.refresh_hosts(&state.remote_config, connected_host_id.as_deref());
                    }
                }
            }
            SettingsEvent::InstalledAgentsChanged => {
                state.installed_agents = crate::detect::installed_agents_with_builtin_lx();
                *agents_reload = true;
            }
        }
        changed = true;
    }
    changed
}

fn resolve_catalog_project(state: &AppState, project: &Path) -> PathBuf {
    if state.mcp_catalog.contains_key(project) || state.mcp_inventory.contains_key(project) {
        return project.to_path_buf();
    }
    let target = crate::git::canonical_or_raw(project);
    state
        .mcp_catalog
        .keys()
        .chain(state.mcp_inventory.keys())
        .find(|key| crate::git::canonical_or_raw(key) == target)
        .cloned()
        .unwrap_or_else(|| project.to_path_buf())
}

/// 处理 MCP 运行事件：状态快照、启动进度与失败/登录提示。
pub(crate) fn drain_mcp_events(
    receiver: &mut UnboundedReceiver<McpEvent>,
    state: &mut AppState,
    settings_service: Option<&SettingsService>,
    mcp_statuses: &mut BTreeMap<(PathBuf, String), McpStatusView>,
    mcp_toasted: &mut HashSet<(PathBuf, String, String)>,
) -> bool {
    let mut changed = false;
    while let Ok(event) = receiver.try_recv() {
        match event {
            McpEvent::Status {
                project,
                server,
                status,
            } => {
                let project = resolve_catalog_project(state, &project);
                let (label, error) = match &status {
                    ServerStatus::Disabled => ("disabled", None),
                    ServerStatus::Starting => ("starting", None),
                    ServerStatus::Ready { .. } => ("ready", None),
                    ServerStatus::Failed { error } => ("failed", Some(error.clone())),
                    ServerStatus::NeedsLogin => ("needs_login", None),
                };
                mcp_statuses.insert(
                    (project.clone(), server.clone()),
                    McpStatusView {
                        project: project.clone(),
                        server: server.clone(),
                        status: label.into(),
                        error: error.clone(),
                    },
                );
                if matches!(status, ServerStatus::Starting | ServerStatus::Ready { .. }) {
                    mcp_toasted.retain(|(p, s, _)| p != &project || s != &server);
                }
                if let Some(entries) = state.mcp_catalog.get_mut(&project)
                    && let Some(entry) = entries.iter_mut().find(|entry| entry.name == server)
                {
                    match &status {
                        ServerStatus::Disabled => {
                            entry.config_enabled = false;
                        }
                        ServerStatus::Starting => {
                            entry.runtime = crate::app::state::McpRuntimeState::Connecting;
                        }
                        ServerStatus::Ready { tools } => {
                            entry.runtime =
                                crate::app::state::McpRuntimeState::Ready { tools: *tools };
                        }
                        ServerStatus::Failed { error } => {
                            entry.runtime = crate::app::state::McpRuntimeState::Failed {
                                error: error.clone(),
                            };
                        }
                        ServerStatus::NeedsLogin => {
                            entry.runtime = crate::app::state::McpRuntimeState::NeedsLogin;
                        }
                    }
                }
                update_mcp_status(state, &project, mcp_statuses);
                update::refresh_all_open_mcp_panels(state);
                let notice = match &status {
                    ServerStatus::Failed { error } => Some((
                        text::mcp::start_failed(&server, error),
                        error.clone(),
                        crate::app::toast::ToastKind::Danger,
                    )),
                    ServerStatus::NeedsLogin => Some((
                        text::mcp::needs_login(&server),
                        "needs_login".to_string(),
                        crate::app::toast::ToastKind::Warning,
                    )),
                    _ => None,
                };
                if let Some((message, key, kind)) = notice {
                    let target_panes: Vec<PaneId> = panes_for_project(state, &project)
                        .into_iter()
                        .filter(|&pane| {
                            !state
                                .pane_anywhere(pane)
                                .is_some_and(|target| target.lx.is_mcp_server_disabled(&server))
                        })
                        .collect();
                    if !target_panes.is_empty()
                        && mcp_toasted.insert((project.clone(), server.clone(), key))
                    {
                        for pane in target_panes {
                            update::show_lx_toast(
                                state,
                                pane,
                                Toast::new(kind, message.clone(), Some(pane), Instant::now()),
                            );
                        }
                    }
                }
                if let Some(service) = settings_service {
                    service.set_mcp_status(mcp_statuses.values().cloned().collect());
                }
                changed = true;
            }
            McpEvent::StartupProgress {
                project,
                done,
                total,
            } => {
                let project = resolve_catalog_project(state, &project);
                update_mcp_progress(state, &project, done, total);
                changed = true;
            }
        }
    }
    changed
}

/// 启动（或首次打开工作区）时按配置初始化 MCP 计数与 `@` 面板候选并后台预热。
pub(crate) fn initialize_mcp(state: &mut AppState, persistence: &Persistence, roots: &[PathBuf]) {
    let empty_statuses = BTreeMap::new();
    for root in roots {
        let effective = super::chat::mcp::effective_for_root(persistence, root);
        sync_mcp_catalog_for_root(state, root, &effective, &empty_statuses);
        let mentions: Vec<crate::app::prompt::McpMentionEntry> = effective
            .iter()
            .filter(|server| server.config.enabled)
            .map(|server| {
                crate::app::prompt::McpMentionEntry::new(
                    server.name.clone(),
                    server.config.summary(),
                )
            })
            .collect();
        apply_mcp_mentions(state, root, &mentions);
        let total = mentions.len();
        // 已有项目保留已就绪/错误计数，但同步最新配置下的启用总数 total。
        if let Some(existing) = state.mcp_inventory.get_mut(root) {
            existing.total = total;
            existing.loading = total > 0 && existing.ready.saturating_add(existing.errors) < total;
            continue;
        }
        state.mcp_inventory.insert(
            root.clone(),
            StartupCount {
                total,
                ready: 0,
                errors: 0,
                loading: total > 0,
            },
        );
    }
    update::refresh_all_open_mcp_panels(state);
    super::chat::mcp::prewarm_projects(persistence, roots);
}

fn apply_mcp_mentions(
    state: &mut AppState,
    root: &Path,
    mentions: &[crate::app::prompt::McpMentionEntry],
) {
    let prompt_root = state
        .prompt_owner()
        .repo_key()
        .map(std::path::Path::to_path_buf);
    if prompt_root.as_deref() == Some(root) {
        state.prompt.set_mention_mcp_servers(mentions.to_vec());
    }
    if state.docs_referenced_key().as_deref() == Some(root) {
        state.docs.set_mention_mcp_servers(mentions.to_vec());
    }
    for workspace in &mut state.workspaces {
        if workspace.repo_key() != Some(root) {
            continue;
        }
        for tab in &mut workspace.tabs {
            for id in tab.layout.pane_ids() {
                if let Some(pane) = tab.pane_mut(id) {
                    pane.lx.set_mention_mcp_servers(mentions.to_vec());
                }
            }
        }
    }
}

/// 配置变化后清掉已移除 server 的旧状态，避免下一次事件把准备计数又加回来。
pub(crate) fn prune_mcp_statuses(
    persistence: &Persistence,
    roots: &[PathBuf],
    statuses: &mut BTreeMap<(PathBuf, String), McpStatusView>,
) {
    let known: HashSet<(PathBuf, String)> = roots
        .iter()
        .flat_map(|root| {
            super::chat::mcp::effective_for_root(persistence, root)
                .into_iter()
                .filter(|server| server.config.enabled)
                .map(|server| (root.clone(), server.name))
        })
        .collect();
    statuses.retain(|key, _| known.contains(key));
}

/// 配置变化后刷新总数、状态聚合与 `@` 面板候选。
pub(crate) fn refresh_mcp(
    state: &mut AppState,
    persistence: &Persistence,
    roots: &[PathBuf],
    statuses: &BTreeMap<(PathBuf, String), McpStatusView>,
) {
    state.mcp_inventory.retain(|root, _| roots.contains(root));
    state.mcp_catalog.retain(|root, _| roots.contains(root));
    for root in roots {
        let effective = super::chat::mcp::effective_for_root(persistence, root);
        sync_mcp_catalog_for_root(state, root, &effective, statuses);
        let mentions: Vec<crate::app::prompt::McpMentionEntry> = effective
            .iter()
            .filter(|server| server.config.enabled)
            .map(|server| {
                crate::app::prompt::McpMentionEntry::new(
                    server.name.clone(),
                    server.config.summary(),
                )
            })
            .collect();
        apply_mcp_mentions(state, root, &mentions);
        let total = mentions.len();
        state.mcp_inventory.entry(root.clone()).or_default().total = total;
        update_mcp_status(state, root, statuses);
    }
    update::refresh_all_open_mcp_panels(state);
    super::chat::mcp::prewarm_projects(persistence, roots);
}

/// 刷新单个项目根（如 `/move` 后的目标工作区）的 MCP 目录、状态与后台预热。
pub(crate) fn refresh_mcp_root(state: &mut AppState, persistence: &Persistence, root: &Path) {
    let empty_statuses = BTreeMap::new();
    let effective = super::chat::mcp::effective_for_root(persistence, root);
    sync_mcp_catalog_for_root(state, root, &effective, &empty_statuses);
    let mentions: Vec<crate::app::prompt::McpMentionEntry> = effective
        .iter()
        .filter(|server| server.config.enabled)
        .map(|server| {
            crate::app::prompt::McpMentionEntry::new(server.name.clone(), server.config.summary())
        })
        .collect();
    apply_mcp_mentions(state, root, &mentions);
    let total = mentions.len();
    state
        .mcp_inventory
        .entry(root.to_path_buf())
        .or_default()
        .total = total;
    update_mcp_status(state, root, &empty_statuses);
    update::refresh_all_open_mcp_panels(state);
    super::chat::mcp::prewarm_root(persistence, root);
}

/// 同步指定项目根的 `state.mcp_catalog`（合并配置项、实时状态与缓存快照工具数）。
pub(crate) fn sync_mcp_catalog_for_root(
    state: &mut AppState,
    root: &Path,
    effective: &[crate::config::mcp::EffectiveServer],
    statuses: &BTreeMap<(PathBuf, String), McpStatusView>,
) {
    let snapshot = crate::mcp::global_manager().cached_snapshot(root);
    let previous = state.mcp_catalog.get(root);
    let user_path = crate::config::mcp::user_mcp_path().ok();
    let project_path = crate::config::mcp::project_mcp_path(root).ok();
    let entries: Vec<crate::app::state::McpCatalogEntry> = effective
        .iter()
        .map(|server| {
            let snapshot_tools = snapshot
                .tools()
                .iter()
                .filter(|tool| tool.server == server.name)
                .count();
            let prev_entry =
                previous.and_then(|list| list.iter().find(|item| item.name == server.name));
            let prev_tools = prev_entry.and_then(|item| match item.runtime {
                crate::app::state::McpRuntimeState::Ready { tools } => Some(tools),
                _ => None,
            });
            let runtime = if !server.config.enabled {
                crate::app::state::McpRuntimeState::Connecting
            } else if let Some(view) = statuses.get(&(root.to_path_buf(), server.name.clone())) {
                match view.status.as_str() {
                    "ready" => crate::app::state::McpRuntimeState::Ready {
                        tools: if snapshot_tools > 0 {
                            snapshot_tools
                        } else {
                            prev_tools.unwrap_or(0)
                        },
                    },
                    "failed" => crate::app::state::McpRuntimeState::Failed {
                        error: view.error.clone().unwrap_or_default(),
                    },
                    "needs_login" => crate::app::state::McpRuntimeState::NeedsLogin,
                    _ => crate::app::state::McpRuntimeState::Connecting,
                }
            } else if snapshot.server(&server.name).is_some() {
                crate::app::state::McpRuntimeState::Ready {
                    tools: snapshot_tools,
                }
            } else if let Some(prev) = prev_entry {
                prev.runtime.clone()
            } else {
                crate::app::state::McpRuntimeState::Connecting
            };
            let config_path = match server.scope {
                crate::config::mcp::McpScope::User => user_path.clone().unwrap_or_default(),
                crate::config::mcp::McpScope::Project => project_path.clone().unwrap_or_default(),
            };
            crate::app::state::McpCatalogEntry {
                name: server.name.clone(),
                summary: server.config.summary(),
                config_enabled: server.config.enabled,
                runtime,
                scope: server.scope,
                config_path,
            }
        })
        .collect();
    state.mcp_catalog.insert(root.to_path_buf(), entries);
}

/// 消费 `/mcp` 面板产生的效应（刷新目录、重启单个 server 连接）。
pub(crate) fn apply_mcp_effects(
    state: &mut AppState,
    persistence: &Persistence,
    statuses: &mut BTreeMap<(PathBuf, String), McpStatusView>,
) -> bool {
    let has_mcp_effects = state.effects.iter().any(|effect| {
        matches!(
            effect,
            crate::app::effects::Effect::RefreshMcpCatalog { .. }
                | crate::app::effects::Effect::RestartMcpServer { .. }
        )
    });
    if !has_mcp_effects {
        return false;
    }
    let effects = std::mem::take(&mut state.effects);
    let mut remaining = Vec::with_capacity(effects.len());
    let mut changed = false;
    for effect in effects {
        match effect {
            crate::app::effects::Effect::RefreshMcpCatalog { pane } => {
                if let Some(root) = update::mcp_root_for_pane(state, pane) {
                    let effective = super::chat::mcp::effective_for_root(persistence, &root);
                    sync_mcp_catalog_for_root(state, &root, &effective, statuses);
                    let mentions: Vec<crate::app::prompt::McpMentionEntry> = effective
                        .iter()
                        .filter(|server| server.config.enabled)
                        .map(|server| {
                            crate::app::prompt::McpMentionEntry::new(
                                server.name.clone(),
                                server.config.summary(),
                            )
                        })
                        .collect();
                    apply_mcp_mentions(state, &root, &mentions);
                    super::chat::mcp::prewarm_projects(persistence, std::slice::from_ref(&root));
                    update::refresh_pane_mcp_panel(state, pane);
                    state.sync_lx_inventory();
                    changed = true;
                }
            }
            crate::app::effects::Effect::RestartMcpServer { pane, server } => {
                if let Some(root) = update::mcp_root_for_pane(state, pane) {
                    statuses.insert(
                        (root.clone(), server.clone()),
                        McpStatusView {
                            project: root.clone(),
                            server: server.clone(),
                            status: "starting".into(),
                            error: None,
                        },
                    );
                    update_mcp_status(state, &root, statuses);
                    super::chat::mcp::restart_projects(persistence, &[root], Some(&server));
                    update::refresh_all_open_mcp_panels(state);
                    state.sync_lx_inventory();
                    changed = true;
                }
            }
            other => remaining.push(other),
        }
    }
    state.effects = remaining;
    changed
}

/// 单个 server 状态或配置变化后，按项目重算 ready / error / loading。
pub(crate) fn update_mcp_status(
    state: &mut AppState,
    project: &Path,
    statuses: &BTreeMap<(PathBuf, String), McpStatusView>,
) {
    let mut ready: usize = 0;
    let mut errors: usize = 0;
    let mut starting: usize = 0;
    let mut tracked: usize = 0;
    for ((root, _), status) in statuses {
        if root.as_path() != project {
            continue;
        }
        tracked += 1;
        match status.status.as_str() {
            "ready" => ready += 1,
            "failed" | "needs_login" => errors += 1,
            "starting" => starting += 1,
            _ => {}
        }
    }
    let current = state
        .mcp_inventory
        .get(project)
        .copied()
        .unwrap_or_default();
    let total = if current.total == 0 {
        tracked
    } else {
        current.total.max(tracked)
    };
    let settled = ready.saturating_add(errors);
    state.mcp_inventory.insert(
        project.to_path_buf(),
        StartupCount {
            total,
            ready,
            errors,
            loading: starting > 0 || (total > 0 && settled < total),
        },
    );
}

/// 启动进度：完成前保持 loading，完成后按已结算状态停止 loading。
pub(crate) fn update_mcp_progress(state: &mut AppState, project: &Path, done: usize, total: usize) {
    let mut count = state
        .mcp_inventory
        .get(project)
        .copied()
        .unwrap_or_default();
    count.total = total;
    count.loading = total > 0 && done < total;
    state.mcp_inventory.insert(project.to_path_buf(), count);
}

/// 后台预扫描全部已打开工作区的 skill 目录；结果经 [`AppEvent::SkillsLoaded`] 回到事件循环。
pub(crate) fn spawn_skills_preload(
    state: &mut AppState,
    persistence: &Persistence,
    sender: &UnboundedSender<AppEvent>,
) {
    let has_runtime = tokio::runtime::Handle::try_current().is_ok();
    for root in skill_roots(state) {
        let Some(job) = super::chat::skills::prepare_preload(persistence, root.as_deref(), false)
        else {
            apply_skills_loaded(state, root, 0, 0, &[]);
            continue;
        };
        if !state.skill_inventory.contains_key(&root) {
            state
                .skill_inventory
                .entry(root.clone())
                .or_default()
                .loading = true;
        }
        if !has_runtime {
            let (root, total, errors, entries) = job.run();
            apply_skills_loaded(state, root, total, errors, &entries);
            continue;
        }
        let sender = sender.clone();
        tokio::task::spawn_blocking(move || {
            let (root, total, errors, entries) = job.run();
            let _ = sender.send(AppEvent::SkillsLoaded {
                root,
                total,
                errors,
                entries,
            });
        });
    }
}

/// 写入后台扫描结果，并把 skill 候选复制到同一工作区的窗格与右侧 Prompt。
pub(crate) fn apply_skills_loaded(
    state: &mut AppState,
    root: Option<PathBuf>,
    total: usize,
    errors: usize,
    entries: &[crate::skills::SkillEntry],
) {
    state.skill_inventory.insert(
        root.clone(),
        StartupCount {
            total,
            ready: total.saturating_sub(errors),
            errors,
            loading: false,
        },
    );
    if state
        .prompt_owner()
        .repo_key()
        .map(std::path::Path::to_path_buf)
        == root
    {
        state.prompt.set_mention_skills(entries.to_vec());
    }
    if state.docs_referenced_key() == root {
        state.docs.set_mention_skills(entries.to_vec());
    }
    for workspace in &mut state.workspaces {
        if workspace.repo_key().map(std::path::Path::to_path_buf) != root {
            continue;
        }
        for tab in &mut workspace.tabs {
            for id in tab.layout.pane_ids() {
                if let Some(pane) = tab.pane_mut(id) {
                    pane.lx.set_mention_skills(entries.to_vec());
                }
            }
        }
    }
}

/// 当右侧 Prompt 切换所属工作区时，同步该工作区的 MCP `@` 面板候选。
pub(crate) fn sync_prompt_mcp_mentions(state: &mut AppState, persistence: &Persistence) {
    let Some(root) = state
        .prompt_owner()
        .repo_key()
        .map(std::path::Path::to_path_buf)
    else {
        state.prompt.set_mention_mcp_servers(Vec::new());
        return;
    };
    let mentions: Vec<crate::app::prompt::McpMentionEntry> =
        super::chat::mcp::effective_for_root(persistence, &root)
            .into_iter()
            .filter(|server| server.config.enabled)
            .map(|server| {
                crate::app::prompt::McpMentionEntry::new(server.name, server.config.summary())
            })
            .collect();
    state.prompt.set_mention_mcp_servers(mentions);
}

/// 当 Docs 关联的激活工作区变化时，同步该工作区下的 MCP 与 Skills `@` 候选。
pub(crate) fn sync_docs_mentions(
    state: &mut AppState,
    persistence: &Persistence,
    sender: Option<&UnboundedSender<AppEvent>>,
) {
    let key = state.docs_referenced_key();
    if let Some(root) = key.as_deref() {
        let mentions: Vec<crate::app::prompt::McpMentionEntry> =
            super::chat::mcp::effective_for_root(persistence, root)
                .into_iter()
                .filter(|server| server.config.enabled)
                .map(|server| {
                    crate::app::prompt::McpMentionEntry::new(server.name, server.config.summary())
                })
                .collect();
        state.docs.set_mention_mcp_servers(mentions);
    } else {
        state.docs.set_mention_mcp_servers(Vec::new());
    }
    let Some(job) = super::chat::skills::prepare_preload(persistence, key.as_deref(), false) else {
        state.docs.set_mention_skills(Vec::new());
        return;
    };
    let has_runtime = tokio::runtime::Handle::try_current().is_ok();
    if !has_runtime || sender.is_none() {
        let (root, total, errors, entries) = job.run();
        apply_skills_loaded(state, root, total, errors, &entries);
        return;
    }
    if let Some(sender) = sender {
        if !state.skill_inventory.contains_key(&key) {
            state.skill_inventory.entry(key).or_default().loading = true;
        }
        let sender = sender.clone();
        tokio::task::spawn_blocking(move || {
            let (root, total, errors, entries) = job.run();
            let _ = sender.send(AppEvent::SkillsLoaded {
                root,
                total,
                errors,
                entries,
            });
        });
    }
}

/// 当前所有打开工作区的 `AGENTS.md` 作用域指纹（`(config_root, workspace_root, trusted)`），
/// 与 `chat::start_stream` 的指令加载口径完全一致。
pub(crate) fn agents_md_scopes(
    state: &AppState,
    persistence: &Persistence,
) -> Vec<(Option<PathBuf>, Option<PathBuf>, bool)> {
    let mut scopes = Vec::with_capacity(state.workspaces.len());
    for workspace in &state.workspaces {
        let config_root = workspace
            .repo_key()
            .map(Path::to_path_buf)
            .or_else(|| workspace.cwd.clone());
        let workspace_root = workspace.cwd.clone();
        let trusted = workspace_root
            .as_deref()
            .is_some_and(|cwd| persistence.is_trusted(cwd))
            || config_root
                .as_deref()
                .is_some_and(|root| persistence.is_trusted(root));
        let entry = (config_root, workspace_root, trusted);
        if !scopes.contains(&entry) {
            scopes.push(entry);
        }
        if !workspace.is_remote() {
            for tab in &workspace.tabs {
                for id in tab.layout.pane_ids() {
                    if let Some(override_root) = tab
                        .pane(id)
                        .and_then(|pane| pane.lx.session_workspace_override.as_ref())
                    {
                        let trusted = persistence.is_trusted(override_root);
                        let ov_entry = (
                            Some(override_root.clone()),
                            Some(override_root.clone()),
                            trusted,
                        );
                        if !scopes.contains(&ov_entry) {
                            scopes.push(ov_entry);
                        }
                    }
                }
            }
        }
    }
    scopes
}

/// 刷新所有已打开工作区的生效 `AGENTS.md` 文件数量与路径来源（全局 `~/.lx-t[-dev]` + 已信任项目目录链）。
pub(crate) fn refresh_agents_md(state: &mut AppState, persistence: &Persistence) {
    let user_root = crate::config::user_data_root().ok();
    for (config_root, workspace_root, trusted) in agents_md_scopes(state, persistence) {
        let loaded = crate::chat::agent::load_instructions(
            user_root.as_deref(),
            config_root.as_deref(),
            workspace_root.as_deref(),
            trusted,
        );
        let count = loaded.active_count();
        let mut sources = Vec::with_capacity(count.saturating_add(1));
        if let Some(path) = loaded.global_source {
            sources.push(crate::app::state::AgentsMdSourceEntry {
                path,
                is_global: true,
                is_empty: false,
            });
        } else if let Some(path) = loaded.global_file_path {
            sources.push(crate::app::state::AgentsMdSourceEntry {
                path,
                is_global: true,
                is_empty: true,
            });
        }
        for path in loaded.project_sources {
            sources.push(crate::app::state::AgentsMdSourceEntry {
                path,
                is_global: false,
                is_empty: false,
            });
        }
        state
            .agents_md_inventory
            .insert(workspace_root.clone(), count);
        state.agents_md_sources.insert(workspace_root, sources);
    }
}

/// 刷新所有打开窗格的 `@` 面板 Subagents 角色候选
/// （内置角色 + 全局自定义 + 已信任工作区的项目级角色）。
pub(crate) fn refresh_subagent_mentions(state: &mut AppState, persistence: &Persistence) {
    for workspace in &mut state.workspaces {
        let config_root = workspace
            .repo_key()
            .map(Path::to_path_buf)
            .or_else(|| workspace.cwd.clone());
        let workspace_root = workspace.cwd.clone();
        let trusted = workspace_root
            .as_deref()
            .is_some_and(|cwd| persistence.is_trusted(cwd))
            || config_root
                .as_deref()
                .is_some_and(|root| persistence.is_trusted(root));
        let effective = crate::config::subagents::merge_project_roles_for_paths(
            &state.subagents_config,
            config_root.as_deref(),
            workspace_root.as_deref(),
            trusted,
        );
        let roles = effective.all_roles();
        for tab in &mut workspace.tabs {
            for id in tab.layout.pane_ids() {
                if let Some(pane) = tab.pane_mut(id) {
                    pane.lx.set_mention_subagent_roles(roles.clone());
                }
            }
        }
    }
}

/// 按当前存活工作区裁剪 AGENTS.md、skill 与 Hook 目录缓存，避免已关闭工作区条目常驻内存。
pub(crate) fn retain_workspaces(state: &mut AppState, live_roots: &[PathBuf]) {
    let mut live_option_keys: HashSet<Option<PathBuf>> =
        live_roots.iter().cloned().map(Some).collect();
    let mut live_hook_keys: HashSet<PathBuf> = live_roots.iter().cloned().collect();
    for workspace in &state.workspaces {
        live_option_keys.insert(workspace.cwd.clone());
        live_option_keys.insert(workspace.repo_key().map(Path::to_path_buf));
        let hook_key = workspace
            .repo_key()
            .map(Path::to_path_buf)
            .or_else(|| workspace.cwd.clone())
            .unwrap_or_default();
        live_hook_keys.insert(hook_key);
        if let Some(cwd) = &workspace.cwd {
            live_hook_keys.insert(cwd.clone());
        }
    }
    state
        .agents_md_inventory
        .retain(|key, _| live_option_keys.contains(key));
    state
        .agents_md_sources
        .retain(|key, _| live_option_keys.contains(key));
    state
        .skill_inventory
        .retain(|key, _| live_option_keys.contains(key));
    state
        .hooks_catalog
        .retain(|key, _| live_hook_keys.contains(key));
}

#[cfg(test)]
mod tests;
