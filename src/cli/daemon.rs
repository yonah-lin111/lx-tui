//! `lx daemon` 子命令：后台守护进程启动、停止、重启、状态查询与活跃会话内容检视。

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::cli::args;
use crate::cli::{CliAction, EXIT_ERR, EXIT_OK, HelpTopic};
use crate::daemon::{SessionRunStatus, canonical_db_key};

/// `lx daemon` 解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonCli {
    pub subcommand: DaemonSubcommand,
    pub json: bool,
}

/// `lx daemon` 子命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonSubcommand {
    /// 前景运行守护进程（由 TUI 自动拉起，也可手动前景调试）。
    Run { db: Option<PathBuf> },
    /// 后台按需启动（或复用）同库 Daemon。
    Start,
    /// 查询同库 Daemon 状态（PID、端口、库路径、活跃轮次/进程/子代理/连接数与版本漂移）。
    Status,
    /// 查看当前 Daemon 活跃会话列表，或指定 `session_id` 查看实时投影快照内容。
    Sessions { session_id: Option<String> },
    /// 列出本环境（dev/prod）下全部运行中的 Daemon（含主 checkout 与各 linked worktree）。
    List,
    /// 停止同库 Daemon（`--all` 时停止本环境下全部运行中的 Daemon）。
    Stop { only_if_idle: bool, all: bool },
    /// 重启同库 Daemon（优雅关停后再按需拉起新版）。
    Restart,
}

/// 解析 `lx daemon ...` 参数。
pub fn parse(tail: &[OsString]) -> Result<CliAction, String> {
    let mut strings = Vec::with_capacity(tail.len());
    for raw in tail {
        strings.push(args::utf8(raw)?.to_string());
    }
    let Some(first) = strings.first() else {
        return Ok(CliAction::Help(HelpTopic::Daemon));
    };
    if first == "-h" || first == "--help" || first == "help" {
        return Ok(CliAction::Help(HelpTopic::Daemon));
    }
    let mut json = false;
    let rest = &strings[1..];
    match first.as_str() {
        "run" => {
            let mut db: Option<PathBuf> = None;
            let mut i = 0;
            while i < rest.len() {
                let arg = &rest[i];
                if arg == "-h" || arg == "--help" {
                    return Ok(CliAction::Help(HelpTopic::Daemon));
                }
                if let Some(val) = args::take_opt(rest, &mut i, "", "--db")? {
                    db = Some(PathBuf::from(args::required_non_empty(&val, "--db")?));
                    i += 1;
                    continue;
                }
                args::reject_unknown_flag(arg, "lx daemon run")?;
                return Err(format!("unexpected argument '{arg}' for 'lx daemon run'"));
            }
            Ok(CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Run { db },
                json: false,
            }))
        }
        "start" => {
            for arg in rest {
                if arg == "-h" || arg == "--help" {
                    return Ok(CliAction::Help(HelpTopic::Daemon));
                }
                if arg == "--json" {
                    json = true;
                    continue;
                }
                args::reject_unknown_flag(arg, "lx daemon start")?;
                return Err(format!("unexpected argument '{arg}' for 'lx daemon start'"));
            }
            Ok(CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Start,
                json,
            }))
        }
        "status" => {
            for arg in rest {
                if arg == "-h" || arg == "--help" {
                    return Ok(CliAction::Help(HelpTopic::Daemon));
                }
                if arg == "--json" {
                    json = true;
                    continue;
                }
                args::reject_unknown_flag(arg, "lx daemon status")?;
                return Err(format!(
                    "unexpected argument '{arg}' for 'lx daemon status'"
                ));
            }
            Ok(CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Status,
                json,
            }))
        }
        "sessions" => {
            let mut session_id: Option<String> = None;
            for arg in rest {
                if arg == "-h" || arg == "--help" {
                    return Ok(CliAction::Help(HelpTopic::Daemon));
                }
                if arg == "--json" {
                    json = true;
                    continue;
                }
                args::reject_unknown_flag(arg, "lx daemon sessions")?;
                if session_id.is_some() {
                    return Err(format!(
                        "unexpected argument '{arg}' for 'lx daemon sessions'"
                    ));
                }
                session_id = Some(arg.clone());
            }
            Ok(CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Sessions { session_id },
                json,
            }))
        }
        "list" | "ls" => {
            for arg in rest {
                if arg == "-h" || arg == "--help" {
                    return Ok(CliAction::Help(HelpTopic::Daemon));
                }
                if arg == "--json" {
                    json = true;
                    continue;
                }
                args::reject_unknown_flag(arg, "lx daemon list")?;
                return Err(format!("unexpected argument '{arg}' for 'lx daemon list'"));
            }
            Ok(CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::List,
                json,
            }))
        }
        "stop" => {
            let mut only_if_idle = false;
            let mut all = false;
            for arg in rest {
                if arg == "-h" || arg == "--help" {
                    return Ok(CliAction::Help(HelpTopic::Daemon));
                }
                if arg == "--json" {
                    json = true;
                    continue;
                }
                if arg == "--if-idle" {
                    only_if_idle = true;
                    continue;
                }
                if arg == "--all" {
                    all = true;
                    continue;
                }
                args::reject_unknown_flag(arg, "lx daemon stop")?;
                return Err(format!("unexpected argument '{arg}' for 'lx daemon stop'"));
            }
            Ok(CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Stop { only_if_idle, all },
                json,
            }))
        }
        "restart" => {
            for arg in rest {
                if arg == "-h" || arg == "--help" {
                    return Ok(CliAction::Help(HelpTopic::Daemon));
                }
                if arg == "--json" {
                    json = true;
                    continue;
                }
                args::reject_unknown_flag(arg, "lx daemon restart")?;
                return Err(format!(
                    "unexpected argument '{arg}' for 'lx daemon restart'"
                ));
            }
            Ok(CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Restart,
                json,
            }))
        }
        other => Err(format!(
            "unknown daemon subcommand '{other}'; expected one of: start, status, sessions, list, stop, restart, run"
        )),
    }
}

