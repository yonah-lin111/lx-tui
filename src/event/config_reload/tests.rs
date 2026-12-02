use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use crossterm::event::{Event as TerminalEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use tokio::sync::mpsc;

use super::*;
use crate::app::state::AppState;
use crate::config::ai::ModelSelection;
use crate::config::sandbox::SandboxMode;

pub(super) struct TempConfigDir {
    root: PathBuf,
    pub(super) paths: ConfigPaths,
}

impl TempConfigDir {
    pub(super) fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "lx-config-reload-{}-{label}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        let config_dir = root.join("config");
        fs::create_dir_all(&config_dir).expect("create temp config dir");
        let paths = ConfigPaths {
            settings: Some(root.join("settings.json")),
            ai: Some(config_dir.join("ai.json")),
            connect: Some(config_dir.join("connect.json")),
            subagents: Some(config_dir.join("subagents.json")),
            sandbox: Some(config_dir.join("sandbox.json")),
            skills: Some(config_dir.join("skills.json")),
            user_mcp: Some(config_dir.join("mcp.json")),
            user_hooks: Some(config_dir.join("hooks.json")),
            hooks_state: Some(config_dir.join("hooks_state.json")),
            openclaw: Some(config_dir.join("openclaw.json")),
            todo: Some(config_dir.join("todo.json")),
            ai_web: Some(config_dir.join("web.json")),
            remote: Some(config_dir.join("remote.json")),
        };
        Self { root, paths }
    }

    fn write_ai(&self, default_model: &str, api_key: &str, include_secondary: bool) {
        let secondary = if include_secondary {
            r#",
        "alt": { "id": "alt", "name": "Alt Model" }"#
        } else {
            ""
        };
        let json = format!(
            r#"{{
  "ai": {{
    "enabled_providers": ["p1"],
    "defaultModel": {{ "provider": "p1", "model": "{default_model}" }},
    "providers": {{
      "p1": {{
        "id": "p1",
        "type": "openai-compatible",
        "name": "Provider 1",
        "options": {{
          "baseURL": "https://api.example.invalid/v1",
          "apiKey": "{api_key}"
        }},
        "models": {{
          "m1": {{ "id": "m1", "name": "Model 1" }},
          "m2": {{ "id": "m2", "name": "Model 2" }}{secondary}
        }}
      }}
    }}
  }}
}}"#
        );
        fs::write(self.paths.ai.as_ref().expect("ai path"), json).expect("write ai.json");
    }

    fn write_sandbox(&self, mode: &str, network: bool) {
        let json = format!(
            r#"{{
  "mode": "{mode}",
  "network_access": {network},
  "escalation": "ask",
  "writable_roots": []
}}"#
        );
        fs::write(self.paths.sandbox.as_ref().expect("sandbox path"), json)
            .expect("write sandbox.json");
    }

    fn write_subagents(&self, max_concurrent: usize) {
        let json = format!(
            r#"{{
  "subagents": {{
    "delegationMode": "auto",
    "maxConcurrent": {max_concurrent},
    "maxDepth": 2
  }}
}}"#
        );
        fs::write(self.paths.subagents.as_ref().expect("subagents path"), json)
            .expect("write subagents.json");
    }

    fn write_todo(&self, custom: &[(&str, &str)]) {
        let items = custom
            .iter()
            .map(|(name, color)| format!(r#"{{"name":"{name}","color":"{color}"}}"#))
            .collect::<Vec<_>>()
            .join(",");
        fs::write(
            self.paths.todo.as_ref().expect("todo path"),
            format!(r#"{{"customTypes":[{items}]}}"#),
        )
        .expect("write todo.json");
    }

    fn write_settings(&self, log_level: &str) {
        let cfg = Config {
            log_level: log_level.to_string(),
            ..Config::default()
        };
        crate::config::save(self.paths.settings.as_ref().expect("settings path"), &cfg)
            .expect("write settings.json");
    }
}

impl Drop for TempConfigDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub(super) struct TestHarness {
    pub(super) state: AppState,
    pub(super) config: Config,
    pub(super) streams: ChatStreams,
    pub(super) persistence: Persistence,
    pub(super) mcp_statuses: BTreeMap<(PathBuf, String), McpStatusView>,
    pub(super) sender: mpsc::UnboundedSender<AppEvent>,
}

pub(super) fn empty_state() -> TestHarness {
    let mut state = AppState::standalone_lx();
    // 禁用 cwd 以避免测试触发真实项目 MCP/Skills 扫描。
    for ws in &mut state.workspaces {
        ws.cwd = None;
    }
    let (sender, _receiver) = mpsc::unbounded_channel();
    TestHarness {
        state,
        config: Config::default(),
        streams: ChatStreams::default(),
        persistence: Persistence::without_database(),
        mcp_statuses: BTreeMap::new(),
        sender,
    }
}

#[test]
fn reload_all_reloads_all_disk_configs_and_refreshes_pinned_subagent_models() {
    let dir = TempConfigDir::new("reload-all");
    dir.write_ai("m1", "sk-initial-key", true);
    dir.write_sandbox("workspace-write", false);
    dir.write_subagents(4);
    dir.write_settings("info");

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);

    // 首次全量加载基线。
    let initial = watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(initial.models);
    assert_eq!(state.subagents_config.max_concurrent, 4);
    assert_eq!(state.sandbox.mode, SandboxMode::WorkspaceWrite);
    assert_eq!(config.log_level, "info");

    // 固定两个常驻子 agent：一个用 m1（后续换 Key 保留），一个用 alt（后续删除该模型）。
    let pinned_m1 = FrozenModel::resolve(
        &state.models,
        &ModelSelection {
            provider: "p1".into(),
            model: "m1".into(),
            variant: None,
        },
    )
    .expect("m1 resolves");
    let pinned_alt = FrozenModel::resolve(
        &state.models,
        &ModelSelection {
            provider: "p1".into(),
            model: "alt".into(),
            variant: None,
        },
    )
    .expect("alt resolves");
    streams
        .pinned_subagent_models
        .insert("child-keep".into(), pinned_m1.clone());
    streams.frozen.insert("child-keep".into(), pinned_m1);
    streams
        .pinned_subagent_models
        .insert("child-drop".into(), pinned_alt.clone());
    streams.frozen.insert("child-drop".into(), pinned_alt);

    // 外部修改全部配置文件。
    dir.write_ai("m2", "sk-rotated-key-longer", false);
    dir.write_sandbox("read-only", true);
    dir.write_subagents(8);
    dir.write_settings("debug");

    let report = watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(report.models);
    assert!(report.sandbox);
    assert!(report.subagents);
    assert!(report.settings);
    assert_eq!(
        state
            .models
            .settings
            .default_model
            .as_ref()
            .map(|sel| sel.model.as_str()),
        Some("m2")
    );
    assert_eq!(state.sandbox.mode, SandboxMode::ReadOnly);
    assert!(state.sandbox.network_access);
    assert_eq!(state.subagents_config.max_concurrent, 8);
    assert_eq!(config.log_level, "debug");

    // 常驻子 agent：child-keep 同步拿到新 API Key；已失效的 child-drop 被同时移出 pinned 与 frozen。
    assert_eq!(
        streams
            .pinned_subagent_models
            .get("child-keep")
            .map(|m| m.api_key.as_str()),
        Some("sk-rotated-key-longer")
    );
    assert_eq!(
        streams.frozen.get("child-keep").map(|m| m.api_key.as_str()),
        Some("sk-rotated-key-longer")
    );
    assert!(!streams.pinned_subagent_models.contains_key("child-drop"));
    assert!(!streams.frozen.contains_key("child-drop"));
}

#[test]
fn sync_if_changed_detects_edits_and_preserves_session_overrides() {
    let dir = TempConfigDir::new("sync-incremental");
    dir.write_ai("m1", "sk-v1", false);
    dir.write_sandbox("workspace-write", false);
    dir.write_subagents(3);
    dir.write_settings("info");

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    let pane = state.standalone_pane_id().expect("standalone pane");
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);
    watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );

    // 未改动任何文件时，sync_if_changed 必须是零重载空操作。
    let idle = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(!idle.any(), "unchanged files must not trigger reload");

    // 模拟当前会话已显式选择模型 m1 与会话级 /permission FullAccess。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-active".into());
        target.lx.chat.selection = Some(ModelSelection {
            provider: "p1".into(),
            model: "m1".into(),
            variant: None,
        });
        target.lx.sandbox_mode = Some(SandboxMode::DangerFullAccess);
    }

    // 外部修改 ai.json（新 Key + 新 defaultModel）与 sandbox.json（新默认 mode + network_access）。
    dir.write_ai("m2", "sk-v2-rotated", false);
    dir.write_sandbox("read-only", true);

    let report = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(report.models);
    assert!(report.sandbox);
    assert!(!report.subagents, "unchanged subagents must not reload");
    assert!(!report.settings, "unchanged settings must not reload");

    // session_defaults_only：保留当前会话手动选好的模型与 /permission 覆盖，但端点 Key 与全局默认已更新。
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target.lx.chat.selection.as_ref().map(|s| s.model.as_str()),
        Some("m1"),
        "incremental sync must preserve existing session model selection"
    );
    assert_eq!(
        target.lx.sandbox_mode,
        Some(SandboxMode::DangerFullAccess),
        "incremental sync must preserve existing session /permission override"
    );
    let resolved = FrozenModel::resolve(
        &state.models,
        target.lx.chat.selection.as_ref().expect("selection"),
    )
    .expect("resolve with fresh key");
    assert_eq!(resolved.api_key, "sk-v2-rotated");
    assert_eq!(state.sandbox.mode, SandboxMode::ReadOnly);
    assert!(state.sandbox.network_access);

    // 再次同步无变化返回 false。
    assert!(
        !watcher
            .sync_if_changed(
                &mut state,
                &mut config,
                &mut streams,
                &persistence,
                &mut mcp_statuses,
                &sender,
            )
            .any()
    );
}

