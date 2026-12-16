//! 右侧 `Files` Tab 纯内存状态模型（Yazi 风格单目录流式浏览 + 模糊过滤 + 只读预览）。

pub mod cache;
pub mod entry;
pub mod path;
pub mod preview;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::time::Instant;

use crate::app::markdown::fuzzy;
use crate::app::overlay::TextInput;
use crate::config::remote::RemoteOs;

pub use cache::{
    CachedFolder, FILES_CHUNK_SIZE, FILES_LRU_MAX_DIRS, FILES_LRU_MAX_TOTAL_ENTRIES, FILES_LRU_TTL,
    FILES_MAX_DIR_ENTRIES, FolderCacheKey, FolderLruCache,
};
pub use entry::{FileEntry, FileEntryKind, compare_entries, format_file_size};
pub use path::{FilesPath, PathStyle};
pub use preview::{
    FILES_PREVIEW_MAX_BYTES, FilePreviewState, PreviewContent, decode_preview_bytes,
    infer_highlight_lang,
};

/// 浏览目标作用域（本机或远端主机）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilesScope {
    Local,
    Remote {
        host_id: String,
        os: Option<RemoteOs>,
        display_target: String,
    },
}

impl FilesScope {
    /// 缓存与连接池键。
    pub fn scope_key(&self) -> String {
        match self {
            Self::Local => "local".to_string(),
            Self::Remote { host_id, .. } => format!("remote://{host_id}"),
        }
    }

    /// 对应的路径语义风格。
    pub fn path_style(&self) -> PathStyle {
        match self {
            Self::Local => {
                if cfg!(windows) {
                    PathStyle::Windows
                } else {
                    PathStyle::Posix
                }
            }
            Self::Remote {
                os: Some(RemoteOs::Windows),
                ..
            } => PathStyle::Windows,
            Self::Remote { .. } => PathStyle::Posix,
        }
    }

    /// 是否为远端作用域。
    pub fn is_remote(&self) -> bool {
        matches!(self, Self::Remote { .. })
    }
}

/// 当前目录加载阶段（对齐 Yazi `FolderStage`）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FolderStage {
    #[default]
    Idle,
    Loading {
        ticket: u64,
    },
    Loaded {
        truncated: bool,
    },
    Failed(FilesError),
}

impl FolderStage {
    pub fn is_loading(&self) -> bool {
        matches!(self, Self::Loading { .. })
    }

    pub fn is_truncated(&self) -> bool {
        matches!(self, Self::Loaded { truncated: true })
    }
}

/// 文件浏览失败分类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilesError {
    NotFound(String),
    PermissionDenied(String),
    RemoteDisconnected(String),
    HostUnavailable(String),
    Timeout,
    Other(String),
}

impl FilesError {
    /// 面向 UI 展示的英文错误摘要。
    pub fn display_message(&self) -> String {
        match self {
            Self::NotFound(p) => format!("Path not found: {p}"),
            Self::PermissionDenied(p) => format!("Permission denied: {p}"),
            Self::RemoteDisconnected(r) if r.is_empty() => "Remote host disconnected".to_string(),
            Self::RemoteDisconnected(r) => format!("Remote disconnected: {r}"),
            Self::HostUnavailable(h) => format!("Remote host unavailable: {h}"),
            Self::Timeout => "Directory load timed out".to_string(),
            Self::Other(msg) => msg.clone(),
        }
    }
}

/// 面板视图模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FilesViewMode {
    #[default]
    List,
    Preview,
}

/// 列表可见行类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilesRow {
    /// 返回上级目录项 `..`。
    Parent,
    /// `FilesPanel.entries` 中的真实下标。
    Entry(usize),
}

/// 待事件层泵取的目录流式加载请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesListRequest {
    pub ticket: u64,
    pub scope: FilesScope,
    /// `None` 表示由目标 OS 解析默认目录（如远端 `$HOME` 或本机 `$HOME`）。
    pub dir: Option<FilesPath>,
    /// 静默刷新（已有缓存展示，收到 `Done` 再整体替换，避免列表闪烁）。
    pub silent: bool,
}

/// 待事件层泵取的文件只读预览请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesPreviewRequest {
    pub ticket: u64,
    pub scope: FilesScope,
    pub path: FilesPath,
    pub file_name: String,
    pub size: Option<u64>,
}

