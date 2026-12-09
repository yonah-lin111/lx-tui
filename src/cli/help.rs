//! 全局与各领域子命令的英文帮助主题与文本常量。

use std::ffi::OsString;

use crate::chat::agent::exec;

use super::CliAction;
use super::args::utf8;

/// CLI 帮助主题枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpTopic {
    Root,
    Chat,
    Lxc,
    Exec,
    ExecResume,
    Web,
    Session,
    Prompt,
    Todo,
    Workspace,
    Model,
    Mcp,
    Skill,
    Command,
    Subagent,
    Settings,
    Daemon,
}

impl HelpTopic {
    pub fn from_exec(topic: exec::HelpTopic) -> Self {
        match topic {
            exec::HelpTopic::Root => Self::Root,
            exec::HelpTopic::Exec => Self::Exec,
            exec::HelpTopic::ExecResume => Self::ExecResume,
        }
    }
}

/// 解析 `lx-tui help [topic...]`。
pub fn parse_help(topics: &[OsString]) -> Result<CliAction, String> {
    let first = topics.first().map(|s| utf8(s)).transpose()?;
    let second = topics.get(1).map(|s| utf8(s)).transpose()?;
    if topics.len() > 2 {
        return Err("too many arguments for 'help'".to_string());
    }
    let topic = match (first, second) {
        (None, _) => HelpTopic::Root,
        (Some("chat" | "agent"), None) => HelpTopic::Chat,
        (Some("lxc"), None) => HelpTopic::Lxc,
        (Some("exec"), None) => HelpTopic::Exec,
        (Some("exec"), Some("resume")) | (Some("resume"), None) => HelpTopic::ExecResume,
        (Some("web"), None) => HelpTopic::Web,
        (Some("session"), None) => HelpTopic::Session,
        (Some("prompt"), None) => HelpTopic::Prompt,
        (Some("todo"), None) => HelpTopic::Todo,
        (Some("workspace"), None) => HelpTopic::Workspace,
        (Some("model"), None) => HelpTopic::Model,
        (Some("mcp"), None) => HelpTopic::Mcp,
        (Some("skill"), None) => HelpTopic::Skill,
        (Some("command"), None) => HelpTopic::Command,
        (Some("subagent"), None) => HelpTopic::Subagent,
        (Some("settings"), None) => HelpTopic::Settings,
        (Some("daemon"), None) => HelpTopic::Daemon,
        (Some(other), _) => return Err(format!("unknown help topic '{other}'")),
    };
    Ok(CliAction::Help(topic))
}

/// 返回对应主题的英文帮助文本。
pub fn help_text(topic: HelpTopic) -> &'static str {
    match topic {
        HelpTopic::Root => ROOT_HELP,
        HelpTopic::Chat => CHAT_HELP,
        HelpTopic::Lxc => LXC_HELP,
        HelpTopic::Exec => exec::help_text(exec::HelpTopic::Exec),
        HelpTopic::ExecResume => exec::help_text(exec::HelpTopic::ExecResume),
        HelpTopic::Web => WEB_HELP,
        HelpTopic::Session => SESSION_HELP,
        HelpTopic::Prompt => PROMPT_HELP,
        HelpTopic::Todo => TODO_HELP,
        HelpTopic::Workspace => WORKSPACE_HELP,
        HelpTopic::Model => MODEL_HELP,
        HelpTopic::Mcp => MCP_HELP,
        HelpTopic::Skill => SKILL_HELP,
        HelpTopic::Command => COMMAND_HELP,
        HelpTopic::Subagent => SUBAGENT_HELP,
        HelpTopic::Settings => SETTINGS_HELP,
        HelpTopic::Daemon => DAEMON_HELP,
    }
}

const ROOT_HELP: &str = "\
lx-tui - Terminal agent workspace and headless CLI

Usage:
  lx-tui                        Launch the interactive TUI
  lx-tui <COMMAND> [OPTIONS]

Commands:
  chat        Launch the standalone lx agent window (alias: agent)
  exec        Run lx agent non-interactively in the terminal
  web         Drive Web AI sites (DeepSeek / Gemini / Grok) via ego-browser
  session     List, inspect, rename, delete, fork, rewind, or compact chat sessions
  prompt      Manage workspace prompts, folders, pages, and referenced directories
  todo        Manage daily todos, priorities, rollovers, and completion stats
  workspace   Manage workspace history, trust state, and Git worktrees
  model       Configure AI providers, models, defaults, and fetch remote models
  mcp         Configure, enable/disable, probe, and authorize MCP servers
  skill       Discover, enable/disable, create, edit, and delete skills
  command     Manage custom slash commands (agentMD and agentBlock)
  subagent    Configure subagent concurrency, depth, builtins, and custom roles
  settings    Inspect/update layout settings or open the browser settings UI
  daemon      Manage the local shared session daemon (start, stop, restart, status, sessions, list)
  help        Print help for lx-tui or a subcommand
  version     Print version information