#[test]
fn reload_gracefully_keeps_previous_config_on_malformed_json() {
    let dir = TempConfigDir::new("malformed");
    dir.write_ai("m1", "sk-good", false);
    dir.write_sandbox("read-only", true);
    dir.write_subagents(5);
    dir.write_settings("warn");

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);
    watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );

    // 写入损坏 JSON（模拟外部写半截或手改语法错误）。
    fs::write(dir.paths.ai.as_ref().expect("ai"), "{ invalid json").expect("corrupt ai");
    fs::write(dir.paths.sandbox.as_ref().expect("sandbox"), "not json").expect("corrupt sandbox");
    fs::write(dir.paths.subagents.as_ref().expect("subagents"), "{").expect("corrupt subagents");
    fs::write(dir.paths.settings.as_ref().expect("settings"), "[").expect("corrupt settings");

    let report = watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(!report.models);
    assert!(!report.sandbox);
    assert!(!report.subagents);
    assert!(!report.settings);

    // 所有已加载的有效内存配置必须完整保留，不回退成空壳也不崩溃。
    assert_eq!(
        state
            .models
            .settings
            .default_model
            .as_ref()
            .map(|s| s.model.as_str()),
        Some("m1")
    );
    assert_eq!(state.sandbox.mode, SandboxMode::ReadOnly);
    assert_eq!(state.subagents_config.max_concurrent, 5);
    assert_eq!(config.log_level, "warn");
}

