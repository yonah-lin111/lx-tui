//! lx 运行时 Hook 状态机（300ms/600ms 防闪烁）、持久化卡片视图与 `/hooks` 两级浏览面板。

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
/// 已露出呼吸态卡片后若静默完成，至少保留至满 600ms 再自动消失。
pub const QUIET_HOOK_MIN_VISIBLE_MS: u64 = 600;

/// 内存中正在运行或处于短暂停留的同步 Hook 阶段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveHookPhase {
    /// 启动不足 300ms：不在历史区占行，仅驱动底部 `chat_bar` 的 `statusMessage`。
    PendingReveal { started_at_ms: u64 },
    /// 已运行 >= 300ms：历史区尾部显示呼吸态 `◇ Hook running · <Event>`。
    VisibleRunning { revealed_at_ms: u64 },
    /// 静默完成但展示不足 600ms：短暂停留防闪现，到期自动移除不留卡片。
    QuietLinger { remove_at_ms: u64 },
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
        matches!(
            self.phase,
            LiveHookPhase::VisibleRunning { .. } | LiveHookPhase::QuietLinger { .. }
        )
    }

    /// 是否仍在活动运行中（非 `QuietLinger`）。
    pub fn is_running(&self) -> bool {
        !matches!(self.phase, LiveHookPhase::QuietLinger { .. })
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
    pub entries: Vec<HookOutputEntry>,
    pub visible: bool,
    pub duration_ms: u64,
    pub created_at_ms: i64,
}

impl HookEventView {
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
            entries,
            visible: record.visible,
            duration_ms: record.duration_ms,
            created_at_ms: record.created_at_ms,
        }
    }
}

/// 窗格级 Hook 运行与卡片状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LxHooksState {
    /// 内存中正在运行或处于 `QuietLinger` 的同步 Hook。
    pub live_runs: Vec<LiveHookRun>,
    /// 已持久化的可见 Hook 卡片（按 `sequence` 升序）。
    pub events: Vec<HookEventView>,
    /// 展开的卡片 `external_id` 集合（默认折叠前 2 行）。
    pub expanded: BTreeSet<String>,
    /// 当前工作区未信任/已修改的仓库 Hook 数量。
    pub pending_review_count: usize,
    /// 当前待审查仓库 Hook 的聚合指纹（会话内仅弹窗一次）。
    pub pending_review_fingerprint: Option<String>,
}

impl LxHooksState {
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

    /// 同步 Hook 执行完成：按展示时长与是否留卡决策移除或进入 `QuietLinger`。
    pub fn complete_run(&mut self, summary: &HookRunSummary, now_ms: u64) -> bool {
        let Some(pos) = self
            .live_runs
            .iter()
            .position(|run| run.run_id == summary.run_id)
        else {
            return false;
        };
        if summary.should_show_card() {
            self.live_runs.remove(pos);
            return true;
        }
        let phase = self.live_runs[pos].phase.clone();
        match phase {
            LiveHookPhase::PendingReveal { .. } => {
                // 不足 300ms 静默完成：直接移除，零闪烁。
                self.live_runs.remove(pos);
            }
            LiveHookPhase::VisibleRunning { revealed_at_ms } => {
                let min_end = revealed_at_ms.saturating_add(QUIET_HOOK_MIN_VISIBLE_MS);
                if now_ms < min_end {
                    self.live_runs[pos].phase = LiveHookPhase::QuietLinger {
                        remove_at_ms: min_end,
                    };
                } else {
                    self.live_runs.remove(pos);
                }
            }
            LiveHookPhase::QuietLinger { .. } => {}
        }
        true
    }

    /// 定时器推进：300ms 后显露呼吸态卡片，600ms 停留期满后清理 `QuietLinger`。
    pub fn tick(&mut self, now_ms: u64) -> bool {
        let mut changed = false;
        let mut i = 0;
        while i < self.live_runs.len() {
            match self.live_runs[i].phase {
                LiveHookPhase::PendingReveal { started_at_ms } => {
                    if now_ms.saturating_sub(started_at_ms) >= HOOK_REVEAL_DELAY_MS {
                        self.live_runs[i].phase = LiveHookPhase::VisibleRunning {
                            revealed_at_ms: now_ms,
                        };
                        changed = true;
                    }
                    i += 1;
                }
                LiveHookPhase::QuietLinger { remove_at_ms } => {
                    if now_ms >= remove_at_ms {
                        self.live_runs.remove(i);
                        changed = true;
                    } else {
                        i += 1;
                    }
                }
                LiveHookPhase::VisibleRunning { .. } => {
                    i += 1;
                }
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
                LiveHookPhase::QuietLinger { remove_at_ms } => Some(remove_at_ms),
                LiveHookPhase::VisibleRunning { .. } => None,
            })
            .min()
    }

    /// 替换持久化的 Hook 卡片列表（按 `sequence` 升序）。
    pub fn replace_events(&mut self, mut next: Vec<HookEventView>) {
        next.sort_by_key(|event| event.sequence);
        self.events = next;
        self.expanded
            .retain(|id| self.events.iter().any(|event| &event.id == id));
    }

    /// 插入或更新一条刚落库的 Hook 事件。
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

    /// 切换指定持久化 Hook 卡片的展开状态。
    pub fn toggle_expanded(&mut self, event_id: &str) -> bool {
        if !self
            .events
            .iter()
            .any(|event| event.visible && event.id == event_id)
        {
            return false;
        }
        if !self.expanded.remove(event_id) {
            self.expanded.insert(event_id.to_string());
        }
        true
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
