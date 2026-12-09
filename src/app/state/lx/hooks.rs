//! lx 运行时 Hook 状态机（300ms 显露门限）、持久化卡片视图与 `/hooks` 两级浏览面板。

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::slash::PanelWindow;
use crate::chat::hooks::{
    HookExecutionMode, HookHandlerType, HookOutputEntry, HookRunStatus, HookRunSummary,
};
use crate::config::hooks::{HookEventName, HookListEntry, HookSource, HookTrustStatus};
use crate::db::chat::HookEventRecord;

/// 同步 Hook 超过 300ms 才在历史区显式占行，避免瞬间完成导致视觉闪烁。
pub const HOOK_REVEAL_DELAY_MS: u64 = 300;

/// 内存中正在运行的同步 Hook 阶段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveHookPhase {
    /// 启动不足 300ms：不在历史区占行，仅驱动底部 `chat_bar` 的 `statusMessage`。
    PendingReveal { started_at_ms: u64 },
    /// 已运行 >= 300ms：历史区尾部显示呼吸态 `◇ Hook running · <Event>`。
    VisibleRunning { revealed_at_ms: u64 },
}

/// 一条内存中的同步 Hook 运行实例。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveHookRun {
    pub run_id: String,
    pub event_name: HookEventName,
    pub handler_type: HookHandlerType,
    pub source_label: String,
    pub status_message: Option<String>,
    pub started_at_ms: u64,
    pub phase: LiveHookPhase,
}

impl LiveHookRun {
    /// 是否已在历史区占据可见行。
    pub fn is_history_visible(&self) -> bool {
        matches!(self.phase, LiveHookPhase::VisibleRunning { .. })
    }

    /// 是否仍在活动运行中。
    pub fn is_running(&self) -> bool {
        true
    }
}

/// 一条已持久化到 SQLite 的可见 Hook 时间线卡片视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookEventView {
    pub id: String,
    pub sequence: i64,
    pub event_name: HookEventName,
    pub event_label: String,
    pub handler_type: HookHandlerType,
    pub source: HookSource,
    pub source_label: String,
    pub status: HookRunStatus,
    pub status_message: Option<String>,
    pub summary_text: String,
    pub executed_content: String,
    pub entries: Vec<HookOutputEntry>,
    pub has_injected_context: bool,
    pub visible: bool,
    pub duration_ms: u64,
    pub created_at_ms: i64,
    pub message_id: Option<String>,
    pub step_position: Option<i64>,
    pub target_summary: Option<String>,
    pub trigger_detail: Option<String>,
    pub tool_call_id: Option<String>,
}

impl HookEventView {
    /// 是否处于异常终态（`Blocked` / `Failed` / `Stopped`）。
    pub fn is_anomalous(&self) -> bool {
        !matches!(self.status, HookRunStatus::Completed)
    }

    /// 从数据库记录构造展示视图。
    pub fn from_record(record: &HookEventRecord) -> Self {
        let event_name =
            HookEventName::parse_name(&record.event_name).unwrap_or(HookEventName::PreToolUse);
        let handler_type =
            HookHandlerType::parse(&record.handler_type).unwrap_or(HookHandlerType::Command);
        let source = match record.source.trim() {
            "project_local" => HookSource::ProjectLocal,
            "repo" => HookSource::Repo,
            _ => HookSource::User,
        };
        let status = HookRunStatus::parse(&record.status).unwrap_or(HookRunStatus::Completed);
        let entries: Vec<HookOutputEntry> =
            serde_json::from_str(&record.entries_json).unwrap_or_default();
        let injected = record
            .injected_context
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty());
        let has_injected_context = injected.is_some();
        let summary_trimmed = record.summary_text.trim();
        let executed_content = match (summary_trimmed.is_empty(), injected) {
            (false, Some(ctx)) if summary_trimmed != ctx => {
                format!("{summary_trimmed}\n\n{ctx}")
            }
            (false, _) => summary_trimmed.to_string(),
            (true, Some(ctx)) => ctx.to_string(),
            (true, None) => String::new(),
        };
        let detail: crate::db::chat::HookEventDetail = record
            .detail_json
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        Self {
            id: record.id.clone(),
            sequence: record.sequence,
            event_name,
            event_label: record.event_name.clone(),
            handler_type,
            source,
            source_label: record.source_label.clone(),
            status,
            status_message: record.status_message.clone(),
            summary_text: record.summary_text.clone(),
            executed_content,
            entries,
            has_injected_context,
            visible: record.visible,
            duration_ms: record.duration_ms,
            created_at_ms: record.created_at_ms,
            message_id: record.message_id.clone(),
            step_position: record.step_position,
            target_summary: detail.target_summary,
            trigger_detail: detail.trigger_detail,
            tool_call_id: detail.tool_call_id,
        }
    }
}

