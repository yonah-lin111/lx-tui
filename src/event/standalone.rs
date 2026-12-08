//! 独立单窗口 `lx` 事件循环：全屏对话，无工作区/标签/PTY 管理。
//!
//! 复用工作区的聊天编排与后台泵，只替换几何、渲染与退出语义。

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossterm::event::{
    Event as TerminalEvent, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use crossterm::terminal::SetTitle;
use ratatui::layout::Rect;
use tokio::sync::mpsc;
use tokio_stream::StreamExt;

use super::remote::PaneSession;
use crate::app::state::AppState;
use crate::app::toast::{Toast, ToastKind};
use crate::app::update;
use crate::chat::process::ProcessUiEvent;
use crate::config::Config;
use crate::db::service::Persistence;
use crate::mcp::McpEvent;
use crate::settings::service::{McpStatusView, SettingsEvent, SettingsService};
use crate::tiling::PaneId;
use crate::tui::Tui;
use crate::ui;

use super::{AppEvent, chat, commands, git, handle_app_event, input, inventory, mouse, session};

/// 空输入双击 `Ctrl+C` 的确认窗口。
const QUIT_ARM_WINDOW: Duration = Duration::from_secs(2);
/// 最小帧间隔；与工作区一致。
const FRAME_INTERVAL: Duration = Duration::from_millis(16);
/// 空闲等待：只由输入或后台事件唤醒。
const IDLE_WAIT: Duration = Duration::from_secs(3600);
/// lx loading 转轮帧间隔。
const LOADING_FRAME_INTERVAL: Duration = Duration::from_millis(100);
/// 后台任务面板列表轮询间隔。
const TASK_PAGE_REFRESH_INTERVAL: Duration = Duration::from_millis(500);

/// 同步入口：构造 tokio 运行时并阻塞到独立窗口结束。
pub fn run_standalone(
    tui: &mut Tui,
    state: &mut AppState,
    config: &Config,
    persistence: Persistence,
) -> io::Result<()> {
    run_standalone_with_session(tui, state, config, persistence, None)
}

/// 带初始恢复会话的独立窗口同步入口（`lx chat --session <ID>`）。
pub fn run_standalone_with_session(
    tui: &mut Tui,
    state: &mut AppState,
    config: &Config,
    persistence: Persistence,
    initial_session: Option<&str>,
) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let mut persistence = persistence;
    runtime.block_on(run_loop(
        tui,
        state,
        config,
        &mut persistence,
        initial_session,
    ))
}

