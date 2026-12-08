//! `lx daemon` 子命令：内部拉起（`run --db <PATH>`）与用户管理（`status` / `stop` / `restart`）。

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::cli::args;
use crate::cli::{CliAction, EXIT_ERR, EXIT_OK, HelpTopic};

/// `lx daemon` 解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonCli {
    pub subcommand: DaemonSubcommand,
    pub json: bool,
}

/// `lx daemon` 子命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonSubcommand {
    /// 内部启动守护进程（由 TUI 自动拉起，也可手动前景调试）。
    Run { db: Option<PathBuf> },
    /// 查询同库 Daemon 状态（PID、端口、活跃轮次/连接数、版本漂移）。
    Status,
    /// 停止同库 Daemon。
    Stop { only_if_idle: bool },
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
        "stop" => {
            let mut only_if_idle = false;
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
                args::reject_unknown_flag(arg, "lx daemon stop")?;
                return Err(format!("unexpected argument '{arg}' for 'lx daemon stop'"));
            }
            Ok(CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Stop { only_if_idle },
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
            "unknown daemon subcommand '{other}'; expected one of: run, status, stop, restart"
        )),
    }
}

/// 执行 `lx daemon` 子命令。
pub fn run(
    cli: DaemonCli,
    linked_worktree: Option<&Path>,
) -> Result<i32, Box<dyn std::error::Error>> {
    let default_db = crate::db::database_path(crate::db::is_dev_environment(), linked_worktree)?;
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
        DaemonSubcommand::Status => {
            let found = rt.block_on(crate::daemon::discover_daemon(&http, &default_db))?;
            if cli.json {
                let payload = match found {
                    Some((info, health)) => serde_json::json!({
                        "running": true,
                        "pid": info.pid,
                        "port": info.port,
                        "db_path": health.db_path,
                        "protocol_version": health.protocol_version,
                        "binary_fingerprint": health.binary_fingerprint,
                        "active_turns": health.active_turns,
                        "active_processes": health.active_processes,
                        "active_subagents": health.active_subagents,
                        "connected_clients": health.connected_clients,
                        "draining": health.draining,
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
                    println!(
                        "running (pid={}, port={}, clients={}, active_turns={}, active_processes={}, draining={})",
                        info.pid,
                        info.port,
                        health.connected_clients,
                        health.active_turns,
                        health.active_processes,
                        health.draining,
                    );
                }
                None => {
                    println!("stopped (db={})", default_db.display());
                }
            }
            Ok(EXIT_OK)
        }
        DaemonSubcommand::Stop { only_if_idle } => {
            let stopped =
                rt.block_on(crate::daemon::stop_daemon(&http, &default_db, only_if_idle))?;
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({ "stopped": stopped, "db_path": default_db.to_string_lossy() })
                );
            } else if stopped {
                println!("daemon stopped");
            } else {
                println!("daemon not running (or busy)");
            }
            Ok(EXIT_OK)
        }
        DaemonSubcommand::Restart => {
            let _ = rt.block_on(crate::daemon::stop_daemon(&http, &default_db, false))?;
            match rt.block_on(crate::daemon::ensure_daemon(&http, &default_db)) {
                Ok(outcome) => {
                    if cli.json {
                        println!(
                            "{}",
                            serde_json::json!({
                                "restarted": true,
                                "pid": outcome.info.pid,
                                "port": outcome.info.port,
                            })
                        );
                    } else {
                        println!(
                            "daemon restarted (pid={}, port={})",
                            outcome.info.pid, outcome.info.port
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::parse_cli;

    #[test]
    fn parses_daemon_subcommands() {
        assert_eq!(
            parse_cli(["lx", "daemon", "status", "--json"]).expect("status"),
            CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Status,
                json: true,
            })
        );
        assert_eq!(
            parse_cli(["lx", "daemon", "stop", "--if-idle"]).expect("stop"),
            CliAction::Daemon(DaemonCli {
                subcommand: DaemonSubcommand::Stop { only_if_idle: true },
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
