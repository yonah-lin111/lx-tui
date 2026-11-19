//! 跨进程磁盘配置重读：复刻 Codex `/new` 全量重读 + 轮次/聚焦边界轻量 mtime 增量刷新。
//!
//! 独立 `lx` 进程运行在工作区窗格 PTY 中，收不到宿主浏览器 Settings 的进程内 `SettingsEvent`。
//! 本模块统一提供两条低耦合同步路径：
//! - **全量重读（`/new`）**：对齐 Codex `prepare_fresh_session`，无条件重读全部磁盘配置文件并刷新
//!   Skills / MCP / Subagents / Logging 与常驻子 agent 模型快照；任意文件 JSON 损坏时告警并保留旧值；
//! - **增量同步（聚焦恢复 / 发送轮次起点）**：通过 6 次微秒级 `fs::metadata`（`modified + len`）
//!   检测外部改盘，仅重载变化的域，遵守 Codex `session_defaults_only` 语义——不覆盖当前会话已显式
//!   选择的模型或 `/permission` 模式，绝不打断在途轮次。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crossterm::event::{Event as TerminalEvent, KeyCode, KeyEventKind};
use tokio::sync::mpsc::UnboundedSender;

use crate::app::effects::Effect;
use crate::app::state::{AppState, FrozenModel, ModelsSnapshot};
use crate::app::update;
use crate::config::Config;
use crate::config::ai::ModelSelection;
use crate::db::service::Persistence;
use crate::settings::service::McpStatusView;

use super::AppEvent;
use super::chat::ChatStreams;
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

/// 待监控的磁盘配置文件路径集合（生产从默认数据目录推导，测试注入临时目录）。
#[derive(Debug, Clone, Default)]
pub(crate) struct ConfigPaths {
    pub settings: Option<PathBuf>,
    pub ai: Option<PathBuf>,
    pub connect: Option<PathBuf>,
    pub subagents: Option<PathBuf>,
    pub sandbox: Option<PathBuf>,
    pub skills: Option<PathBuf>,
    pub user_mcp: Option<PathBuf>,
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
            skills: crate::config::skills::skills_config_path().ok(),
            user_mcp: crate::config::mcp::user_mcp_path().ok(),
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
    pub skills: bool,
    pub mcp: bool,
}

