//! `/resume` 历史会话与 `/fork` 分叉节点列表状态及相对时间格式化（从 `slash.rs` 拆分）。

use std::collections::{HashMap, HashSet};

use crate::daemon::{SessionActivitySummary, SessionRunStatus};

use super::{PanelWindow, best_score, command_score};

/// `/resume` 历史列表条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub session_id: String,
    pub title: String,
    /// `active` / `closed`。
    pub status: String,
    /// 本地会话入口模式（`native` / `hybrid`）；AI Web / Automation 远端会话为 None。
    pub entry_mode: Option<String>,
    pub updated_at_ms: i64,
    /// 是否收藏（DB v49，仅本地 Native / Hybrid 会话支持）。
    pub is_favorite: bool,
    /// 收藏时刻（UTC 毫秒）；未收藏为 None。
    pub favorited_at_ms: Option<i64>,
    /// 来自本地共享 Daemon 或进程内活跃流的实时运行/等待态（驱动 `/resume` 左侧状态槽）。
    pub live_status: Option<SessionRunStatus>,
}

/// 超过该时长改用绝对日期（对齐 opencode 的"近期相对、久远绝对"）。
const RELATIVE_TIME_LIMIT_MS: i64 = 7 * 24 * 60 * 60 * 1000;

impl HistoryEntry {
    /// 右侧时间列：7 天内相对时间（`just now` / `5m ago` / `3h ago` / `2d ago`），
    /// 更早显示 `YYYY-MM-DD`。`now_ms` 由渲染层传入（`ui/` 不自己取系统时间）。
    ///
    /// 未来时间戳（时钟回拨）按 `just now` 处理，不显示负数。
    pub fn time_label(&self, now_ms: i64) -> String {
        relative_time_label(self.updated_at_ms, now_ms)
    }

    /// 本地会话模式标签（`Native` / `Hybrid`）；远端会话返回 None。
    pub fn mode_label(&self) -> Option<&'static str> {
        match self.entry_mode.as_deref() {
            Some("hybrid") => Some(crate::ui::text::LX_ENTRY_HYBRID),
            Some("native") => Some(crate::ui::text::LX_ENTRY_NATIVE),
            _ => None,
        }
    }

    /// 是否支持收藏功能（仅本地 Native / Hybrid 会话开放收藏）。
    pub fn supports_favorite(&self) -> bool {
        self.entry_mode.is_some()
    }

    /// `/resume` 右端标签：本地会话展示 `[Hybrid] [5m ago]` / `[Native] [5m ago]`，远端维持 `5m ago`（外层包 `[5m ago]`）。
    pub fn tag_label(&self, now_ms: i64) -> String {
        let time = self.time_label(now_ms);
        match self.mode_label() {
            Some(mode) => format!("[{mode}] [{time}]"),
            None => time,
        }
    }
}

/// 相对时间列文案：7 天内相对、更早绝对日期；未来时间按 `just now`。
pub(super) fn relative_time_label(ms: i64, now_ms: i64) -> String {
    let elapsed = now_ms.saturating_sub(ms);
    if elapsed < 60_000 {
        return "just now".to_string();
    }
    if elapsed < 60 * 60 * 1000 {
        return format!("{}m ago", elapsed / 60_000);
    }
    if elapsed < 24 * 60 * 60 * 1000 {
        return format!("{}h ago", elapsed / (60 * 60 * 1000));
    }
    if elapsed < RELATIVE_TIME_LIMIT_MS {
        return format!("{}d ago", elapsed / (24 * 60 * 60 * 1000));
    }
    format_date(ms)
}

/// 由 UTC 毫秒时间戳格式化为 `YYYY-MM-DD`（不引入时区依赖）。
pub(super) fn format_date(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// 自 1970-01-01 起的天数 → 公历年月日（Howard Hinnant 的 civil_from_days）。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = u32::try_from(day_of_year - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let month = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// `/resume` 历史面板。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryPanel {
    pub entries: Vec<HistoryEntry>,
    /// 列表是否仍在后台拉取中。
    pub loading: bool,
    /// 当前窗格已绑定的会话在 `entries` 中的索引（行首 `❯` 与底色标记）。
    pub current: Option<usize>,
    /// 计算相对时间的"现在"（UTC 毫秒），由事件循环每轮 `tick` 刷新。
    pub now_ms: i64,
    /// 窗口状态（高亮/锚点/显式视口）。
    pub window: PanelWindow,
    /// 过滤词（输入框全文快照）；空表示不过滤。
    pub filter: String,
    /// 过滤后的条目索引视图（按分数排序）；空过滤时为恒等序列。
    pub filtered: Vec<usize>,
}