Global Options (supported across domain subcommands):
  -C, --cd <DIR>                Run as if started in <DIR>
      --json                    Print structured JSON output to stdout
      --color <auto|always|never>  Control ANSI color in human output [default: auto]
  -h, --help                    Print help
  -V, --version                 Print version

Notes:
  Run `lxc` in any external or lx-tui terminal to launch the standalone lx agent window directly.
";

const CHAT_HELP: &str = "\
Launch the standalone lx agent window

Usage:
  lx chat [-C, --cd <DIR>] [-s, --session <ID>] [--entry <MODE>] [--report-file <PATH>]
  lx agent [-C, --cd <DIR>] [-s, --session <ID>] [--entry <MODE>] [--report-file <PATH>]
  lxc [-C, --cd <DIR>] [-s, --session <ID>] [--entry <MODE>] [--report-file <PATH>]

Options:
  -C, --cd <DIR>                Start in <DIR>
  -s, --session <ID>            Resume a saved chat session
      --entry <MODE>            Initial entry mode: native, hybrid, automation, or web
      --report-file <PATH>      One-shot handoff JSON file to insert into input and remove
  -h, --help                    Print help

Notes:
  Use `lxc` to open this window directly from any external terminal or lx-tui pane.
  Running `lx` inside a lx-tui pane opens this window automatically.
  Exit with /exit, Ctrl+D on an empty input, or Ctrl+C twice.
";

const LXC_HELP: &str = "\
lxc - Launch the standalone lx agent window

Usage:
  lxc [-C, --cd <DIR>] [-s, --session <ID>] [--entry <MODE>] [--report-file <PATH>]

Options:
  -C, --cd <DIR>                Start in <DIR>
  -s, --session <ID>            Resume a saved chat session
      --entry <MODE>            Initial entry mode: native, hybrid, automation, or web
      --report-file <PATH>      One-shot handoff JSON file to insert into input and remove
  -h, --help                    Print help
  -V, --version                 Print version

Notes:
  Works directly in any external terminal (Ghostty, iTerm2, tmux, IDE terminal) or lx-tui pane.
  `lxc chat ...` and `lxc agent ...` are also accepted for compatibility.
  Exit with /exit, Ctrl+D on an empty input, or Ctrl+C twice.
";

const SESSION_HELP: &str = "\
Manage workspace chat sessions

Usage:
  lx-tui session <SUBCOMMAND> [OPTIONS]

Subcommands:
  list [--limit <N>] [--offset <N>]
      List sessions in the target workspace
  show (<SESSION_ID> | --last) [--tools] [--thinking]
      Show messages, active compact checkpoint, and notices for a session
  rename (<SESSION_ID> | --last) <NEW_TITLE>
      Rename a session
  delete (<SESSION_ID> | --last)
      Delete a session (fails if the session is active in another process)
  fork (<SESSION_ID> | --last) [--before <USER_MESSAGE_ID>]
      Fork a session into a new session ID
  rewind (<SESSION_ID> | --last) [--mode <MODE>] [--dry-run]
      Rewind the latest user turn or restore compact checkpoint
      Modes: revert-and-delete (default), delete-only, revert-only, restore-compact
  compact (<SESSION_ID> | --last) [-m, --model <MODEL>] [--revert]
      Compact completed turns into a summary checkpoint, or revert the active checkpoint
  agents (<SESSION_ID> | --last) [--tree] [--filter <all|active|done>]
      List subagents spawned by a session
  processes (<SESSION_ID> | --last)
      List background/command processes recorded for a session

Global Options:
  -C, --cd <DIR>                Working directory
      --json                    Output as JSON
      --color <auto|always|never>
  -h, --help                    Print help
";

const PROMPT_HELP: &str = "\
Manage workspace prompts, folders, multi-page content, and referenced directories

Usage:
  lx-tui prompt <SUBCOMMAND> [OPTIONS]

Prompt Subcommands:
  list [--folder <FOLDER_ID>]
  show <PROMPT_ID> [--page <PAGE_ID_OR_INDEX>]
  create <NAME> [--folder <FOLDER_ID>] [--page-name <NAME>] [--content <TEXT> | -f <FILE>]
  edit <PROMPT_ID> [--page <PAGE_ID>] [--content <TEXT> | -f <FILE>]
  rename <PROMPT_ID> <NEW_NAME>
  move <PROMPT_ID> (--folder <FOLDER_ID> | --root)
  delete <PROMPT_ID>