async fn run_loop(
    tui: &mut Tui,
    state: &mut AppState,
    config: &Config,
    persistence: &mut Persistence,
    initial_session: Option<&str>,
) -> io::Result<()> {
    state.nested_in_tui = is_nested_lx_pane();
    if let Some(database) = persistence.database() {
        chat::rewind::recover_startup(database);
        chat::btw::recover_startup(database);
    }
    let mut config = config.clone();
    // MCP 状态事件：与工作区共用全局管理器；独立窗口不启动设置页服务。
    let (mcp_sender, mut mcp_receiver) = mpsc::unbounded_channel::<McpEvent>();
    crate::mcp::global_manager().set_events(mcp_sender);
    let mut mcp_statuses: std::collections::BTreeMap<(PathBuf, String), McpStatusView> =
        std::collections::BTreeMap::new();
    let mut mcp_toasted: HashSet<(PathBuf, String, String)> = HashSet::new();
    chat::connect::load_models_snapshot(state).await;
    state.connect_env = crate::config::ai::collect_preset_env_snapshot();
    state
        .effects
        .push(crate::app::effects::Effect::RefreshModelsCatalog {
            pane: None,
            provider_id: None,
        });
    state.subagents_config = crate::config::subagents::load_subagents_or_default();
    state.paste_config = config.paste_config();
    state.sandbox = crate::config::sandbox::load_sandbox_or_default();
    state.openclaw_config = match crate::config::openclaw::load_openclaw() {
        Ok(cfg) => cfg,
        Err(error) => {
            tracing::warn!(%error, "loading openclaw.json failed; using defaults");
            crate::config::openclaw::OpenClawSettings::default()
        }
    };
    state.ai_web_prompts = match crate::config::web::load_ai_web_prompts() {
        Ok(cfg) => cfg,
        Err(error) => {
            tracing::warn!(%error, "loading web.json failed; using defaults");
            crate::config::web::AiWebPromptsConfig::default()
        }
    };
    let (_, _, used_auto_detect) =
        crate::config::openclaw::effective_connection_params(&state.openclaw_config);
    state.openclaw.used_auto_detect = used_auto_detect;

    let (sender, mut receiver) = mpsc::unbounded_channel::<AppEvent>();
    let (settings_sender, mut settings_receiver) = mpsc::unbounded_channel::<SettingsEvent>();
    let mut settings_service: Option<SettingsService> = None;
    let mut commands_reload = false;
    let mut skills_reload = false;
    let mut events = EventStream::new();
    let mut dirty = true;
    let mut last_draw = Instant::now();
    let mut spinner_at: Option<Instant> = None;
    let mut ui_cache = ui::RenderCache::default();
    let mut task_page_refresh_at: Option<Instant> = None;
    let mut chat_streams = chat::ChatStreams::default();
    let daemon_bridge =
        super::daemon::DaemonBridge::start(persistence.database_path(), sender.clone());
    let connect_tasks = chat::connect::ConnectTasks::default();
    let (process_sender, mut process_receiver) = mpsc::unbounded_channel::<ProcessUiEvent>();
    chat_streams.set_process_sender(process_sender);
    chat_streams.set_event_sender(sender.clone());
    let mut openclaw_bridge = chat::openclaw::OpenClawBridge::spawn_with_activation(
        state.openclaw_config.clone(),
        chat::openclaw::active_automation_gateways(state),
        sender.clone(),
    );
    state.openclaw.device_id = openclaw_bridge.device_id();
    chat_streams.set_openclaw_bridge(openclaw_bridge.clone());
    let mut git_refresh_monitor = git::GitRefreshMonitor::default();

    let mut mcp_roots = chat::mcp::project_roots(state);
    let mut disk_config = super::config_reload::DiskConfigWatcher::new(&mcp_roots);
    let mut skill_roots = inventory::skill_roots(state);
    let mut agents_scopes = inventory::agents_md_scopes(state, persistence);
    inventory::refresh_agents_md(state, persistence);
    inventory::refresh_subagent_mentions(state, persistence);
    chat::hybrid::sync_catalog_to_state(state);
    inventory::initialize_mcp(state, persistence, &mcp_roots);
    inventory::spawn_skills_preload(state, persistence, &sender);
    // Git 元数据用于解析仓库根（linked worktree 与主 checkout 共用会话列表）。
    commands::seed_git_requests(state);
    if let Some(session_id) = initial_session {
        restore_standalone_session(persistence, state, session_id);
    }

    let mut last_size: Option<(u16, u16)> = None;
    let mut last_title: Option<String> = None;
    let mut last_rc_zone: Option<Option<Rect>> = None;
    let mut last_session_osc: Option<Option<String>> = None;
    let mut last_cwd_osc: Option<Option<String>> = None;

    let mut loop_result: io::Result<()> = Ok(());
    while !state.should_quit {
        let size = match tui.terminal().size() {
            Ok(size) => size,
            Err(error) => {
                loop_result = Err(error);
                break;
            }
        };
        let screen = Rect::new(0, 0, size.width, size.height);
        if last_size != Some((size.width, size.height)) {
            last_size = Some((size.width, size.height));
            update::resize_standalone_lx(state, screen);
            dirty = true;
        }
        let pane = state.standalone_pane_id();
        let geometry = session::Geometry {
            screen,
            rects: pane.map(|pane| vec![(pane, screen)]).unwrap_or_default(),
            view: ui::standalone::view(screen),
        };
        // 资源根变化（切 cwd、技能/AGENTS.md 变更）时重新预热。
        let roots = chat::mcp::project_roots(state);
        if roots != mcp_roots {
            mcp_roots = roots.clone();
            inventory::initialize_mcp(state, persistence, &mcp_roots);
            disk_config.mark_synced(state);
        }
        let current_skill_roots = inventory::skill_roots(state);
        if current_skill_roots != skill_roots {
            skill_roots = current_skill_roots;
            agents_scopes = inventory::agents_md_scopes(state, persistence);
            inventory::refresh_agents_md(state, persistence);
            inventory::refresh_subagent_mentions(state, persistence);
            inventory::spawn_skills_preload(state, persistence, &sender);
        }
        if settings_service.is_none()
            && state
                .effects
                .iter()
                .any(|effect| matches!(effect, crate::app::effects::Effect::OpenOpenClawSettings))
        {
            match SettingsService::start(settings_sender.clone()).await {
                Ok(service) => {
                    service.set_projects(chat::mcp::project_views(state, persistence));
                    service.set_openclaw_status(Some(chat::openclaw::build_runtime_summary(state)));
                    chat_streams.set_settings_url(service.settings_url());
                    settings_service = Some(service);
                }
                Err(error) => {
                    tracing::warn!(%error, "settings web service failed to start in standalone mode");
                }
            }
        }
        let mut agents_reload = false;
        if settings_service.is_some()
            && inventory::drain_settings_events(
                &mut settings_receiver,
                state,
                persistence,
                &mut config,
                &mut commands_reload,
                &mut skills_reload,
                &mut agents_reload,
                &mut mcp_statuses,
                Some(&openclaw_bridge),
            )
        {
            disk_config.mark_synced(state);
            dirty = true;
        }
        if agents_reload {
            chat::hybrid::refresh_external_catalog(state, &mut chat_streams, &sender);
        }
        if inventory::drain_mcp_events(
            &mut mcp_receiver,
            state,
            settings_service.as_ref(),
            &mut mcp_statuses,
            &mut mcp_toasted,
        ) {
            dirty = true;
        }
        dirty |= chat::apply_rewind_effects(state, &sender, persistence);
        dirty |= chat::apply_compact_effects_with_hooks(
            state,
            Some(&mut chat_streams),
            &sender,
            persistence,
        );
        dirty |= super::config_reload::pump_disk_config(
            &mut disk_config,
            state,
            &mut config,
            &mut chat_streams,
            persistence,
            &mut mcp_statuses,
            &sender,
        );
        dirty |= daemon_bridge.pump_effects(state, persistence, &sender);
        dirty |= chat::guard_begin_turns(state, &mut chat_streams, persistence);
        dirty |= chat::connect::apply_effects(state, &connect_tasks, &sender);
        dirty |= inventory::apply_mcp_effects(state, persistence, &mut mcp_statuses);
        dirty |= chat::hooks::apply_hook_effects(state, &mut chat_streams, &mut disk_config);
        dirty |= chat::hooks::sync_missing_hooks_catalog(state, &mut chat_streams);
        dirty |= update::maybe_open_hook_review_for_focused_pane(state);
        let saved_model_choice = super::config_reload::has_save_model_choice(state);
        dirty |= persistence.pump(state);
        if saved_model_choice {
            disk_config.mark_synced(state);
        }
        let current_agents_scopes = inventory::agents_md_scopes(state, persistence);
        if current_agents_scopes != agents_scopes {
            agents_scopes = current_agents_scopes;
            inventory::refresh_agents_md(state, persistence);
            inventory::refresh_subagent_mentions(state, persistence);
            let roots = chat::mcp::project_roots(state);
            inventory::prune_mcp_statuses(persistence, &roots, &mut mcp_statuses);
            inventory::refresh_mcp(state, persistence, &roots, &mcp_statuses);
            dirty = true;
        }
        dirty |= update::clear_expired_arms(state);
        if update::discard_stale_resume_edit(state) {
            dirty = true;
        }
        openclaw_bridge.sync_activation(
            &state.openclaw_config,
            &chat::openclaw::active_automation_gateways(state),
        );
        let saved_ai_web_prompt = super::config_reload::has_save_ai_web_prompt_enabled(state);
        dirty |= chat::pump_chat_streams(state, &mut chat_streams, &sender, persistence);
        if saved_ai_web_prompt {
            disk_config.mark_synced(state);
        }
        dirty |= super::cleanup::apply_standalone_cleanup_effects(
            state,
            &mut chat_streams,
            persistence,
            &mut ui_cache,
        );
        dirty |= chat::apply_title_effects(state, &sender);
        dirty |= chat::apply_recap_effects(state, &sender);
        dirty |= chat::apply_usage_effects(state, persistence);
        dirty |= chat::prune_pending_guards(state, &mut chat_streams);
        dirty |= chat::pump_user_shells(state, &mut chat_streams, &sender, persistence);
        dirty |= chat::apply_process_effects(state, &mut chat_streams);
        dirty |= chat::apply_subagent_effects(state, &mut chat_streams, persistence);
        dirty |= chat::sync_background_task_counts(state, &chat_streams);
        if task_page_refresh_at.is_none_or(|at| Instant::now() >= at) {
            chat::refresh_open_task_pages(state);
            task_page_refresh_at = Some(Instant::now() + TASK_PAGE_REFRESH_INTERVAL);
        }
        if chat::tick_task_pages(state) {
            dirty = true;
        }
        if update::sync_all_lx_mention_roots(state) {
            dirty = true;
        }
        if state.sync_lx_inventory() {
            dirty = true;
        }
        super::commands::pump_lx_mention_scan(state, &sender);
        let now = Instant::now();
        update::retry_git_queries(state, now);
        git_refresh_monitor.pump_requests(state, &sender, now);
        if state
            .lx_quit_armed_at
            .is_some_and(|at| now.duration_since(at) > QUIT_ARM_WINDOW)
        {
            state.lx_quit_armed_at = None;
        }
        if update::tick(state, now) {
            dirty = true;
        }
        if chat::hybrid::reap_idle_external_agents(state, &mut chat_streams, persistence, now) {
            dirty = true;
        }
        if mouse::autoscroll::tick(state, &geometry, &mut ui_cache, now) {
            dirty = true;
        }
        let streaming = state.has_streaming_lx();
        if streaming {
            let at = spinner_at.get_or_insert_with(|| Instant::now() + LOADING_FRAME_INTERVAL);
            if Instant::now() >= *at {
                spinner_at = Some(*at + LOADING_FRAME_INTERVAL);
                if update::advance_lx_loading(state) {
                    dirty = true;
                }
            }
        } else {
            spinner_at = None;
        }
        sync_title(&mut last_title, state);
        sync_session_osc(&mut last_session_osc, state);
        sync_cwd_osc(&mut last_cwd_osc, state);
        chat_streams.set_visible_panes(&geometry.rects);

        if dirty && last_draw.elapsed() >= FRAME_INTERVAL {
            ui_cache.prepare_frame();
            update::flush_subagent_cards(state);
            update::flush_external_cards(state);
            update::resolve_lx_rewind_center(state, &geometry.rects, &mut ui_cache);
            update::resolve_lx_history(state, &geometry.rects, &mut ui_cache);
            update::resolve_task_output_visible(state, &geometry.rects);
            update::resolve_task_agents_visible(state, &geometry.rects, &mut ui_cache);
            update::resolve_task_external_visible(state, &geometry.rects, &mut ui_cache);
            update::resolve_task_btw_visible(state, &geometry.rects, &mut ui_cache);
            update::resolve_ask_list_window(state, &geometry.rects);
            sync_right_click_zone(&mut last_rc_zone, state, screen);
            ui_cache.begin_frame();
            let drawn = tui.draw(|frame| {
                ui::render_cached(frame, state, &config, &mut ui_cache);
            });
            ui_cache.finish_frame();
            if let Err(error) = drawn {
                loop_result = Err(error);
                break;
            }
            dirty = false;
            last_draw = Instant::now();
            if chat::flush_pending_tool_begins(state, &mut chat_streams, persistence) {
                dirty = true;
            }
        }

        let mut wait = if dirty || !state.effects.is_empty() {
            FRAME_INTERVAL.saturating_sub(last_draw.elapsed())
        } else {
            IDLE_WAIT
        };
        if let Some(deadline) = update::next_deadline(state) {
            wait = wait.min(deadline.saturating_duration_since(Instant::now()));
        }
        if let Some(at) = spinner_at {
            wait = wait.min(at.saturating_duration_since(Instant::now()));
        }
        if let Some(at) = chat::hybrid::next_idle_reap_deadline(&chat_streams) {
            wait = wait.min(at.saturating_duration_since(Instant::now()));
        }

        tokio::select! {
            event = events.next() => match event {
                Some(Ok(event)) => {
                    if super::config_reload::should_sync_before_terminal_event(state, &event) {
                        dirty |= disk_config
                            .sync_if_changed(
                                state,
                                &mut config,
                                &mut chat_streams,
                                persistence,
                                &mut mcp_statuses,
                                &sender,
                            )
                            .any();
                    }
                    handle_terminal_event(
                        event,
                        state,
                        &geometry,
                        &config,
                        &mut ui_cache,
                        &mut dirty,
                    );
                    openclaw_bridge.sync_activation(
                        &state.openclaw_config,
                        &chat::openclaw::active_automation_gateways(state),
                    );
                    super::commands::pump_lx_mention_scan(state, &sender);
                }
                Some(Err(error)) => {
                    loop_result = Err(error);
                    break;
                }
                None => break,
            },
            process_event = process_receiver.recv() => {
                if let Some(event) = process_event {
                    // 本地 shell 终态可能立刻触发 drain_queue 发起下一轮，先做微秒级增量同步。
                    let _ = disk_config.sync_if_changed(
                        state,
                        &mut config,
                        &mut chat_streams,
                        persistence,
                        &mut mcp_statuses,
                        &sender,
                    );
                    chat::handle_process_event(state, &mut chat_streams, persistence, event);
                    dirty = true;
                    while let Ok(event) = process_receiver.try_recv() {
                        chat::handle_process_event(state, &mut chat_streams, persistence, event);
                    }
                }
            }
            message = receiver.recv() => {
                if let Some(first) = message {
                    let mut sessions: HashMap<PaneId, PaneSession> = HashMap::new();
                    let mut wrote_connect = false;
                    let mut sync_openclaw_status = false;
                    let mut wrote_openclaw = false;
                    let mut pending = Some(first);
                    while let Some(message) = pending.take().or_else(|| receiver.try_recv().ok()) {
                        wrote_connect |= super::config_reload::is_connect_disk_write(&message);
                        sync_openclaw_status |= matches!(
                            &message,
                            AppEvent::OpenClaw(crate::openclaw::GatewayOpenClawEvent {
                                event: crate::openclaw::OpenClawEvent::ConnectionChanged { .. }
                                    | crate::openclaw::OpenClawEvent::CatalogLoaded { .. },
                                ..
                            })
                        );
                        wrote_openclaw |= matches!(
                            &message,
                            AppEvent::OpenClawAutoDetected {
                                detection: Some(_),
                                ..
                            }
                        );
                        if let AppEvent::GitRefreshed {
                            ref query_key,
                            ref result,
                            ..
                        } = message
                        {
                            git_refresh_monitor.finish_refresh(query_key, result);
                        }
                        handle_app_event(
                            message,
                            state,
                            &mut sessions,
                            &mut chat_streams,
                            persistence,
                        );
                    }
                    if wrote_connect || wrote_openclaw {
                        disk_config.mark_synced(state);
                    }
                    openclaw_bridge.sync_activation(
                        &state.openclaw_config,
                        &chat::openclaw::active_automation_gateways(state),
                    );
                    if sync_openclaw_status
                        && let Some(service) = settings_service.as_ref()
                    {
                        service.set_openclaw_status(Some(chat::openclaw::build_runtime_summary(
                            state,
                        )));
                    }
                    dirty = true;
                }
            }
            () = tokio::time::sleep(wait) => {}
        }
    }

    reset_title();
    reset_right_click_zone();
    reset_cwd_osc(state.nested_in_tui);
    super::cleanup::shutdown_for_exit(
        state,
        None,
        &mut chat_streams,
        persistence,
        settings_service.as_ref(),
        Some(&mut openclaw_bridge),
    )
    .await;
    loop_result
}