/// 执行 `lx daemon` 子命令。
pub fn run(
    cli: DaemonCli,
    linked_worktree: Option<&Path>,
) -> Result<i32, Box<dyn std::error::Error>> {
    let default_db = crate::db::default_db_path(linked_worktree)?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let http = reqwest::Client::builder().no_proxy().build()?;

    match cli.subcommand {
        DaemonSubcommand::Run { db } => {
            let db_path = db.unwrap_or(default_db);
            rt.block_on(crate::daemon::run_daemon_server(&db_path))?;
            Ok(EXIT_OK)
        }
        DaemonSubcommand::Start => {
            match rt.block_on(crate::daemon::ensure_daemon(&http, &default_db)) {
                Ok(outcome) => {
                    if cli.json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "running": true,
                                "spawned": outcome.spawned,
                                "version_drift": outcome.version_drift,
                                "pid": outcome.info.pid,
                                "port": outcome.info.port,
                                "db_path": outcome.health.db_path,
                            }))?
                        );
                    } else if outcome.spawned {
                        println!(
                            "daemon started (pid={}, port={}, db={})",
                            outcome.info.pid, outcome.info.port, outcome.health.db_path
                        );
                    } else if outcome.version_drift {
                        println!(
                            "daemon already running with previous binary (pid={}, port={}, active_turns={}, db={})",
                            outcome.info.pid,
                            outcome.info.port,
                            outcome.health.active_turns,
                            outcome.health.db_path
                        );
                    } else {
                        println!(
                            "daemon already running (pid={}, port={}, db={})",
                            outcome.info.pid, outcome.info.port, outcome.health.db_path
                        );
                    }
                    Ok(EXIT_OK)
                }
                Err(err) => {
                    eprintln!("lx daemon start failed: {err}");
                    Ok(EXIT_ERR)
                }
            }
        }
        DaemonSubcommand::Status => run_status(&rt, &http, &default_db, cli.json),
        DaemonSubcommand::Sessions { session_id } => {
            run_sessions(&rt, &http, &default_db, session_id.as_deref(), cli.json)
        }
        DaemonSubcommand::List => run_list(&rt, &http, &default_db, cli.json),
        DaemonSubcommand::Stop { only_if_idle, all } => {
            run_stop(&rt, &http, &default_db, only_if_idle, all, cli.json)
        }
        DaemonSubcommand::Restart => {
            let _ = rt.block_on(crate::daemon::stop_daemon(&http, &default_db, false))?;
            match rt.block_on(crate::daemon::ensure_daemon(&http, &default_db)) {
                Ok(outcome) => {
                    if cli.json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "restarted": true,
                                "pid": outcome.info.pid,
                                "port": outcome.info.port,
                                "db_path": outcome.health.db_path,
                            }))?
                        );
                    } else {
                        println!(
                            "daemon restarted (pid={}, port={}, db={})",
                            outcome.info.pid, outcome.info.port, outcome.health.db_path
                        );
                    }
                    Ok(EXIT_OK)
                }
                Err(err) => {
                    eprintln!("lx daemon restart failed: {err}");
                    Ok(EXIT_ERR)
                }
            }
        }
    }
}