Folder Subcommands:
  folder list
  folder create <NAME> [--parent <FOLDER_ID>]
  folder rename <FOLDER_ID> <NEW_NAME>
  folder move <FOLDER_ID> (--parent <FOLDER_ID> | --root)
  folder delete <FOLDER_ID>

Page Subcommands:
  page list <PROMPT_ID>
  page create <PROMPT_ID> <PAGE_NAME> [--content <TEXT> | -f <FILE>]
  page edit <PAGE_ID> [--content <TEXT> | -f <FILE>]
  page rename <PAGE_ID> <NEW_NAME>
  page active <PROMPT_ID> <PAGE_ID>
  page delete <PAGE_ID>

Referenced Folder Subcommands:
  ref list
  ref add <DIR_PATH>
  ref remove <REF_ID>

Global Options:
  -C, --cd <DIR>                Working directory
      --json                    Output as JSON
      --color <auto|always|never>
  -h, --help                    Print help
";

const TODO_HELP: &str = "\
Manage daily todos and completion statistics

Usage:
  lx-tui todo <SUBCOMMAND> [OPTIONS]

Subcommands:
  list [--date <YYYY-MM-DD> | --all | --past-incomplete] [--status <todo|in_progress|done>] [-p, --priority <P0|P1|P2|P3>] [--workspace <PATH> | --global]
  add <TEXT> [--date <YYYY-MM-DD>] [-p, --priority <P0|P1|P2|P3>] [--status <todo|in_progress|done>] [--workspace <PATH> | --global]
  update <TODO_ID> [--text <TEXT>] [--status <todo|in_progress|done>] [-p, --priority <P0|P1|P2|P3>] [--date <YYYY-MM-DD>] [--workspace <PATH> | --global]
  done <TODO_ID> [--workspace <PATH> | --global]
  start <TODO_ID> [--workspace <PATH> | --global]
  reopen <TODO_ID> [--workspace <PATH> | --global]
  delete <TODO_ID> [--workspace <PATH> | --global]
  group <ID1> <ID2> ... [--id <TODO_ID>...] [--workspace <PATH> | --global]
  ungroup <TODO_ID> [--all] [--workspace <PATH> | --global]
  reorder --date <YYYY-MM-DD> <ID1> <ID2> ... [--workspace <PATH> | --global]
  rollover [--to <YYYY-MM-DD>] [--id <TODO_ID>...] [--workspace <PATH> | --global]
  stats [--days <N> | --from <YYYY-MM-DD> --to <YYYY-MM-DD>] [--workspace <PATH> | --global]

Global Options:
  -C, --cd <DIR>                Working directory
      --json                    Output as JSON
      --color <auto|always|never>
  -h, --help                    Print help
";

const WORKSPACE_HELP: &str = "\
Manage workspace history list, trust state, and Git worktrees

Usage:
  lx-tui workspace <SUBCOMMAND> [OPTIONS]

Subcommands:
  list [--raw] [--search <QUERY>]
      List workspace history entries (tree view by default, or flat records with --raw)
  status
      Show current workspace trust state, Git branch, worktree info, and DB path
  add [<DIR>] [--name <NAME>] [--trust]
      Record a workspace in the history list (and optionally grant trust)
  rename <NEW_NAME>
      Rename the target workspace in history
  delete [<DIR>] [--include-worktrees]
      Cascade-delete a workspace from history (fails if any session is active)
  reorder <PATH1> <PATH2> ...
      Save explicit global display order for workspaces
  trust [--name <NAME>]
      Mark the target workspace as trusted
  worktrees
      List Git worktrees for the current repository

Global Options:
  -C, --cd <DIR>                Target workspace directory
      --json                    Output as JSON
      --color <auto|always|never>
  -h, --help                    Print help
";

const MODEL_HELP: &str = "\
Configure AI providers, models, default selections, and remote model discovery

Usage:
  lx-tui model <SUBCOMMAND> [OPTIONS]

