//! `lx` 首页资源居中模态弹窗模型（`AGENTS.md` / `MCP Servers` / `Skills`）。

use std::path::{Path, PathBuf};

use crate::app::state::lx::McpRuntimeState;
use crate::app::state::{AppState, home_dir};
use crate::tiling::PaneId;

/// 居中弹窗单次最大完整可视条目数（每条占 2 行）。
pub const LX_INVENTORY_MAX_ITEMS: usize = 7;

/// 首页资源弹窗种类（各自打开独立居中弹窗）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LxInventoryKind {
    AgentsMd,
    Mcp,
    Skills,
}

/// 资源弹窗内的单条展示项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LxInventoryItem {
    /// 主标题（文件名 / MCP server 名 / Skill 名）。
    pub name: String,
    /// 来源/作用域标签（`global` / `project` / `user` / `system` 等）。
    pub scope: String,
    /// 状态摘要（如 `ready` / `disabled` / `error: ...` / `shadowed`）。
    pub status: Option<String>,
    /// 状态是否异常（用于着色）。
    pub is_error: bool,
    /// 副行路径或描述（展示给用户）。
    pub detail: String,
    /// `Ctrl + 左键` / `o` / `Enter` 定位到资源管理器的目标文件路径。
    pub reveal_path: Option<PathBuf>,
}

/// `lx` 首页资源模态弹窗状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LxInventoryOverlay {
    pub kind: LxInventoryKind,
    /// 打开该弹窗的源窗格（用于关闭后 Toast 归属；未关闭时走全局 Toast）。
    pub source_pane: PaneId,
    /// 多窗格时显示 `[T1 P2]`，单窗格/独立 `lx` 窗口为 `None`。
    pub pane_badge: Option<String>,
    pub items: Vec<LxInventoryItem>,
    pub selected: usize,
    pub scroll: usize,
    /// 滚轮/滚动条手动滚动视口锁：为 `true` 时视口不强迫跟随高亮；键盘或点击条目后复位。
    pub manual_scroll: bool,
    /// 滚动条 thumb 拖拽抓取偏移。
    pub scroll_drag: Option<u16>,
}

impl LxInventoryOverlay {
    /// 构造首页资源弹窗状态（默认高亮首项、滚动归零）。
    pub fn new(
        kind: LxInventoryKind,
        source_pane: PaneId,
        pane_badge: Option<String>,
        items: Vec<LxInventoryItem>,
    ) -> Self {
        Self {
            kind,
            source_pane,
            pane_badge,
            items,
            selected: 0,
            scroll: 0,
            manual_scroll: false,
            scroll_drag: None,
        }
    }

    /// 当前高亮的条目；空列表返回 `None`。
    pub fn selected_item(&self) -> Option<&LxInventoryItem> {
        self.items.get(self.selected)
    }

    /// 计算当前有效的可视窗口起始下标（渲染与命中共用唯一口径）。
    pub fn effective_start(&self, max_items: usize) -> usize {
        let total = self.items.len();
        if max_items == 0 || total == 0 {
            return 0;
        }
        let max_start = total.saturating_sub(max_items);
        let mut start = self.scroll.min(max_start);
        if !self.manual_scroll {
            let selected = self.selected.min(total - 1);
            if selected < start {
                start = selected;
            } else if selected >= start.saturating_add(max_items) {
                start = selected.saturating_add(1).saturating_sub(max_items);
            }
        }
        start.min(max_start)
    }

    /// 按步长移动高亮（钳制，不循环），并同步维持选中项在可见窗口内；返回是否变化。
    pub fn move_selection(&mut self, delta: isize, visible: usize) -> bool {
        let len = self.items.len();
        if len == 0 {
            self.selected = 0;
            self.scroll = 0;
            self.manual_scroll = false;
            return false;
        }
        let last = len - 1;
        let current = self.selected.min(last);
        let next = if delta.is_negative() {
            current.saturating_sub(delta.unsigned_abs())
        } else {
            current.saturating_add(delta.unsigned_abs()).min(last)
        };
        let prev_scroll = self.scroll;
        let changed = next != self.selected || self.manual_scroll;
        self.selected = next;
        self.manual_scroll = false;
        let step_visible = visible.max(1);
        self.scroll = self.effective_start(step_visible);
        changed || self.scroll != prev_scroll
    }

