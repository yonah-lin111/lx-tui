//! 跨进程磁盘配置重读：复刻 Codex `/new` 全量重读 + 轮次/聚焦边界轻量 mtime 增量刷新。
//!
//! 独立 `lx` 进程运行在工作区窗格 PTY 中，收不到宿主浏览器 Settings 的进程内 `SettingsEvent`。
//! 本模块统一提供两条低耦合、纯本地微秒级同步路径（绝不在 UI 事件循环上发起网络 I/O；
//! OAuth 网络续期由 `stream_start.rs` 后台任务按需完成）：
//! - **全量重读（`/new`）**：对齐 Codex `prepare_fresh_session`，无条件重读全部磁盘配置文件并刷新
//!   `AGENTS.md` / Skills / MCP / Subagents / Logging 与常驻子 agent 模型快照；任意文件 JSON 损坏时
//!   告警并保留旧值；
//! - **增量同步（聚焦恢复 / 面板入口 / 轮次边界）**：通过用户级配置文件与已打开项目级 MCP 的
//!   `fs::metadata`（`modified + len`）检测外部改盘，仅重载变化的域，遵守 Codex
//!   `session_defaults_only` 语义——不覆盖当前会话已显式选择的模型或 `/permission` 模式，绝不打断在途轮次。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crossterm::event::{
    Event as TerminalEvent, KeyCode, KeyEventKind, MouseButton, MouseEventKind,
};
use tokio::sync::mpsc::UnboundedSender;

use crate::app::effects::Effect;
use crate::app::state::lx::{SlashCommand, SlashEntry, SlashPanel};
use crate::app::state::{AppState, FrozenModel, ModelsSnapshot, PaneView};
use crate::app::update;
use crate::config::Config;
use crate::config::ai::ModelSelection;
use crate::db::service::Persistence;
use crate::settings::service::McpStatusView;

use super::AppEvent;
use super::chat::ChatStreams;
use super::chat::connect::ConnectEvent;
use super::inventory;

/// 文件状态指纹：同时记录修改时间与字节数，避免同秒内快速覆盖写入漏检。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

impl FileStamp {
    fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            modified: meta.modified().ok(),
            len: meta.len(),
        })
    }
}

/// 磁盘热重载会整份替换 `openclaw_config`；若异步落盘尚未完成，保留刚颁发且仍连通的
/// 内存 `device_token`，避免握手成功后被磁盘旧值（空）回滚并触发无效重连。
/// 仅在同 ID 且 `gateway_url` 未变时保留：用户改 URL 或显式清空令牌仍以磁盘为准。
fn preserve_inflight_device_tokens(
    state: &AppState,
    next: &mut crate::config::openclaw::OpenClawSettings,
) {
    for profile in &mut next.gateways {
        if !profile.device_token.is_empty() {
            continue;
        }
        let Some(current) = state.openclaw_config.gateway(&profile.id) else {
            continue;
        };
        if current.gateway_url != profile.gateway_url || current.device_token.is_empty() {
            continue;
        }
        let connected = state.openclaw.gateway(&profile.id).is_some_and(|runtime| {
            runtime.status == crate::openclaw::OpenClawConnStatus::Connected
        });
        if connected {
            profile.device_token = current.device_token.clone();
        }
    }
}

/// 待监控的磁盘配置文件路径集合（生产从默认数据目录推导，测试注入临时目录）。
#[derive(Debug, Clone, Default)]
pub(crate) struct ConfigPaths {
    pub settings: Option<PathBuf>,
    pub ai: Option<PathBuf>,
    pub connect: Option<PathBuf>,
    pub subagents: Option<PathBuf>,
    pub sandbox: Option<PathBuf>,
    pub plan_mode: Option<PathBuf>,
    pub skills: Option<PathBuf>,
    pub user_mcp: Option<PathBuf>,
    pub user_hooks: Option<PathBuf>,
    pub hooks_state: Option<PathBuf>,
    pub openclaw: Option<PathBuf>,
    pub todo: Option<PathBuf>,
    pub ai_web: Option<PathBuf>,
    pub remote: Option<PathBuf>,
    pub global_agents_dir: Option<PathBuf>,
}

