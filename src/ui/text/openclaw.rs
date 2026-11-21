//! OpenClaw / Automation 模式用户可见英文文案。

use crate::openclaw::{OpenClawConnStatus, OpenClawDisconnectReason};

// ===== Slash Commands =====

pub const LX_AGENT_COMMAND_DESC: &str = "Switch active OpenClaw agent";
pub const LX_RESET_COMMAND_DESC: &str = "Reset the current OpenClaw session";
pub const LX_TASKS_COMMAND_DESC: &str = "Open OpenClaw tasks, schedule, and agents";
pub const LX_STOP_COMMAND_DESC: &str = "Stop the active OpenClaw run";

pub const OPENCLAW_AGENT_ACTIVE_TAG: &str = "active";

pub const OPENCLAW_DOT_CONNECTED: &str = "●";
pub const OPENCLAW_DOT_RECONNECTING: &str = "◐";
pub const OPENCLAW_DOT_OFFLINE: &str = "○";
pub const OPENCLAW_RECONNECT_FRAMES: [&str; 4] = ["◐", "◓", "◑", "◒"];

// ===== Welcome Guide =====

pub const OPENCLAW_GUIDE_DISABLED_TITLE: &str = "OpenClaw integration is disabled";
pub const OPENCLAW_GUIDE_DISABLED_BODY: &str =
    "Enable it in Settings → OpenClaw to use Automation mode.";

pub const OPENCLAW_GUIDE_NOT_CONFIGURED_TITLE: &str = "OpenClaw is not configured yet";
pub const OPENCLAW_GUIDE_NOT_CONFIGURED_STEP_1: &str = "1. Install or start OpenClaw locally";
pub const OPENCLAW_GUIDE_NOT_CONFIGURED_STEP_2: &str =
    "2. Open Settings → OpenClaw and click Auto-detect";
pub const OPENCLAW_GUIDE_NOT_CONFIGURED_STEP_3: &str = "3. Save & reconnect";

pub const OPENCLAW_GUIDE_UNREACHABLE_TITLE: &str = "Cannot reach OpenClaw Gateway";
pub const OPENCLAW_GUIDE_UNREACHABLE_HINT: &str =
    "Make sure the local gateway is running: openclaw gateway start";

pub const OPENCLAW_GUIDE_AUTH_FAILED_TITLE: &str = "OpenClaw authentication failed";
pub const OPENCLAW_GUIDE_AUTH_FAILED_HINT: &str = "Gateway token mismatch. Click Auto-detect to refresh the token from ~/.openclaw/openclaw.json.";

pub const OPENCLAW_GUIDE_PROTOCOL_MISMATCH_TITLE: &str = "OpenClaw protocol mismatch";
pub const OPENCLAW_GUIDE_PROTOCOL_MISMATCH_HINT: &str =
    "Upgrade OpenClaw Gateway to a version supporting WebSocket RPC v4.";

pub const OPENCLAW_GUIDE_NETWORK_ERROR_TITLE: &str = "OpenClaw connection lost";
pub const OPENCLAW_GUIDE_NETWORK_ERROR_HINT: &str =
    "Reconnecting automatically to OpenClaw Gateway...";

pub const OPENCLAW_GUIDE_CONNECTING: &str = "Connecting to OpenClaw Gateway...";
pub const OPENCLAW_GUIDE_RECONNECTING: &str = "Reconnecting to OpenClaw Gateway...";

pub const OPENCLAW_BTN_OPEN_SETTINGS: &str = "Open Settings";
pub const OPENCLAW_BTN_AUTO_DETECT: &str = "Auto-detect";
pub const OPENCLAW_BTN_RETRY: &str = "Retry";