fn handle_terminal_event(
    event: TerminalEvent,
    state: &mut AppState,
    geometry: &session::Geometry,
    config: &Config,
    cache: &mut ui::RenderCache,
    dirty: &mut bool,
) {
    match event {
        TerminalEvent::Key(key) => {
            if handle_quit_key(key, state) {
                *dirty = true;
                return;
            }
            if key.kind != KeyEventKind::Release {
                state.lx_quit_armed_at = None;
            }
            let mut sessions = HashMap::new();
            input::handle_key_event(key, state, &mut sessions, geometry, cache, dirty);
        }
        TerminalEvent::Paste(text) => {
            let mut sessions = HashMap::new();
            input::handle_paste_event(text, state, &mut sessions, dirty);
        }
        TerminalEvent::Mouse(mouse_event) => {
            let mut sessions = HashMap::new();
            mouse::handle_mouse_event(
                mouse_event,
                state,
                &mut sessions,
                geometry,
                config,
                cache,
                dirty,
            );
        }
        TerminalEvent::FocusLost => {
            state.app_focused = false;
            update::on_terminal_focus_lost(state, Instant::now());
        }
        TerminalEvent::FocusGained => {
            state.app_focused = true;
            *dirty |= update::on_terminal_focus_gained(state);
        }
        TerminalEvent::Resize(..) => *dirty = true,
    }
}