    /// 点选某一行；越界忽略，返回是否变化。
    pub fn select_row(&mut self, index: usize) -> bool {
        if index >= self.items.len() {
            return false;
        }
        let changed = self.selected != index || self.manual_scroll;
        self.selected = index;
        self.manual_scroll = false;
        changed
    }

    /// 滚轮滚动视口（高亮不变，越界钳制）；返回是否变化。
    pub fn scroll_viewport(&mut self, delta: isize, base: usize, visible: usize) -> bool {
        let len = self.items.len();
        if len <= visible || visible == 0 {
            return false;
        }
        let max_start = len - visible;
        let current = if self.manual_scroll {
            self.scroll
        } else {
            base
        }
        .min(max_start);
        let next = if delta.is_negative() {
            current.saturating_sub(delta.unsigned_abs())
        } else {
            current.saturating_add(delta.unsigned_abs()).min(max_start)
        };
        let changed = next != current || !self.manual_scroll;
        self.scroll = next;
        self.manual_scroll = true;
        changed
    }

    /// 直接设定视口起点（滚动条点击/拖拽）；返回是否变化。
    pub fn set_viewport(&mut self, offset: usize, visible: usize) -> bool {
        let len = self.items.len();
        if len <= visible || visible == 0 {
            return false;
        }
        let next = offset.min(len - visible);
        let changed = next != self.scroll || !self.manual_scroll;
        self.scroll = next;
        self.manual_scroll = true;
        changed
    }
}

/// 计算多窗格来源徽标 `[Tn Pm]`（1 基 Tab + 1 基 BSP 窗格树序，对齐 `sidebar_agents`）。
///
/// 独立 `lx` 模式或所属工作区仅有 1 个窗格时返回 `None`。
pub fn pane_badge_for(state: &AppState, pane: PaneId) -> Option<String> {
    if state.standalone_lx {
        return None;
    }
    let workspace = state.workspace_for_pane(pane)?;
    let total_panes: usize = workspace
        .tabs
        .iter()
        .map(|tab| tab.layout.pane_ids().len())
        .sum();
    if total_panes <= 1 {
        return None;
    }
    for (tab_index, tab) in workspace.tabs.iter().enumerate() {
        if let Some(pane_index) = tab.layout.pane_ids().into_iter().position(|id| id == pane) {
            return Some(format!(
                "[T{} P{}]",
                tab_index.saturating_add(1),
                pane_index.saturating_add(1)
            ));
        }
    }
    None
}