/// 按连接状态返回友好的英文引导 `(标题, 提示正文)`。
pub fn openclaw_status_guide(status: &OpenClawConnStatus) -> Option<(&'static str, String)> {
    match status {
        OpenClawConnStatus::Connected => None,
        OpenClawConnStatus::Connecting => Some((OPENCLAW_GUIDE_CONNECTING, String::new())),
        OpenClawConnStatus::Reconnecting { attempt, .. } => Some((
            OPENCLAW_GUIDE_RECONNECTING,
            format!("Reconnect attempt {attempt}..."),
        )),
        OpenClawConnStatus::Disconnected(reason) => Some(match reason {
            OpenClawDisconnectReason::Disabled => (
                OPENCLAW_GUIDE_DISABLED_TITLE,
                OPENCLAW_GUIDE_DISABLED_BODY.to_string(),
            ),
            OpenClawDisconnectReason::NotConfigured => (
                OPENCLAW_GUIDE_NOT_CONFIGURED_TITLE,
                format!(
                    "{OPENCLAW_GUIDE_NOT_CONFIGURED_STEP_1}\n{OPENCLAW_GUIDE_NOT_CONFIGURED_STEP_2}\n{OPENCLAW_GUIDE_NOT_CONFIGURED_STEP_3}"
                ),
            ),
            OpenClawDisconnectReason::GatewayUnreachable { url, .. } => (
                OPENCLAW_GUIDE_UNREACHABLE_TITLE,
                format!("{url} — {OPENCLAW_GUIDE_UNREACHABLE_HINT}"),
            ),
            OpenClawDisconnectReason::AuthFailed { .. } => (
                OPENCLAW_GUIDE_AUTH_FAILED_TITLE,
                OPENCLAW_GUIDE_AUTH_FAILED_HINT.to_string(),
            ),
            OpenClawDisconnectReason::ProtocolMismatch { expected } => (
                OPENCLAW_GUIDE_PROTOCOL_MISMATCH_TITLE,
                format!("Expected protocol v{expected}. {OPENCLAW_GUIDE_PROTOCOL_MISMATCH_HINT}"),
            ),
            OpenClawDisconnectReason::PairingRequired {
                request_id,
                device_id,
                ..
            } => (
                "Device pairing required",
                if let Some(req) = request_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    format!(
                        "Request ID: {req}\nRun on the remote OpenClaw host:\nopenclaw devices approve {req}\nDevice ID: {device_id}"
                    )
                } else {
                    format!(
                        "Approve device {device_id} on the remote OpenClaw host, then click Retry."
                    )
                },
            ),
            OpenClawDisconnectReason::NetworkError { detail } => (
                OPENCLAW_GUIDE_NETWORK_ERROR_TITLE,
                if detail.is_empty() {
                    OPENCLAW_GUIDE_NETWORK_ERROR_HINT.to_string()
                } else {
                    detail.clone()
                },
            ),
        }),
    }
}

// ===== Send Modes & Queue =====

pub const OPENCLAW_SEND_MODE_STEER: &str = "Steer";
pub const OPENCLAW_SEND_MODE_QUEUE: &str = "Queue";
pub const OPENCLAW_SEND_MODE_INTERRUPT: &str = "Interrupt";
pub const OPENCLAW_SEND_MODE_TAB_HINT: &str = "[Tab]";
pub const OPENCLAW_QUEUE_STRIP_HINT: &str = "↑ edit · click list";
pub const OPENCLAW_QUEUE_PANEL_TITLE: &str = "Queued messages";
pub const OPENCLAW_QUEUE_PANEL_FOOTER: &str = "↑↓ select · ↵ edit · del remove · esc close";
pub const OPENCLAW_QUEUE_EMPTY: &str = "No queued messages";

pub fn openclaw_queue_label(index: usize) -> String {
    format!("[queue #{index}]")
}

pub fn openclaw_queue_more(count: usize) -> String {
    format!("+{count} more queued · {OPENCLAW_QUEUE_STRIP_HINT}")
}

// ===== Status Bar Heartbeat / Activity =====

pub const OPENCLAW_STATUS_ONLINE: &str = "OpenClaw";
pub const OPENCLAW_STATUS_OFFLINE: &str = "OpenClaw offline";
pub const OPENCLAW_STATUS_CONNECTING: &str = "Connecting...";
pub const OPENCLAW_STATUS_RECONNECTING: &str = "Reconnecting...";

pub fn openclaw_running_label(count: usize) -> String {
    format!("{count} running")
}

pub fn openclaw_next_cron_label(remaining_ms: i64) -> String {
    let mins = (remaining_ms.max(0) + 59_999) / 60_000;
    if mins <= 1 {
        "cron <1m".to_string()
    } else if mins < 60 {
        format!("cron {mins}m")
    } else {
        let hours = mins / 60;
        let rem = mins % 60;
        if rem == 0 {
            format!("cron {hours}h")
        } else {
            format!("cron {hours}h {rem}m")
        }
    }
}

// ===== 3-Tab /tasks & /agent Panels =====

pub const OPENCLAW_TASKS_PANEL_TITLE: &str = "OpenClaw";
pub const OPENCLAW_TAB_TASKS: &str = "Tasks";
pub const OPENCLAW_TAB_SCHEDULE: &str = "Schedule";
pub const OPENCLAW_TAB_AGENTS: &str = "Agents";
pub const OPENCLAW_SCOPE_CURRENT_AGENT: &str = "Current Agent";
pub const OPENCLAW_SCOPE_ALL: &str = "All OpenClaw";
pub const OPENCLAW_SCOPE_ALL_HOSTS: &str = "All Hosts";
pub const OPENCLAW_TASKS_EMPTY: &str = "No background tasks";
pub const OPENCLAW_SCHEDULE_EMPTY: &str = "No scheduled jobs";
pub const OPENCLAW_AGENTS_EMPTY: &str = "No agents available";
pub const OPENCLAW_TASKS_FOOTER_TASKS: &str =
    "←→ tabs · ↑↓ select · ↵ open · c cancel · r retry · d dismiss · a scope · esc close";
pub const OPENCLAW_TASKS_FOOTER_SCHEDULE: &str =
    "←→ tabs · ↑↓ select · ↵ run · space toggle · h history · d delete · a scope · esc close";