/// 窗格级 Hook 运行与卡片状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LxHooksState {
    /// 内存中正在运行的同步 Hook。
    pub live_runs: Vec<LiveHookRun>,
    /// 已持久化的消息级可见 Hook 卡片（`message_id` 为空，按 `sequence` 升序）。
    pub events: Vec<HookEventView>,
    /// 展开的卡片 `external_id` 集合（默认折叠前 2 行；含内联与消息级卡片）。
    pub expanded: BTreeSet<String>,
    /// 当前工作区未信任/已修改的仓库 Hook 数量。
    pub pending_review_count: usize,
    /// 当前待审查仓库 Hook 的聚合指纹（会话内仅弹窗一次）。
    pub pending_review_fingerprint: Option<String>,
}

impl LxHooksState {
    /// 工具卡片挂载 Hook 子树展开键前缀（存于 `expanded` 集合内）。
    pub const TOOL_HOOKS_PREFIX: &str = "tool_hooks:";

    /// 指定工具调用的挂载 Hook 子树是否处于展开态。
    pub fn tool_hooks_expanded(&self, call_id: &str) -> bool {
        if call_id.is_empty() {
            return false;
        }
        self.expanded
            .contains(&format!("{}{call_id}", Self::TOOL_HOOKS_PREFIX))
    }

    /// 切换指定工具调用的挂载 Hook 子树展开态，返回切换后的状态。
    pub fn toggle_tool_hooks(&mut self, call_id: &str) -> bool {
        if call_id.is_empty() {
            return false;
        }
        let key = format!("{}{call_id}", Self::TOOL_HOOKS_PREFIX);
        if self.expanded.remove(&key) {
            false
        } else {
            self.expanded.insert(key);
            true
        }
    }

    /// 切换/新建会话时清理会话级运行态与卡片，保留工作区级的待审查计数。
    pub fn reset_session(&mut self) {
        self.live_runs.clear();
        self.events.clear();
        self.expanded.clear();
    }

    /// 历史区是否存在可见内容（供 `has_history_content` 判定）。
    pub fn is_empty(&self) -> bool {
        !self.has_visible_live_runs() && !self.events.iter().any(|event| event.visible)
    }

    /// 是否存在历史区可见的运行中 / `QuietLinger` 条目。
    pub fn has_visible_live_runs(&self) -> bool {
        self.live_runs.iter().any(LiveHookRun::is_history_visible)
    }

    /// 是否存在任意需要定时器推进的实时条目（含 `<300ms` 的 `PendingReveal`）。
    pub fn has_active_timers(&self) -> bool {
        !self.live_runs.is_empty()
    }