#[test]
fn new_session_clears_selection_and_emits_reload_disk_config_effect() {
    let dir = TempConfigDir::new("new-session");
    dir.write_ai("m1", "sk-1", false);
    dir.write_sandbox("workspace-write", false);

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    let pane = state.standalone_pane_id().expect("standalone pane");
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);
    watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );

    // 旧会话钉住了 m1 与 DangerFullAccess。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-old".into());
        target.lx.chat.selection = Some(ModelSelection {
            provider: "p1".into(),
            model: "m1".into(),
            variant: None,
        });
        target.lx.sandbox_mode = Some(SandboxMode::DangerFullAccess);
    }

    // 外部 Settings 改了 defaultModel 为 m2、全局 sandbox.mode 为 read-only。
    dir.write_ai("m2", "sk-2", false);
    dir.write_sandbox("read-only", false);

    // 用户执行 `/new`。
    state.effects.clear();
    assert!(update::new_session(&mut state, pane));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.chat.selection,
        None,
        "/new must clear previous session model selection"
    );
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.sandbox_mode,
        None,
        "/new must clear previous session sandbox mode override"
    );
    assert!(
        take_reload_effects(&mut state),
        "/new must enqueue Effect::ReloadDiskConfig"
    );
    assert!(!take_reload_effects(&mut state));

    // 事件循环执行全量重读后，新会话立即生效最新 defaultModel 与 sandbox.mode。
    watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    let target = state.pane_anywhere(pane).expect("pane");
    assert_eq!(
        target
            .lx
            .chat
            .effective_selection(&state.models)
            .map(|s| s.model),
        Some("m2".to_string()),
        "fresh session after /new must adopt latest defaultModel from disk"
    );
    assert_eq!(
        state.effective_sandbox_for_pane(pane).mode,
        SandboxMode::ReadOnly,
        "fresh session after /new must adopt latest global sandbox mode from disk"
    );
}

