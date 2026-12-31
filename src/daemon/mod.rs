//! 本地共享后台 Daemon（按 `db_path` 隔离，loopback HTTP + SSE）。
//!
//! 职责边界：
//! - 托管全部本地 `Native` + `Hybrid` 会话执行引擎（主轮、工具、子 Agent、BTW、Compact、
//!   ProcessManager、Pending Ask/Approval、Hooks/MCP），使同进程多窗格与跨 OS 终端实时同步；
//! - 关闭发起终端或执行 `/resume` 切会话时永不中断正在进行的对话；
//! - 零连接且零活跃任务/进程持续空闲 [`DAEMON_IDLE_TIMEOUT_SECS`] 秒后自动退出。

pub mod bus;
pub mod client;
pub mod coordinator;
pub mod discovery;
pub mod live_state;
pub mod protocol;
pub mod server;
pub mod sse;

pub use bus::{EventFeed, EventSubscription};
pub use client::DaemonClient;
pub use coordinator::{CoordinatorError, ResolveAttentionResult, SessionCoordinator};
pub use discovery::{
    DAEMON_LOCK_FILE_NAME, EnsureOutcome, SERVICE_FILE_NAME, base_url, binary_fingerprint,
    canonical_db_key, daemon_dir_for_db, daemon_dir_for_db_in, daemon_root_dir, daemon_root_dir_in,
    discover_all_daemons, discover_all_daemons_in, discover_daemon, ensure_daemon,
    ensure_daemon_for_console_startup, fetch_active_sessions, fetch_session_snapshot,
    format_daemon_exit_status, format_daemon_startup_notice, generate_bearer_token, health_check,
    read_service_info, remove_service_info, request_drain, request_shutdown, stop_all_daemons,
    stop_daemon, write_service_info_atomic,
};
pub use live_state::{LiveTurnBuffer, LiveWorkModeSnapshot};
pub use protocol::{
    ActiveSessionsResponse, AttentionPrompt, AttentionReply, ClientTurnEnv,
    DAEMON_IDLE_TIMEOUT_SECS, DAEMON_PROTOCOL_VERSION, DaemonEvent, EventEnvelope, FavoriteRequest,
    FavoriteResponse, HealthResponse, LivePartSnapshot, LiveToolSnapshot, LiveTurnSnapshot,
    RenameRequest, SSE_CLIENT_IDLE_TIMEOUT_SECS, SSE_HEARTBEAT_INTERVAL_SECS,
    SSE_SUBSCRIBER_CAPACITY, ServiceInfo, SessionActivitySummary, SessionRunStatus,
    SessionSnapshotResponse, ShutdownRequest, StartTurnRequest, StartTurnResponse, SteerRequest,
    capture_sanitized_client_env,
};
pub use server::{DaemonServerConfig, RunningServer, run_daemon_server, start_server};
pub use sse::{DaemonClientEvent, fold_event_batch, replay_after_snapshot, spawn_sse_subscriber};
