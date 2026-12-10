//! 本地共享 Daemon 的客户端 UI 状态（纯数据，无 IO）。

use std::collections::{HashMap, HashSet};

use crate::daemon::{SessionActivitySummary, SessionRunStatus};

/// 跨终端/后台会话运行状态与 Daemon 连接视图。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DaemonUiState {
    /// 客户端是否启用了本地共享 Daemon 桥接（区别于纯本地/无盘模式；SSE 短暂重连期间保持 `true`）。
    pub enabled: bool,
    /// SSE 事件流当前是否已连接。
    pub connected: bool,
    /// 当前是否连接到了旧版本指纹的活跃 Daemon（版本漂移告警状态）。
    pub version_drift: bool,
    /// 是否已向用户展示过一次版本漂移提示（避免重连刷屏）。
    pub drift_notified: bool,
    /// 最新处理的 Daemon 单调事件序号。
    pub last_seq: u64,
    /// 当前连接的 Daemon 进程 PID（重启导致 PID 变更时重置 `last_seq` 防止丢弃新事件）。
    pub daemon_pid: Option<u32>,
    /// 全局所有运行中 / 待审批 / 待提问的会话状态表（按 `session_id` 索引）。
    pub active_sessions: HashMap<String, SessionActivitySummary>,
    /// 已弹出过后台阻塞提醒 toast 的 `request_id` 集合（防止重连水合重复提示）。
    pub notified_requests: HashSet<String>,
    /// Daemon 侧各会话当前运行中的后台 Shell 进程数（与本地 `!cmd` 进程数合并展示）。
    pub session_process_counts: HashMap<String, usize>,
}

impl DaemonUiState {
    /// 查询某会话当前的实时运行/等待态；空闲返回 `None`。
    pub fn status_for(&self, session_id: &str) -> Option<SessionRunStatus> {
        self.active_sessions.get(session_id).map(|s| s.status)
    }

    /// 以权威活跃快照替换 `active_sessions` 并推进 `last_seq`。
    pub fn replace_active(&mut self, seq: u64, sessions: Vec<SessionActivitySummary>) {
        self.last_seq = self.last_seq.max(seq);
        self.active_sessions.clear();
        for summary in sessions {
            self.active_sessions
                .insert(summary.session_id.clone(), summary);
        }
    }

    /// 是否存在任一处于 `Running` 的全局会话。
    pub fn has_any_running(&self) -> bool {
        self.active_sessions
            .values()
            .any(|s| s.status == SessionRunStatus::Running)
    }

    /// 尝试标记某 `request_id` 已提醒；首次返回 `true`，重复返回 `false`。
    pub fn claim_notification(&mut self, request_id: &str) -> bool {
        self.notified_requests.insert(request_id.to_string())
    }
}