#[test]
fn sync_triggers_on_focus_panel_keys_and_turn_effects_while_skipping_new_enter() {
    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("pane");
    assert!(should_sync_before_terminal_event(
        &state,
        &TerminalEvent::FocusGained
    ));
    assert!(!should_sync_before_terminal_event(
        &state,
        &TerminalEvent::FocusLost
    ));
    assert!(should_sync_before_terminal_event(
        &state,
        &TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
    ));
    assert!(should_sync_before_terminal_event(
        &state,
        &TerminalEvent::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE))
    ));
    assert!(should_sync_before_terminal_event(
        &state,
        &TerminalEvent::Key(KeyEvent::new(KeyCode::Char('@'), KeyModifiers::NONE))
    ));
    assert!(should_sync_before_terminal_event(
        &state,
        &TerminalEvent::Key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE))
    ));
    assert!(!should_sync_before_terminal_event(
        &state,
        &TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT))
    ));
    assert!(!should_sync_before_terminal_event(
        &state,
        &TerminalEvent::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE))
    ));
    let mut release_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    release_enter.kind = KeyEventKind::Release;
    assert!(!should_sync_before_terminal_event(
        &state,
        &TerminalEvent::Key(release_enter)
    ));

    // 输入 `/new` 或 `/clear` 或命令面板高亮 `/new` 时，裸 Enter 跳过事件前增量同步（避免双重重载）。
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/new".into();
    assert!(!should_sync_before_terminal_event(
        &state,
        &TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
    ));
    state.pane_mut_anywhere(pane).expect("pane").lx.input = "/clear".into();
    assert!(!should_sync_before_terminal_event(
        &state,
        &TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
    ));
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.input = "/n".into();
        target.lx.slash = Some(SlashPanel::Commands {
            items: vec![SlashEntry::Command(SlashCommand::New)],
            window: crate::app::state::lx::PanelWindow::new(0),
            query: "n".into(),
        });
    }
    assert!(!should_sync_before_terminal_event(
        &state,
        &TerminalEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
    ));

    // 出箱效应检测：覆盖 StartChatStream、FinishChatTurn 与 DrainSubagentReports。
    assert!(!has_turn_start_effect(&state));
    state.effects.push(Effect::DrainSubagentReports { pane });
    assert!(has_turn_start_effect(&state));
    state.effects.clear();
    state.effects.push(Effect::StartChatStream {
        key: crate::app::state::RequestKey {
            pane,
            session: "sess-1".into(),
            generation: 1,
        },
        assistant_id: "a1".into(),
    });
    assert!(has_turn_start_effect(&state));
}

#[test]
fn pump_disk_config_handles_reload_effect_and_turn_start_sync() {
    let dir = TempConfigDir::new("pump-sync");
    dir.write_ai("m1", "sk-initial", false);
    dir.write_sandbox("workspace-write", false);

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    let pane = state.standalone_pane_id().expect("pane");
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);
    watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );

    // 1. 无待处理效应时 pump_disk_config 直接返回 false，且 reload_models 不再自动推 RefreshModelsCatalog。
    assert!(
        !state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::RefreshModelsCatalog { .. })),
        "reload_models must not spam Effect::RefreshModelsCatalog"
    );
    assert!(!pump_disk_config(
        &mut watcher,
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    ));

    // 2. 外部改盘 + 存在 StartChatStream 效应：触发轻量 mtime 增量同步。
    dir.write_sandbox("read-only", true);
    state.effects.push(Effect::StartChatStream {
        key: crate::app::state::RequestKey {
            pane,
            session: "sess-1".into(),
            generation: 1,
        },
        assistant_id: "a1".into(),
    });
    assert!(pump_disk_config(
        &mut watcher,
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    ));
    assert_eq!(state.sandbox.mode, SandboxMode::ReadOnly);
    assert!(state.sandbox.network_access);

    // 3. /new 入队 ReloadDiskConfig：无条件全量重读并消费该效应。
    dir.write_ai("m2", "sk-fresh", false);
    assert!(update::new_session(&mut state, pane));
    assert!(pump_disk_config(
        &mut watcher,
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    ));
    assert!(
        !take_reload_effects(&mut state),
        "pump_disk_config must consume ReloadDiskConfig"
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::RefreshModelsCatalog { .. })),
        "reload_all must not enqueue RefreshModelsCatalog"
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .effective_selection(&state.models)
            .map(|sel| sel.model),
        Some("m2".to_string())
    );
}

#[test]
fn malformed_skills_and_mcp_json_do_not_clobber_existing_state() {
    let dir = TempConfigDir::new("malformed-skills-mcp");
    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);

    // 写入合法初始配置后预填一条 MCP 状态用于检验不被损坏配置清空。
    fs::write(dir.paths.skills.as_ref().expect("skills"), "{}").expect("write skills");
    fs::write(
        dir.paths.user_mcp.as_ref().expect("mcp"),
        r#"{"mcpServers":{}}"#,
    )
    .expect("write mcp");
    watcher.mark_synced(&state);
    mcp_statuses.insert(
        (PathBuf::from("/fake/project"), "srv".into()),
        McpStatusView {
            project: PathBuf::from("/fake/project"),
            server: "srv".into(),
            status: "ready".into(),
            error: None,
        },
    );

    // 写入损坏 JSON：sync_if_changed 必须拒绝刷新并保留已有 MCP 状态。
    fs::write(dir.paths.skills.as_ref().expect("skills"), "{ broken").expect("corrupt skills");
    fs::write(dir.paths.user_mcp.as_ref().expect("mcp"), "{ broken").expect("corrupt mcp");

    let report = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(!report.skills, "malformed skills.json must not reload");
    assert!(!report.mcp, "malformed mcp.json must not reload");
    assert_eq!(
        mcp_statuses.len(),
        1,
        "malformed mcp.json must preserve running MCP status"
    );
}