impl ConfigPaths {
    /// 采集当前运行环境下的全部用户级配置文件路径。
    pub(crate) fn discover() -> Self {
        let ai = crate::config::ai::ai_config_path().ok();
        let connect = ai
            .as_deref()
            .map(crate::config::ai::connect::connect_path_for_ai_path);
        Self {
            settings: crate::config::settings_path().ok(),
            ai,
            connect,
            subagents: crate::config::subagents::subagents_config_path().ok(),
            sandbox: crate::config::sandbox::sandbox_config_path().ok(),
            plan_mode: crate::config::plan_mode::plan_mode_config_path().ok(),
            skills: crate::config::skills::skills_config_path().ok(),
            user_mcp: crate::config::mcp::user_mcp_path().ok(),
            user_hooks: crate::config::hooks::user_hooks_path().ok(),
            hooks_state: crate::config::hooks::hooks_state_path().ok(),
            openclaw: crate::config::openclaw::openclaw_config_path().ok(),
            todo: crate::config::todo::todo_config_path().ok(),
            ai_web: crate::config::web::ai_web_config_path().ok(),
            remote: crate::config::remote::remote_config_path().ok(),
            global_agents_dir: crate::config::user_data_root().ok(),
        }
    }
}

/// 一次重载/增量同步实际刷新过的配置域报告。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReloadReport {
    pub settings: bool,
    pub models: bool,
    pub subagents: bool,
    pub sandbox: bool,
    pub plan_mode: bool,
    pub skills: bool,
    pub mcp: bool,
    pub hooks: bool,
    pub openclaw: bool,
    pub todo: bool,
    pub ai_web: bool,
    pub remote: bool,
    pub agents_md: bool,
}

impl ReloadReport {
    /// 是否有任意配置域发生刷新。
    pub(crate) fn any(self) -> bool {
        self.settings
            || self.models
            || self.subagents
            || self.sandbox
            || self.plan_mode
            || self.skills
            || self.mcp
            || self.hooks
            || self.openclaw
            || self.todo
            || self.ai_web
            || self.remote
            || self.agents_md
    }
}

/// 独立进程磁盘配置指纹追踪器：记录上次加载/同步时的各配置文件指纹。
#[derive(Debug, Clone)]
pub(crate) struct DiskConfigWatcher {
    paths: ConfigPaths,
    settings: Option<FileStamp>,
    ai: Option<FileStamp>,
    connect: Option<FileStamp>,
    subagents: Option<FileStamp>,
    sandbox: Option<FileStamp>,
    plan_mode: Option<FileStamp>,
    skills: Option<FileStamp>,
    user_mcp: Option<FileStamp>,
    user_hooks: Option<FileStamp>,
    hooks_state: Option<FileStamp>,
    openclaw: Option<FileStamp>,
    todo: Option<FileStamp>,
    ai_web: Option<FileStamp>,
    remote: Option<FileStamp>,
    global_agents_md: [Option<FileStamp>; 4],
    project_mcps: BTreeMap<PathBuf, Option<FileStamp>>,
    project_hooks: BTreeMap<PathBuf, Option<FileStamp>>,
}

impl DiskConfigWatcher {
    /// 启动时基于默认路径与已打开项目根拍摄初始指纹。
    pub(crate) fn new(project_roots: &[PathBuf]) -> Self {
        Self::with_paths(ConfigPaths::discover(), project_roots)
    }

    /// 使用指定路径集合拍摄初始指纹（测试隔离用）。
    pub(crate) fn with_paths(paths: ConfigPaths, project_roots: &[PathBuf]) -> Self {
        let mut watcher = Self {
            paths,
            settings: None,
            ai: None,
            connect: None,
            subagents: None,
            sandbox: None,
            plan_mode: None,
            skills: None,
            user_mcp: None,
            user_hooks: None,
            hooks_state: None,
            openclaw: None,
            todo: None,
            ai_web: None,
            remote: None,
            global_agents_md: [None; 4],
            project_mcps: BTreeMap::new(),
            project_hooks: BTreeMap::new(),
        };
        watcher.snapshot_stamps(project_roots);
        watcher
    }

