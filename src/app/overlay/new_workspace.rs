//! 新建工作区双 Tab（`Local` | `Remote`）模态弹窗状态模型。

use std::collections::HashSet;
use std::time::Instant;

use crate::config::remote::{DEFAULT_SSH_PORT, RemoteAuthType, RemoteOs, RemoteSettings};

use super::TextInput;

/// 新建工作区弹窗的当前标签页。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NewWorkspaceTab {
    #[default]
    Local,
    Remote,
}

impl NewWorkspaceTab {
    /// 切换到另一个标签页。
    pub fn toggled(self) -> Self {
        match self {
            Self::Local => Self::Remote,
            Self::Remote => Self::Local,
        }
    }
}

/// Remote Tab 中单条远程主机展示快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWorkspaceRemoteRow {
    pub id: String,
    /// 第 1 行主标识：优先自定义名称，未设置时为 `user@ip[:port]`。
    pub display_target: String,
    /// 远程主机操作系统（可选）。
    pub os: Option<RemoteOs>,
    /// 原始 IP 配置（用于搜索过滤）。
    pub ip: String,
    /// 解析后的端口号（默认 22）。
    pub port: u16,
    /// SSH 用户名（用于搜索过滤）。
    pub username: String,
    /// SSH 认证方式（用于次行标注与搜索过滤）。
    pub auth_type: RemoteAuthType,
    /// 当前 Active WS 列表中是否已存在该主机对应的远程工作区。
    pub opened: bool,
}

/// 新建工作区模态弹窗：支持 `Local` 路径输入与 `Remote` 主机选择。
#[derive(Debug)]
pub struct NewWorkspace {
    pub tab: NewWorkspaceTab,
    pub tab_hover: Option<NewWorkspaceTab>,
    pub input: TextInput,
    pub remote_query: TextInput,
    pub remote_rows: Vec<NewWorkspaceRemoteRow>,
    /// 当前高亮在 `filtered_remote_indices()` 中的下标（0 基）。
    pub remote_selected: usize,
    /// 滚轮/滚动条拖动后的显式视口起点；键盘移动或搜索变化时清空并自动跟随高亮项。
    pub remote_viewport: Option<usize>,
    /// 滚动条 thumb 抓取偏移。
    pub remote_scroll_drag: Option<u16>,
    /// 双击判定状态（记录上次单击的过滤下标与时间戳）。
    pub remote_last_click: Option<(usize, Instant)>,
}

impl NewWorkspace {
    /// 按当前远程主机配置与已打开主机集合构造弹窗（默认打开 `Local` Tab）。
    pub fn new(settings: &RemoteSettings, opened_host_ids: &HashSet<String>) -> Self {
        Self {
            tab: NewWorkspaceTab::Local,
            tab_hover: None,
            input: TextInput::new(String::new()),
            remote_query: TextInput::new(String::new()),
            remote_rows: Self::build_remote_rows(settings, opened_host_ids),
            remote_selected: 0,
            remote_viewport: None,
            remote_scroll_drag: None,
            remote_last_click: None,
        }
    }

    /// 构造仅本地空输入的默认弹窗（无远程主机配置时使用）。
    pub fn local_only() -> Self {
        Self::local_with_input("")
    }

    /// 构造带初始本地输入文本的弹窗（测试便捷构造）。
    pub fn local_with_input(text: impl Into<String>) -> Self {
        Self {
            tab: NewWorkspaceTab::Local,
            tab_hover: None,
            input: TextInput::new(text),
            remote_query: TextInput::new(String::new()),
            remote_rows: Vec::new(),
            remote_selected: 0,
            remote_viewport: None,
            remote_scroll_drag: None,
            remote_last_click: None,
        }
    }

    fn build_remote_rows(
        settings: &RemoteSettings,
        opened_host_ids: &HashSet<String>,
    ) -> Vec<NewWorkspaceRemoteRow> {
        settings
            .hosts
            .iter()
            .map(|host| {
                let port = host
                    .parsed_addr()
                    .map(|addr| addr.port)
                    .unwrap_or(DEFAULT_SSH_PORT);
                NewWorkspaceRemoteRow {
                    id: host.id.clone(),
                    display_target: host.display_target(),
                    os: host.os,
                    ip: host.ip.clone(),
                    port,
                    username: host.username.clone(),
                    auth_type: host.auth_type,
                    opened: opened_host_ids.contains(&host.id),
                }
            })
            .collect()
    }

    /// 配置热更新或工作区变更后原地刷新主机列表：内容未变时直接返回 false（不打断拖拽/双击），
    /// 有变化时保留搜索词并钳制选中/视口。
    pub fn refresh_remote_hosts(
        &mut self,
        settings: &RemoteSettings,
        opened_host_ids: &HashSet<String>,
    ) -> bool {
        let next_rows = Self::build_remote_rows(settings, opened_host_ids);
        if next_rows == self.remote_rows {
            return false;
        }
        self.remote_rows = next_rows;
        let filtered_len = self.filtered_remote_indices().len();
        if filtered_len == 0 {
            self.remote_selected = 0;
            self.remote_viewport = None;
        } else {
            self.remote_selected = self.remote_selected.min(filtered_len - 1);
            if let Some(viewport) = self.remote_viewport.as_mut() {
                *viewport = (*viewport).min(filtered_len - 1);
            }
        }
        self.remote_scroll_drag = None;
        self.remote_last_click = None;
        true
    }