/// 独立窗口的退出键：`Ctrl+Q` 直接退出；空输入空闲时 `Ctrl+D` / 双击 `Ctrl+C` 退出。
///
/// 返回 true 表示按键已被退出逻辑消费，不再进入编辑器/面板路由。
fn handle_quit_key(key: KeyEvent, state: &mut AppState) -> bool {
    if matches!(key.kind, KeyEventKind::Release | KeyEventKind::Repeat)
        || !key.modifiers.contains(KeyModifiers::CONTROL)
    {
        return false;
    }
    if key
        .modifiers
        .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT | KeyModifiers::SUPER)
    {
        return false;
    }
    match key.code {
        KeyCode::Char('q' | 'Q') => {
            state.should_quit = true;
            true
        }
        KeyCode::Char('d' | 'D') if can_idle_quit(state) => {
            state.should_quit = true;
            true
        }
        KeyCode::Char('c' | 'C') if can_idle_quit(state) => {
            let now = Instant::now();
            if state
                .lx_quit_armed_at
                .is_some_and(|at| now.duration_since(at) <= QUIT_ARM_WINDOW)
            {
                state.should_quit = true;
                return true;
            }
            state.lx_quit_armed_at = Some(now);
            if let Some(pane) = state.standalone_pane_id() {
                update::show_lx_toast(
                    state,
                    pane,
                    Toast::new(
                        ToastKind::Default,
                        crate::ui::text::LX_EXIT_CTRL_C_HINT,
                        None,
                        now,
                    ),
                );
            }
            true
        }
        _ => false,
    }
}