    /// 进程内完成写盘或应用 `SettingsEvent` / `initialize_mcp` 后刷新指纹，避免自写盘引发重复重载。
    pub(crate) fn mark_synced(&mut self, state: &AppState) {
        let roots = super::chat::mcp::project_roots(state);
        self.snapshot_stamps(&roots);
    }

    /// 同步全量重读（对齐 Codex `/new`）：无条件重读全部配置并刷新指纹；文件损坏时保留旧值。
    pub(crate) fn reload_all(
        &mut self,
        state: &mut AppState,
        config: &mut Config,
        streams: &mut ChatStreams,
        persistence: &Persistence,
        mcp_statuses: &mut BTreeMap<(PathBuf, String), McpStatusView>,
        sender: &UnboundedSender<AppEvent>,
    ) -> ReloadReport {
        let roots = super::chat::mcp::project_roots(state);
        let settings = self.reload_settings(config, state);
        let models = self.reload_models(state, streams);
        let subagents = self.reload_subagents(state, persistence);
        let sandbox = self.reload_sandbox(state);
        let plan_mode = self.reload_plan_mode(state);
        let skills = self.reload_skills(state, persistence, sender);
        let mcp = self.reload_mcp(state, persistence, &roots, mcp_statuses);
        let hooks = streams.hooks.reload_for_roots(state, &roots);
        if models {
            streams.hooks.update_models(&state.models);
        }
        let openclaw = self.reload_openclaw(state, streams);
        let todo = self.reload_todo(state);
        let ai_web = self.reload_ai_web(state);
        let remote = self.reload_remote(state);
        super::chat::hybrid::reload_configured_defaults(state, streams);
        inventory::refresh_agents_md(state, persistence);
        self.snapshot_stamps(&roots);
        ReloadReport {
            settings,
            models,
            subagents,
            sandbox,
            plan_mode,
            skills,
            mcp,
            hooks,
            openclaw,
            todo,
            ai_web,
            remote,
            agents_md: true,
        }
    }