impl HistoryPanel {
    /// 按 `query` 重算 `filtered`：匹配**标题或会话 id**，按分数降序、同分保持原序。
    pub fn refilter(&mut self, query: &str) {
        if self.filter != query {
            self.filter = query.to_string();
            self.window = PanelWindow::default();
        }
        if query.trim().is_empty() {
            self.filtered = (0..self.entries.len()).collect();
            self.clamp_window();
            return;
        }
        let query = query.trim().to_lowercase();
        let mut scored: Vec<(u32, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let mode = entry.mode_label().unwrap_or("");
                best_score(&[&entry.title, &entry.session_id, mode], &query)
                    .map(|score| (score, index))
            })
            .collect();
        scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
        self.filtered = scored.into_iter().map(|(_, index)| index).collect();
        self.clamp_window();
    }

    /// 过滤后可见的条目（按视图顺序）；供渲染与命中共用。
    pub fn visible(&self) -> Vec<&HistoryEntry> {
        self.filtered
            .iter()
            .filter_map(|index| self.entries.get(*index))
            .collect()
    }

    /// 高亮项在 `entries` 中的真实索引（供采纳/复制/编辑读取数据）。
    pub fn active_entry(&self) -> Option<&HistoryEntry> {
        self.filtered
            .get(self.window.active)
            .and_then(|index| self.entries.get(*index))
    }

    /// 高亮项对应的 `entries` 索引（供 `current` 标记换算）。
    pub fn active_entry_index(&self) -> Option<usize> {
        self.filtered.get(self.window.active).copied()
    }

    /// 可见项数变化后把窗口三索引钳进新范围。
    pub fn clamp_window(&mut self) {
        self.window.clamp(self.filtered.len());
    }

    /// 过滤为空（有过滤词但无命中）——与「真的没有会话」不同，渲染要区分提示。
    pub fn is_filter_empty(&self) -> bool {
        !self.filter.trim().is_empty() && self.filtered.is_empty()
    }

    /// 无过滤词且存在至少一条收藏条目时，启用 `Favorites` / `Recent` 分组视图。
    pub fn has_favorite_sections(&self) -> bool {
        self.filter.trim().is_empty()
            && self
                .filtered
                .iter()
                .filter_map(|i| self.entries.get(*i))
                .any(|e| e.is_favorite)
    }

    /// 稳定分区：仅将收藏项排在普通项之前，不打乱调用方/DB 已排好的组内顺序。
    pub fn partition_favorites_stably(&mut self) {
        let current_sid = self
            .current
            .and_then(|i| self.entries.get(i))
            .map(|e| e.session_id.clone());
        self.entries.sort_by_key(|entry| !entry.is_favorite);
        self.current = current_sid.as_deref().and_then(|sid| {
            self.entries
                .iter()
                .position(|entry| entry.session_id == sid)
        });
    }

    /// 按「收藏置顶，组内按 `updated_at_ms` 倒序」重排 `entries`，同时保住 `current` 指向同一会话。
    pub fn sort_entries_for_sections(&mut self) {
        let current_sid = self
            .current
            .and_then(|i| self.entries.get(i))
            .map(|e| e.session_id.clone());
        self.entries.sort_by(|a, b| {
            b.is_favorite
                .cmp(&a.is_favorite)
                .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        self.current = current_sid.as_deref().and_then(|sid| {
            self.entries
                .iter()
                .position(|entry| entry.session_id == sid)
        });
    }

    /// 原地更新指定会话的收藏态，重排并重算过滤，同时把键盘高亮锚定在同一 `session_id` 上。
    pub fn apply_favorite_update(
        &mut self,
        session_id: &str,
        is_favorite: bool,
        favorited_at_ms: Option<i64>,
    ) -> bool {
        let active_sid = self.active_entry().map(|e| e.session_id.clone());
        let Some(entry) = self.entries.iter_mut().find(|e| e.session_id == session_id) else {
            return false;
        };
        if entry.is_favorite == is_favorite && entry.favorited_at_ms == favorited_at_ms {
            return false;
        }
        entry.is_favorite = is_favorite;
        entry.favorited_at_ms = favorited_at_ms;
        self.sort_entries_for_sections();
        let query = self.filter.clone();
        self.refilter(&query);
        if let Some(sid) = active_sid
            && let Some(vis_pos) = self
                .filtered
                .iter()
                .position(|&idx| self.entries.get(idx).is_some_and(|e| e.session_id == sid))
        {
            self.window = PanelWindow::new(vis_pos);
        }
        true
    }

    /// 同步全局 Daemon 活跃状态与本进程流中窗格到列表每条目的 `live_status`。
    pub fn sync_live_statuses(
        &mut self,
        active: &HashMap<String, SessionActivitySummary>,
        local_busy: &HashSet<String>,
    ) -> bool {
        let mut changed = false;
        for entry in &mut self.entries {
            let next = active.get(&entry.session_id).map(|s| s.status).or_else(|| {
                local_busy
                    .contains(&entry.session_id)
                    .then_some(SessionRunStatus::Running)
            });
            if entry.live_status != next {
                entry.live_status = next;
                changed = true;
            }
        }
        changed
    }
}

/// `/fork` 节点面板的一条候选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkEntry {
    /// 选中的用户消息 id；`None` 表示首项 `Full session`。
    pub message_id: Option<String>,
    /// 单行截断后的展示文本；`Full session` 为空串。
    pub label: String,
    /// 消息创建时间；`Full session` 或未知时间为 None。
    pub created_at_ms: Option<i64>,
}

