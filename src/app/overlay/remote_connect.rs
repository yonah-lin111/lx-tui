//! 主区域窗格远程终端选择弹窗模型（结构对齐左侧 Agents `Edit title` 弹窗 + 滚动条）。

use std::time::Instant;

use crate::config::remote::{DEFAULT_SSH_PORT, RemoteAuthType, RemoteOs, RemoteSettings};
use crate::tiling::PaneId;

use super::TextInput;

/// 弹窗内单条远程主机展示快照（打开弹窗时由 `AppState.remote_config` 生成）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteHostRow {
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
    /// 当前目标窗格是否已连接到该主机。
    pub connected: bool,
}

/// 远程终端选择模态弹窗：顶部单行搜索过滤 + 分割线 + 双行主机列表 + 底部按钮。
#[derive(Debug)]
pub struct RemoteConnectDialog {
    pub workspace: usize,
    pub tab: usize,
    pub pane: PaneId,
    pub query: TextInput,
    pub rows: Vec<RemoteHostRow>,
    /// 当前高亮在 `filtered_indices()` 中的下标（0 基）。
    pub selected: usize,
    /// 滚轮/滚动条拖动后的显式视口起点；键盘移动或搜索变化时清空并自动跟随高亮项。
    pub viewport: Option<usize>,
    /// 滚动条 thumb 抓取偏移（随弹窗销毁自动释放，不污染全局状态）。
    pub scroll_drag: Option<u16>,
    /// 双击判定状态（记录上次单击的过滤下标与时间戳）。
    pub last_click: Option<(usize, Instant)>,
}

impl RemoteConnectDialog {
    /// 按当前配置与窗格连接态构造弹窗；若目标窗格正连接某主机则默认高亮该项。
    pub fn new(
        workspace: usize,
        tab: usize,
        pane: PaneId,
        settings: &RemoteSettings,
        connected_host_id: Option<&str>,
    ) -> Self {
        let rows = Self::build_rows(settings, connected_host_id);
        let selected = rows.iter().position(|row| row.connected).unwrap_or(0);
        Self {
            workspace,
            tab,
            pane,
            query: TextInput::new(String::new()),
            rows,
            selected,
            viewport: None,
            scroll_drag: None,
            last_click: None,
        }
    }

    fn build_rows(
        settings: &RemoteSettings,
        connected_host_id: Option<&str>,
    ) -> Vec<RemoteHostRow> {
        settings
            .hosts
            .iter()
            .map(|host| {
                let port = host
                    .parsed_addr()
                    .map(|addr| addr.port)
                    .unwrap_or(DEFAULT_SSH_PORT);
                RemoteHostRow {
                    id: host.id.clone(),
                    display_target: host.display_target(),
                    os: host.os,
                    ip: host.ip.clone(),
                    port,
                    username: host.username.clone(),
                    auth_type: host.auth_type,
                    connected: connected_host_id == Some(host.id.as_str()),
                }
            })
            .collect()
    }

    /// 配置热更新后原地刷新主机列表：内容未变时直接返回 false（不打断拖拽/双击），
    /// 有变化时保留当前搜索词、重算过滤集、钳制高亮与视口并清空双击/拖拽现场。
    pub fn refresh_hosts(
        &mut self,
        settings: &RemoteSettings,
        connected_host_id: Option<&str>,
    ) -> bool {
        let next_rows = Self::build_rows(settings, connected_host_id);
        if next_rows == self.rows {
            return false;
        }
        self.rows = next_rows;
        let filtered_len = self.filtered_indices().len();
        if filtered_len == 0 {
            self.selected = 0;
            self.viewport = None;
        } else {
            self.selected = self.selected.min(filtered_len - 1);
            if let Some(viewport) = self.viewport.as_mut() {
                *viewport = (*viewport).min(filtered_len - 1);
            }
        }
        self.scroll_drag = None;
        self.last_click = None;
        true
    }

    /// 按搜索词大小写不敏感子串过滤主机（匹配 `display_target`、`username@ip`、`ip`、`username`、OS、认证方式与端口）。
    pub fn filtered_indices(&self) -> Vec<usize> {
        let needle = self.query.text().trim().to_lowercase();
        if needle.is_empty() {
            return (0..self.rows.len()).collect();
        }
        self.rows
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
    pub fn normalize_selection(&mut self) {
        self.selected = 0;
        self.viewport = None;
        self.scroll_drag = None;
        self.last_click = None;
    }

    /// 当前高亮对应的主机快照。
    pub fn selected_host(&self) -> Option<&RemoteHostRow> {
        let filtered = self.filtered_indices();
        let idx = *filtered.get(self.selected)?;
        self.rows.get(idx)
    }

    /// 上下循环移动高亮并恢复自动跟随视口；无匹配或仅一项返回 false。
    pub fn move_selection(&mut self, delta: isize) -> bool {
        let count = self.filtered_indices().len();
        if count == 0 {
            self.selected = 0;
            self.viewport = None;
            return false;
        }
        let next = if delta >= 0 {
            (self.selected + delta.unsigned_abs()) % count
        } else {
            let step = delta.unsigned_abs() % count;
            (self.selected + count - step) % count
        };
        let changed = next != self.selected || self.viewport.is_some();
        self.selected = next;
        self.viewport = None;
        changed
    }

    /// 直接选中过滤列表中的指定下标。
    pub fn select(&mut self, filtered_index: usize) -> bool {
        let count = self.filtered_indices().len();
        if filtered_index >= count {
            return false;
        }
        let changed = self.selected != filtered_index;
        self.selected = filtered_index;
        changed
    }

    /// 清空搜索词并复位高亮与视口（保持弹窗打开）。
    pub fn clear_query(&mut self) -> bool {
        let had_text = !self.query.text().is_empty();
        self.query.clear();
        self.normalize_selection();
        had_text
    }

    /// 滚轮滚动列表视口（只动视口不动高亮）；返回视口是否变化。
    pub fn scroll_viewport(&mut self, delta: isize, current_start: usize, visible: usize) -> bool {
        if visible == 0 {
            return false;
        }
        let count = self.filtered_indices().len();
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
        let changed = next != current_start || self.viewport != Some(next);
        self.viewport = Some(next);
        changed
    }

    /// 滚动条点击/拖拽直接设定视口起点。
    pub fn set_viewport(&mut self, offset: usize, visible: usize) -> bool {
        if visible == 0 {
            return false;
        }
        let count = self.filtered_indices().len();
        let max_start = count.saturating_sub(visible);
        let clamped = offset.min(max_start);
        let changed = self.viewport != Some(clamped);
        self.viewport = Some(clamped);
        changed
    }
}