    /// 同步轻量增量检测：仅对 `modified + len` 发生变化的配置文件执行对应域重载。
    ///
    /// 严格遵守 `session_defaults_only` 语义：不清空已有会话的 `chat.selection` 或 `sandbox_mode`，
    /// 也不打断在途轮次。
    pub(crate) fn sync_if_changed(
        &mut self,
        state: &mut AppState,
        config: &mut Config,
        streams: &mut ChatStreams,
        persistence: &Persistence,
        mcp_statuses: &mut BTreeMap<(PathBuf, String), McpStatusView>,
        sender: &UnboundedSender<AppEvent>,
    ) -> ReloadReport {
        let roots = super::chat::mcp::project_roots(state);
        let mut report = ReloadReport::default();

        let next_settings = stamp_opt(self.paths.settings.as_deref());
        if next_settings != self.settings {
            self.settings = next_settings;
            report.settings = self.reload_settings(config, state);
        }

        let next_ai = stamp_opt(self.paths.ai.as_deref());
        let next_connect = stamp_opt(self.paths.connect.as_deref());
        if next_ai != self.ai || next_connect != self.connect {
            self.ai = next_ai;
            self.connect = next_connect;
            report.models = self.reload_models(state, streams);
            if report.models {
                streams.hooks.update_models(&state.models);
            }
        }

        let next_subagents = stamp_opt(self.paths.subagents.as_deref());
        if next_subagents != self.subagents {
            self.subagents = next_subagents;
            report.subagents = self.reload_subagents(state, persistence);
        }

        let next_sandbox = stamp_opt(self.paths.sandbox.as_deref());
        if next_sandbox != self.sandbox {
            self.sandbox = next_sandbox;
            report.sandbox = self.reload_sandbox(state);
        }
        let next_plan_mode = stamp_opt(self.paths.plan_mode.as_deref());
        if next_plan_mode != self.plan_mode {
            self.plan_mode = next_plan_mode;
            report.plan_mode = self.reload_plan_mode(state);
        }

        let next_skills = stamp_opt(self.paths.skills.as_deref());
        if next_skills != self.skills {
            self.skills = next_skills;
            report.skills = self.reload_skills(state, persistence, sender);
        }

        let next_user_mcp = stamp_opt(self.paths.user_mcp.as_deref());
        let next_project_mcps = collect_project_mcp_stamps(&roots);
        if next_user_mcp != self.user_mcp || next_project_mcps != self.project_mcps {
            self.user_mcp = next_user_mcp;
            self.project_mcps = next_project_mcps;
            report.mcp = self.reload_mcp(state, persistence, &roots, mcp_statuses);
        }

        let next_user_hooks = stamp_opt(self.paths.user_hooks.as_deref());
        let next_hooks_state = stamp_opt(self.paths.hooks_state.as_deref());
        let next_project_hooks = collect_project_hook_stamps(&roots);
        if next_user_hooks != self.user_hooks
            || next_hooks_state != self.hooks_state
            || next_project_hooks != self.project_hooks
        {
            self.user_hooks = next_user_hooks;
            self.hooks_state = next_hooks_state;
            self.project_hooks = next_project_hooks;
            report.hooks = streams.hooks.reload_for_roots(state, &roots);
        }

        let next_openclaw = stamp_opt(self.paths.openclaw.as_deref());
        if next_openclaw != self.openclaw {
            self.openclaw = next_openclaw;
            report.openclaw = self.reload_openclaw(state, streams);
        }

        let next_todo = stamp_opt(self.paths.todo.as_deref());
        if next_todo != self.todo {
            self.todo = next_todo;
            report.todo = self.reload_todo(state);
        }

        let next_ai_web = stamp_opt(self.paths.ai_web.as_deref());
        if next_ai_web != self.ai_web {
            self.ai_web = next_ai_web;
            report.ai_web = self.reload_ai_web(state);
        }

        let next_remote = stamp_opt(self.paths.remote.as_deref());
        if next_remote != self.remote {
            self.remote = next_remote;
            report.remote = self.reload_remote(state);
        }

        let next_global_agents =
            collect_global_agents_stamps(self.paths.global_agents_dir.as_deref());
        if next_global_agents != self.global_agents_md {
            self.global_agents_md = next_global_agents;
            inventory::refresh_agents_md(state, persistence);
            update::refresh_open_lx_inventory_agents_md(state);
            report.agents_md = true;
        }

        report
    }

    fn snapshot_stamps(&mut self, project_roots: &[PathBuf]) {
        self.settings = stamp_opt(self.paths.settings.as_deref());
        self.ai = stamp_opt(self.paths.ai.as_deref());
        self.connect = stamp_opt(self.paths.connect.as_deref());
        self.subagents = stamp_opt(self.paths.subagents.as_deref());
        self.sandbox = stamp_opt(self.paths.sandbox.as_deref());
        self.plan_mode = stamp_opt(self.paths.plan_mode.as_deref());
        self.skills = stamp_opt(self.paths.skills.as_deref());
        self.user_mcp = stamp_opt(self.paths.user_mcp.as_deref());
        self.user_hooks = stamp_opt(self.paths.user_hooks.as_deref());
        self.hooks_state = stamp_opt(self.paths.hooks_state.as_deref());
        self.openclaw = stamp_opt(self.paths.openclaw.as_deref());
        self.todo = stamp_opt(self.paths.todo.as_deref());
        self.ai_web = stamp_opt(self.paths.ai_web.as_deref());
        self.remote = stamp_opt(self.paths.remote.as_deref());
        self.global_agents_md =
            collect_global_agents_stamps(self.paths.global_agents_dir.as_deref());
        self.project_mcps = collect_project_mcp_stamps(project_roots);
        self.project_hooks = collect_project_hook_stamps(project_roots);
    }