    /// 供 `chat_bar::activity_label()` 展示的当前活动 Hook 状态文案（取最早启动的同步 run）。
    pub fn active_status_message(&self) -> Option<String> {
        let run = self.live_runs.iter().find(|run| run.is_running())?;
        if let Some(msg) = run
            .status_message
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            return Some(msg.to_string());
        }
        Some(format!("Running {} hook...", run.event_name.pascal_name()))
    }

    /// 同步 Hook 开始执行：加入 `PendingReveal` 队列，不立即占用历史区行数。
    pub fn start_run(&mut self, summary: &HookRunSummary, now_ms: u64) -> bool {
        if summary.execution_mode != HookExecutionMode::Sync {
            return false;
        }
        if self
            .live_runs
            .iter()
            .any(|run| run.run_id == summary.run_id)
        {
            return false;
        }
        self.live_runs.push(LiveHookRun {
            run_id: summary.run_id.clone(),
            event_name: summary.event_name,
            handler_type: summary.handler_type,
            source_label: summary.source_label.clone(),
            status_message: summary.status_message.clone(),
            started_at_ms: now_ms,
            phase: LiveHookPhase::PendingReveal {
                started_at_ms: now_ms,
            },
        });
        true
    }

    /// 同步 Hook 执行完成：立即移除运行态条目，交由终态卡片呈现。
    pub fn complete_run(&mut self, summary: &HookRunSummary, _now_ms: u64) -> bool {
        let Some(pos) = self
            .live_runs
            .iter()
            .position(|run| run.run_id == summary.run_id)
        else {
            return false;
        };
        self.live_runs.remove(pos);
        true
    }

    /// 定时器推进：300ms 后显露呼吸态卡片。
    pub fn tick(&mut self, now_ms: u64) -> bool {
        let mut changed = false;
        for run in &mut self.live_runs {
            if let LiveHookPhase::PendingReveal { started_at_ms } = run.phase
                && now_ms.saturating_sub(started_at_ms) >= HOOK_REVEAL_DELAY_MS
            {
                run.phase = LiveHookPhase::VisibleRunning {
                    revealed_at_ms: now_ms,
                };
                changed = true;
            }
        }
        changed
    }

    /// 计算下一处防闪烁状态转换的时间戳（UTC 毫秒）。
    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.live_runs
            .iter()
            .filter_map(|run| match run.phase {
                LiveHookPhase::PendingReveal { started_at_ms } => {
                    Some(started_at_ms.saturating_add(HOOK_REVEAL_DELAY_MS))
                }
                LiveHookPhase::VisibleRunning { .. } => None,
            })
            .min()
    }

    /// 替换持久化的消息级 Hook 卡片列表（按 `sequence` 升序）。
    pub fn replace_events(&mut self, mut next: Vec<HookEventView>) {
        next.sort_by_key(|event| event.sequence);
        self.events = next;
    }

    /// 插入或更新一条刚落库的消息级 Hook 事件。
    pub fn upsert_persisted_event(&mut self, view: HookEventView) -> bool {
        if let Some(existing) = self.events.iter_mut().find(|item| item.id == view.id) {
            if *existing == view {
                return false;
            }
            *existing = view;
        } else {
            self.events.push(view);
            self.events.sort_by_key(|event| event.sequence);
        }
        true
    }

    /// 切换指定持久化 Hook 卡片的展开状态（仅在消息级卡片存在时生效）。
    pub fn toggle_expanded(&mut self, event_id: &str) -> bool {
        if !self
            .events
            .iter()
            .any(|event| event.visible && event.id == event_id)
        {
            return false;
        }
        self.toggle_expanded_unchecked(event_id);
        true
    }

    /// 直接切换指定 Hook 卡片 ID 的展开状态（用于内联或消息级卡片）。
    pub fn toggle_expanded_unchecked(&mut self, event_id: &str) {
        if !self.expanded.remove(event_id) {
            self.expanded.insert(event_id.to_string());
        }
    }
}

/// 按工作区/仓库根缓存的 Hook 目录快照（由事件层同步写入 `AppState`）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HooksCatalogSnapshot {
    pub repo_root: Option<PathBuf>,
    pub entries: Vec<HookListEntry>,
    pub warnings: Vec<String>,
    pub pending_review_count: usize,
    pub pending_review_fingerprint: Option<String>,
}

/// `/hooks` 两级浏览面板当前页面。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HooksPanelStage {
    /// 第一级：14 个生命周期事件概览（已配置事件置顶）。
    Events,
    /// 第二级：某事件下的全部已发现 handler 条目。
    Handlers(HookEventName),
}

/// `/hooks` 第一级事件列表的一行摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HooksEventRow {
    pub event: HookEventName,
    pub total: usize,
    pub active: usize,
    pub review_needed: usize,
}

/// `/hooks` 窗格内联浏览与管理面板状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HooksPanel {
    pub stage: HooksPanelStage,
    pub entries: Vec<HookListEntry>,
    pub warnings: Vec<String>,
    pub event_rows: Vec<HooksEventRow>,
    pub handler_indices: Vec<usize>,
    pub window: PanelWindow,
}

impl Default for HooksPanel {
    fn default() -> Self {
        Self::new(Vec::new(), Vec::new())
    }
}

impl HooksPanel {
    /// 构造初始 `/hooks` 面板（停在 `Events` 页，有配置事件排前）。
    pub fn new(entries: Vec<HookListEntry>, warnings: Vec<String>) -> Self {
        let mut panel = Self {
            stage: HooksPanelStage::Events,
            entries,
            warnings,
            event_rows: Vec::new(),
            handler_indices: Vec::new(),
            window: PanelWindow::new(0),
        };
        panel.rebuild_rows();
        panel
    }