#[test]
fn mark_synced_suppresses_self_write_and_deleted_files_reset_to_defaults() {
    let dir = TempConfigDir::new("mark-synced-and-delete");
    dir.write_ai("m1", "sk-1", false);
    dir.write_sandbox("read-only", true);
    dir.write_subagents(7);
    dir.write_settings("debug");

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);
    watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );

    // 模拟进程内写盘后调用 mark_synced：后续 sync_if_changed 不应误触发重复重载。
    dir.write_sandbox("workspace-write", false);
    watcher.mark_synced(&state);
    assert!(
        !watcher
            .sync_if_changed(
                &mut state,
                &mut config,
                &mut streams,
                &persistence,
                &mut mcp_statuses,
                &sender,
            )
            .any(),
        "mark_synced must suppress self-write reload"
    );

    // 删除外部配置文件后，sync_if_changed 必须检测缺失并回退默认配置。
    fs::remove_file(dir.paths.sandbox.as_ref().expect("sandbox")).expect("remove sandbox");
    fs::remove_file(dir.paths.subagents.as_ref().expect("subagents")).expect("remove subagents");
    fs::remove_file(dir.paths.settings.as_ref().expect("settings")).expect("remove settings");
    let report = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(report.sandbox);
    assert!(report.subagents);
    assert!(report.settings);
    assert_eq!(
        state.sandbox,
        crate::config::sandbox::SandboxSettings::default()
    );
    assert_eq!(
        state.subagents_config,
        crate::config::subagents::SubagentsSection::default()
    );
    assert_eq!(config, Config::default());
}

#[test]
fn open_model_picker_refreshes_on_disk_reload_and_ai_web_new_skips_disk_reload() {
    let dir = TempConfigDir::new("picker-and-ai-web");
    dir.write_ai("m1", "sk-1", false);

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    let pane = state.standalone_pane_id().expect("pane");
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);
    watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );

    // 打开 Native `/model` 面板（初始只有 m1, m2 两个候选）。
    assert!(update::open_model_picker(&mut state, pane));
    let initial_count = match state.pane_anywhere(pane).expect("pane").lx.slash.as_ref() {
        Some(SlashPanel::Model(picker)) => picker.candidates.len(),
        other => panic!("expected SlashPanel::Model, got {other:?}"),
    };
    assert_eq!(initial_count, 2);

    // 外部改盘新增 `alt` 模型后增量同步：已打开的 `/model` 面板候选列表自动更新为 3 项。
    dir.write_ai("m1", "sk-1", true);
    let report = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(report.models);
    let refreshed_count = match state.pane_anywhere(pane).expect("pane").lx.slash.as_ref() {
        Some(SlashPanel::Model(picker)) => picker.candidates.len(),
        other => panic!("expected SlashPanel::Model, got {other:?}"),
    };
    assert_eq!(refreshed_count, 3);

    // AI Web 模式下 `/new` 只推 ResetAiWebSession，不推本地 ReloadDiskConfig。
    state.effects.clear();
    state.pane_mut_anywhere(pane).expect("pane").lx.entry = crate::app::state::LxEntry::AiWeb;
    assert!(update::new_session(&mut state, pane));
    assert!(
        !take_reload_effects(&mut state),
        "AI Web /new must not enqueue local ReloadDiskConfig"
    );
    assert!(
        state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::ResetAiWebSession { .. }))
    );
}