/// 后台 I/O 任务回投到主循环的事件。
#[derive(Debug, Clone)]
pub enum FilesIoEvent {
    /// 远端或本地解析出规范化的真实目录路径。
    Resolved { ticket: u64, dir: FilesPath },
    /// 流式分批目录条目（每批最多 `FILES_CHUNK_SIZE` 条）。
    Part {
        ticket: u64,
        entries: Vec<FileEntry>,
    },
    /// 当前目录读取完成。
    Done {
        ticket: u64,
        resolved_dir: FilesPath,
        truncated: bool,
    },
    /// 目录读取失败。
    Fail { ticket: u64, error: FilesError },
    /// 文件预览字节读取完成。
    PreviewReady {
        ticket: u64,
        bytes: Vec<u8>,
        size: Option<u64>,
    },
    /// 文件预览读取失败。
    PreviewFail { ticket: u64, error: String },
}

/// 右侧 `Files` 面板完整状态（单一结构体挂载在 `AppState.files_panel`）。
#[derive(Debug)]
pub struct FilesPanel {
    /// 当前绑定的工作区持久键（用于记忆上次浏览路径与检测切换）。
    pub workspace_key: Option<String>,
    /// 当前浏览目标（Local 或 Remote）。
    pub scope: FilesScope,
    /// 当前目录路径；尚未解析前为 `None`。
    pub current_dir: Option<FilesPath>,
    /// 加载状态机。
    pub stage: FolderStage,
    /// 当前目录已加载的全部原始条目（始终按 `compare_entries` 排序）。
    pub entries: Vec<FileEntry>,
    /// 静默刷新时暂存的后台批次，完成后原子替换 `entries`。
    pub silent_buffer: Vec<FileEntry>,
    /// 当前加载是否处于静默刷新模式。
    pub silent_loading: bool,
    /// 顶部模糊匹配输入框。
    pub filter: TextInput,
    /// 经隐藏过滤 + `fuzzy::rank_paths` 排序后的 `entries` 下标列表。
    pub filtered_indices: Vec<usize>,
    /// 当前列表选中行下标（含 `..` 行偏移）。
    pub selected: usize,
    /// 列表垂直滚动偏移（首可见行下标）。
    pub scroll: usize,
    /// 是否显示隐藏文件/目录（默认 `false`，对齐 Yazi）。
    pub show_hidden: bool,
    /// 有界 LRU 目录缓存（≤ 16 目录，≤ 20,000 总条目）。
    pub lru: FolderLruCache,
    /// 按 `workspace_key` 记忆各工作区上次停留的目录路径。
    pub workspace_memory: HashMap<String, FilesPath>,
    /// 当前视图模式（列表或只读预览）。
    pub view_mode: FilesViewMode,
    /// 当前预览状态。
    pub preview: Option<FilePreviewState>,
    /// 递增请求代号生成器。
    pub next_ticket: u64,
    /// 当前有效的目录加载代号。
    pub active_list_ticket: u64,
    /// 当前有效的预览加载代号。
    pub active_preview_ticket: u64,
    /// 工作区切换后若面板不可见，置脏标记待切入 `Files` Tab 时再加载。
    pub dirty_on_show: bool,
    /// 待事件层泵取的目录加载请求。
    pub pending_list: Option<FilesListRequest>,
    /// 待事件层泵取的文件预览请求。
    pub pending_preview: Option<FilesPreviewRequest>,
    /// 鼠标悬停的可见行下标。
    pub hover: Option<usize>,
    /// 最近一次左键单击 `(行下标, 时刻)`，用于双击判定。
    pub row_click: Option<(usize, Instant)>,
    /// 拖拽滚动条 thumb 时的抓取偏移。
    pub scroll_drag: Option<u16>,
    /// 是否正在拖拽选择顶部搜索框文本。
    pub search_drag: bool,
}