impl ReloadReport {
    /// 是否有任意配置域发生刷新。
    pub(crate) fn any(self) -> bool {
        self.settings || self.models || self.subagents || self.sandbox || self.skills || self.mcp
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
    skills: Option<FileStamp>,
    user_mcp: Option<FileStamp>,
    project_mcps: BTreeMap<PathBuf, Option<FileStamp>>,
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
            skills: None,
            user_mcp: None,
            project_mcps: BTreeMap::new(),
        };
        watcher.snapshot_stamps(project_roots);
        watcher
    }

    /// 异步全量重读（`/new` 触发）：先检查 OAuth 令牌续期，再无条件重读全部配置域。
    pub(crate) async fn reload_all_async(
        &mut self,
        state: &mut AppState,
        config: &mut Config,
        streams: &mut ChatStreams,
        persistence: &Persistence,
        mcp_statuses: &mut BTreeMap<(PathBuf, String), McpStatusView>,
        sender: &UnboundedSender<AppEvent>,
    ) -> ReloadReport {
        if let Some(ai_path) = self.paths.ai.as_deref() {
            crate::config::ai::oauth::ensure_connect_oauth_fresh(ai_path).await;
        }
        self.reload_all(state, config, streams, persistence, mcp_statuses, sender)
    }

    /// 异步轻量增量同步（聚焦恢复 / 轮次起点触发）：仅在 `ai`/`connect` 指纹变动时续期 OAuth 并重载。
    pub(crate) async fn sync_if_changed_async(
        &mut self,
        state: &mut AppState,
        config: &mut Config,
        streams: &mut ChatStreams,
        persistence: &Persistence,
        mcp_statuses: &mut BTreeMap<(PathBuf, String), McpStatusView>,
        sender: &UnboundedSender<AppEvent>,
    ) -> ReloadReport {
        let ai_dirty = self.stamp_changed(self.paths.ai.as_deref(), self.ai);
        let connect_dirty = self.stamp_changed(self.paths.connect.as_deref(), self.connect);
        if (ai_dirty || connect_dirty)
            && let Some(ai_path) = self.paths.ai.as_deref()
        {
            crate::config::ai::oauth::ensure_connect_oauth_fresh(ai_path).await;
        }
        self.sync_if_changed(state, config, streams, persistence, mcp_statuses, sender)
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
        let settings = self.reload_settings(config);
        let models = self.reload_models(state, streams);
        let subagents = self.reload_subagents(state, persistence);
        let sandbox = self.reload_sandbox(state);
        self.reload_skills(state, persistence, sender);
        self.reload_mcp(state, persistence, &roots, mcp_statuses);
        self.snapshot_stamps(&roots);
        ReloadReport {
            settings,
            models,
            subagents,
            sandbox,
            skills: true,
            mcp: true,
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
            report.settings = self.reload_settings(config);
        }

        let next_ai = stamp_opt(self.paths.ai.as_deref());
        let next_connect = stamp_opt(self.paths.connect.as_deref());
        if next_ai != self.ai || next_connect != self.connect {
            self.ai = next_ai;
            self.connect = next_connect;
            report.models = self.reload_models(state, streams);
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

        let next_skills = stamp_opt(self.paths.skills.as_deref());
        if next_skills != self.skills {
            self.skills = next_skills;
            self.reload_skills(state, persistence, sender);
            report.skills = true;
        }

        let next_user_mcp = stamp_opt(self.paths.user_mcp.as_deref());
        let next_project_mcps = collect_project_mcp_stamps(&roots);
        if next_user_mcp != self.user_mcp || next_project_mcps != self.project_mcps {
            self.user_mcp = next_user_mcp;
            self.project_mcps = next_project_mcps;
            self.reload_mcp(state, persistence, &roots, mcp_statuses);
            report.mcp = true;
        }

        report
    }

    fn stamp_changed(&self, path: Option<&Path>, previous: Option<FileStamp>) -> bool {
        stamp_opt(path) != previous
    }

    fn snapshot_stamps(&mut self, project_roots: &[PathBuf]) {
        self.settings = stamp_opt(self.paths.settings.as_deref());
        self.ai = stamp_opt(self.paths.ai.as_deref());
        self.connect = stamp_opt(self.paths.connect.as_deref());
        self.subagents = stamp_opt(self.paths.subagents.as_deref());
        self.sandbox = stamp_opt(self.paths.sandbox.as_deref());
        self.skills = stamp_opt(self.paths.skills.as_deref());
        self.user_mcp = stamp_opt(self.paths.user_mcp.as_deref());
        self.project_mcps = collect_project_mcp_stamps(project_roots);
    }

    fn reload_settings(&self, config: &mut Config) -> bool {
        let Some(path) = self.paths.settings.as_deref() else {
            return false;
        };
        match crate::config::load_or_default(path) {
            Ok(updated) => {
                crate::logging::apply(&updated);
                let changed = *config != updated;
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
        if changed {
            state.effects.push(Effect::RefreshModelsCatalog {
                pane: None,
                provider_id: None,
            });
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

    fn reload_skills(
        &self,
        state: &mut AppState,
        persistence: &Persistence,
        sender: &UnboundedSender<AppEvent>,
    ) {
        super::chat::skills::invalidate_skill_cache();
        inventory::spawn_skills_preload(state, persistence, sender);
    }

    fn reload_mcp(
        &self,
        state: &mut AppState,
        persistence: &Persistence,
        roots: &[PathBuf],
        mcp_statuses: &mut BTreeMap<(PathBuf, String), McpStatusView>,
    ) {
        inventory::prune_mcp_statuses(persistence, roots, mcp_statuses);
        inventory::refresh_mcp(state, persistence, roots, mcp_statuses);
    }
}

/// 事件循环每帧调用：若 `/new` 入队了 `ReloadDiskConfig` 则无条件全量重读，
/// 否则若出箱包含即将启动的新轮次效应则执行轻量 mtime 增量检测。
pub(crate) async fn pump_disk_config(
    watcher: &mut DiskConfigWatcher,
    state: &mut AppState,
    config: &mut Config,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    mcp_statuses: &mut BTreeMap<(PathBuf, String), McpStatusView>,
    sender: &UnboundedSender<AppEvent>,
) -> bool {
    if take_reload_effects(state) {
        watcher
            .reload_all_async(state, config, streams, persistence, mcp_statuses, sender)
            .await;
        return true;
    }
    if has_turn_start_effect(state) {
        return watcher
            .sync_if_changed_async(state, config, streams, persistence, mcp_statuses, sender)
            .await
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

/// 当前出箱是否包含即将发起新轮次的效应（排队发送 / 自动续轮 / 刚提交的轮次）。
pub(crate) fn has_turn_start_effect(state: &AppState) -> bool {
    state.effects.iter().any(|effect| {
        matches!(
            effect,
            Effect::BeginChatTurn { .. } | Effect::StartChatStream { .. }
        )
    })
}

/// 收到终端事件前是否应先做一次轻量 mtime 增量检测：
/// - `FocusGained`：用户从浏览器设置页切回终端时立即刷新状态行与模型/沙箱/角色；
/// - 裸 `Enter` 按下：在 `try_send` 解析模型快照与沙箱前捕获最新配置，不拖慢普通打字。
pub(crate) fn should_sync_before_terminal_event(event: &TerminalEvent) -> bool {
    match event {
        TerminalEvent::FocusGained => true,
        TerminalEvent::Key(key) => {
            key.kind != KeyEventKind::Release
                && key.code == KeyCode::Enter
                && key.modifiers.is_empty()
        }
        _ => false,
    }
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

#[cfg(test)]
mod tests;
