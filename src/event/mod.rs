//! 唯一事件循环：tokio select 收敛键盘、PTY 输出与渲染调度。

pub(crate) mod agent_session;
pub(crate) mod agent_worktree;
pub(crate) mod chat;
pub(crate) mod cleanup;
pub(crate) mod commands;
pub(crate) mod config_reload;
mod dispatch;
mod git;
pub(crate) mod input;
mod inventory;
mod layout;
pub(crate) mod mouse;
pub(crate) mod overlay;
mod paste;
pub(crate) mod session;
mod standalone;
mod trust;

pub use chat::web::report::{WebReportHandoff, consume_web_report_handoff};
pub(crate) use dispatch::handle_app_event;
pub use standalone::{run_standalone, run_standalone_with_session};
pub use trust::startup_trust;

#[cfg(test)]
pub(crate) use overlay::handle_overlay_click;
#[cfg(test)]
pub(crate) use session::poll_active_agents;

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{Event as TerminalEvent, EventStream};
use ratatui::layout::Rect;
use tokio::sync::mpsc;
use tokio_stream::StreamExt;

use crate::app::markdown::MentionEntry;
use crate::app::state::AppState;
use crate::app::update;
use crate::chat::process::ProcessUiEvent;
use crate::config::Config;
use crate::db::service::Persistence;
use crate::mcp::McpEvent;
use crate::pty::PtySession;
use crate::settings::service::{McpStatusView, SettingsEvent, SettingsService};
use crate::tiling::PaneId;
use crate::tui::Tui;
use crate::ui;