    fn reload_settings(&self, config: &mut Config, state: &mut AppState) -> bool {
        let Some(path) = self.paths.settings.as_deref() else {
            return false;
        };
        match crate::config::load_or_default(path) {
            Ok(updated) => {
                crate::logging::apply(&updated);
                let changed = *config != updated;
                state.paste_config = updated.paste_config();
                *config = updated;
                changed
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "settings.json reload failed; keeping previous config");
                false
            }
        }
    }

    fn reload_models(&self, state: &mut AppState, streams: &mut ChatStreams) -> bool {
        let mut changed = false;
        if let Some(connect_path) = self.paths.connect.as_deref() {
            match crate::config::ai::connect::load_connect(connect_path) {
                Ok(settings) => {
                    let next = settings.unwrap_or_default();
                    if state.connect != next {
                        state.connect = next;
                        changed = true;
                    }
                }
                Err(error) => {
                    tracing::warn!(path = %connect_path.display(), %error, "connect.json reload failed; keeping previous config");
                }
            }
        }
        let env_snapshot = crate::config::ai::collect_preset_env_snapshot();
        if state.connect_env != env_snapshot {
            state.connect_env = env_snapshot;
            changed = true;
        }
        if let Some(ai_path) = self.paths.ai.as_deref() {
            match crate::config::ai::connect::load_runtime_ai_or_empty(ai_path) {
                Ok(settings) => {
                    changed |= update::apply_models_changed(state, &settings);
                    refresh_pinned_subagent_models(streams, &state.models);
                }
                Err(error) => {
                    tracing::warn!(path = %ai_path.display(), %error, "ai.json reload failed; keeping previous config");
                }
            }
        }
        if let Some(crate::app::overlay::Overlay::Connect(panel)) = &mut state.overlay {
            panel.refresh_entries(&state.connect, &state.connect_env);
        }
        changed
    }

    fn reload_subagents(&self, state: &mut AppState, persistence: &Persistence) -> bool {
        let Some(path) = self.paths.subagents.as_deref() else {
            return false;
        };
        match crate::config::subagents::load_subagents(path) {
            Ok(file) => {
                let next = file.map(|parsed| parsed.subagents).unwrap_or_default();
                let changed = state.subagents_config != next;
                state.subagents_config = next;
                inventory::refresh_subagent_mentions(state, persistence);
                changed
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "subagents.json reload failed; keeping previous config");
                false
            }
        }
    }

    fn reload_sandbox(&self, state: &mut AppState) -> bool {
        let Some(path) = self.paths.sandbox.as_deref() else {
            return false;
        };
        match crate::config::sandbox::load_sandbox(path) {
            Ok(settings) => {
                let next = settings.unwrap_or_default();
                let changed = state.sandbox != next;
                update::apply_sandbox_changed(state, next);
                changed
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "sandbox.json reload failed; keeping previous config");
                false
            }
        }
    }

    fn reload_plan_mode(&self, state: &mut AppState) -> bool {
        let Some(path) = self.paths.plan_mode.as_deref() else {
            return false;
        };
        match crate::config::plan_mode::load_plan_mode_or_default(path) {
            Ok(next) => {
                let changed = state.plan_mode_config != next;
                state.plan_mode_config = next;
                changed
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "plan_mode.json reload failed; keeping previous config");
                false
            }
        }
    }

    fn reload_skills(
        &self,
        state: &mut AppState,
        persistence: &Persistence,
        sender: &UnboundedSender<AppEvent>,
    ) -> bool {
        // 先校验磁盘 skills.json 是否可读合法；损坏时保留既有技能缓存与启停覆盖，不清空缓存。
        if let Some(path) = self.paths.skills.as_deref()
            && let Err(error) = crate::config::skills::load_skills(path)
        {
            tracing::warn!(path = %path.display(), %error, "skills.json reload failed; keeping previous skills");
            return false;
        }
        super::chat::skills::invalidate_skill_cache();
        inventory::spawn_skills_preload(state, persistence, sender);
        true
    }

    fn reload_mcp(
        &self,
        state: &mut AppState,
        persistence: &Persistence,
        roots: &[PathBuf],
        mcp_statuses: &mut BTreeMap<(PathBuf, String), McpStatusView>,
    ) -> bool {
        // 先校验用户级与各项目级 mcp.json 合法性；任意文件损坏则保留运行中 MCP server 不停机。
        if let Some(path) = self.paths.user_mcp.as_deref()
            && let Err(error) = crate::config::mcp::load_mcp(path)
        {
            tracing::warn!(path = %path.display(), %error, "mcp.json reload failed; keeping previous MCP state");
            return false;
        }
        for root in roots {
            if let Ok(path) = crate::config::mcp::project_mcp_path(root)
                && let Err(error) = crate::config::mcp::load_mcp(&path)
            {
                tracing::warn!(path = %path.display(), %error, "project mcp.json reload failed; keeping previous MCP state");
                return false;
            }
        }
        inventory::prune_mcp_statuses(persistence, roots, mcp_statuses);
        inventory::refresh_mcp(state, persistence, roots, mcp_statuses);
        true
    }

    /// 重读 `config/todo.json`；损坏 JSON / 校验失败时保留当前类型配置。
    fn reload_todo(&self, state: &mut AppState) -> bool {
        let Some(path) = self.paths.todo.as_deref() else {
            return false;
        };
        match crate::config::todo::load_todo_config(path) {
            Ok(types) => state.todo.set_types(types),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "todo.json reload failed; keeping previous types");
                false
            }
        }
    }

    /// 重读 `config/web.json`；损坏 JSON / 校验失败时保留当前 AI Web 提示词配置。
    fn reload_ai_web(&self, state: &mut AppState) -> bool {
        let Some(path) = self.paths.ai_web.as_deref() else {
            return false;
        };
        match crate::config::web::load_ai_web_prompts_or_default(path) {
            Ok(next) => {
                let changed = state.ai_web_prompts != next;
                if changed {
                    state.ai_web_prompts = next;
                }
                changed
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "web.json reload failed; keeping previous prompts");
                false
            }
        }
    }

    /// 重读 `config/remote.json`；损坏 JSON / 校验失败时保留当前远程主机配置。
    fn reload_remote(&self, state: &mut AppState) -> bool {
        let Some(path) = self.paths.remote.as_deref() else {
            return false;
        };
        match crate::config::remote::load_remote_or_default(path) {
            Ok(next) => {
                if state.remote_config == next {
                    return false;
                }
                state.remote_config = next;
                crate::app::update::sync_remote_workspaces_with_config(state);
                crate::app::update::sync_mention_root(state);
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
                true
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "remote.json reload failed; keeping previous hosts");
                false
            }
        }
    }

    fn reload_openclaw(&self, state: &mut AppState, streams: &ChatStreams) -> bool {
        let Some(path) = self.paths.openclaw.as_deref() else {
            return false;
        };
        match crate::config::openclaw::load_openclaw_from(path) {
            Ok(next) => {
                let mut next = next;
                preserve_inflight_device_tokens(state, &mut next);
                let changed = state.openclaw_config != next;
                if changed {
                    state.openclaw_config = next;
                    let (_, _, used_auto_detect) =
                        crate::config::openclaw::effective_connection_params(
                            &state.openclaw_config,
                        );
                    state.openclaw.used_auto_detect = used_auto_detect;
                    state
                        .openclaw
                        .prune_unconfigured_gateways(&state.openclaw_config);
                    update::reconcile_removed_openclaw_gateways(state);
                    update::refresh_all_lx_status(state);
                    streams.reconfigure_openclaw(state.openclaw_config.clone());
                }
                changed
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "openclaw.json reload failed; keeping previous config");
                false
            }
        }
    }
}

