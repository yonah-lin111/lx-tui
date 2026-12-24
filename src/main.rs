//! 单二进制入口：日志、终端初始化与事件循环编排。

use std::path::{Path, PathBuf};

use lx_tui::app::state::AppState;
use lx_tui::cli::{CliAction, EXIT_ERR, EXIT_OK, parse_cli_with_nested, run_cli};
use lx_tui::config::Config;
use lx_tui::db::is_dev_environment;
use lx_tui::db::service::Persistence;
use lx_tui::event;
use lx_tui::git;
use lx_tui::tui::Tui;

fn main() {
    // guard 必须活到顶层错误分支之后，否则最后一条 error 日志会在 worker 关闭后丢失。
    let (result, log_guard) = run();
    match result {
        Ok(EXIT_OK) => drop(log_guard),
        Ok(code) => {
            drop(log_guard);
            std::process::exit(code);
        }
        Err(error) => {
            tracing::error!(error = %error, "lx-tui exited with error");
            // 顶层错误需要让用户看到；终端已恢复，这不是调试输出。
            eprintln!("lx-tui: {error}");
            drop(log_guard);
            std::process::exit(EXIT_ERR);
        }
    }
}

/// 入口分发：帮助/版本/无头 exec 直接返回退出码，无参数进入 TUI。
fn run() -> (
    Result<i32, Box<dyn std::error::Error>>,
    Option<lx_tui::logging::LogGuard>,
) {
    // 内部沙箱包装子命令必须最早拦截，绕开配置、日志与 git worktree 探测开销。
    if let Some(code) = lx_tui::platform::sandbox::maybe_run_internal_sandbox_helper() {
        return (Ok(code), None);
    }
    let nested_pane = lx_tui::pty::is_lx_tui_pane_env_active();
    let action = match parse_cli_with_nested(std::env::args_os(), nested_pane) {
        Ok(action) => action,
        Err(usage_error) => {
            eprintln!("lx-tui: {usage_error}");
            return (Ok(EXIT_ERR), None);
        }
    };
    let (config, config_error) = match lx_tui::config::load_settings() {
        Ok(config) => (config, None),
        Err(error) => (Config::default(), Some(error)),
    };
    let log_guard = lx_tui::logging::init(&config, role_of(&action));
    if let Some(error) = config_error {
        tracing::warn!(target: "lx::config", %error, "settings.json load failed; using defaults");
    }
    tracing::info!(target: "lx::logging", "lx-tui starting");

    // 必须在任何 `-C/--cd` 切目录之前探测开发 worktree，确保 `lx chat -C <dir>` 仍落入当前分支隔离库。
    let db_worktree = database_worktree();
    if matches!(
        action,
        CliAction::Tui | CliAction::Chat(_) | CliAction::Daemon(_)
    ) {
        let _ = std::thread::Builder::new()
            .name("lx-tool-output-gc".to_string())
            .spawn(|| {
                let removed = lx_tui::platform::cleanup_stale_tool_outputs(
                    lx_tui::platform::DEFAULT_TOOL_OUTPUT_RETENTION,
                );
                if removed > 0 {
                    tracing::debug!(
                        target: "lx::platform",
                        removed,
                        "cleaned up stale tool output directories"
                    );
                }
            });
    }
    let result = match action {
        CliAction::Tui => run_tui(config, db_worktree.as_deref()).map(|()| EXIT_OK),
        CliAction::Chat(cli) => {
            run_standalone_lx(config, &cli, db_worktree.as_deref()).map(|()| EXIT_OK)
        }
        other => run_cli(other, db_worktree.as_deref()),
    };
    (result, Some(log_guard))
}

/// 日志角色：TUI、独立 lx 窗口与 CLI 子命令共用一份日志，用字段区分。
fn role_of(action: &CliAction) -> &'static str {
    match action {
        CliAction::Tui => "tui",
        CliAction::Chat(_) => "lx-chat",
        CliAction::Daemon(_) => "daemon",
        _ => "cli",
    }
}

/// TUI 启动编排：配置 -> 信任页（行内）-> 终端 -> 事件循环。
fn run_tui(config: Config, db_worktree: Option<&Path>) -> Result<(), Box<dyn std::error::Error>> {
    if let Ok(root) = lx_tui::config::user_data_root() {
        let _ = lx_tui::chat::agent::ensure_global_agents_md(&root);
    }
    let mut state = AppState::demo();
    state.remote_config = lx_tui::config::remote::load_remote().unwrap_or_else(|error| {
        tracing::warn!(target: "lx::config", %error, "loading remote.json failed; using defaults");
        lx_tui::config::remote::RemoteSettings::default()
    });
    let mut persistence = Persistence::start(db_worktree);
    // 全局 prompt 历史：库不可用时内部降级为空历史，不阻断启动。
    persistence.load_prompt_history(&mut state);
    // 全局 todo 列表：库不可用时内部降级为空列表，不阻断启动。
    persistence.load_todos(&mut state);
    // 启动信任门：未信任时先在当前终端屏幕（行内）显示信任页；拒绝则不进入应用。
    if !event::startup_trust(&persistence, &mut state)? {
        eprintln!("lx-tui: {}", lx_tui::ui::text::TRUST_REFUSED_MESSAGE);
        return Ok(());
    }
    persistence.load_workspace_history(&mut state);
    // 恢复上次在开工作区列表、分组状态与各工作区布局；仅激活工作区立即起 PTY，后台工作区切入时懒启动。
    persistence.restore_active_workspaces(&mut state);
    announce_daemon_startup(persistence.database_path().as_deref());
    let mut tui = Tui::init()?;
    let result = event::run(&mut tui, &mut state, &config, persistence);
    tui.restore()?;
    if let Some(summary) = state.exit_cleanup_summary.as_deref() {
        println!("{summary}");
    }
    result?;

    tracing::info!("lx-tui stopped");
    Ok(())
}