/// 空闲可退出：无浮层、无面板、无选区、输入为空且没有在途任务。
fn can_idle_quit(state: &AppState) -> bool {
    if state.overlay.is_some() || update::has_visible_selection(state) {
        return false;
    }
    let Some(pane) = state
        .standalone_pane_id()
        .and_then(|id| state.pane_anywhere(id))
    else {
        return false;
    };
    pane.lx.input.is_empty()
        && pane.lx.slash.is_none()
        && pane.lx.panel.is_none()
        && pane.lx.paste_panel().is_none()
        && pane.lx.text_paste_panel().is_none()
        && pane.lx.refer.is_none()
        && pane.lx.ask.is_none()
        && pane.lx.task.is_none()
        && pane.lx.rewind.selected.is_none()
        && pane.lx.approvals.is_empty()
        && !state.has_streaming_lx()
}

/// 同步 OSC 0 终端标题：`<模式>` 或 `<模式> · <会话标题>`；控制字符一律剔除。
fn sync_title(last: &mut Option<String>, state: &AppState) {
    let desired = desired_title(state);
    if last.as_deref() == Some(desired.as_str()) {
        return;
    }
    let mut stdout = std::io::stdout();
    let _ = crossterm::execute!(stdout, SetTitle(desired.clone()));
    *last = Some(desired);
}

