//! 全功能无头 CLI 入口：顶层路由、通用参数扫描、工作区上下文与双模式输出。

pub mod args;
pub mod command;
pub mod context;
pub mod daemon;
pub mod help;
pub mod mcp;
pub mod model;
pub mod output;
pub mod prompt;
pub mod session;
pub mod settings;
pub mod skill;
pub mod subagent;
pub mod todo;
pub mod web;
pub mod workspace;

#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::chat::agent::exec::{self, ExecCli};
pub use crate::chat::agent::exec::{EXIT_ERR, EXIT_INTERRUPTED, EXIT_OK};
pub use help::{HelpTopic, help_text};

/// 判断 `argv[0]` 是否以独立内嵌对话命令 `lxc` 启动（忽略路径前缀、大小写与可执行扩展名）。
pub fn is_lxc_binary(argv0: &std::ffi::OsStr) -> bool {
    let raw = argv0.to_string_lossy();
    let basename = raw
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(&raw)
        .trim()
        .to_ascii_lowercase();
    let stem = basename
        .strip_suffix(".exe")
        .or_else(|| basename.strip_suffix(".cmd"))
        .or_else(|| basename.strip_suffix(".bat"))
        .unwrap_or(&basename);
    stem == "lxc"
}

/// `lx chat` 参数：独立单窗口 `lx` Agent TUI 的启动上下文。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChatCli {
    /// `-C, --cd <DIR>`：切换工作目录后再启动。
    pub cwd: Option<PathBuf>,
    /// `-s, --session <ID>`：启动后直接恢复的会话标识。
    pub session: Option<String>,
    /// `--entry <native|hybrid|automation|web>`：覆盖独立窗口初始入口。
    pub entry: Option<crate::app::state::LxEntry>,
    /// `--report-file <PATH>`：启动后读取并删除的一次性 Web `/report` handoff JSON。
    pub report_file: Option<PathBuf>,
}

/// 顶层 CLI 动作枚举：进程启动时一次性解析。
///
/// 子命令结构体携带完整解析结果，枚举值体积差异大；进程只解析一次，
/// 用堆分配换解析路径的零拷贝不划算，因此保留内联并显式豁免该 lint。
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum CliAction {
    /// 无参数：进入全屏 TUI。
    Tui,
    /// `lx chat` / `lx agent`，或窗格终端内的无参数 `lx`：独立单窗口 `lx` Agent TUI。
    Chat(ChatCli),
    /// `-h` / `--help` 或 `lx-tui help [topic...]`。
    Help(HelpTopic),
    /// `-V` / `--version` / `version`。
    Version,
    /// `lx-tui exec ...`：无头运行 Agent。
    Exec(ExecCli),
    /// `lx-tui web ...`：无头驱动网页端 AI 站点（DeepSeek / Gemini / Grok）。
    Web(web::WebCli),
    /// `lx-tui session ...`：聊天会话管理。
    Session(session::SessionCli),
    /// `lx-tui prompt ...`：提示词库管理。
    Prompt(prompt::PromptCli),
    /// `lx-tui todo ...`：全局日程待办管理。
    Todo(todo::TodoCli),
    /// `lx-tui workspace ...`：工作区历史、信任与 Git worktree。
    Workspace(workspace::WorkspaceCli),
    /// `lx-tui model ...`：AI 模型与供应商配置。
    Model(model::ModelCli),
    /// `lx-tui mcp ...`：MCP 服务管理与探测/授权。
    Mcp(mcp::McpCli),
    /// `lx-tui skill ...`：Skills 发现、启停与读写。
    Skill(skill::SkillCli),
    /// `lx-tui command ...`：自定义斜杠命令管理。
    Command(command::CommandCli),
    /// `lx-tui subagent ...`：子 Agent 角色与并发配置。
    Subagent(subagent::SubagentCli),
    /// `lx-tui settings ...`：通用设置与浏览器设置服务。
    Settings(settings::SettingsCli),
    /// `lx-tui daemon ...`：本地共享会话守护进程管理。
    Daemon(daemon::DaemonCli),
}