/// 事件循环每帧调用：若 `/new` 入队了 `ReloadDiskConfig` 则无条件全量重读，
/// 否则若出箱包含即将发起/续推新轮次的效应则执行轻量 mtime 增量检测。
pub(crate) fn pump_disk_config(
    watcher: &mut DiskConfigWatcher,
    state: &mut AppState,
    config: &mut Config,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    mcp_statuses: &mut BTreeMap<(PathBuf, String), McpStatusView>,
    sender: &UnboundedSender<AppEvent>,
) -> bool {
    if take_reload_effects(state) {
        watcher.reload_all(state, config, streams, persistence, mcp_statuses, sender);
        return true;
    }
    if has_turn_start_effect(state) {
        return watcher
            .sync_if_changed(state, config, streams, persistence, mcp_statuses, sender)
            .any();
    }
    false
}

/// 从 `state.effects` 中取走所有 `Effect::ReloadDiskConfig`；返回是否至少存在一条。
pub(crate) fn take_reload_effects(state: &mut AppState) -> bool {
    let before = state.effects.len();
    state
        .effects
        .retain(|effect| !matches!(effect, Effect::ReloadDiskConfig { .. }));
    state.effects.len() != before
}

/// 当前出箱是否包含即将发起或推进新轮次的效应：
/// - `BeginChatTurn` / `StartChatStream`：显式发送或流启动；
/// - `FinishChatTurn`：终态回执可能立刻触发 `promote_after_finish`（steer 升格）或 `drain_queue`；
/// - `DrainSubagentReports`：子 agent 汇报自动续轮。
pub(crate) fn has_turn_start_effect(state: &AppState) -> bool {
    state.effects.iter().any(|effect| {
        matches!(
            effect,
            Effect::BeginChatTurn { .. }
                | Effect::StartChatStream { .. }
                | Effect::FinishChatTurn { .. }
                | Effect::DrainSubagentReports { .. }
                | Effect::OpenClawSend { .. }
                | Effect::OpenClawCreateSession { .. }
        )
    })
}