#[test]
fn connect_json_reload_updates_state_and_malformed_json_preserves_previous() {
    use crate::config::ai::connect::{ConnectSettings, ConnectedPresetRecord, save_connect};

    let dir = TempConfigDir::new("connect-json");
    let connect_path = dir.paths.connect.as_ref().expect("connect path");
    let mut initial = ConnectSettings::default();
    initial.providers.insert(
        "openai".into(),
        ConnectedPresetRecord {
            id: "openai".into(),
            enabled: true,
            api_key: Some("sk-connect-v1".into()),
            oauth: None,
            base_url: None,
            form_answers: BTreeMap::new(),
            models: None,
        },
    );
    save_connect(connect_path, &initial).expect("write connect.json v1");

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);
    let first = watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(first.models);
    assert_eq!(
        state
            .connect
            .providers
            .get("openai")
            .and_then(|rec| rec.api_key.as_deref()),
        Some("sk-connect-v1")
    );

    // 外部轮换 connect.json 中的 API Key：sync_if_changed 必须增量同步。
    let mut updated = initial.clone();
    updated.providers.get_mut("openai").expect("openai").api_key =
        Some("sk-connect-v2-rotated".into());
    save_connect(connect_path, &updated).expect("write connect.json v2");
    let second = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(second.models);
    assert_eq!(
        state
            .connect
            .providers
            .get("openai")
            .and_then(|rec| rec.api_key.as_deref()),
        Some("sk-connect-v2-rotated")
    );

    // 写入损坏的 connect.json：保留先前有效的 state.connect，不崩溃也不清空。
    fs::write(connect_path, "{ malformed connect").expect("corrupt connect.json");
    let _ = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert_eq!(
        state
            .connect
            .providers
            .get("openai")
            .and_then(|rec| rec.api_key.as_deref()),
        Some("sk-connect-v2-rotated"),
        "malformed connect.json must keep previous in-memory credentials"
    );
}

#[test]
fn openclaw_json_reload_updates_state_and_malformed_json_preserves_previous() {
    use crate::config::openclaw::{OpenClawSettings, save_openclaw_to};

    let dir = TempConfigDir::new("openclaw-json");
    let openclaw_path = dir.paths.openclaw.as_ref().expect("openclaw path");
    let initial = OpenClawSettings {
        enabled: true,
        gateway_url: "ws://127.0.0.1:18789".to_string(),
        auth_token: "tok-v1".to_string(),
        default_agent: "main".to_string(),
        desktop_notifications: true,
        in_app_alerts: true,
        background_connect: true,
        ..OpenClawSettings::default()
    }
    .normalize();
    save_openclaw_to(openclaw_path, &initial).expect("write openclaw.json v1");

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);
    let first = watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(first.openclaw);
    assert_eq!(state.openclaw_config, initial);

    let mut updated = initial.clone();
    updated.desktop_notifications = false;
    updated.gateways[0].gateway_url = "ws://127.0.0.1:19888".to_string();
    updated.gateways[0].auth_token = "tok-v2".to_string();
    updated.gateways[0].default_agent = "lily".to_string();
    let updated = updated.normalize();
    save_openclaw_to(openclaw_path, &updated).expect("write openclaw.json v2");
    let second = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(second.openclaw);
    assert_eq!(state.openclaw_config, updated);

    fs::write(openclaw_path, "{ broken openclaw").expect("corrupt openclaw.json");
    let third = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(!third.openclaw);
    assert_eq!(
        state.openclaw_config, updated,
        "malformed openclaw.json must preserve previous config"
    );
}

#[test]
fn reload_preserves_freshly_issued_device_token_only_for_same_connected_gateway() {
    use crate::config::openclaw::OpenClawGatewayProfile;
    use crate::openclaw::OpenClawConnStatus;

    let mut state = AppState::demo_lx();
    state.openclaw_config.gateways = vec![OpenClawGatewayProfile {
        id: "lan-lab".into(),
        name: "LAN Lab".into(),
        enabled: true,
        gateway_url: "ws://192.168.1.20:18789".into(),
        auth_token: "tok".into(),
        device_token: "fresh-token".into(),
        default_agent: "main".into(),
        allow_empty_token: false,
    }];
    state.openclaw.ensure_gateway("lan-lab").status = OpenClawConnStatus::Connected;

    let mut next = state.openclaw_config.clone();
    next.gateways[0].device_token.clear();
    preserve_inflight_device_tokens(&state, &mut next);
    assert_eq!(next.gateways[0].device_token, "fresh-token");

    // URL 改变：视为新端点，绝不沿用旧令牌。
    let mut moved = state.openclaw_config.clone();
    moved.gateways[0].device_token.clear();
    moved.gateways[0].gateway_url = "ws://192.168.1.21:18789".into();
    preserve_inflight_device_tokens(&state, &mut moved);
    assert!(moved.gateways[0].device_token.is_empty());

    // 主机未连接：异步落盘完成前也不保留，交由磁盘真相决定。
    state.openclaw.ensure_gateway("lan-lab").status =
        OpenClawConnStatus::Disconnected(crate::openclaw::OpenClawDisconnectReason::NetworkError {
            detail: "offline".into(),
        });
    let mut offline = state.openclaw_config.clone();
    offline.gateways[0].device_token.clear();
    preserve_inflight_device_tokens(&state, &mut offline);
    assert!(offline.gateways[0].device_token.is_empty());
}

