//! Hybrid external coding agent user-visible copy (English only).

/// `@` mention panel `External` tab label and empty state.
pub const MENTION_TAB_EXTERNAL: &str = "External";
pub const MENTION_EXTERNAL_EMPTY: &str = "no matching external agents";
pub const MENTION_EXTERNAL_ACTIVE_PREFIX: &str = "Active";
pub const MENTION_EXTERNAL_READY_PREFIX: &str = "Ready";
pub const MENTION_EXTERNAL_MISSING_PREFIX: &str = "Not installed";

/// Warning toast shown when confirming an external agent whose CLI is not installed in PATH.
pub fn lx_external_not_installed_hint(name: &str) -> String {
    format!("{name} CLI not found in PATH")
}

/// Detail line hint when an external agent CLI is missing from PATH.
pub fn mention_external_missing_detail(id: &str) -> String {
    format!("{MENTION_EXTERNAL_MISSING_PREFIX} · install '{id}' in PATH")
}

/// `TaskPage` `External` tab label, empty states, and footer hints.
pub const LX_TASK_TAB_EXTERNAL: &str = "External";
pub const LX_TASK_EXTERNAL_EMPTY: &str = "no external agents in this session";
pub const LX_TASK_EXTERNAL_NO_OUTPUT: &str = "Waiting for output...";
pub const LX_TASK_HINTS_EXTERNAL: &str =
    "[↑/↓] select  [tab] filter  [⇧↵] enter  [^d] stop  [←/→] tabs  [esc] close";
pub const LX_TASK_HINTS_EXTERNAL_ITEMS: [super::Hint; 5] = [
    super::hint("select", "↑/↓"),
    super::hint("tab", "←/→"),
    super::hint("model", "m"),
    super::hint("stop", "x"),
    super::hint("back", "esc"),
];
pub const LX_TASK_EXTERNAL_SEARCH_PLACEHOLDER: &str = "filter external agents";
pub const LX_TASK_EXTERNAL_SEARCH_EMPTY: &str = "no matching external agents";
pub const LX_TASK_EXTERNAL_FILTER_EMPTY: &str = "no external agents match this filter";
pub const LX_TASK_EXTERNAL_INPUT_MARK: &str = "External";
pub const LX_TASK_EXTERNAL_BUSY: &str = "External agent is still running";
pub const LX_TASK_HINTS_EXTERNAL_EDIT: [super::Hint; 5] = [
    super::hint("send", "↵"),
    super::hint("newline", "⇧↵"),
    super::hint("commands", "/"),
    super::hint("stop", "^d"),
    super::hint("back", "esc"),
];
pub const LX_TASK_SELECTED_EXTERNAL_NOT_RUNNING: &str = "Selected external agent is not active";

/// Toast shown when stopping an external agent from `TaskPage::External`.
pub fn stopping_external_agent(name: &str) -> String {
    format!("Stopping {name}")
}

/// `Esc` stop panel action label and unavailable reason for external agents.
pub const LX_STOP_EXTERNAL_AGENTS: &str = "Stop external agents";
pub const LX_STOP_UNAVAILABLE_EXTERNAL_AGENTS: &str = "No running external agents";

/// `hybrid_agent` tool card action verbs.
pub const VERB_TOOL_HYBRID_SPAWN: &str = "Spawn external";
pub const VERB_TOOL_HYBRID_SEND: &str = "Send external";
pub const VERB_TOOL_HYBRID_WAIT: &str = "Wait external";
pub const VERB_TOOL_HYBRID_INTERRUPT: &str = "Interrupt external";
pub const VERB_TOOL_HYBRID_RESUME: &str = "Resume external";
pub const VERB_TOOL_HYBRID_SET_MODEL: &str = "Set model";
pub const VERB_TOOL_HYBRID_CLOSE: &str = "Close external";
pub const VERB_TOOL_HYBRID_LIST: &str = "List external";
pub const VERB_TOOL_HYBRID_GENERIC: &str = "External agent";
pub const VERB_EXTERNAL_TOOL: &str = "External tool";