pub const OPENCLAW_TASKS_FOOTER_AGENTS: &str =
    "←→ tabs · ↑↓ select · ↵ switch · c abort · a scope · esc close";
pub const OPENCLAW_TASKS_PANEL_FOOTER: &str = OPENCLAW_TASKS_FOOTER_TASKS;
pub const OPENCLAW_CRON_DELETE_CONFIRM: &str = "Press d again to delete";
pub const OPENCLAW_CRON_PAUSED: &str = "paused";
pub const OPENCLAW_CRON_NO_RUNS: &str = "No recent runs";
pub const OPENCLAW_TASK_DONE_MARK: &str = "○";
pub const OPENCLAW_TASK_FAILED_MARK: &str = "✕";
pub const OPENCLAW_SUBAGENT_PREFIX: &str = "subagent";

pub fn openclaw_current_agent_scope(agent: &str) -> String {
    format!("Current: {agent}")
}

pub fn openclaw_current_host_agent_scope(host: &str, agent: &str) -> String {
    format!("Current: {host}/{agent}")
}

pub fn openclaw_agent_group_header(host: &str) -> String {
    format!("── {host} ──")
}

pub fn openclaw_cron_in_label(remaining_ms: i64) -> String {
    let mins = (remaining_ms.max(0) + 59_999) / 60_000;
    if mins <= 1 {
        "in <1m".to_string()
    } else if mins < 60 {
        format!("in {mins}m")
    } else {
        let hours = mins / 60;
        let rem = mins % 60;
        if rem == 0 {
            format!("in {hours}h")
        } else {
            format!("in {hours}h {rem}m")
        }
    }
}

pub const OPENCLAW_AGENT_PANEL_TITLE: &str = "Agent";
pub const OPENCLAW_AGENT_PANEL_FOOTER: &str = "↑↓ select · ↵ switch · esc close";
pub const OPENCLAW_AGENT_EMPTY: &str = "No agents available";
pub const OPENCLAW_MODEL_EMPTY: &str = "No OpenClaw models available";
pub const OPENCLAW_AGENT_STATE_WORKING: &str = "Working";
pub const OPENCLAW_AGENT_STATE_IDLE: &str = "Idle";

// ===== Notices & Status Badge =====

pub const OPENCLAW_ALERT_PREFIX: &str = "OpenClaw";

pub fn openclaw_notice_label(count: usize) -> String {
    format!("{count} notice")
}

pub fn openclaw_notice_host_offline(host: &str) -> String {
    format!("Target OpenClaw host {host} is offline")
}

// ===== Toasts & Hints =====

pub const OPENCLAW_MAIN_SESSION_PROTECTED: &str =
    "Main session cannot be deleted; use /reset to clear it";
pub const OPENCLAW_SESSION_RESET: &str = "Session reset";
pub const OPENCLAW_SESSION_FORKED: &str = "Forked into new session";
pub const OPENCLAW_SESSION_REWOUND: &str = "Rewound to selected message";
pub const OPENCLAW_REWIND_UNAVAILABLE: &str =
    "Cannot rewind this message (missing OpenClaw entry ID)";
pub const OPENCLAW_OFFLINE_DRAFT_KEPT: &str =
    "OpenClaw is offline; draft kept. Check Settings → OpenClaw.";
pub const OPENCLAW_AUTO_DETECT_NOT_FOUND: &str = "Local ~/.openclaw/openclaw.json not found";
pub const OPENCLAW_AUTO_DETECT_APPLIED: &str = "Detected local OpenClaw config; reconnecting";
pub const OPENCLAW_COMPACT_STARTED: &str = "Compacting OpenClaw session...";
pub const OPENCLAW_COMPACT_DONE: &str = "Session compacted";
pub const OPENCLAW_SESSION_CREATED: &str = "Started new OpenClaw session";
pub const OPENCLAW_STOP_SENT: &str = "Stopping OpenClaw run...";
pub const OPENCLAW_ALERT_NO_LX_PANE: &str = "Switch to an lx pane to open this session";
pub const OPENCLAW_QUEUE_PAUSED_ERROR: &str =
    "Queue paused after run stopped; edit or resend queued messages";
pub const OPENCLAW_NO_SESSION: &str = "No active OpenClaw session";
pub const OPENCLAW_MISSING_SESSION_NEW: &str =
    "Previous session was not found; started a new session";

pub fn openclaw_agent_switched(agent: &str) -> String {
    format!("Switched OpenClaw agent to {agent}")
}

pub fn openclaw_remote_attachment_note(compressed_images: usize, bundled_folders: usize) -> String {
    match (compressed_images, bundled_folders) {
        (0, 0) => String::new(),
        (1, 0) => "Compressed 1 oversized image for remote send".to_string(),
        (n, 0) => format!("Compressed {n} oversized images for remote send"),
        (0, 1) => "Bundled 1 folder for remote send".to_string(),
        (0, m) => format!("Bundled {m} folders for remote send"),
        (n, m) => {
            format!("Compressed {n} image(s) and bundled {m} folder(s) for remote send")
        }
    }
}