/// 应用级事件：后台任务（PTY 读线程、提及扫描与 git 查询）经此汇入主循环。
#[derive(Debug)]
pub enum AppEvent {
    PaneOutput(PaneId, u64, Vec<u8>),
    PaneExit(PaneId, u64),
    MentionScanned {
        /// 发起扫描的 prompt 编辑器标识；结果按此路由到显示中或挂起的草稿。
        prompt: PaneId,
        generation: u64,
        entries: Vec<MentionEntry>,
    },
    /// lx 输入框 `@` 面板的目录扫描结果；按窗格、编辑器归属、代号与根路由。
    LxMentionScanned {
        pane: PaneId,
        owner: update::MentionScanOwner,
        generation: u64,
        root: PathBuf,
        entries: Vec<MentionEntry>,
    },
    /// 首页 skill 计数：后台预扫描完成。
    SkillsLoaded {
        root: Option<PathBuf>,
        total: usize,
        errors: usize,
        entries: Vec<crate::skills::SkillEntry>,
    },
    /// 工作区 git 元数据查询结果。
    GitRefreshed {
        cwd: PathBuf,
        result: crate::app::update::GitRefresh,
    },
    /// 信任检查的仓库根解析结果；主循环以其重新入队信任检查。
    TrustRootResolved {
        path: PathBuf,
        root: PathBuf,
        trigger: crate::app::trust::TrustTrigger,
    },
    /// prompt 模板块绑定用的 worktree 候选查询结果。
    PromptWorktreeListed {
        repo_root: PathBuf,
        candidates: Vec<crate::app::markdown::WorktreeCandidate>,
        failed: bool,
    },
    /// 引用文件夹内容扫描结果。
    ReferencedScanned {
        id: u64,
        outcome: Result<crate::app::referenced::ReferencedScanOutcome, ()>,
    },
    /// 引用文件夹新增路径后台校验结果：规范化绝对路径或失败原因（含重复）。
    ReferencedValidated {
        id: u64,
        outcome: Result<PathBuf, crate::app::referenced::PathValidation>,
    },
    /// lx 聊天网络流事件（delta / finished）；按 request key 过滤。
    ChatNet(chat::ChatNetEvent),
    /// 旁路问答（`/btw`）的加载、提交与回答状态回投。
    Btw(chat::btw::BtwEvent),
    /// lx agent loop 的工具调用握手（pending/running/结果落库 ack）。
    /// 事件层在 DB 与状态都就绪后才回执，因此 loop 拿到 ticket 才执行文件 IO。
    AgentHost(chat::AgentHostEvent),
    /// 子 agent 轮次终态（需要 DB，回投事件循环结算）。
    SubagentFinished {
        key: crate::app::state::RequestKey,
        reason: crate::chat::events::StopReason,
        /// 多步累计 Token 预算耗尽（子轮专用）；与普通取消区分。
        budget_exceeded: bool,
        usage: crate::db::chat::Usage,
        billing: crate::db::chat::Usage,
        /// 整轮累计吞吐（tok/s 口径）。
        throughput: crate::chat::agent_loop::TurnThroughput,
    },
    /// 子 agent 运行时自动压缩完成：把摘要作为 compact 检查点写入 DB 并挂到子 agent 面板。
    SubagentAutoCompact {
        key: crate::app::state::RequestKey,
        notice: crate::chat::compact::AutoCompactNotice,
        reply: Option<tokio::sync::oneshot::Sender<Result<(), crate::chat::agent_loop::HostError>>>,
    },
    /// 子 agent `wait_agent` 到期：事件层读库结算并回执。
    SubagentWaitReady {
        key: crate::app::state::RequestKey,
        targets: Vec<String>,
        timed_out: bool,
        all: bool,
        mode: crate::chat::agent::WaitMode,
        timeout_ms: u64,
        auto_continue: bool,
        reply: tokio::sync::oneshot::Sender<
            Result<crate::chat::agent::SubagentOutcome, crate::chat::agent_loop::HostError>,
        >,
    },
    /// 会话运行实例被回收后其进程的终态快照；停止在后台执行，终态必须回投落库。
    ProcessesReaped {
        workspace: PathBuf,
        epoch: String,
        snapshots: Vec<crate::chat::process::ProcessSnapshot>,
    },
    /// `/compact` 的后台执行结果（摘要请求 + 检查点事务）。
    CompactFinished {
        pane: PaneId,
        session_id: String,
        /// 会话 DB 工作区键（回执重载只认它）。
        workspace: PathBuf,
        /// 发起时的 operation id：迟到回执不得覆盖更新的一次执行。
        operation_id: String,
        outcome: chat::compact::CompactOutcome,
    },
    /// compact 撤销的后台执行结果（只切检查点状态与指针）。
    CompactReverted {
        pane: PaneId,
        session_id: String,
        /// 发起时冻结的会话 DB 工作区键；回执不得按当前窗格重新解析。
        workspace: PathBuf,
        /// 发起时的 operation id：迟到回执不得覆盖更新的一次执行。
        operation_id: String,
        outcome: Result<(), String>,
    },
    /// 最新轮次撤销的后台执行结果（文件恢复 + 最终事务）。
    RewindFinished {
        pane: PaneId,
        session_id: String,
        /// 发起时冻结的会话 DB 工作区键（回执重载只认它）。
        workspace: std::path::PathBuf,
        /// 发起时的 operation id：迟到回执不得覆盖更新的一次执行。
        operation_id: String,
        outcome: chat::RewindOutcome,
    },
    /// 本地命令 spawn 成功：登记进程 ID，按修订号决定是否清空草稿。
    UserShellSpawned {
        pane: PaneId,
        generation: u64,
        message_id: String,
        process_id: u64,
    },
    /// 本地命令 spawn 失败：记录失败原因，保留草稿可重试。
    UserShellSpawnFailed {
        pane: PaneId,
        generation: u64,
        message_id: String,
        code: String,
    },
    /// `lx` 会话自动标题或 Prompt 模板块 `/title` 后台生成完成。
    TitleGenerated(chat::TitleGeneratedEvent),
    /// 会话回顾（recap）后台生成完成。
    RecapGenerated(chat::recap::RecapGeneratedEvent),
    /// `/connect` 快捷连接的后台结果（凭证保存、OAuth 回调）。
    Connect(chat::connect::ConnectEvent),
    /// AI Web 后台会话事件（会话绑定、历史列表、历史加载与错误提示）。
    AiWeb(chat::web::AiWebEvent),
    /// OpenClaw Gateway 后台客户端事件（携带来源主机 ID）。
    OpenClaw(crate::openclaw::GatewayOpenClawEvent),
    /// OpenClaw 本机配置探测结果回投。
    OpenClawAutoDetected {
        pane: PaneId,
        detection: Option<crate::config::openclaw::LocalOpenClawDetection>,
    },
    /// OpenClaw 后台异步操作产生的窗格内反馈 Toast（如超限附件路径降级）。
    OpenClawToast {
        pane: PaneId,
        kind: crate::app::toast::ToastKind,
        message: String,
    },
    /// 远程 OpenClaw 附件打包失败拦截：不发送消息、回滚乐观轮次、恢复草稿并弹窗格错误 Toast。
    OpenClawRemoteAttachmentRejected {
        pane: PaneId,
        draft: String,
        reason: String,
    },
    /// 远程 OpenClaw 附件自动压缩或文件夹打包完成后的窗格内提示 Toast。
    OpenClawRemoteAttachmentNote {
        pane: PaneId,
        message: String,
    },
    /// Hybrid 外部 ACP Agent 异步事件（流式更新、等待就绪、轮次完成、启动/恢复就绪）。
    HybridAcp(chat::hybrid::HybridAcpEvent),
    /// 侧栏 Agents `Bind session` 弹窗历史会话异步列表回投。
    AgentSessionsListed {
        request_id: u64,
        pane: PaneId,
        kind: crate::detect::AgentKind,
        sessions: Vec<crate::agent_session::AgentSessionSummary>,
    },
    /// 运行中 Agent 切会话后台追踪结果回投。
    AgentSessionSynced {
        generation: u64,
        updates: Vec<crate::agent_session::matcher::SessionBindingUpdate>,
        last_seen_ts: HashMap<(String, crate::detect::AgentKind), i64>,
    },
    /// 后台从 CLI 会话元数据补采的 Agent 工作目录回投。
    AgentWorktreeCwdsSynced {
        generation: u64,
        updates: Vec<agent_worktree::SessionCwdUpdate>,
    },
    /// 运行时 Hook 开始执行（驱动 `chat_bar` 与 300ms 呼吸态防闪烁）。
    HookStarted {
        pane: PaneId,
        session_id: String,
        summary: crate::chat::hooks::HookRunSummary,
    },
    /// 运行时 Hook 执行完成（更新实时卡片并按需落库 `agent_hook_event`）。
    HookCompleted {
        pane: PaneId,
        workspace: PathBuf,
        session_id: String,
        summary: crate::chat::hooks::HookRunSummary,
        contexts: Vec<crate::chat::hooks::HookContextPayload>,
        persist: bool,
    },
}