impl Default for FilesPanel {
    fn default() -> Self {
        Self {
            workspace_key: None,
            scope: FilesScope::Local,
            current_dir: None,
            stage: FolderStage::Idle,
            entries: Vec::new(),
            silent_buffer: Vec::new(),
            silent_loading: false,
            filter: TextInput::new(""),
            filtered_indices: Vec::new(),
            selected: 0,
            scroll: 0,
            show_hidden: false,
            lru: FolderLruCache::new(),
            workspace_memory: HashMap::new(),
            view_mode: FilesViewMode::List,
            preview: None,
            next_ticket: 0,
            active_list_ticket: 0,
            active_preview_ticket: 0,
            dirty_on_show: true,
            pending_list: None,
            pending_preview: None,
            hover: None,
            row_click: None,
            scroll_drag: None,
            search_drag: false,
        }
    }
}

impl FilesPanel {
    /// 分配下一个单调递增请求代号。
    pub fn alloc_ticket(&mut self) -> u64 {
        self.next_ticket = self.next_ticket.wrapping_add(1).max(1);
        self.next_ticket
    }

    /// 清理切离 Tab 时的瞬态指针状态（不丢失当前目录、缓存或预览）。
    pub fn clear_transient(&mut self) {
        self.hover = None;
        self.row_click = None;
        self.scroll_drag = None;
        self.search_drag = false;
        self.filter.clear_selection();
    }

    /// 当前目录是否存在父目录（决定首行是否渲染 `..`）。
    pub fn has_parent_row(&self) -> bool {
        self.current_dir
            .as_ref()
            .is_some_and(|dir| !dir.is_top_root())
    }

    /// 返回当前可见列表总行数（含 `..` 首行）。
    pub fn visible_row_count(&self) -> usize {
        usize::from(self.has_parent_row()) + self.filtered_indices.len()
    }

    /// 按可见行下标解析对应的 `FilesRow`。
    pub fn row_at(&self, visual_index: usize) -> Option<FilesRow> {
        if self.has_parent_row() {
            if visual_index == 0 {
                return Some(FilesRow::Parent);
            }
            self.filtered_indices
                .get(visual_index - 1)
                .copied()
                .map(FilesRow::Entry)
        } else {
            self.filtered_indices
                .get(visual_index)
                .copied()
                .map(FilesRow::Entry)
        }
    }

    /// 返回当前选中行对应的 `FilesRow`。
    pub fn selected_row(&self) -> Option<FilesRow> {
        self.row_at(self.selected)
    }

    /// 返回当前选中条目（若选中 `..` 或列表为空则返回 `None`）。
    pub fn selected_entry(&self) -> Option<&FileEntry> {
        match self.selected_row()? {
            FilesRow::Parent => None,
            FilesRow::Entry(idx) => self.entries.get(idx),
        }
    }

    /// 按 `show_hidden` 与顶部模糊搜索框重算 `filtered_indices`（对齐 `fuzzy::rank_paths`）。
    pub fn recompute_filter(&mut self) {
        let query = self.filter.text().trim();
        let include_hidden = self.show_hidden || query.starts_with('.');

        if query.is_empty() {
            self.filtered_indices.clear();
            for (idx, entry) in self.entries.iter().enumerate() {
                if include_hidden || !entry.is_hidden {
                    self.filtered_indices.push(idx);
                }
            }
        } else {
            let candidates: Vec<(usize, &FileEntry)> = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| include_hidden || !entry.is_hidden)
                .collect();
            let ranked = fuzzy::rank_paths(
                &candidates,
                query,
                candidates.len(),
                |(_, entry)| entry.name.as_str(),
                |(_, entry)| entry.kind.is_navigable_dir(),
            );
            self.filtered_indices = ranked
                .into_iter()
                .filter_map(|pos| candidates.get(pos).map(|(orig_idx, _)| *orig_idx))
                .collect();
        }
        self.clamp_selection();
    }

    /// 将选中行与滚动偏移夹到有效范围内。
    pub fn clamp_selection(&mut self) {
        let total = self.visible_row_count();
        if total == 0 {
            self.selected = 0;
            self.scroll = 0;
        } else {
            self.selected = self.selected.min(total - 1);
            self.scroll = self.scroll.min(total - 1);
        }
    }

    /// 取出待执行的目录加载请求。
    pub fn take_pending_list(&mut self) -> Option<FilesListRequest> {
        self.pending_list.take()
    }

    /// 取出待执行的文件预览请求。
    pub fn take_pending_preview(&mut self) -> Option<FilesPreviewRequest> {
        self.pending_preview.take()
    }
}