Subcommands:
  list [--all]
  show [<PROVIDER_ID>[/<MODEL_ID>]]
  default [<PROVIDER>/<MODEL>[#<VARIANT>] | --clear] [--title-summary]
  provider-set <PROVIDER_ID> [--type <openai|anthropic|google|openai-compatible>] [--name <NAME>]
               [--base-url <URL>] [--api-key <KEY> | --clear-api-key] [--enable | --disable]
  provider-rm <PROVIDER_ID>
  model-set <PROVIDER_ID>/<MODEL_ID> [--name <NAME>] [--transport <TRANSPORT>]
            [--context-limit <N>] [--output-limit <N>] [--variant <NAME>] [--image-input <true|false>]
  model-rm <PROVIDER_ID>/<MODEL_ID>
  fetch <PROVIDER_ID> [--base-url <URL>] [--api-key <KEY>] [--save]
  config [--title-language <auto|zh-CN|zh-TW|en|ja|ko>] [--timeout-ms <MS>]
         [--exa-key <KEY>] [--tavily-key <KEY>]

Global Options:
  -C, --cd <DIR>                Working directory
      --json                    Output as JSON
      --color <auto|always|never>
  -h, --help                    Print help
";

const MCP_HELP: &str = "\
Configure, enable/disable, probe, and authorize MCP servers

Usage:
  lx-tui mcp <SUBCOMMAND> [OPTIONS]

Subcommands:
  list [--scope <all|user|project>] [--disable-mcp <NAME>...]
  show <NAME> [--scope <user|project>]
  add-stdio <NAME> --command <CMD> [--arg <ARG>...] [--cwd <DIR>] [--env <KEY=VAL>...]
            [--env-var <VAR>...] [--startup-timeout <SEC>] [--tool-timeout <SEC>] [--scope <user|project>]
  add-http <NAME> --url <URL> [--auth <none|bearer|oauth>] [--bearer-token <TOKEN>]
           [--bearer-env <VAR>] [--header <KEY=VAL>...] [--scope-item <SCOPE>...]
           [--client-id <ID>] [--client-secret <SECRET>] [--startup-timeout <SEC>]
           [--tool-timeout <SEC>] [--scope <user|project>]
  remove <NAME> [--scope <user|project>]
  enable <NAME> [--scope <user|project>]
  disable <NAME> [--scope <user|project>]
  probe <NAME> [--scope <user|project>]
  login <NAME> [--scope <user|project>] [--no-open]
  logout <NAME> [--scope <user|project>]

Global Options:
  -C, --cd <DIR>                Working directory for project scope
      --json                    Output as JSON
      --color <auto|always|never>
  -h, --help                    Print help
";

const SKILL_HELP: &str = "\
Discover, enable/disable, create, edit, and delete skills

Usage:
  lx-tui skill <SUBCOMMAND> [OPTIONS]

Subcommands:
  list [--scope <all|user|project>]
  show <NAME> [--scope <user|project>]
  enable <NAME_OR_PATH>
  disable <NAME_OR_PATH>
  create <NAME> --description <DESC> [--content <TEXT> | -f <FILE>] [--scope <user|project>]
  edit <NAME> [--description <DESC>] [--content <TEXT> | -f <FILE>] [--scope <user|project>]
  delete <NAME> [--scope <user|project>]

Global Options:
  -C, --cd <DIR>                Working directory for project scope
      --json                    Output as JSON
      --color <auto|always|never>
  -h, --help                    Print help
";

const COMMAND_HELP: &str = "\
Manage custom slash commands (agentMD and agentBlock)

Usage:
  lx-tui command <SUBCOMMAND> [OPTIONS]

Subcommands:
  list [--scope <all|user|project>] [--kind <agentMD|agentBlock>]
  show <NAME> [--scope <user|project>] [--kind <agentMD|agentBlock>]
  create <NAME> --kind <agentMD|agentBlock> --description <DESC>
         [--md-scope <global|template>] [--block <template|supple>]
         [--arg-hint <HINT>] [--title <TITLE>] [--content <TEXT> | -f <FILE>]
         [--scope <user|project>] [--overwrite]
  edit <NAME> [--scope <user|project>] [--kind <agentMD|agentBlock>]
       [--description <DESC>] [--md-scope <global|template>] [--block <template|supple>]
       [--arg-hint <HINT>] [--title <TITLE>] [--content <TEXT> | -f <FILE>]
  rename <OLD_NAME> <NEW_NAME> [--scope <user|project>] [--kind <agentMD|agentBlock>]
  delete <NAME> [--scope <user|project>] [--kind <agentMD|agentBlock>]

Global Options:
  -C, --cd <DIR>                Working directory for project scope
      --json                    Output as JSON
      --color <auto|always|never>
  -h, --help                    Print help
";

const SUBAGENT_HELP: &str = "\
Configure subagent concurrency, depth, delegation mode, builtins, and custom roles

Usage:
  lx-tui subagent <SUBCOMMAND> [OPTIONS]

Subcommands:
  show [<ROLE_NAME>] [--scope <all|user|project>]
  set [--max-concurrent <1..12>] [--max-depth <1..3>]
      [--default-max-tokens <N> | --clear-max-tokens]
      [--delegation-mode <auto|proactive|explicit>]
  role-set <NAME> [--base <explorer|executor|monitor>] [--description <DESC>]
           [--prompt <TEXT> | -f <FILE>] [--model <PROVIDER>/<MODEL>[#<VARIANT>] | --clear-model]
           [--lock-model <true|false>] [--allow-web-search <true|false>]
           [--allow-mcp <true|false>] [--allow-skills <true|false>]
           [--nicknames <N1,N2,...>] [--scope <user|project>]
  role-reset <explorer|executor|monitor>
  role-rm <CUSTOM_ROLE_NAME> [--scope <user|project>]

Global Options:
  -C, --cd <DIR>                Working directory for project-scoped roles
      --json                    Output as JSON
      --color <auto|always|never>
  -h, --help                    Print help
";

const SETTINGS_HELP: &str = "\
Inspect/update layout settings or open the browser settings UI

Usage:
  lx-tui settings <SUBCOMMAND> [OPTIONS]

Subcommands:
  show
      Show layout settings and configuration file paths
  set [--sidebar-width <N>] [--sidebar-min-width <N>] [--sidebar-max-width <N>]
      [--min-width <N>] [--min-height <N>]
      [--min-pane-width <N>] [--min-pane-height <N>]
      [--image-download-dir <DIR>]
      [--log-level <trace|debug|info|warn|error|off>] [--log-payload <true|false>]
      Update layout and logging settings in settings.json
  reset
      Reset settings.json to default values
  open [--no-open]
      Start the local settings web server on 127.0.0.1 until Ctrl+C

Global Options:
  -C, --cd <DIR>                Working directory for project settings context
      --json                    Output as JSON
      --color <auto|always|never>
  -h, --help                    Print help
";

const DAEMON_HELP: &str = "\
Manage the local shared session daemon

Usage:
  lx-tui daemon <SUBCOMMAND> [OPTIONS]

Subcommands:
  start [--json]                    Start (or reuse) the daemon for the current database
  status [--json]                   Show daemon PID, port, DB path, clients, and active work
  sessions [<SESSION_ID>] [--json]  List active sessions or inspect one live session snapshot
  list [--json]                     List all running daemons in this environment (all worktrees)
  stop [--if-idle] [--all] [--json] Stop the current daemon (or all daemons with --all)
  restart [--json]                  Stop and restart the daemon with the current binary
  run [--db <PATH>]                 Run the daemon in the foreground (used internally by lx-tui)

Options:
  -h, --help                        Print help
";

const WEB_HELP: &str = "\
Drive Web AI sites (DeepSeek / Gemini / Grok) via ego-browser

Usage:
  lx-tui web <SUBCOMMAND> [OPTIONS]

Subcommands:
  models [--site <deepseek|gemini|grok>]
      List available Web models, thinking variants, defaults, and session prefixes
  chat [<PROMPT>] [--site <deepseek|gemini|grok>] [-m, --model <MODEL>]
       [-t, --thinking <THINKING>] [-s, --session <SESSION_ID>] [--first-turn]
       [--edit-index <N>] [--file <PATH>...] [--keep-file <NAME>...]
      Send a message or rewind a previous turn (/rewind) on DeepSeek, Gemini, or Grok
      Grok supports --model Fast|Build and has no thinking variants
      For Grok, --edit-index appends a retry turn because Grok web has no in-place edit
      --edit-index requires --session; --keep-file requires --edit-index;
      --first-turn cannot be combined with --session or --edit-index
  new [--site <deepseek|gemini|grok>]
      Reset the target Web site to a fresh conversation (/new)
  stop [--site <deepseek|gemini|grok>]
      Stop the active generation stream on the target Web site
  list [--site <deepseek|gemini|grok>] [--limit <N>]
      List cloud sessions on DeepSeek, Gemini, or Grok (/resume)
  show <SESSION_ID> [--site <deepseek|gemini|grok>] [--thinking]
      Load and display all messages of a cloud session (/resume)
  rename <SESSION_ID> <NEW_TITLE> [--site <deepseek|gemini|grok>]
      Rename a cloud session (/rename)
  delete <SESSION_ID> [--site <deepseek|gemini|grok>]
      Delete a cloud session

Global Options:
  -C, --cd <DIR>                Working directory for resolving @file references
      --json                    Output as JSON
      --color <auto|always|never>
  -h, --help                    Print help
";