/// 当前出箱是否包含本进程写回 `ai.json` 的 `SaveModelChoice` 效应。
pub(crate) fn has_save_model_choice(state: &AppState) -> bool {
    state
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::SaveModelChoice { .. }))
}

/// 当前出箱是否包含本进程写回 `config/web.json` 的 `SaveAiWebPromptEnabled` 效应。
pub(crate) fn has_save_ai_web_prompt_enabled(state: &AppState) -> bool {
    state
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::SaveAiWebPromptEnabled { .. }))
}

/// `AppEvent` 是否对应会改写 `ai.json` / `connect.json` 的预设连接事件。
pub(crate) fn is_connect_disk_write(event: &AppEvent) -> bool {
    matches!(
        event,
        AppEvent::Connect(
            ConnectEvent::Connected { .. }
                | ConnectEvent::Disconnected { .. }
                | ConnectEvent::ModelsRefreshed { .. }
        )
    )
}

/// 收到终端事件前是否应先做一次轻量 mtime 增量检测：
/// - `FocusGained`：从浏览器设置页切回终端时立即刷新；
/// - `Paste` / 右键按下：兼容不上报 `FocusGained` 的终端，在粘贴判定或弹出选区菜单前同步 `paste_config`；
/// - 裸 `Enter`（非 `/new` / `/clear`）：在 `try_send` 冻结模型前捕获最新配置，同时避免 `/new` 双重重载；
/// - 裸 `Tab` / `@` / `/`：兼容不上报 `FocusGained` 的终端（如 `Terminal.app`、`tmux`），打开面板前同步最新配置。
pub(crate) fn should_sync_before_terminal_event(state: &AppState, event: &TerminalEvent) -> bool {
    match event {
        TerminalEvent::FocusGained | TerminalEvent::Paste(_) => true,
        TerminalEvent::Mouse(mouse) => {
            matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right))
        }
        TerminalEvent::Key(key)
            if key.kind != KeyEventKind::Release && key.modifiers.is_empty() =>
        {
            match key.code {
                KeyCode::Enter => !is_focused_lx_new_command(state),
                KeyCode::Tab | KeyCode::Char('@' | '/') => true,
                _ => false,
            }
        }
        _ => false,
    }
}