#[test]
fn reload_all_and_sync_if_changed_reload_todo_types() {
    let dir = TempConfigDir::new("todo-types");
    dir.write_todo(&[("perf", "yellow")]);

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);

    let initial = watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(initial.todo, "reload_all must report the todo domain");
    let types = state.todo.types();
    assert_eq!(types.custom_types.len(), 1);
    assert_eq!(types.custom_types[0].name, "perf");

    // 外部追加自定义类型：增量同步必须刷新。
    dir.write_todo(&[("perf", "yellow"), ("release", "lime")]);
    let report = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(report.todo);
    assert_eq!(state.todo.types().custom_types.len(), 2);
    assert_eq!(state.todo.types().custom_types[1].name, "release");

    // 无改动时不得重复刷新。
    let idle = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(!idle.todo);
}

#[test]
fn malformed_todo_json_keeps_previous_valid_types() {
    let dir = TempConfigDir::new("todo-malformed");
    dir.write_todo(&[("perf", "yellow")]);

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);
    watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert_eq!(state.todo.types().custom_types[0].name, "perf");

    fs::write(
        dir.paths.todo.as_ref().expect("todo path"),
        "{not valid json",
    )
    .expect("corrupt todo.json");
    let report = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(!report.todo, "malformed file must not report a reload");
    assert_eq!(
        state.todo.types().custom_types[0].name,
        "perf",
        "previous valid custom types are preserved"
    );
}

#[test]
fn sync_if_changed_reloads_paste_config_and_triggers_on_paste_or_right_click() {
    use crate::config::paste::{CustomPasteItem, PasteItemColor};
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

    let dir = TempConfigDir::new("paste-config");
    dir.write_settings("info");

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);
    watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert_eq!(state.paste_config.line_threshold, 5);
    assert!(state.paste_config.custom_items.is_empty());

    let updated = Config {
        paste_line_threshold: 8,
        paste_custom_items: vec![
            CustomPasteItem {
                name: "sql".into(),
                color: PasteItemColor::Purple,
            },
            CustomPasteItem {
                name: "diff".into(),
                color: PasteItemColor::Orange,
            },
        ],
        ..Config::default()
    };
    crate::config::save(
        dir.paths.settings.as_ref().expect("settings path"),
        &updated,
    )
    .expect("write updated settings.json");

    let report = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(report.settings);
    assert_eq!(state.paste_config.line_threshold, 8);
    assert_eq!(state.paste_config.custom_names(), vec!["sql", "diff"]);

    assert!(should_sync_before_terminal_event(
        &state,
        &TerminalEvent::Paste("line1\nline2".into())
    ));
    assert!(should_sync_before_terminal_event(
        &state,
        &TerminalEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        })
    ));
    assert!(!should_sync_before_terminal_event(
        &state,
        &TerminalEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        })
    ));
}

#[test]
fn reload_all_and_sync_if_changed_reload_ai_web_prompts_and_keep_previous_on_malformed() {
    let dir = TempConfigDir::new("ai-web-prompts");
    let mut cfg = crate::config::web::AiWebPromptsConfig::default();
    cfg.deepseek.prompt = "DeepSeek v1".into();
    cfg.gemini.enabled = false;
    cfg.gemini.prompt = "Gemini v1".into();
    crate::config::web::save_ai_web_prompts_to(dir.paths.ai_web.as_ref().expect("ai_web"), &cfg)
        .expect("save web.json");

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);

    let initial = watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(initial.ai_web);
    assert_eq!(state.ai_web_prompts, cfg);

    // 外部更新 web.json：增量同步必须刷新。
    let mut updated = cfg.clone();
    updated.grok.prompt = "Grok timeline".into();
    crate::config::web::save_ai_web_prompts_to(
        dir.paths.ai_web.as_ref().expect("ai_web"),
        &updated,
    )
    .expect("save updated web.json");
    let report = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(report.ai_web);
    assert_eq!(state.ai_web_prompts, updated);

    // 损坏 JSON 时保留旧有效配置。
    fs::write(dir.paths.ai_web.as_ref().expect("ai_web"), "{broken json")
        .expect("write broken json");
    let bad = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(!bad.ai_web);
    assert_eq!(state.ai_web_prompts, updated);
}