/// 最小帧间隔；PTY 洪峰经此合并。
const FRAME_INTERVAL: Duration = Duration::from_millis(16);
/// 空闲等待：只由输入或 PTY 输出唤醒。
const IDLE_WAIT: Duration = Duration::from_secs(3600);
/// lx loading 转轮每帧间隔（对齐 codex motion.rs 的 100ms）。
const LOADING_FRAME_INTERVAL: Duration = Duration::from_millis(100);
/// 后台任务面板列表轮询间隔：避免每轮事件循环都访问 SQLite。
const TASK_PAGE_REFRESH_INTERVAL: Duration = Duration::from_millis(500);

/// 同步入口：构造 tokio 运行时并阻塞到主循环结束；持久化服务由入口构造并移交。
pub fn run(
    tui: &mut Tui,
    state: &mut AppState,
    config: &Config,
    mut persistence: Persistence,
) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(run_loop(tui, state, config, &mut persistence))
}

async fn run_loop(
    tui: &mut Tui,
    state: &mut AppState,
    config: &Config,
    persistence: &mut Persistence,
) -> io::Result<()> {
    // 启动恢复：进入事件循环前按 session guard 结算遗留 journal 与旧流/工具/进程。
    if let Some(database) = persistence.database() {
        chat::rewind::recover_startup(database);
        chat::btw::recover_startup(database);
    }
    // 运行时配置副本：设置页保存后经事件更新，渲染每帧读取。
    let mut config = config.clone();
    // 本地设置服务：仅回环监听；失败只影响设置页，不阻断 TUI。
    let (settings_sender, mut settings_receiver) = mpsc::unbounded_channel::<SettingsEvent>();
    let settings_service = match SettingsService::start(settings_sender).await {
        Ok(service) => Some(service),
        Err(error) => {
            tracing::warn!(%error, "settings web service failed to start");
            None
        }
    };
    state.settings_available = settings_service.is_some();
    // MCP 状态事件：设置页状态点、lx 页 toast 与启动进度。
    let (mcp_sender, mut mcp_receiver) = mpsc::unbounded_channel::<McpEvent>();
    crate::mcp::global_manager().set_events(mcp_sender);
    // 按 (项目, server) 汇总的状态；toast 去重用同一键 + 错误文本。
    let mut mcp_statuses: std::collections::BTreeMap<(PathBuf, String), McpStatusView> =
        std::collections::BTreeMap::new();
    let mut mcp_toasted: HashSet<(PathBuf, String, String)> = HashSet::new();
    // 启动时把设置页项目表推给服务（同样逻辑在每轮循环里做增量比较）。
    if let Some(service) = settings_service.as_ref() {
        service.set_projects(chat::mcp::project_views(state, persistence));
    }
    // 模型配置：启动加载（首次已由 main 导入）；加载后刷新状态行。
    chat::connect::load_models_snapshot(state).await;
    // 预设环境变量快照：`/connect` 的 `$ENV` 状态与断开判定统一读这份内存快照。
    state.connect_env = crate::config::ai::collect_preset_env_snapshot();
    // 启动后台静默刷新云端模型目录（不阻塞首帧，也不弹 Toast）。
    state
        .effects
        .push(crate::app::effects::Effect::RefreshModelsCatalog {
            pane: None,
            provider_id: None,
        });
    state.subagents_config = crate::config::subagents::load_subagents_or_default();
    state.paste_config = config.paste_config();
    state.sandbox = crate::config::sandbox::load_sandbox_or_default();
    // Todo 类型前缀：缺失文件回退内置类型，损坏文件只告警并回退默认，绝不阻断启动。
    state
        .todo
        .set_types(match crate::config::todo::todo_config_path() {
            Ok(path) => crate::config::todo::load_todo_config_or_default(&path).unwrap_or_default(),
            Err(error) => {
                tracing::warn!(%error, "todo config path unavailable; using built-in types");
                crate::config::todo::TodoTypesConfig::default()
            }
        });
    state.openclaw_config = match crate::config::openclaw::load_openclaw() {
        Ok(cfg) => cfg,
        Err(error) => {
            tracing::warn!(%error, "loading openclaw.json failed; using defaults");
            crate::config::openclaw::OpenClawSettings::default()
        }
    };
    let (_, _, used_auto_detect) =
        crate::config::openclaw::effective_connection_params(&state.openclaw_config);
    state.openclaw.used_auto_detect = used_auto_detect;
    // 自定义命令重载触发：启动、切换显示工作区与设置页写入后。
    let mut commands_reload = true;
    // skill 目录缓存刷新触发：切换显示工作区与设置页写入后；启动时单独预扫描。
    let mut skills_reload = false;
    let mut last_prompt_workspace = state.prompt_workspace();
    session::initialize_layout_widths(tui, state, &config)?;
    let (sender, mut receiver) = mpsc::unbounded_channel::<AppEvent>();
    let mut sessions: HashMap<PaneId, PtySession> = HashMap::new();
    let mut events = EventStream::new();
    let mut dirty = true;
    let mut last_draw = Instant::now();
    // lx loading 转轮的下一帧时刻；无流中窗格时为 None（空闲不轮询）。
    let mut spinner_at: Option<Instant> = None;
    let mut last_rects: Vec<(PaneId, Rect)> = Vec::new();
    let mut last_screen = Rect::ZERO;
    let mut last_compact = state.compact_restore.is_some();
    let mut last_active_ws_tab = (
        state.active_workspace,
        state.active_workspace().active_tab,
        state.active_workspace().tabs.len(),
    );
    // UI 渲染缓存：跨帧复用历史几何快照；按窗格隔离，窗格集合变化时清理。
    let mut ui_cache = ui::RenderCache::default();
    // PTY 输出后的 cwd 去抖检查时刻；空闲时不设置、不轮询。
    let mut cwd_check: Option<Instant> = None;
    // PTY 输出后的 Agent 去抖扫描时刻；与 cwd 检查同窗口合并。
    let mut agent_check: Option<Instant> = None;
    // prompt 模板块 worktree 候选查询在途的仓库根；结果返回前不重复发起。
    let mut git_inflight: HashSet<PathBuf> = HashSet::new();
    // 后台任务面板的列表轮询节拍：不能每个事件循环都拉一次 SQLite。
    let mut task_page_refresh_at: Option<Instant> = None;
    // lx 聊天在途流的取消句柄 + 会话进程运行实例。
    let mut chat_streams = chat::ChatStreams::default();
    let connect_tasks = chat::connect::ConnectTasks::default();
    // 进程 UI 事件走独立通道：它们不携带请求代次，只按进程会话 ID 过滤归属。
    let (process_sender, mut process_receiver) = mpsc::unbounded_channel::<ProcessUiEvent>();
    chat_streams.set_process_sender(process_sender);
    chat_streams.set_event_sender(sender.clone());
    chat_streams.hooks.update_models(&state.models);
    let mut openclaw_bridge = chat::openclaw::OpenClawBridge::spawn_with_activation(
        state.openclaw_config.clone(),
        chat::openclaw::active_automation_gateways(state),
        sender.clone(),
    );
    state.openclaw.device_id = openclaw_bridge.device_id();
    if let Some(service) = settings_service.as_ref() {
        service.set_openclaw_status(Some(chat::openclaw::build_runtime_summary(state)));
        chat_streams.set_settings_url(service.settings_url());
    }
    chat_streams.set_openclaw_bridge(openclaw_bridge.clone());
    commands::seed_git_requests(state);
    // 进入应用即装载资源：AGENTS.md 计数、MCP 后台预热、skill 目录后台扫描。
    let mut mcp_roots = chat::mcp::project_roots(state);
    let mut disk_config = config_reload::DiskConfigWatcher::new(&mcp_roots);
    let mut skill_roots = inventory::skill_roots(state);
    let mut agents_scopes = inventory::agents_md_scopes(state, persistence);
    let mut agent_session_tracker = agent_session::AgentSessionTracker::default();
    let mut agent_worktree_monitor = agent_worktree::AgentWorktreeMonitor::default();
    inventory::refresh_agents_md(state, persistence);
    inventory::refresh_subagent_mentions(state, persistence);
    chat::hybrid::sync_catalog_to_state(state);
    inventory::initialize_mcp(state, persistence, &mcp_roots);
    inventory::spawn_skills_preload(state, persistence, &sender);

    let mut loop_result: io::Result<()> = Ok(());
    while !state.should_quit {
        // 先执行待恢复工作区布局，避免为临时空白工作区多起一次 shell PTY。
        if persistence.pump_restore_layouts(state) {
            chat::hybrid::sync_catalog_to_state(state);
            dirty = true;
        }
        // 会话按状态对齐：新建工作区的窗格在此启动，被移除工作区的会话在此终止。
        let host_db = persistence.database_path();
        if session::reconcile_sessions_with_host(state, &mut sessions, &sender, host_db.as_deref())
        {
            cleanup::prune_pane_caches(state, &mut agent_session_tracker, &mut ui_cache);
        }
        // 新建 Agent 标签等到 PTY 就绪且延时到点后再写入启动命令。
        if session::flush_pending_agent_launches(state, &mut sessions) {
            dirty = true;
        }
        // 新打开的工作区或 GitRefreshed 解析出的新仓库根也要立即预热 MCP 与 Skills，并收敛已失活根。
        let roots = chat::mcp::project_roots(state);
        if roots != mcp_roots {
            mcp_roots = roots.clone();
            inventory::initialize_mcp(state, persistence, &mcp_roots);
            crate::mcp::global_manager()
                .clone()
                .schedule_retain_roots(mcp_roots.clone());
            disk_config.mark_synced(state);
        }
        let current_skill_roots = inventory::skill_roots(state);
        if current_skill_roots != skill_roots {
            skill_roots = current_skill_roots;
            skills_reload = true;
        }
        // 设置页项目表：工作区打开/关闭/信任变化都可能改变 scope 映射。
        if let Some(service) = settings_service.as_ref() {
            service.set_projects(chat::mcp::project_views(state, persistence));
        }
        if inventory::drain_settings_events(
            &mut settings_receiver,
            state,
            persistence,
            &mut config,
            &mut commands_reload,
            &mut skills_reload,
            &mut mcp_statuses,
            Some(&openclaw_bridge),
        ) {
            disk_config.mark_synced(state);
            dirty = true;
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
        // 侧栏底边框 `[WEB]` 点击：后台打开统一 Web 控制台，不阻塞事件循环。
        if std::mem::take(&mut state.web_open_requested) {
            if let Some(url) = settings_service.as_ref().map(SettingsService::url) {
                tokio::task::spawn_blocking(move || {
                    if let Err(error) = crate::platform::open_browser(&url) {
                        tracing::warn!(%error, "opening web console failed");
                    }
                });
            } else {
                tracing::warn!("web console service is unavailable");
                update::show_toast(
                    state,
                    crate::app::toast::Toast::new(
                        crate::app::toast::ToastKind::Danger,
                        ui::text::TOAST_WEB_UNAVAILABLE,
                        None,
                        Instant::now(),
                    ),
                );
                dirty = true;
            }
        }
        // 显示工作区变化或设置页写入后重载自定义命令；git 元数据到达后同步仓库根。
        let prompt_workspace = state.prompt_workspace();
        // `/resume` 编辑模态归属失效即作废，丢弃未保存标题。
        if update::discard_stale_resume_edit(state) {
            dirty = true;
        }
        if prompt_workspace != last_prompt_workspace {
            last_prompt_workspace = prompt_workspace;
            commands_reload = true;
            skills_reload = true;
            inventory::sync_prompt_mcp_mentions(state, persistence);
        }
        let repo_changed = commands::sync_prompt_repo(state);
        if commands::reload_custom_commands(state, commands_reload) || repo_changed {
            dirty = true;
            // 命令集变化时刷新设置页快照，避免每帧克隆全量命令。
            if let Some(service) = settings_service.as_ref() {
                service.set_commands_snapshot(&commands::command_views(state));
            }
        }
        commands_reload = false;
        if skills_reload {
            skills_reload = false;
            agents_scopes = inventory::agents_md_scopes(state, persistence);
            inventory::refresh_agents_md(state, persistence);
            inventory::refresh_subagent_mentions(state, persistence);
            inventory::spawn_skills_preload(state, persistence, &sender);
        }
        // 撤销、压缩、续轮 session guard、`/connect`、`/mcp` 与持久化泵效应按序执行。
        dirty |= chat::apply_rewind_effects(state, &sender, persistence);
        dirty |= chat::apply_compact_effects_with_hooks(
            state,
            Some(&mut chat_streams),
            &sender,
            persistence,
        );
        dirty |= config_reload::pump_disk_config(
            &mut disk_config,
            state,
            &mut config,
            &mut chat_streams,
            persistence,
            &mut mcp_statuses,
            &sender,
        );
        dirty |= chat::guard_begin_turns(state, &mut chat_streams, persistence);
        dirty |= chat::connect::apply_effects(state, &connect_tasks, &sender);
        dirty |= inventory::apply_mcp_effects(state, persistence, &mut mcp_statuses);
        dirty |= agent_session::apply_effects(state, persistence, &sender);
        let host_db = persistence.database_path();
        dirty |= session::apply_pty_effects_with_tracker(
            state,
            &mut sessions,
            &sender,
            host_db.as_deref(),
            Some(&mut agent_session_tracker),
        );
        dirty |= chat::hooks::apply_hook_effects(state, &mut chat_streams, &mut disk_config);
        dirty |= chat::hooks::sync_missing_hooks_catalog(state, &mut chat_streams);
        dirty |= update::maybe_open_hook_review_for_focused_pane(state);
        let saved_model_choice = config_reload::has_save_model_choice(state);
        dirty |= layout::pump_with_layout_sync(state, persistence, &mut sessions, &sender);
        if saved_model_choice {
            disk_config.mark_synced(state);
        }
        // 工作区集合、cwd（含 linked worktree / 子目录）或信任状态变化时精准刷新 AGENTS.md 与项目级 MCP。
        let current_agents_scopes = inventory::agents_md_scopes(state, persistence);
        if current_agents_scopes != agents_scopes {
            agents_scopes = current_agents_scopes;
            inventory::refresh_agents_md(state, persistence);
            inventory::refresh_subagent_mentions(state, persistence);
            let roots = chat::mcp::project_roots(state);
            inventory::prune_mcp_statuses(persistence, &roots, &mut mcp_statuses);
            inventory::refresh_mcp(state, persistence, &roots, &mcp_statuses);
            crate::mcp::global_manager()
                .clone()
                .schedule_retain_roots(roots);
            dirty = true;
        }
        // 双 Esc 待命超时、聊天网络流、标题/recap、pending guard、本地命令、后台任务与子 agent 效应。
        dirty |= update::clear_expired_arms(state);
        openclaw_bridge.sync_activation(
            &state.openclaw_config,
            &chat::openclaw::active_automation_gateways(state),
        );
        dirty |= chat::pump_chat_streams(state, &mut chat_streams, &sender, persistence);
        dirty |= cleanup::apply_cleanup_effects(
            state,
            &mut chat_streams,
            persistence,
            &mut agent_session_tracker,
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
        // 面板打开期间按 500ms 轮询列表（避免每轮循环访问 SQLite）。
        if task_page_refresh_at.is_none_or(|at| Instant::now() >= at) {
            chat::refresh_open_task_pages(state);
            task_page_refresh_at = Some(Instant::now() + TASK_PAGE_REFRESH_INTERVAL);
        }
        // 后台任务面板的运行时长节拍：`now_ms` 只在列表回投时更新会冻住时长。
        if chat::tick_task_pages(state) {
            dirty = true;
        }
        if cwd_check.is_some_and(|at| Instant::now() >= at) {
            cwd_check = None;
            if session::poll_process_cwds(state, &sessions) {
                dirty = true;
            }
        }
        if agent_check.is_some_and(|at| Instant::now() >= at)
            || layout::restoring_agent_due(state, Instant::now())
        {
            agent_check = None;
            if session::poll_active_agents_with_tracker(
                state,
                &sessions,
                Instant::now(),
                Some(&mut agent_session_tracker),
            ) {
                dirty = true;
            }
        }
        agent_session::maybe_schedule_sync(
            &mut agent_session_tracker,
            state,
            persistence,
            &sender,
            Instant::now(),
        );
        agent_worktree_monitor.maybe_schedule_git_refresh(state, Instant::now());
        agent_worktree_monitor.maybe_schedule_session_cwd_sync(
            state,
            persistence,
            &sender,
            Instant::now(),
        );
        // lx `@` 面板有效根随窗格 cwd、pane 生命周期与工作区切换同步；变化即重算面板。
        if update::sync_all_lx_mention_roots(state) {
            dirty = true;
        }
        // 资源计数按项目集中维护：每帧同步到所有窗格，新窗格不会显示成 0。
        if state.sync_lx_inventory() {
            dirty = true;
        }
        commands::pump_mention_scan(state, &sender);
        commands::pump_lx_mention_scan(state, &sender);
        git::pump_git_queries(state, &sender);
        let geometry = match session::current_geometry(tui, state, &config) {
            Ok(geometry) => geometry,
            Err(error) => {
                loop_result = Err(error);
                break;
            }
        };
        // 工具调用 loading 门槛按「窗格本帧是否可见」决定是否等一帧；每帧都刷新以避免首帧误判。
        chat_streams.set_visible_panes(&geometry.rects);
        if let Some(rows) = ui::workspace_list_rows(&geometry.view, state)
            && update::clamp_workspace_scroll(state, rows)
        {
            dirty = true;
        }
        session::reveal_ws_tab_if_changed(
            state,
            &geometry.view,
            &mut last_active_ws_tab,
            &mut dirty,
        );
        if let Some(height) = ui::agents_list_height(&geometry.view, state)
            && update::clamp_agent_scroll(state, height)
        {
            dirty = true;
        }
        // 历史列表滚动与选中项：折叠后夹取偏移，并在进入/新建/重载后把选中项滚入可见区。
        if let Some(rows) = ui::workspace_history_visible_rows(&geometry.view, state) {
            let mut changed = state.workspace_history.clamp(rows);
            if state.workspace_history.reveal_selected {
                state.workspace_history.scroll_selected_into_view(rows);
                state.workspace_history.reveal_selected = false;
                changed = true;
            }
            if changed {
                dirty = true;
            }
        }
        session::sync_layout_geometry(
            state,
            &mut sessions,
            &mut ui_cache,
            &geometry,
            &mut last_rects,
            &mut last_screen,
            &mut last_compact,
            &mut dirty,
        );
        let now = Instant::now();
        if update::tick(state, now) {
            dirty = true;
        }
        if mouse::autoscroll::tick(state, &geometry, &mut ui_cache, now) {
            dirty = true;
        }
        update::retry_git_queries(state, now);
        // lx loading 转轮：流中/压缩中每 `LX_LOADING_FRAME_MS` 推进一帧（空闲不计时）。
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

        if dirty && last_draw.elapsed() >= FRAME_INTERVAL {
            // 本轮输入已固定：resolve 与 draw 共用同一份列表指纹（每轮只算一次）。
            ui_cache.prepare_frame();
            // 同帧内的 delta 只做一次委派卡片对账；视觉延迟最多一帧。
            update::flush_subagent_cards(state);
            update::flush_external_cards(state);
            // 双击 Esc 选中的最新用户消息：先按几何滚到视口居中，再算置顶/顶部行。
            let lx_rects = mouse::hit::lx_rects(state, &geometry.rects, &geometry.view);
            update::resolve_lx_rewind_center(state, &lx_rects, &mut ui_cache);
            // 视口顶部行与置顶抑制记忆：一次几何计算同时落两处状态（渲染层只读）。
            update::resolve_lx_history(state, &lx_rects, &mut ui_cache);
            // 后台任务面板的输出/Agents 详情/ask/Todo 可见行数：供翻页与滚动条钳制。
            update::resolve_task_output_visible(state, &lx_rects);
            update::resolve_task_agents_visible(state, &lx_rects, &mut ui_cache);
            update::resolve_task_external_visible(state, &lx_rects, &mut ui_cache);
            update::resolve_task_btw_visible(state, &lx_rects, &mut ui_cache);
            update::resolve_ask_list_window(state, &lx_rects);
            if geometry.view.right_panel.width > crate::tiling::COLLAPSED_STRIP
                && geometry.view.right_panel.height > 2
                && (!state.prompt_collapsed || geometry.view.compact)
                && state.right_tab == crate::app::state::RightTab::Todo
            {
                update::resolve_todo_viewport(state, geometry.view.right_panel);
            }
            ui_cache.begin_frame();
            let drawn = tui.draw(|frame| ui::render_cached(frame, state, &config, &mut ui_cache));
            // 绘制结束即关闭指纹记忆：draw 之后到达的鼠标事件必须按最新状态取几何。
            ui_cache.finish_frame();
            if let Err(error) = drawn {
                loop_result = Err(error);
                break;
            }
            dirty = false;
            last_draw = Instant::now();
            // 工具调用 loading 已绘制：推进 pending → running 并回执 ticket，loop 才执行文件 IO。
            if chat::flush_pending_tool_begins(state, &mut chat_streams, persistence) {
                dirty = true;
            }
        }

        // 待执行效应必须尽快进入下一轮 pump，不随空闲睡死。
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
        if let Some(at) = cwd_check {
            wait = wait.min(at.saturating_duration_since(Instant::now()));
        }
        if let Some(at) = agent_check {
            wait = wait.min(at.saturating_duration_since(Instant::now()));
        }
        if let Some(at) = agent_session_tracker.next_deadline(state) {
            wait = wait.min(at.saturating_duration_since(Instant::now()));
        }
        if let Some(at) = agent_worktree_monitor.next_deadline(state) {
            wait = wait.min(at.saturating_duration_since(Instant::now()));
        }

        tokio::select! {
            event = events.next() => match event {
                Some(Ok(event)) => {
                    if config_reload::should_sync_before_terminal_event(state, &event) {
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
                        &mut sessions,
                        &geometry,
                        &config,
                        &mut ui_cache,
                        &mut dirty,
                    );
                    openclaw_bridge.sync_activation(
                        &state.openclaw_config,
                        &chat::openclaw::active_automation_gateways(state),
                    );
                    commands::pump_mention_scan(state, &sender);
                    commands::pump_lx_mention_scan(state, &sender);
                    commands::pump_prompt_worktree(state, &sender, &mut git_inflight);
                    git::pump_git_queries(state, &sender);
                    commands::pump_referenced_requests(state, &sender);
                }
                Some(Err(error)) => {
                    loop_result = Err(error);
                    break;
                }
                None => break,
            },
            process_event = process_receiver.recv() => {
                if let Some(event) = process_event {
                    chat::handle_process_event(state, &mut chat_streams, persistence, event);
                    // 后台输出/退出一定意味着需要重绘；批量排空同一帧的剩余事件。
                    dirty = true;
                    while let Ok(event) = process_receiver.try_recv() {
                        chat::handle_process_event(state, &mut chat_streams, persistence, event);
                    }
                }
            }
            message = receiver.recv() => {
                if let Some(message) = message {
                    let mut wrote_connect = config_reload::is_connect_disk_write(&message);
                    let mut sync_openclaw_status = matches!(
                        &message,
                        AppEvent::OpenClaw(crate::openclaw::GatewayOpenClawEvent {
                            event: crate::openclaw::OpenClawEvent::ConnectionChanged { .. }
                                | crate::openclaw::OpenClawEvent::CatalogLoaded { .. },
                            ..
                        })
                    );
                    let mut wrote_openclaw = matches!(
                        &message,
                        AppEvent::OpenClawAutoDetected {
                            detection: Some(_),
                            ..
                        }
                    );
                    if let AppEvent::AgentSessionSynced {
                        generation,
                        ref updates,
                        ref last_seen_ts,
                    } = message
                    {
                        agent_session::record_sync_tracker(
                            &mut agent_session_tracker,
                            generation,
                            updates,
                            last_seen_ts.clone(),
                        );
                    }
                    if let AppEvent::AgentWorktreeCwdsSynced { generation, updates } = message {
                        if agent_worktree_monitor.finish_sync(generation) {
                            let _ = agent_worktree::apply_cwd_updates(state, updates);
                        }
                    } else {
                        handle_app_event(
                            message,
                            state,
                            &mut sessions,
                            &mut git_inflight,
                            &mut chat_streams,
                            persistence,
                        );
                    }
                    while let Ok(message) = receiver.try_recv() {
                        wrote_connect |= config_reload::is_connect_disk_write(&message);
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
                        if let AppEvent::AgentSessionSynced {
                            generation,
                            ref updates,
                            ref last_seen_ts,
                        } = message
                        {
                            agent_session::record_sync_tracker(
                                &mut agent_session_tracker,
                                generation,
                                updates,
                                last_seen_ts.clone(),
                            );
                        }
                        if let AppEvent::AgentWorktreeCwdsSynced { generation, updates } = message
                        {
                            if agent_worktree_monitor.finish_sync(generation) {
                                let _ = agent_worktree::apply_cwd_updates(state, updates);
                            }
                            continue;
                        }
                        handle_app_event(
                            message,
                            state,
                            &mut sessions,
                            &mut git_inflight,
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
                    // 输出后安排一次去抖检查；窗口内合并，空闲不轮询。
                    cwd_check.get_or_insert_with(|| Instant::now() + session::CWD_CHECK_DELAY);
                    agent_check.get_or_insert_with(|| Instant::now() + session::AGENT_CHECK_DELAY);
                    dirty = true;
                }
            }
            () = tokio::time::sleep(wait) => {}
        }
    }

    cleanup::shutdown_for_exit(
        state,
        Some(&mut sessions),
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
    sessions: &mut HashMap<PaneId, PtySession>,
    geometry: &session::Geometry,
    config: &Config,
    cache: &mut ui::RenderCache,
    dirty: &mut bool,
) {
    match event {
        TerminalEvent::Key(key) => {
            input::handle_key_event(key, state, sessions, geometry, cache, dirty);
        }
        TerminalEvent::Paste(text) => input::handle_paste_event(text, state, sessions, dirty),
        TerminalEvent::Mouse(mouse) => {
            mouse::handle_mouse_event(mouse, state, sessions, geometry, config, cache, dirty);
        }
        TerminalEvent::FocusLost => {
            state.app_focused = false;
            update::on_terminal_focus_lost(state, Instant::now());
        }
        TerminalEvent::FocusGained => {
            state.app_focused = true;
            *dirty |= update::on_terminal_focus_gained(state);
        }
        // 尺寸变化会改变紧凑布局与 PTY 几何：下一轮必须重绘并重新对齐。
        TerminalEvent::Resize(..) => *dirty = true,
    }
}

#[cfg(test)]
mod tests;
