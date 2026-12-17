//! 单元测试；仅测试构建编译。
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
}