fn run_status(
    rt: &tokio::runtime::Runtime,
    http: &reqwest::Client,
    default_db: &Path,
    json: bool,
) -> Result<i32, Box<dyn std::error::Error>> {
    let found = rt.block_on(crate::daemon::discover_daemon(http, default_db))?;
    let local_fp = crate::daemon::binary_fingerprint();
    let active = match &found {
        Some((info, _)) => rt
            .block_on(crate::daemon::fetch_active_sessions(http, info))
            .ok(),
        None => None,
    };

    if json {
        let payload = match found {
            Some((info, health)) => serde_json::json!({
                "running": true,
                "pid": info.pid,
                "port": info.port,
                "db_path": health.db_path,
                "protocol_version": health.protocol_version,
                "binary_fingerprint": health.binary_fingerprint,
                "version_drift": health.binary_fingerprint != local_fp,
                "active_turns": health.active_turns,
                "active_processes": health.active_processes,
                "active_subagents": health.active_subagents,
                "connected_clients": health.connected_clients,
                "draining": health.draining,
                "active_sessions": active.map(|a| a.sessions).unwrap_or_default(),
            }),
            None => serde_json::json!({
                "running": false,
                "db_path": default_db.to_string_lossy(),
            }),
        };
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(EXIT_OK);
    }

    match found {
        Some((info, health)) => {
            let drift = health.binary_fingerprint != local_fp;
            println!(
                "running (pid={}, port={}, clients={}, active_turns={}, active_processes={}, active_subagents={}, draining={}, version_drift={})",
                info.pid,
                info.port,
                health.connected_clients,
                health.active_turns,
                health.active_processes,
                health.active_subagents,
                health.draining,
                drift,
            );
            println!("db: {}", health.db_path);
            if let Some(active) = active
                && !active.sessions.is_empty()
            {
                println!("active sessions ({}):", active.sessions.len());
                for s in &active.sessions {
                    println!(
                        "  {}  [{}]  {}  ({})",
                        s.session_id,
                        format_run_status(s.status),
                        s.title,
                        s.workspace
                    );
                }
            }
        }
        None => {
            println!("stopped (db={})", default_db.display());
        }
    }
    Ok(EXIT_OK)
}