/// 解析进程命令行参数（首项为二进制名 `argv[0]`）。
///
/// 纯函数：不读取进程环境，测试与默认场景不受当前终端状态影响。
pub fn parse_cli<I, T>(args: I) -> Result<CliAction, String>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    parse_cli_with_nested(args, false)
}

/// 解析进程命令行参数；`nested_pane` 为真（运行在 lx-tui 窗格终端内）且无子命令时
/// 路由至独立 `lx` 单窗口模式，避免嵌套启动第二层工作区 TUI。
/// 若 `argv[0]` 为 `lxc`，则无论是否在窗格内均直接解析为独立 `lx` 对话入口。
pub fn parse_cli_with_nested<I, T>(args: I, nested_pane: bool) -> Result<CliAction, String>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    if args.first().is_some_and(|argv0| is_lxc_binary(argv0)) {
        return parse_lxc_cli(&args[1..]);
    }
    let Some(first) = args.get(1) else {
        return Ok(if nested_pane {
            CliAction::Chat(ChatCli::default())
        } else {
            CliAction::Tui
        });
    };
    let sub = args::utf8(first)?;
    let tail = &args[2..];
    match sub {
        "-h" | "--help" => Ok(CliAction::Help(HelpTopic::Root)),
        "-V" | "--version" | "version" => Ok(CliAction::Version),
        "help" => help::parse_help(tail),
        "chat" | "agent" => parse_chat_with_cmd(tail, "lx chat", HelpTopic::Chat),
        "exec" => match exec::parse_cli(args) {
            Ok(exec::CliAction::Exec(cli)) => Ok(CliAction::Exec(cli)),
            Ok(exec::CliAction::Help(topic)) => Ok(CliAction::Help(HelpTopic::from_exec(topic))),
            Ok(exec::CliAction::Version) => Ok(CliAction::Version),
            Ok(exec::CliAction::Tui) => Ok(CliAction::Tui),
            Err(err) => Err(err),
        },
        "web" => web::parse(tail),
        "session" => session::parse(tail),
        "prompt" => prompt::parse(tail),
        "todo" => todo::parse(tail),
        "workspace" => workspace::parse(tail),
        "model" => model::parse(tail),
        "mcp" => mcp::parse(tail),
        "skill" => skill::parse(tail),
        "command" => command::parse(tail),
        "subagent" => subagent::parse(tail),
        "settings" => settings::parse(tail),
        "daemon" => daemon::parse(tail),
        other => Err(format!(
            "unexpected argument '{other}'; run 'lx-tui --help' for usage"
        )),
    }
}

/// 解析独立命令 `lxc`：无参数与所有 chat 选项直接进入 `CliAction::Chat`，
/// 不受 `LX_TUI_PANE` 限制，同时兼容 `lxc chat ...` / `lxc agent ...` 与 `-h`/`-V`。
fn parse_lxc_cli(tail: &[OsString]) -> Result<CliAction, String> {
    let Some(first) = tail.first() else {
        return Ok(CliAction::Chat(ChatCli::default()));
    };
    let head = args::utf8(first)?;
    match head {
        "-h" | "--help" => Ok(CliAction::Help(HelpTopic::Lxc)),
        "help" => {
            if tail.len() > 1 {
                return Err("too many arguments for 'help'".to_string());
            }
            Ok(CliAction::Help(HelpTopic::Lxc))
        }
        "-V" | "--version" | "version" => {
            if tail.len() > 1 {
                return Err(format!(
                    "unexpected argument '{}'; run 'lxc --help' for usage",
                    args::utf8(&tail[1])?
                ));
            }
            Ok(CliAction::Version)
        }
        "chat" | "agent" => parse_chat_with_cmd(&tail[1..], "lxc", HelpTopic::Lxc),
        "daemon" => daemon::parse(&tail[1..]),
        _ => parse_chat_with_cmd(tail, "lxc", HelpTopic::Lxc),
    }
}

