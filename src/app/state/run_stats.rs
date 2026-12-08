//! 进程运行期间的操作计数、独立会话追踪与退出统计卡片数据模型。
//!
//! 保持纯内存与无 IO 依赖：时间戳仅来自 `std::time`，退出前由 `db` 与 `event` 层只读装配。

use std::collections::BTreeSet;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 进程启动时刻的 Unix 毫秒时间戳；系统时钟早于纪元时兜底返回 0。
fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
}

/// 当前进程运行周期内的操作与会话统计（纯内存，不落库）。
#[derive(Debug, Clone)]
pub struct RunStats {
    /// 进程启动单调时钟（计算精确运行时长）。
    pub started_at: Instant,
    /// 进程启动 Unix 毫秒时间戳（供退出前查询 SQLite 时间窗口用）。
    pub started_at_ms: i64,
    // ===== lx-tui 工作区操作新增统计 =====
    pub prompts_created: usize,
    pub prompt_pages_created: usize,
    pub prompt_folders_created: usize,
    pub docs_created: usize,
    pub doc_folders_created: usize,
    pub todos_created: usize,
    pub todos_completed: usize,
    pub tabs_created: usize,
    pub panes_split: usize,
    // ===== 独立 lx 会话追踪（用于防多开串数据与 Resume 提示）=====
    pub touched_sessions: BTreeSet<String>,
    pub last_session_id: Option<String>,
}

impl Default for RunStats {
    fn default() -> Self {
        Self {
            started_at: Instant::now(),
            started_at_ms: now_unix_ms(),
            prompts_created: 0,
            prompt_pages_created: 0,
            prompt_folders_created: 0,
            docs_created: 0,
            doc_folders_created: 0,
            todos_created: 0,
            todos_completed: 0,
            tabs_created: 0,
            panes_split: 0,
            touched_sessions: BTreeSet::new(),
            last_session_id: None,
        }
    }
}

impl RunStats {
    /// 自进程启动至今的精确运行时长。
    pub fn elapsed(&self) -> Duration {
        self.started_at.elapsed()
    }

    /// 登记本进程触达的本地会话 ID（忽略空串或纯空白字符串），并更新最近活跃会话 ID。
    pub fn record_touched_session(&mut self, session_id: impl Into<String>) {
        let raw = session_id.into();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        let normalized = if trimmed.len() == raw.len() {
            raw
        } else {
            trimmed.to_string()
        };
        self.touched_sessions.insert(normalized.clone());
        self.last_session_id = Some(normalized);
    }

    /// 按字典序返回已去重的触达会话 ID 列表。
    pub fn touched_session_list(&self) -> Vec<String> {
        self.touched_sessions.iter().cloned().collect()
    }

    /// 提取供退出卡片展示的工作区与内容新增操作摘要。
    pub fn to_activity_summary(&self) -> RunActivitySummary {
        RunActivitySummary {
            prompts_created: self.prompts_created,
            prompt_pages_created: self.prompt_pages_created,
            prompt_folders_created: self.prompt_folders_created,
            docs_created: self.docs_created,
            doc_folders_created: self.doc_folders_created,
            todos_created: self.todos_created,
            todos_completed: self.todos_completed,
            tabs_created: self.tabs_created,
            panes_split: self.panes_split,
        }
    }
}

/// 退出卡片的工作区操作与内容新增计数摘要。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunActivitySummary {
    pub prompts_created: usize,
    pub prompt_pages_created: usize,
    pub prompt_folders_created: usize,
    pub docs_created: usize,
    pub doc_folders_created: usize,
    pub todos_created: usize,
    pub todos_completed: usize,
    pub tabs_created: usize,
    pub panes_split: usize,
}

impl RunActivitySummary {
    /// 是否所有操作新增计数均为零。
    pub fn is_empty(&self) -> bool {
        self.prompts_created == 0
            && self.prompt_pages_created == 0
            && self.prompt_folders_created == 0
            && self.docs_created == 0
            && self.doc_folders_created == 0
            && self.todos_created == 0
            && self.todos_completed == 0
            && self.tabs_created == 0
            && self.panes_split == 0
    }
}

/// 退出前汇总的单模型用量条目。
#[derive(Debug, Clone, PartialEq)]
pub struct RunModelUsage {
    pub model: String,
    pub requests: usize,
    pub total_cost_usd: Option<f64>,
}

/// 退出前从 SQLite 汇总的 lx 使用量快照。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunUsageSnapshot {
    pub sessions: usize,
    pub turns: usize,
    pub tool_calls: usize,
    pub requests: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub total_cost_usd: Option<f64>,
    /// 按成本降序（无成本按请求数降序）的 Top 模型列表（最多取前 2 个用于展示）。
    pub top_models: Vec<RunModelUsage>,
}

impl RunUsageSnapshot {
    /// 是否没有任何会话、轮次、工具调用、请求与 Token 消耗。
    pub fn is_empty(&self) -> bool {
        self.sessions == 0
            && self.turns == 0
            && self.tool_calls == 0
            && self.requests == 0
            && self.total_tokens() == 0
            && self.cache_read_tokens == 0
            && self.cache_write_tokens == 0
    }

    /// 总消耗 Token（`input_tokens` 已含 `cache_read_tokens` + `cache_write_tokens`，与 `usage_log` 同口径）。
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }
}

/// 传递给 `ui::exit_summary::format_exit_summary` 的只读展示快照。
#[derive(Debug, Clone, PartialEq)]
pub struct ExitSummaryData {
    pub standalone: bool,
    pub version: &'static str,
    pub duration: Duration,
    pub activity: RunActivitySummary,
    pub usage: RunUsageSnapshot,
    /// 独立 lx 模式下的最近活跃会话 ID（用于生成 `Resume · lx chat --session <id>`）。
    pub resume_session_id: Option<String>,
    /// 折叠自 `ExitCleanupReport` 的紧凑释放项（如 `["2 PTY", "web", "db flushed"]`）。
    pub released_items: Vec<String>,
    /// 本地共享 Daemon 退出时状态摘要（如 `"running · pid 123 · port 456 · idle (auto-exits in 120s)"`）。
    pub daemon_status: Option<String>,
}

#[cfg(test)]
mod tests;