#[test]
fn reload_all_and_sync_if_changed_reload_remote_config_and_keep_previous_on_malformed() {
    let dir = TempConfigDir::new("remote-hosts");
    let cfg = crate::config::remote::RemoteSettings {
        hosts: vec![crate::config::remote::RemoteHostConfig {
            id: "remote-1".into(),
            name: String::new(),
            os: None,
            ip: "192.168.1.20".into(),
            username: "ubuntu".into(),
            password: "pw1".into(),
            host_key_fingerprint: None,
        }],
    };
    crate::config::remote::save_remote_to(dir.paths.remote.as_ref().expect("remote"), &cfg)
        .expect("save remote.json");

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);

    let initial = watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(initial.remote);
    assert_eq!(state.remote_config, cfg);

    let updated = crate::config::remote::RemoteSettings {
        hosts: vec![crate::config::remote::RemoteHostConfig {
            id: "remote-2".into(),
            name: String::new(),
            os: None,
            ip: "10.0.0.8:2222".into(),
            username: "dev".into(),
            password: "pw2".into(),
            host_key_fingerprint: Some("SHA256:abc".into()),
        }],
    };
    crate::config::remote::save_remote_to(dir.paths.remote.as_ref().expect("remote"), &updated)
        .expect("save updated remote.json");
    let report = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(report.remote);
    assert_eq!(state.remote_config, updated);

    fs::write(dir.paths.remote.as_ref().expect("remote"), "{broken json")
        .expect("write broken json");
    let bad = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(!bad.remote);
    assert_eq!(state.remote_config, updated);
}

#[test]
fn remote_config_reload_syncs_open_workspaces_history_and_new_workspace_dialog() {
    use crate::app::overlay::{NewWorkspaceTab, Overlay};
    use crate::app::state::{Workspace, WorkspaceHistoryEntry, WorkspaceRemote};

    let dir = TempConfigDir::new("remote-workspace-sync");
    let cfg = crate::config::remote::RemoteSettings {
        hosts: vec![crate::config::remote::RemoteHostConfig {
            id: "remote-1".into(),
            name: String::new(),
            os: None,
            ip: "192.168.1.20".into(),
            username: "ubuntu".into(),
            password: "pw1".into(),
            host_key_fingerprint: None,
        }],
    };
    crate::config::remote::save_remote_to(dir.paths.remote.as_ref().expect("remote"), &cfg)
        .expect("save remote.json");

    let TestHarness {
        mut state,
        mut config,
        mut streams,
        persistence,
        mut mcp_statuses,
        sender,
    } = empty_state();
    state.workspaces.push(Workspace::single_remote(
        "ubuntu@192.168.1.20".into(),
        WorkspaceRemote {
            host_id: "remote-1".into(),
            display_target: "ubuntu@192.168.1.20".into(),
            scope_key: PathBuf::from("remote://remote-1"),
            host_available: true,
        },
    ));
    state.workspace_history.entries = vec![WorkspaceHistoryEntry {
        name: "ubuntu@192.168.1.20".into(),
        path: PathBuf::from("remote://remote-1"),
        exists: true,
        name_is_manual: false,
        position: 0,
        trusted: true,
        git: None,
        remote_host_id: Some("remote-1".into()),
    }];
    update::open_new_workspace_dialog(&mut state);
    update::switch_new_workspace_tab(&mut state, NewWorkspaceTab::Remote);

    let mut watcher = DiskConfigWatcher::with_paths(dir.paths.clone(), &[]);
    watcher.reload_all(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );

    // 删除主机：已开工作区与历史条目同时标为不可用，弹窗列表即时清空。
    crate::config::remote::save_remote_to(
        dir.paths.remote.as_ref().expect("remote"),
        &crate::config::remote::RemoteSettings::default(),
    )
    .expect("save empty remote.json");
    let report = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(report.remote);
    assert!(!state.workspaces[1].is_remote_available());
    assert!(!state.workspace_history.entries[0].exists);
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_ref() else {
        panic!("expected NewWorkspace overlay");
    };
    assert!(dialog.remote_rows.is_empty());

    // 恢复主机并更换 IP：自动恢复可用并更新默认展示名。
    let restored = crate::config::remote::RemoteSettings {
        hosts: vec![crate::config::remote::RemoteHostConfig {
            id: "remote-1".into(),
            name: String::new(),
            os: None,
            ip: "10.10.0.5:2222".into(),
            username: "admin".into(),
            password: "pw2".into(),
            host_key_fingerprint: None,
        }],
    };
    crate::config::remote::save_remote_to(dir.paths.remote.as_ref().expect("remote"), &restored)
        .expect("save restored remote.json");
    let report2 = watcher.sync_if_changed(
        &mut state,
        &mut config,
        &mut streams,
        &persistence,
        &mut mcp_statuses,
        &sender,
    );
    assert!(report2.remote);
    assert!(state.workspaces[1].is_remote_available());
    assert_eq!(state.workspaces[1].name, "admin@10.10.0.5:2222");
    assert!(state.workspace_history.entries[0].exists);
    assert_eq!(
        state.workspace_history.entries[0].name,
        "admin@10.10.0.5:2222"
    );
    let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_ref() else {
        panic!("expected NewWorkspace overlay");
    };
    assert_eq!(dialog.remote_rows.len(), 1);
    assert!(dialog.remote_rows[0].opened);
}