fn run_sessions(
    rt: &tokio::runtime::Runtime,
    http: &reqwest::Client,
    default_db: &Path,
    session_id: Option<&str>,
    json: bool,
) -> Result<i32, Box<dyn std::error::Error>> {
    let Some((info, _)) = rt.block_on(crate::daemon::discover_daemon(http, default_db))? else {
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "running": false,
                    "db_path": default_db.to_string_lossy(),
                    "sessions": [],
                }))?
            );
        } else {
            println!("daemon not running (db={})", default_db.display());
        }
        return Ok(EXIT_OK);
    };

    if let Some(sid) = session_id {
        let snap = rt.block_on(crate::daemon::fetch_session_snapshot(http, &info, sid))?;
        if json {
            println!("{}", serde_json::to_string_pretty(&snap)?);
            return Ok(EXIT_OK);
        }
        println!("session: {} (seq={})", snap.session_id, snap.snapshot_seq);
        let Some(live) = snap.live else {
            println!("status: idle (no active live turn)");
            return Ok(EXIT_OK);
        };
        println!(
            "phase: {}  generation: {}  output_tokens: {}  context_tokens: {}",
            live.phase_label,
            live.generation,
            live.output_tokens,
            live.context_tokens
                .map(|n| n.to_string())
                .unwrap_or_else(|| "-".to_string()),
        );
        println!("title: {}", live.title);
        println!("workspace: {}", live.workspace);
        if !live.tools.is_empty() {
            println!("tools ({}):", live.tools.len());
            for t in &live.tools {
                println!("  [{}] {} ({})", t.status, t.name, t.call_id);
            }
        }
        if !live.pending_attentions.is_empty() {
            println!("pending attentions ({}):", live.pending_attentions.len());
            for (req_id, prompt) in &live.pending_attentions {
                println!("  {req_id}: {prompt:?}");
            }
        }
        let text_preview: String = live
            .parts
            .iter()
            .filter(|p| p.kind == "text")
            .map(|p| p.content.as_str())
            .collect();
        if !text_preview.trim().is_empty() {
            let clipped: String = text_preview.trim().chars().take(240).collect();
            println!("output preview:\n  {clipped}");
        }
        return Ok(EXIT_OK);
    }

    let active = rt.block_on(crate::daemon::fetch_active_sessions(http, &info))?;
    if json {
        println!("{}", serde_json::to_string_pretty(&active)?);
        return Ok(EXIT_OK);
    }
    if active.sessions.is_empty() {
        println!("no active sessions (pid={}, seq={})", info.pid, active.seq);
        return Ok(EXIT_OK);
    }
    println!(
        "active sessions ({}, pid={}, seq={}):",
        active.sessions.len(),
        info.pid,
        active.seq
    );
    for s in &active.sessions {
        println!(
            "  {}  [{}]  phase={}  {}  ({})",
            s.session_id,
            format_run_status(s.status),
            s.phase_label,
            s.title,
            s.workspace
        );
    }
    Ok(EXIT_OK)
}