/// 独立 `lx` 窗口启动编排：cwd -> 信任页（行内）-> 终端 -> 全屏对话事件循环。
fn run_standalone_lx(
    config: Config,
    cli: &lx_tui::cli::ChatCli,
    db_worktree: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    debug_assert!(
        lx_tui::pty::is_lx_tui_pane_env_active(),
        "run_standalone_lx must only be entered inside an lx terminal pane"
    );
    if let Some(dir) = cli.cwd.as_deref() {
        std::env::set_current_dir(dir)?;
    }
    if let Ok(root) = lx_tui::config::user_data_root() {
        let _ = lx_tui::chat::agent::ensure_global_agents_md(&root);
    }
    let mut state = AppState::standalone_lx();
    state.remote_config = lx_tui::config::remote::load_remote().unwrap_or_else(|error| {
        tracing::warn!(target: "lx::config", %error, "loading remote.json failed; using defaults");
        lx_tui::config::remote::RemoteSettings::default()
    });
    let persistence = Persistence::start(db_worktree);
    persistence.load_prompt_history(&mut state);
    if !event::startup_trust(&persistence, &mut state)? {
        eprintln!("lx: {}", lx_tui::ui::text::TRUST_REFUSED_MESSAGE);
        return Ok(());
    }
    apply_standalone_chat_cli(&mut state, cli);
    // 宿主 lx-tui 启动时已确保同库 Daemon 就绪，内部 lxc 窗格直接进屏，
    // 避免每次新建窗格白等 400ms 并在 PTY 中闪过一行控制台提示；
    // 事件循环中的 DaemonBridge::start 仍会异步建连并按需自愈。
    let mut tui = Tui::init()?;
    let result = event::run_standalone_with_session(
        &mut tui,
        &mut state,
        &config,
        persistence,
        cli.session.as_deref(),
    );
    tui.restore()?;
    if let Some(summary) = state.exit_cleanup_summary.as_deref() {
        println!("{summary}");
    }
    result?;

    tracing::info!("lx standalone stopped");
    Ok(())
}

/// 应用独立 `lx chat` 启动参数：切换目标入口并一次性消费 `--report-file` 填入折叠芯片。
fn apply_standalone_chat_cli(state: &mut AppState, cli: &lx_tui::cli::ChatCli) {
    let Some(pane) = state.standalone_pane_id() else {
        return;
    };
    if let Some(entry) = cli.entry {
        lx_tui::app::update::set_lx_entry(state, pane, entry);
    }
    let Some(path) = cli.report_file.as_deref() else {
        return;
    };
    match lx_tui::event::consume_web_report_handoff(path) {
        Ok(handoff) => {
            if cli.entry.is_none()
                && let Some(entry) = lx_tui::app::state::LxEntry::from_cli_name(&handoff.entry)
                && matches!(
                    entry,
                    lx_tui::app::state::LxEntry::Native | lx_tui::app::state::LxEntry::Hybrid
                )
            {
                lx_tui::app::update::set_lx_entry(state, pane, entry);
            }
            let inserted = state.pane_mut_anywhere(pane).is_some_and(|target| {
                target.lx.exit_shell_mode();
                target.lx.insert_report_chip(
                    lx_tui::app::paste::FoldedKind::WebReport,
                    &handoff.source,
                    &handoff.body,
                )
            });
            let (kind, msg) = if inserted {
                (
                    lx_tui::app::toast::ToastKind::Default,
                    lx_tui::ui::text::detail::LX_REPORT_FILLED,
                )
            } else {
                (
                    lx_tui::app::toast::ToastKind::Warning,
                    lx_tui::ui::text::detail::LX_REPORT_UNAVAILABLE,
                )
            };
            lx_tui::app::update::show_lx_toast(
                state,
                pane,
                lx_tui::app::toast::Toast::new(kind, msg, Some(pane), std::time::Instant::now()),
            );
        }
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "failed to consume web report handoff");
            lx_tui::app::update::show_lx_toast(
                state,
                pane,
                lx_tui::app::toast::Toast::new(
                    lx_tui::app::toast::ToastKind::Warning,
                    lx_tui::ui::text::detail::LX_REPORT_UNAVAILABLE,
                    Some(pane),
                    std::time::Instant::now(),
                ),
            );
        }
    }
}

/// 在进入备用屏之前探测/拉起同库 Daemon 并在控制台输出一行状态提示；
/// 交互终端下短暂停留约 400ms，让用户在新控制台打开时也能看清已连接/已启动提示后再进入 TUI。
fn announce_daemon_startup(db_path: Option<&Path>) {
    use std::io::{IsTerminal, Write};
    let Some(path) = db_path else {
        return;
    };
    let outcome = lx_tui::daemon::ensure_daemon_for_console_startup(path);
    let line = lx_tui::daemon::format_daemon_startup_notice(&outcome);
    let _ = writeln!(std::io::stdout(), "{line}");
    let _ = std::io::stdout().flush();
    if std::io::stdout().is_terminal() {
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
}

/// 开发构建位于 linked worktree 时返回其根：持久层据此使用独立库文件，
/// 避免不同分支各自推进的 Schema 互相判废。主 checkout 与非仓库不隔离。
fn database_worktree() -> Option<PathBuf> {
    if !is_dev_environment() {
        return None;
    }
    git::dev_database_worktree(Path::new("."))
}