impl ForkEntry {
    /// 是否 `Full session`（复制全部消息、不回填输入框）。
    pub fn is_full_session(&self) -> bool {
        self.message_id.is_none()
    }

    /// 右侧时间列；`Full session` 或未知时间返回空串。
    pub fn time_label(&self, now_ms: i64) -> String {
        self.created_at_ms
            .map(|created_at_ms| relative_time_label(created_at_ms, now_ms))
            .unwrap_or_default()
    }
}

/// `/fork` 节点面板。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForkPanel {
    /// 首项固定 `Full session`，其余为用户聊天消息（最新在上）。
    pub entries: Vec<ForkEntry>,
    /// 窗口状态（高亮/锚点/显式视口）。
    pub window: PanelWindow,
    /// 过滤词（输入框全文快照）；空表示不过滤。
    pub filter: String,
    /// 过滤后的条目索引视图；`Full session` 恒在首位。
    pub filtered: Vec<usize>,
    /// 计算相对时间的"现在"（UTC 毫秒），由事件循环每轮 `tick` 刷新。
    pub now_ms: i64,
}

impl ForkPanel {
    /// 按 `query` 重算 `filtered`：`Full session` 恒定保留在首位，其余按消息文本匹配。
    pub fn refilter(&mut self, query: &str) {
        let filter_changed = self.filter != query;
        if filter_changed {
            self.filter = query.to_string();
        }
        let mut filtered = if self.entries.is_empty() {
            Vec::new()
        } else {
            vec![0]
        };
        let query_trimmed = query.trim();
        if query_trimmed.is_empty() {
            filtered.extend(1..self.entries.len());
        } else {
            let query = query_trimmed.to_lowercase();
            let mut scored: Vec<(u32, usize)> = self
                .entries
                .iter()
                .enumerate()
                .skip(1)
                .filter_map(|(index, entry)| {
                    command_score(&entry.label.to_lowercase(), &query).map(|score| (score, index))
                })
                .collect();
            scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
            filtered.extend(scored.into_iter().map(|(_, index)| index));
        }
        self.filtered = filtered;
        if filter_changed {
            let default_active = if !query_trimmed.is_empty() && self.filtered.len() > 1 {
                1
            } else {
                0
            };
            self.window = PanelWindow::new(default_active);
        }
        self.clamp_window();
    }

    /// 过滤后可见的条目（按视图顺序）；供渲染与命中共用。
    pub fn visible(&self) -> Vec<&ForkEntry> {
        self.filtered
            .iter()
            .filter_map(|index| self.entries.get(*index))
            .collect()
    }

    /// 当前高亮项。
    pub fn active_entry(&self) -> Option<&ForkEntry> {
        self.filtered
            .get(self.window.active)
            .and_then(|index| self.entries.get(*index))
    }

    /// 可见项数变化后把窗口三索引钳进新范围。
    pub fn clamp_window(&mut self) {
        self.window.clamp(self.filtered.len());
    }
}