    /// 按搜索词大小写不敏感子串过滤远程主机（匹配 `display_target`、`username@ip`、`ip`、`username`、OS、认证方式与端口）。
    pub fn filtered_remote_indices(&self) -> Vec<usize> {
        let needle = self.remote_query.text().trim().to_lowercase();
        if needle.is_empty() {
            return (0..self.remote_rows.len()).collect();
        }
        self.remote_rows
            .iter()
            .enumerate()
            .filter_map(|(idx, row)| {
                let port_str = row.port.to_string();
                let user_at_ip = format!("{}@{}", row.username, row.ip).to_lowercase();
                let os_matched = row.os.is_some_and(|os| {
                    os.label().to_lowercase().contains(&needle) || os.as_str().contains(&needle)
                });
                let auth_matched = row.auth_type.short_label().contains(&needle)
                    || row.auth_type.as_str().contains(&needle);
                let matched = row.display_target.to_lowercase().contains(&needle)
                    || user_at_ip.contains(&needle)
                    || os_matched
                    || auth_matched
                    || port_str.contains(&needle);
                matched.then_some(idx)
            })
            .collect()
    }

    /// 搜索词变化后将选中项与视口重置到首行，并清空双击与滚动拖拽现场。
    pub fn normalize_remote_selection(&mut self) {
        self.remote_selected = 0;
        self.remote_viewport = None;
        self.remote_scroll_drag = None;
        self.remote_last_click = None;
    }

    /// 当前高亮对应的远程主机快照。
    pub fn selected_remote_host(&self) -> Option<&NewWorkspaceRemoteRow> {
        let filtered = self.filtered_remote_indices();
        let idx = *filtered.get(self.remote_selected)?;
        self.remote_rows.get(idx)
    }

    /// 上下循环移动 Remote 列表高亮并恢复自动跟随视口；无匹配或仅一项返回 false。
    pub fn move_remote_selection(&mut self, delta: isize) -> bool {
        let count = self.filtered_remote_indices().len();
        if count == 0 {
            self.remote_selected = 0;
            self.remote_viewport = None;
            return false;
        }
        let next = if delta >= 0 {
            (self.remote_selected + delta.unsigned_abs()) % count
        } else {
            let step = delta.unsigned_abs() % count;
            (self.remote_selected + count - step) % count
        };
        let changed = next != self.remote_selected || self.remote_viewport.is_some();
        self.remote_selected = next;
        self.remote_viewport = None;
        changed
    }

    /// 直接选中过滤列表中的指定下标。
    pub fn select_remote(&mut self, filtered_index: usize) -> bool {
        let count = self.filtered_remote_indices().len();
        if filtered_index >= count {
            return false;
        }
        let changed = self.remote_selected != filtered_index;
        self.remote_selected = filtered_index;
        changed
    }

    /// 清空 Remote 搜索词并复位高亮与视口（保持弹窗打开）。
    pub fn clear_remote_query(&mut self) -> bool {
        let had_text = !self.remote_query.text().is_empty();
        self.remote_query.clear();
        self.normalize_remote_selection();
        had_text
    }

    /// 滚轮滚动 Remote 列表视口（只动视口不动高亮）；返回视口是否变化。
    pub fn scroll_remote_viewport(
        &mut self,
        delta: isize,
        current_start: usize,
        visible: usize,
    ) -> bool {
        if visible == 0 {
            return false;
        }
        let count = self.filtered_remote_indices().len();
        let max_start = count.saturating_sub(visible);
        if max_start == 0 {
            return false;
        }
        let next = if delta >= 0 {
            current_start
                .saturating_add(delta.unsigned_abs())
                .min(max_start)
        } else {
            current_start.saturating_sub(delta.unsigned_abs())
        };
        let changed = next != current_start || self.remote_viewport != Some(next);
        self.remote_viewport = Some(next);
        changed
    }

    /// 滚动条点击/拖拽直接设定 Remote 视口起点。
    pub fn set_remote_viewport(&mut self, offset: usize, visible: usize) -> bool {
        if visible == 0 {
            return false;
        }
        let count = self.filtered_remote_indices().len();
        let max_start = count.saturating_sub(visible);
        let clamped = offset.min(max_start);
        let changed = self.remote_viewport != Some(clamped);
        self.remote_viewport = Some(clamped);
        changed
    }

    /// 切换标签页；清空当前输入框选区与交互现场。
    pub fn switch_tab(&mut self, next: NewWorkspaceTab) -> bool {
        if self.tab == next {
            return false;
        }
        self.input.clear_selection();
        self.remote_query.clear_selection();
        self.tab_hover = None;
        self.remote_scroll_drag = None;
        self.remote_last_click = None;
        self.tab = next;
        true
    }

    /// 当前激活标签页对应的单行输入框。
    pub fn active_input(&self) -> &TextInput {
        match self.tab {
            NewWorkspaceTab::Local => &self.input,
            NewWorkspaceTab::Remote => &self.remote_query,
        }
    }

    /// 当前激活标签页对应的单行输入框（可变）。
    pub fn active_input_mut(&mut self) -> &mut TextInput {
        match self.tab {
            NewWorkspaceTab::Local => &mut self.input,
            NewWorkspaceTab::Remote => &mut self.remote_query,
        }
    }
}

#[cfg(test)]
#[path = "new_workspace/tests.rs"]
mod tests;