/// 独立窗口应同步给外层终端的 OSC 0 标题（供外层识别当前 lx 模式与会话标题）。
fn desired_title(state: &AppState) -> String {
    state
        .standalone_pane_id()
        .and_then(|id| state.pane_anywhere(id))
        .map(|pane| {
            let mode = if pane.lx.entry == crate::app::state::LxEntry::Automation {
                let gw_raw = pane.lx.openclaw.selected_gateway.trim();
                let gateway_id = if gw_raw.is_empty() {
                    state.openclaw.default_gateway_id(&state.openclaw_config)
                } else {
                    gw_raw.to_string()
                };
                let selected = pane.lx.openclaw.selected_agent.trim();
                let agent = if !selected.is_empty() {
                    selected.to_string()
                } else {
                    state
                        .openclaw
                        .default_agent_id_for(&gateway_id, &state.openclaw_config)
                };
                if state
                    .openclaw
                    .is_multi_host(&state.openclaw_config, &gateway_id)
                {
                    let host = state
                        .openclaw
                        .gateway_name_for(&gateway_id, &state.openclaw_config);
                    format!(
                        "{}:{}/{}",
                        ui::text::LX_AGENT_AUTOMATION,
                        sanitize_title(&host),
                        sanitize_title(&agent)
                    )
                } else {
                    format!(
                        "{}:{}",
                        ui::text::LX_AGENT_AUTOMATION,
                        sanitize_title(&agent)
                    )
                }
            } else {
                ui::text::lx_agent_label(pane.lx.entry, pane.lx.ai_web_site).to_string()
            };
            match pane
                .lx
                .chat
                .session_title
                .as_deref()
                .map(str::trim)
                .filter(|title| !title.is_empty())
            {
                Some(title) => format!("{mode} · {}", sanitize_title(title)),
                None => mode,
            }
        })
        .unwrap_or_else(|| ui::text::LX_AGENT_NATIVE.to_string())
}