    /// 目录更新时原地刷新，尽量保持当前页与高亮位置。
    pub fn sync_catalog(&mut self, entries: Vec<HookListEntry>, warnings: Vec<String>) {
        let prev_event = self.active_event();
        let prev_key = self.active_handler().map(|entry| entry.key.clone());
        self.entries = entries;
        self.warnings = warnings;
        self.rebuild_rows();
        match self.stage {
            HooksPanelStage::Events => {
                if let Some(event) = prev_event
                    && let Some(pos) = self.event_rows.iter().position(|row| row.event == event)
                {
                    self.window.set_active(pos);
                }
            }
            HooksPanelStage::Handlers(_) => {
                if let Some(key) = prev_key
                    && let Some(pos) = self.handler_indices.iter().position(|&idx| {
                        self.entries.get(idx).is_some_and(|entry| entry.key == key)
                    })
                {
                    self.window.set_active(pos);
                }
            }
        }
        self.clamp_window();
    }

    /// 进入当前高亮事件对应的 `Handlers(event)` 页。
    pub fn enter_selected_event(&mut self) -> bool {
        let HooksPanelStage::Events = self.stage else {
            return false;
        };
        let Some(row) = self.event_rows.get(self.window.active) else {
            return false;
        };
        self.stage = HooksPanelStage::Handlers(row.event);
        self.window = PanelWindow::new(0);
        self.rebuild_rows();
        true
    }

    /// 从 `Handlers(event)` 返回 `Events` 页并恢复该事件高亮。
    pub fn back_to_events(&mut self) -> bool {
        let HooksPanelStage::Handlers(event) = self.stage else {
            return false;
        };
        self.stage = HooksPanelStage::Events;
        self.rebuild_rows();
        let pos = self
            .event_rows
            .iter()
            .position(|row| row.event == event)
            .unwrap_or(0);
        self.window = PanelWindow::new(pos);
        true
    }

    /// 当前页条目数。
    pub fn item_count(&self) -> usize {
        match self.stage {
            HooksPanelStage::Events => self.event_rows.len(),
            HooksPanelStage::Handlers(_) => self.handler_indices.len(),
        }
    }

    /// 当前高亮的事件（`Events` 页取高亮行，`Handlers` 页取所属事件）。
    pub fn active_event(&self) -> Option<HookEventName> {
        match self.stage {
            HooksPanelStage::Events => self.event_rows.get(self.window.active).map(|row| row.event),
            HooksPanelStage::Handlers(event) => Some(event),
        }
    }

    /// 当前高亮的 handler 条目（仅 `Handlers` 页有效）。
    pub fn active_handler(&self) -> Option<&HookListEntry> {
        let HooksPanelStage::Handlers(_) = self.stage else {
            return None;
        };
        let &idx = self.handler_indices.get(self.window.active)?;
        self.entries.get(idx)
    }

    /// `Handlers` 页的有序条目切片。
    pub fn visible_handlers(&self) -> Vec<&HookListEntry> {
        self.handler_indices
            .iter()
            .filter_map(|&idx| self.entries.get(idx))
            .collect()
    }

    fn rebuild_rows(&mut self) {
        let mut configured = Vec::new();
        let mut empty = Vec::new();
        for event in HookEventName::ALL {
            let mut total = 0usize;
            let mut active = 0usize;
            let mut review_needed = 0usize;
            for entry in &self.entries {
                if entry.event_name == event {
                    total += 1;
                    if entry.runnable {
                        active += 1;
                    }
                    if entry.source == HookSource::Repo
                        && entry.trust_status != HookTrustStatus::Trusted
                    {
                        review_needed += 1;
                    }
                }
            }
            let row = HooksEventRow {
                event,
                total,
                active,
                review_needed,
            };
            if total > 0 {
                configured.push(row);
            } else {
                empty.push(row);
            }
        }
        configured.extend(empty);
        self.event_rows = configured;

        if let HooksPanelStage::Handlers(event) = self.stage {
            self.handler_indices = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry.event_name == event)
                .map(|(idx, _)| idx)
                .collect();
        } else {
            self.handler_indices.clear();
        }
        self.clamp_window();
    }

    fn clamp_window(&mut self) {
        self.window.clamp(self.item_count());
    }
}