/// 解析 `lx chat [-C, --cd <DIR>] [-s, --session <ID>] [--entry <MODE>] [--report-file <PATH>]`。
fn parse_chat_with_cmd(
    tail: &[OsString],
    cmd_name: &str,
    help_topic: HelpTopic,
) -> Result<CliAction, String> {
    let mut strings = Vec::with_capacity(tail.len());
    for raw in tail {
        strings.push(args::utf8(raw)?.to_string());
    }
    let mut cwd: Option<PathBuf> = None;
    let mut session: Option<String> = None;
    let mut entry: Option<crate::app::state::LxEntry> = None;
    let mut report_file: Option<PathBuf> = None;
    let mut i = 0;
    while i < strings.len() {
        let arg = &strings[i];
        if arg == "-h" || arg == "--help" {
            return Ok(CliAction::Help(help_topic));
        }
        if let Some(val) = args::take_opt(&strings, &mut i, "-C", "--cd")? {
            cwd = Some(PathBuf::from(args::required_non_empty(&val, "--cd")?));
            i += 1;
            continue;
        }
        if let Some(val) = args::take_opt(&strings, &mut i, "-s", "--session")? {
            if session.is_some() {
                return Err("option '--session' cannot be specified more than once".into());
            }
            session = Some(args::required_non_empty(&val, "--session")?);
            i += 1;
            continue;
        }
        if let Some(val) = args::take_opt(&strings, &mut i, "", "--entry")? {
            if entry.is_some() {
                return Err("option '--entry' cannot be specified more than once".into());
            }
            let raw = args::required_non_empty(&val, "--entry")?;
            let parsed = crate::app::state::LxEntry::from_cli_name(&raw).ok_or_else(|| {
                format!(
                    "invalid '--entry' value '{raw}'; expected one of: native, hybrid, automation, web"
                )
            })?;
            entry = Some(parsed);
            i += 1;
            continue;
        }
        if let Some(val) = args::take_opt(&strings, &mut i, "", "--report-file")? {
            if report_file.is_some() {
                return Err("option '--report-file' cannot be specified more than once".into());
            }
            report_file = Some(PathBuf::from(args::required_non_empty(
                &val,
                "--report-file",
            )?));
            i += 1;
            continue;
        }
        args::reject_unknown_flag(arg, cmd_name)?;
        return Err(format!(
            "unexpected argument '{arg}'; run '{cmd_name} --help' for usage"
        ));
    }
    Ok(CliAction::Chat(ChatCli {
        cwd,
        session,
        entry,
        report_file,
    }))
}

/// 执行除 `CliAction::Tui` 外的全部 CLI 动作。
pub fn run_cli(
    action: CliAction,
    linked_worktree: Option<&Path>,
) -> Result<i32, Box<dyn std::error::Error>> {
    match action {
        CliAction::Tui => Ok(EXIT_OK),
        // 独立窗口由交互入口 `main::run_standalone_lx` 启动，不经过无头执行器。
        CliAction::Chat(_) => Err("'chat' is handled by the interactive entry point".into()),
        CliAction::Help(topic) => {
            print!("{}", help_text(topic));
            Ok(EXIT_OK)
        }
        CliAction::Version => {
            println!("lx-tui {}", env!("CARGO_PKG_VERSION"));
            Ok(EXIT_OK)
        }
        CliAction::Exec(cli) => exec::run_main(cli, linked_worktree),
        CliAction::Web(cli) => web::run(cli),
        CliAction::Session(cli) => session::run(cli, linked_worktree),
        CliAction::Prompt(cli) => prompt::run(cli, linked_worktree),
        CliAction::Todo(cli) => todo::run(cli, linked_worktree),
        CliAction::Workspace(cli) => workspace::run(cli, linked_worktree),
        CliAction::Model(cli) => model::run(cli),
        CliAction::Mcp(cli) => mcp::run(cli, linked_worktree),
        CliAction::Skill(cli) => skill::run(cli, linked_worktree),
        CliAction::Command(cli) => command::run(cli, linked_worktree),
        CliAction::Subagent(cli) => subagent::run(cli, linked_worktree),
        CliAction::Settings(cli) => settings::run(cli, linked_worktree),
        CliAction::Daemon(cli) => daemon::run(cli, linked_worktree),
    }
}