/// 从 `AppState` 与目标窗格构造指定种类的首页资源列表项（纯只读投影）。
pub fn build_lx_inventory_items(
    state: &AppState,
    pane: PaneId,
    kind: LxInventoryKind,
) -> Vec<LxInventoryItem> {
    let home = home_dir();
    match kind {
        LxInventoryKind::AgentsMd => {
            let workspace = state.workspace_for_pane(pane);
            let cwd_key = workspace.and_then(|ws| ws.cwd.clone());
            let root_key = workspace.and_then(|ws| ws.repo_key().map(Path::to_path_buf));
            let Some(entries) = state
                .agents_md_sources
                .get(&cwd_key)
                .or_else(|| state.agents_md_sources.get(&root_key))
            else {
                return Vec::new();
            };
            entries
                .iter()
                .map(|entry| {
                    let name = entry
                        .path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| entry.path.display().to_string());
                    let scope = if entry.is_global { "global" } else { "project" }.to_string();
                    let detail = format_inventory_path(&entry.path, home.as_deref());
                    let reveal_path =
                        (!entry.path.as_os_str().is_empty()).then(|| entry.path.clone());
                    LxInventoryItem {
                        name,
                        scope,
                        status: entry.is_empty.then(|| "empty".to_string()),
                        is_error: false,
                        detail,
                        reveal_path,
                    }
                })
                .collect()
        }
        LxInventoryKind::Mcp => {
            let Some(root) = state
                .chat_session_key_for_pane(pane)
                .or_else(|| state.workspace_cwd_for_pane(pane))
            else {
                return Vec::new();
            };
            let Some(entries) = state.mcp_catalog.get(&root) else {
                return Vec::new();
            };
            let disabled = state
                .pane_anywhere(pane)
                .map(|target| target.lx.disabled_mcp_servers());
            entries
                .iter()
                .map(|entry| {
                    let (status, is_error) = if !entry.config_enabled {
                        (Some("disabled in settings".to_string()), false)
                    } else if disabled.is_some_and(|set| set.contains(&entry.name)) {
                        (Some("disabled".to_string()), false)
                    } else {
                        match &entry.runtime {
                            McpRuntimeState::Ready { tools } => {
                                (Some(format_mcp_ready_status(*tools)), false)
                            }
                            McpRuntimeState::Connecting => (Some("connecting".to_string()), false),
                            McpRuntimeState::NeedsLogin => (Some("needs login".to_string()), true),
                            McpRuntimeState::Failed { error } => {
                                let clean = sanitize_single_line(error);
                                let label = if clean.is_empty() {
                                    "failed".to_string()
                                } else {
                                    format!("error: {clean}")
                                };
                                (Some(label), true)
                            }
                        }
                    };
                    let has_path = !entry.config_path.as_os_str().is_empty();
                    let detail = if has_path {
                        format_inventory_path(&entry.config_path, home.as_deref())
                    } else {
                        entry.summary.clone()
                    };
                    LxInventoryItem {
                        name: entry.name.clone(),
                        scope: entry.scope.as_str().to_string(),
                        status,
                        is_error,
                        detail,
                        reveal_path: has_path.then(|| entry.config_path.clone()),
                    }
                })
                .collect()
        }
        LxInventoryKind::Skills => {
            let Some(target) = state.pane_anywhere(pane) else {
                return Vec::new();
            };
            target
                .lx
                .mention()
                .skills()
                .iter()
                .map(|skill| {
                    let scope = match skill.source {
                        crate::skills::SkillSource::System => skill.source.as_str().to_string(),
                        crate::skills::SkillSource::Agents => {
                            format!("{} · {}", skill.scope.as_str(), skill.source.as_str())
                        }
                        crate::skills::SkillSource::Lx => skill.scope.as_str().to_string(),
                    };
                    let status = if skill.shadowed_by.is_some() {
                        Some("shadowed".to_string())
                    } else if !skill.enabled {
                        Some("disabled".to_string())
                    } else {
                        Some("ready".to_string())
                    };
                    let has_path = !skill.path.as_os_str().is_empty();
                    let detail = if has_path {
                        format_inventory_path(&skill.path, home.as_deref())
                    } else {
                        skill.description.clone()
                    };
                    LxInventoryItem {
                        name: skill.name.clone(),
                        scope,
                        status,
                        is_error: false,
                        detail,
                        reveal_path: has_path.then(|| skill.path.clone()),
                    }
                })
                .collect()
        }
    }
}

fn format_inventory_path(path: &Path, home: Option<&Path>) -> String {
    if let Some(home) = home
        && let Ok(rel) = path.strip_prefix(home)
    {
        if rel.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}

fn format_mcp_ready_status(tools: usize) -> String {
    match tools {
        0 => "ready".to_string(),
        1 => "ready (1 tool)".to_string(),
        n => format!("ready ({n} tools)"),
    }
}

fn sanitize_single_line(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.peek() == Some(&'[') {
                let _ = chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            continue;
        }
        if ch == '\n' || ch == '\r' {
            out.push('\n');
        } else if ch == '\t' {
            out.push(' ');
        } else if !ch.is_control() {
            out.push(ch);
        }
    }
    out.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_string()
}

#[cfg(test)]
mod tests;