/// 判断焦点 `lx` 窗格按裸 `Enter` 时是否即将执行 `/new`（或别名 `/clear`）。
fn is_focused_lx_new_command(state: &AppState) -> bool {
    let Some(pane) = state.active_lx_pane_id() else {
        return false;
    };
    let Some(target) = state
        .pane_anywhere(pane)
        .filter(|target| target.view == PaneView::Lx)
    else {
        return false;
    };
    if let Some(SlashPanel::Commands { items, window, .. }) = target.lx.slash.as_ref() {
        return matches!(
            items.get(window.active),
            Some(SlashEntry::Command(SlashCommand::New))
        );
    }
    target.lx.slash.is_none() && matches!(target.lx.input.trim(), "/new" | "/clear")
}

/// 按最新模型快照原地重解析已固定的常驻子 agent 模型（同步新 API Key / baseUrl / 限额），
/// 若原模型或供应商已失效则同时移除 `pinned_subagent_models` 与 `frozen` 使其回退到父模型。
pub(crate) fn refresh_pinned_subagent_models(streams: &mut ChatStreams, models: &ModelsSnapshot) {
    let entries: Vec<(String, ModelSelection)> = streams
        .pinned_subagent_models
        .iter()
        .map(|(child_id, frozen)| {
            (
                child_id.clone(),
                ModelSelection {
                    provider: frozen.provider.clone(),
                    model: frozen.model.clone(),
                    variant: frozen.variant.clone(),
                },
            )
        })
        .collect();
    for (child_id, selection) in entries {
        match FrozenModel::resolve(models, &selection) {
            Some(refreshed) => {
                streams
                    .pinned_subagent_models
                    .insert(child_id.clone(), refreshed.clone());
                streams.frozen.insert(child_id, refreshed);
            }
            None => {
                streams.pinned_subagent_models.remove(&child_id);
                streams.frozen.remove(&child_id);
            }
        }
    }
}

fn stamp_opt(path: Option<&Path>) -> Option<FileStamp> {
    path.and_then(FileStamp::of)
}

fn collect_global_agents_stamps(dir: Option<&Path>) -> [Option<FileStamp>; 4] {
    let Some(dir) = dir else {
        return [None; 4];
    };
    let names = crate::chat::agent::CANDIDATE_AGENT_FILENAMES;
    [
        FileStamp::of(&dir.join(names[0])),
        FileStamp::of(&dir.join(names[1])),
        FileStamp::of(&dir.join(names[2])),
        FileStamp::of(&dir.join(names[3])),
    ]
}

fn collect_project_mcp_stamps(roots: &[PathBuf]) -> BTreeMap<PathBuf, Option<FileStamp>> {
    let mut map = BTreeMap::new();
    for root in roots {
        if let Ok(path) = crate::config::mcp::project_mcp_path(root) {
            let stamp = FileStamp::of(&path);
            map.insert(path, stamp);
        }
    }
    map
}

fn collect_project_hook_stamps(roots: &[PathBuf]) -> BTreeMap<PathBuf, Option<FileStamp>> {
    let mut map = BTreeMap::new();
    for root in roots {
        let repo_root = crate::config::hooks::resolve_repo_root(root);
        if let Ok(local_path) = crate::config::hooks::project_local_hooks_path(&repo_root) {
            let stamp = FileStamp::of(&local_path);
            map.insert(local_path, stamp);
        }
        let repo_path = crate::config::hooks::repo_hooks_path(&repo_root);
        let stamp = FileStamp::of(&repo_path);
        map.insert(repo_path, stamp);
    }
    map
}

#[cfg(test)]
mod tests;