fn run_list(
    rt: &tokio::runtime::Runtime,
    http: &reqwest::Client,
    default_db: &Path,
    json: bool,
) -> Result<i32, Box<dyn std::error::Error>> {
    let found = rt.block_on(crate::daemon::discover_all_daemons(http))?;
    let current_key = canonical_db_key(default_db);
    let local_fp = crate::daemon::binary_fingerprint();
    if json {
        let items: Vec<serde_json::Value> = found
            .iter()
            .map(|(info, health)| {
                serde_json::json!({
                    "current": canonical_db_key(Path::new(&health.db_path)) == current_key,
                    "pid": info.pid,
                    "port": info.port,
                    "db_path": health.db_path,
                    "connected_clients": health.connected_clients,
                    "active_turns": health.active_turns,
                    "active_processes": health.active_processes,
                    "active_subagents": health.active_subagents,
                    "draining": health.draining,
                    "version_drift": health.binary_fingerprint != local_fp,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({ "daemons": items }))?
        );
        return Ok(EXIT_OK);
    }
    if found.is_empty() {
        println!("no running daemons");
        return Ok(EXIT_OK);
    }
    for (info, health) in &found {
        let marker = if canonical_db_key(Path::new(&health.db_path)) == current_key {
            "*"
        } else {
            " "
        };
        println!(
            "{marker} pid={}  port={}  clients={}  turns={}  procs={}  subagents={}  draining={}  db={}",
            info.pid,
            info.port,
            health.connected_clients,
            health.active_turns,
            health.active_processes,
            health.active_subagents,
            health.draining,
            health.db_path,
        );
    }
    Ok(EXIT_OK)
}

fn run_stop(
    rt: &tokio::runtime::Runtime,
    http: &reqwest::Client,
    default_db: &Path,
    only_if_idle: bool,
    all: bool,
    json: bool,
) -> Result<i32, Box<dyn std::error::Error>> {
    if all {
        let results = rt.block_on(crate::daemon::stop_all_daemons(http, only_if_idle))?;
        if json {
            let items: Vec<serde_json::Value> = results
                .iter()
                .map(|(info, health, stopped)| {
                    serde_json::json!({
                        "pid": info.pid,
                        "port": info.port,
                        "db_path": health.db_path,
                        "stopped": stopped,
                    })
                })
                .collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({ "daemons": items }))?
            );
            return Ok(EXIT_OK);
        }
        if results.is_empty() {
            println!("no running daemons");
            return Ok(EXIT_OK);
        }
        let stopped_count = results.iter().filter(|(_, _, s)| *s).count();
        for (info, health, stopped) in &results {
            let verb = if *stopped {
                "stopped"
            } else {
                "skipped (busy)"
            };
            println!("{verb}: pid={} db={}", info.pid, health.db_path);
        }
        println!("stopped {stopped_count}/{} daemon(s)", results.len());
        return Ok(EXIT_OK);
    }

    let stopped = rt.block_on(crate::daemon::stop_daemon(http, default_db, only_if_idle))?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "stopped": stopped,
                "db_path": default_db.to_string_lossy(),
            }))?
        );
    } else if stopped {
        println!("daemon stopped");
    } else {
        println!("daemon not running (or busy)");
    }
    Ok(EXIT_OK)
}

fn format_run_status(status: SessionRunStatus) -> &'static str {
    match status {
        SessionRunStatus::Running => "running",
        SessionRunStatus::NeedsApproval => "needs_approval",
        SessionRunStatus::NeedsInput => "needs_input",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::parse_cli;

    #[test]
    fn parses_daemon_subcommands() {
        assert_eq!(
            parse_cli(["lx", "daemon", "start"]).expect("start"),
            CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Start,
                json: false,
            })
        );
        assert_eq!(
            parse_cli(["lx", "daemon", "status", "--json"]).expect("status"),
            CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Status,
                json: true,
            })
        );
        assert_eq!(
            parse_cli(["lx", "daemon", "sessions"]).expect("sessions"),
            CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Sessions { session_id: None },
                json: false,
            })
        );
        assert_eq!(
            parse_cli(["lx", "daemon", "sessions", "sess-123", "--json"]).expect("sessions id"),
            CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Sessions {
                    session_id: Some("sess-123".into())
                },
                json: true,
            })
        );
        assert_eq!(
            parse_cli(["lx", "daemon", "list", "--json"]).expect("list"),
            CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::List,
                json: true,
            })
        );
        assert_eq!(
            parse_cli(["lx", "daemon", "stop", "--if-idle", "--all"]).expect("stop all"),
            CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Stop {
                    only_if_idle: true,
                    all: true,
                },
                json: false,
            })
        );
        assert_eq!(
            parse_cli(["lx", "daemon", "restart"]).expect("restart"),
            CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Restart,
                json: false,
            })
        );
        assert_eq!(
            parse_cli(["lx", "daemon", "run", "--db", "/tmp/lx.db"]).expect("run"),
            CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Run {
                    db: Some(PathBuf::from("/tmp/lx.db"))
                },
                json: false,
            })
        );
        assert_eq!(
            parse_cli(["lxc", "daemon", "run", "--db", "/tmp/lx.db"]).expect("lxc daemon run"),
            CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Run {
                    db: Some(PathBuf::from("/tmp/lx.db"))
                },
                json: false,
            })
        );
    }
}
