//! 本地共享后台 Daemon（按 `db_path` 隔离，loopback HTTP + SSE）。
//!
//! 职责边界：
//! - 托管全部本地 `Native` + `Hybrid` 会话执行引擎（主轮、工具、子 Agent、BTW、Compact、
//!   ProcessManager、Pending Ask/Approval、Hooks/MCP），使同进程多窗格与跨 OS 终端实时同步；
//! - 关闭发起终端或执行 `/resume` 切会话时永不中断正在进行的对话；
//! - 零连接且零活跃任务/进程持续空闲 [`DAEMON_IDLE_TIMEOUT_SECS`] 秒后自动退出。

pub mod bus;
pub mod protocol;

pub use bus::{EventFeed, EventSubscription};
pub use protocol::{
    ActiveSessionsResponse, AttentionPrompt, AttentionReply, ClientTurnEnv,
    DAEMON_IDLE_TIMEOUT_SECS, DAEMON_PROTOCOL_VERSION, DaemonEvent, EventEnvelope, FavoriteRequest,
    FavoriteResponse, HealthResponse, LivePartSnapshot, LiveToolSnapshot, LiveTurnSnapshot,
    RenameRequest, SSE_CLIENT_IDLE_TIMEOUT_SECS, SSE_HEARTBEAT_INTERVAL_SECS,
    SSE_SUBSCRIBER_CAPACITY, ServiceInfo, SessionActivitySummary, SessionRunStatus,
    SessionSnapshotResponse, ShutdownRequest, StartTurnRequest, StartTurnResponse, SteerRequest,
};