/// 恢复终端默认标题（空标题）。
fn reset_title() {
    let mut stdout = std::io::stdout();
    let _ = crossterm::execute!(stdout, SetTitle(String::new()));
}

/// 计算嵌套 `lx` 需要外层转发右键的窗格相对区域：浮层打开时覆盖整屏，
/// 否则仅在存在折叠芯片或可折叠文本选区时覆盖输入框内容区。
pub(crate) fn desired_right_click_zone(state: &AppState, screen: Rect) -> Option<Rect> {
    if state.overlay.is_some() {
        return (!screen.is_empty()).then_some(screen);
    }
    let pane = state
        .standalone_pane_id()
        .and_then(|id| state.pane_anywhere(id))?;
    let geom = ui::main_content::lx::input_geom(screen, &pane.lx)?;
    let editor = pane.lx.active_editor();
    let wants_right_click = editor.projection().has_tokens()
        || (editor.preview_selection().is_none()
            && editor
                .text_selection_range()
                .is_some_and(|(start, end)| editor.can_wrap_range(start..end)));
    if wants_right_click {
        let rect = geom.rect();
        (!rect.is_empty()).then_some(rect)
    } else {
        None
    }
}

/// 当前进程是否运行在 `lx-tui` 终端窗格嵌套内（`LX_TUI_PANE` 非空且不为 `"0"`）。
fn is_nested_lx_pane() -> bool {
    std::env::var(crate::pty::LX_TUI_PANE_ENV)
        .ok()
        .is_some_and(|v| !v.is_empty() && v != "0")
}

/// 同步 `OSC 777;lx-rc;...` 给外层 `lx-tui` 终端窗格（仅在 `LX_TUI_PANE` 嵌套下发送）。
fn sync_right_click_zone(last: &mut Option<Option<Rect>>, state: &AppState, screen: Rect) {
    if !is_nested_lx_pane() {
        return;
    }
    let desired = desired_right_click_zone(state, screen);
    if *last == Some(desired) {
        return;
    }
    let seq = match desired {
        Some(rect) => format!(
            "\x1b]777;lx-rc;{},{},{},{}\x07",
            rect.x, rect.y, rect.width, rect.height
        ),
        None => "\x1b]777;lx-rc;none\x07".to_string(),
    };
    use std::io::Write;
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(seq.as_bytes());
    let _ = stdout.flush();
    *last = Some(desired);
}

/// 退出嵌套 `lx` 时清除外层终端窗格的右键透传区。
fn reset_right_click_zone() {
    if !is_nested_lx_pane() {
        return;
    }
    use std::io::Write;
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(b"\x1b]777;lx-rc;none\x07");
    let _ = stdout.flush();
}

/// 启动时按 `--session <ID>` 恢复指定 `lx` 对话；找不到或库不可用时保留欢迎页并在窗格内提示。
///
/// 先同步填充 git 仓库元数据，确保随后第 1 帧消费的 `ListSubagents` / `LoadExternalAgents`
/// 与 `set_project_root` 均拿到主仓库根（即使位于仓库外路径的 linked worktree）。
fn restore_standalone_session(persistence: &Persistence, state: &mut AppState, session_id: &str) {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        return;
    }
    let Some(pane) = state.standalone_pane_id() else {
        return;
    };
    let cwd = state
        .workspace_cwd_for_pane(pane)
        .or_else(|| std::env::current_dir().ok());
    let loaded = cwd.is_some_and(|dir| {
        let git_refresh = super::git::resolve_workspace_git(&dir);
        update::apply_git_refresh(state, &dir, &dir, git_refresh);
        let workspace = state
            .chat_session_key_for_pane(pane)
            .unwrap_or_else(|| dir.clone());
        persistence.resume_chat_session_into_pane(state, pane, &workspace, trimmed)
    });
    if !loaded {
        update::show_lx_toast(
            state,
            pane,
            crate::app::toast::Toast::new(
                crate::app::toast::ToastKind::Warning,
                crate::ui::text::TOAST_LX_SESSION_NOT_FOUND,
                Some(pane),
                Instant::now(),
            ),
        );
    }
}

