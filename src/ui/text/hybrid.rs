//! Hybrid external coding agent user-visible copy (English only).

/// `@` mention panel `External` tab label and empty state.
pub const MENTION_TAB_EXTERNAL: &str = "External";
pub const MENTION_EXTERNAL_EMPTY: &str = "no matching external agents";
pub const MENTION_EXTERNAL_ACTIVE_PREFIX: &str = "Active";
pub const MENTION_EXTERNAL_READY_PREFIX: &str = "Ready";
pub const MENTION_EXTERNAL_MISSING_PREFIX: &str = "Not installed";
pub const EXTERNAL_MENTION_ADAPTER_MISSING: &str =
    "ACP adapter not installed · install in Settings → Agents";
pub const EXTERNAL_MENTION_NOT_INSTALLED: &str = "not installed · install in Settings → Agents";

/// Warning toast shown when confirming an external agent whose CLI is not installed in PATH.
pub fn lx_external_not_installed_hint(name: &str) -> String {
    format!("{name} CLI not found in PATH")
}

/// Warning toast shown when confirming an unavailable external agent (distinguishing missing ACP adapter vs CLI).
pub fn lx_external_unavailable_hint(name: &str, adapter_missing: bool) -> String {
    if adapter_missing {
        format!("{name} ACP adapter not installed · install in Settings → Agents")
    } else {
        lx_external_not_installed_hint(name)
    }
}

/// Detail line hint when an external agent or its ACP adapter is missing locally.
pub fn mention_external_missing_detail(requires_adapter: bool) -> &'static str {
    if requires_adapter {
        EXTERNAL_MENTION_ADAPTER_MISSING
    } else {
        EXTERNAL_MENTION_NOT_INSTALLED
    }
}

/// `TaskPage` `External` tab label, empty states, and footer hints.
pub const LX_TASK_TAB_EXTERNAL: &str = "External";
pub const LX_TASK_EXTERNAL_EMPTY: &str = "no external agents in this session";
pub const LX_TASK_EXTERNAL_NO_OUTPUT: &str = "Waiting for output...";
pub const LX_TASK_HINTS_EXTERNAL: &str =
    "[↑↓ select]  [tab filter]  [^d stop]  [←→ tabs]  [esc close]";
pub const LX_TASK_HINTS_EXTERNAL_ITEMS: [super::Hint; 5] = [
    super::hint("select", "↑↓"),
    super::hint("filter", "tab"),
    super::hint("stop", "^d"),
    super::hint("tabs", "←→"),
    super::hint("close", "esc"),
];
pub const LX_TASK_EXTERNAL_SEARCH_PLACEHOLDER: &str = "search external…";
pub const LX_TASK_EXTERNAL_SEARCH_EMPTY: &str = "no matching external agents";
pub const LX_TASK_EXTERNAL_FILTER_EMPTY: &str = "no external agents match this filter";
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

/// External ACP `mode: "url"` confirmation options (three-way).
pub const LX_EXTERNAL_URL_OPT_OPEN: &str = "Open in browser";
pub const LX_EXTERNAL_URL_OPT_DECLINE: &str = "Decline";
pub const LX_EXTERNAL_URL_OPT_CANCEL: &str = "Cancel";

/// External approval / question panel context labels.
pub const LX_EXTERNAL_APPROVAL_TITLE: &str = "External permission request";
pub const LX_EXTERNAL_URL_TITLE: &str = "External link confirmation";
pub const LX_EXTERNAL_APPROVAL_SOURCE_LABEL: &str = "Source:";
pub const LX_EXTERNAL_APPROVAL_HOST_LABEL: &str = "Host:";
pub const LX_EXTERNAL_APPROVAL_URL_LABEL: &str = "URL:";
pub const LX_EXTERNAL_APPROVAL_MESSAGE_LABEL: &str = "Message:";
pub const LX_EXTERNAL_APPROVAL_DESCRIPTION_LABEL: &str = "Description:";
pub const LX_EXTERNAL_APPROVAL_DIFF_LABEL: &str = "Diff:";

/// External native permission / URL confirmation footer hints.
pub const LX_EXTERNAL_APPROVAL_FOOTER: &str = "↑↓ select · ↵ confirm · esc decline";
pub const LX_EXTERNAL_URL_FOOTER: &str = "↑↓ select · ↵ confirm · esc cancel";

/// External run status column marker while waiting for the user.
pub const LX_EXTERNAL_WAITING: &str = "waiting";

/// Bottom status bar running external agent counter: `1 external` / `3 externals`.
pub fn lx_external_count_label(count: usize) -> String {
    if count == 1 {
        "1 external".to_string()
    } else {
        format!("{count} externals")
    }
}

/// Chat bar activity label while external ACP agents keep running in the background.
pub fn running_external_agents(count: usize) -> String {
    match count {
        0 | 1 => "Running 1 external agent...".to_string(),
        count => format!("Running {count} external agents..."),
    }
}

/// Chat bar activity label while subagents and external ACP agents run together.
pub fn waiting_agents_with_external(count: usize) -> String {
    format!("{} ({count} external)", super::chat::WAITING_AGENTS_LABEL)
}

/// Ask panel source header separator (`provider · title`) and queue counter suffix.
pub const LX_EXTERNAL_SOURCE_SEPARATOR: &str = " · ";
pub fn lx_external_from_source(source: &str) -> String {
    format!("from {source}")
}
pub fn lx_external_ask_queued(count: usize) -> String {
    format!("+{count} queued")
}

/// In-pane toast when an external agent waits on a background TaskTab (not taking input focus).
pub fn lx_external_needs_approval(name: &str) -> String {
    format!("{name} needs approval — press Esc or switch to External")
}
pub fn lx_external_needs_answer(name: &str) -> String {
    format!("{name} needs your answer — press Esc or switch to External")
}