/// 计算需要发送的 `OSC 777;lx-session` 序列（纯函数便于单测）。
///
/// 规则：仅在会话真正变成 `Some(id)` 或从 `Some(_)` 切回 `None`（`/new`）时发射；
/// 初始无会话时不发射 `none`，避免覆盖外层窗格尚未切换的绑定。
fn next_session_osc_sequence(
    last: &mut Option<Option<String>>,
    current: Option<&str>,
) -> Option<String> {
    let normalized = current
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .map(str::to_string);
    if let Some(prev) = last.as_ref()
        && *prev == normalized
    {
        return None;
    }
    let seq = match normalized.as_deref() {
        Some(id) => Some(format!("\x1b]777;lx-session;{id}\x07")),
        None if last.as_ref().is_some_and(Option::is_some) => {
            Some("\x1b]777;lx-session;none\x07".to_string())
        }
        None => None,
    };
    *last = Some(normalized);
    seq
}

/// 同步当前 `lx` 会话 ID 给外层 `lx-tui` 窗格；仅同步本地聊天模式（Native / Hybrid），
/// 切入 AiWeb / Automation 时视为无本地会话（若此前上报过则发送 `none` 解绑）；退出时不清除。
fn sync_session_osc(last: &mut Option<Option<String>>, state: &AppState) {
    if !is_nested_lx_pane() {
        return;
    }
    let current = standalone_local_session_id(state);
    let Some(seq) = next_session_osc_sequence(last, current) else {
        return;
    };
    use std::io::Write;
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(seq.as_bytes());
    let _ = stdout.flush();
}

/// 仅提取本地聊天模式（Native / Hybrid）下的当前会话 ID，屏蔽 `ai-web-*` / `openclaw:*`。
fn standalone_local_session_id(state: &AppState) -> Option<&str> {
    state
        .standalone_pane_id()
        .and_then(|pane| state.pane_anywhere(pane))
        .filter(|pane| pane.lx.entry.uses_local_chat())
        .and_then(|pane| pane.lx.chat.session_id.as_deref())
}

/// 计算需要发送的 `OSC 777;lx-cwd` 序列（纯函数便于单测）。
///
/// 规则：仅在有效工作路径变化或从 `Some(_)` 切回 `None`（切入 AiWeb/Automation）时发射；
/// 初始无路径时不发射冗余 `none`。
fn next_cwd_osc_sequence(
    last: &mut Option<Option<String>>,
    current: Option<&Path>,
) -> Option<String> {
    let normalized = current
        .map(|p| p.to_string_lossy().trim().to_string())
        .filter(|s| {
            !s.is_empty() && s != "none" && s.len() <= 4096 && !s.chars().any(char::is_control)
        });
    if let Some(prev) = last.as_ref()
        && *prev == normalized
    {
        return None;
    }
    let seq = match normalized.as_deref() {
        Some(path) => Some(format!("\x1b]777;lx-cwd;{path}\x07")),
        None if last.as_ref().is_some_and(Option::is_some) => {
            Some("\x1b]777;lx-cwd;none\x07".to_string())
        }
        None => None,
    };
    *last = Some(normalized);
    seq
}

/// 同步当前 `lx` 生效工作目录给外层 `lx-tui` 窗格（仅在 `nested_in_tui` 下发送）。
fn sync_cwd_osc(last: &mut Option<Option<String>>, state: &AppState) {
    if !state.nested_in_tui {
        return;
    }
    let current = standalone_local_cwd(state);
    let Some(seq) = next_cwd_osc_sequence(last, current.as_deref()) else {
        return;
    };
    use std::io::Write;
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(seq.as_bytes());
    let _ = stdout.flush();
}

/// 退出嵌套 `lx` 时清除外层终端窗格上报的 `lx_cwd`。
fn reset_cwd_osc(nested_in_tui: bool) {
    if !nested_in_tui {
        return;
    }
    use std::io::Write;
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(b"\x1b]777;lx-cwd;none\x07");
    let _ = stdout.flush();
}

/// 仅提取本地聊天模式（Native / Hybrid）下的当前生效目录；
/// 优先 `active_cwd` 覆盖，其次所属工作区路径与窗格路径，AiWeb / Automation 返回 None。
fn standalone_local_cwd(state: &AppState) -> Option<PathBuf> {
    let pane_id = state.standalone_pane_id()?;
    let pane = state.pane_anywhere(pane_id)?;
    if !pane.lx.entry.uses_local_chat() {
        return None;
    }
    pane.lx
        .cwd_switch
        .active_cwd
        .clone()
        .or_else(|| state.workspace_cwd_for_pane(pane_id))
        .or_else(|| pane.cwd.clone())
}

/// 剔除 ASCII 控制字符，防止会话标题注入终端控制序列。
fn sanitize_title(title: &str) -> String {
    title.chars().filter(|ch| !ch.is_control()).collect()
}

#[cfg(test)]
mod tests;
