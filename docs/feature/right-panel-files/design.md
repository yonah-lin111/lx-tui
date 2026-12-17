# 右侧容器新增 `Files` Tab（本地与远端操作系统磁盘浏览器）设计文档

> 状态：**已完成 T1–T9 实现与三端远端实机验证（位于 `.worktrees/right-panel-files`，待用户确认合并）**
> 关联文档：[task.md](task.md)
> 目标目录：`docs/feature/right-panel-files/`

---

## 1. 背景与目标

### 1.1 背景

`lx-tui` 右侧统一容器（`src/ui/right_panel/`）目前承载五个 Tab：`Prompt`、`Docs`、`Todo`、`Preview`、`Web`。用户在本地开发或通过左侧面板（`src/ui/left_panel/`）打开远端主机工作区（如 `win-box` / `mac-deploy` / `yonha-ubuntu`）时，缺少一个常驻、轻量、跨操作系统且**绝不因超大目录爆内存**的磁盘文件浏览视图。

### 1.2 核心目标

1. **右侧容器新增 `Files` Tab**：排布顺序为 `Prompt │ Docs │ Todo │ Preview │ Web │ Files`，支持本地与远端操作系统的完整磁盘浏览。
2. **Yazi 风格防 OOM 遍历与缓存架构**：参考 [sxyazi/yazi](https://github.com/sxyazi/yazi) 的 `FolderStage` + `FilesOp::Part/Done/Fail` 流式分批加载、`ticket` 过期丢弃、`CancellationToken` 立即中止、单目录硬上限与有界 LRU 目录缓存，彻底防止进入 `/`、`C:\`、`node_modules` 或百万级文件目录时内存刷爆或阻塞 TUI。
3. **对齐项目现有模糊匹配逻辑**：顶部提供模糊匹配输入框，直接复用 `src/app/markdown/fuzzy.rs`（`fuzzysort` 风格位掩码剪枝 + 词边界回溯 + `rank_paths`），仅对当前目录已加载条目做 0ms 内存过滤与排序。
4. **无缝支持本地与远端多 OS（Linux / macOS / Windows）**：
   - 本地工作区浏览本机磁盘；左侧打开远端条目（`Workspace.remote`）时自动切换至该远端主机的磁盘视图；
   - 优先复用当前远端工作区已有终端窗格的 `RemoteExecHandle` 多路复用 SSH `exec` 通道；无已连接窗格时按 `host_id` 自动建立并保活轻量 SSH 连接；
   - 兼容 Windows 盘符根（`C:\`、`D:\` 等虚拟 `Drives` 根目录）与 POSIX 根目录（`/`），并在 `win-box`（Windows）、`mac-deploy`（macOS）、`yonha-ubuntu`（Linux）三类真实远端主机上完成验证。
5. **只读有界文件预览与路径快捷操作**：双击/回车文件可在面板内只读预览（硬上限 `64 KiB` + 二进制检测 + 复用 `markdown_render::highlight` 代码着色），右键菜单支持 `Copy Path`、`Refresh`、`Toggle Hidden`。

### 1.3 非目标（本期明确不做）

- 不做文件写操作（新建、重命名、删除、移动、权限修改）；
- 不做本地↔远端文件上传/下载传输；
- 不引入系统级 `notify` 文件监听器或 SFTP 依赖；
- 不做全盘/递归子目录搜索（顶部搜索框严格限定于当前目录已加载条目）；
- 不落盘 SQLite（目录浏览位置、缓存与 `show_hidden` 偏好本期仅存内存，不新增 Schema 迁移）。

---

## 2. 已确认的设计边界（Grill Me 决策记录）

| 序号 | 决策项 | 已确认结论 | 关键约束与影响 |
|---|---|---|---|
| 1 | **浏览形态** | **Yazi 式单目录列表导航** | 顶部路径面包屑 + 模糊搜索框 + 当前目录直接子项列表；双击/回车进入子目录，`..` / 面包屑 / `Backspace` 返回上级；避免窄栏缩进挤压与整树驻留内存 |
| 2 | **模糊搜索作用域** | **仅过滤当前目录已加载条目** | 直接复用 `src/app/markdown/fuzzy.rs`（`rank_paths` / `fuzzy_score`）；零额外磁盘/SSH 扫描开销；切换目录时自动清空搜索词 |
| 3 | **初始目录与工作区联动** | **跟随工作区起步 + 允许全盘导航 + 按工作区记忆位置** | 本地从 `workspace.cwd`（回退本机 `$HOME` / `/`）起步；远端从激活窗格 `remote_cwd`（回退远端 `$HOME`）起步；允许一路向上至 POSIX `/` 或 Windows 盘符根列表；按 `workspace.persistence_key()` 在内存中记住上次目录 |
| 4 | **远端 SSH 通道策略** | **优先复用窗格 `RemoteExecHandle`，无连接时按 `host_id` 自动按需建连** | 复用已有 `russh` 会话时零握手开销；无已连接终端窗格（如仅开 `lx` 窗格或终端断开）时由轻量连接池按需建立并保活 SSH 控制连接，断开支持 `[Retry]` |
| 5 | **文件交互边界** | **只读浏览 + 64 KiB 有界文件预览 + 路径快捷操作** | 文件双击/回车进入面板内只读预览（`64 KiB` 硬上限 + NUL/二进制拦截 + 代码高亮，`Esc` 返回）；右键菜单提供 `Copy Path` / `Refresh` / `Toggle Hidden`；本期无写操作 |
| 6 | **防 OOM 硬上限与隐藏文件** | **单目录 10,000 条流式分批 + LRU 16 目录/20,000 条总上限 + 远端 2 MiB/8s + 默认隐藏点文件可切换** | 本地/远端单目录最多 10,000 条，按 `500` 条/批经 `ticket` 流式推送；超限立即停止并展示截断提示；不套 `.gitignore`；默认隐藏 `.` 开头及 Windows `Hidden` 项，支持 `Toggle Hidden` |
| 7 | **Tab 标签与排布** | **标签 `Files` 排在末尾，保持现有 `tab_rects` 尾部丢弃规则** | 顺序 `Prompt │ Docs │ Todo │ Preview │ Web │ Files`；窄于 49 列时沿用现有尾部丢弃逻辑（用户可拖拽右栏边界调宽） |

---

## 3. 现状核验与文件行数红线预算

项目规范要求生产代码单文件严格 **`< 1000` 行**。以下为核心涉及文件的当前行数与拆分策略：

| 现有文件 | 当前行数 | 本期改动策略 | 预计增量 | 改动后 |
|---|---:|---|---:|---:|
| `src/ui/text.rs` | 1003 | 仅增 `pub mod files;` 声明（不增常量） | +1 | 1004（存量） |
| `src/ui/text/workspace.rs` | 1000 | **不修改**；`RIGHT_TAB_FILES_LABEL` 放 `src/ui/text/files.rs` | 0 | 1000 |
| `src/app/effects.rs` | 1016 | **不修改**（路径复制复用已有 `Effect::CopyText`，加载请求通过 `FilesPanel` 待处理队列在 `event/` 泵消费） | 0 | 1016 |
| `src/app/state.rs` | 931 | 仅增 1 个聚合字段 `pub files_panel: FilesPanel` 与少量透传辅助 | +12 | ~943 |
| `src/event/mouse/wheel.rs` | 925 | 仅增 1 处 `RightTab::Files` 分派调用 `super::files::handle_files_wheel` | +6 | ~931 |
| `src/event/mod.rs` | 872 | 挂载 `FilesBrowserManager` 字段并在主循环增加 2 行泵/接收调用 | +12 | ~884 |
| `src/event/remote.rs` | 846 | **不堆业务**；仅暴露已有的 `exec_handle` / `windows_shell` 查找辅助（若尚未公开） | +15 | ~861 |
| `src/event/mouse/press.rs` | 817 | 仅增 1 处 `RightTab::Files` 左/右键分派到 `super::files` | +12 | ~829 |
| `src/input/mod.rs` | 800 | `FocusedContainer::Files` 1 处分派至 `self::files::files_key(key)` | +8 | ~808 |
| `src/event/mouse/hover.rs` | 544 | 增加 `RightTab::Files` 悬停行计算（调用 `ui::right_panel::files::hit_at`） | +18 | ~562 |
| `src/remote/fs.rs` | 474 | 仅抽出 `exec_stream` 流式通道读取供 `src/remote/files.rs` 复用 | +65 | ~539 |
| `src/ui/right_panel/mod.rs` | 408 | `tab_label` / `tab_rects` / `render` / `render_bottom` 增加 `RightTab::Files` 分支 | +30 | ~438 |
| `src/app/state/interaction.rs` | 218 | `RightTab::Files`、`FocusedContainer::Files` | +4 | ~222 |
| `src/app/update/right_panel.rs` | 161 | `select_right_tab` / `focus_right_tab` / `files_panel_active` 接入 `Files` | +25 | ~186 |

**全部新增独立模块**（单文件严格控制在 150–450 行）：
- `src/app/files/mod.rs`、`src/app/files/entry.rs`、`src/app/files/path.rs`、`src/app/files/cache.rs`、`src/app/files/preview.rs`、`src/app/files/tests.rs`
- `src/app/update/files.rs`（含 `tests.rs`）
- `src/input/files.rs`
- `src/remote/files.rs`（含 `tests.rs`）
- `src/event/files/mod.rs`、`src/event/files/local.rs`、`src/event/files/remote.rs`、`src/event/files/preview.rs`
- `src/event/mouse/files.rs`
- `src/ui/right_panel/files/mod.rs`、`src/ui/right_panel/files/geometry.rs`、`src/ui/right_panel/files/list.rs`、`src/ui/right_panel/files/preview.rs`、`src/ui/right_panel/files/tests.rs`
- `src/ui/text/files.rs`

---

## 4. 总体架构与端到端数据流

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│                                  TUI 输入层                                   │
│  键盘: src/input/mod.rs → src/input/files.rs (Routed::Files(FilesCommand))   │
│  鼠标: src/event/mouse/{press,hover,wheel}.rs → src/event/mouse/files.rs     │
│  工作区切换: src/app/update/workspace.rs → update::files::sync_workspace     │
└────────────────────────────────────┬─────────────────────────────────────────┘
                                     ▼
┌──────────────────────────────────────────────────────────────────────────────┐
│                        纯状态层 (src/app/files/ + update/files.rs)            │
│  AppState.files_panel: FilesPanel                                            │
│   ├─ scope: FilesScope (Local | Remote { host_id, os, display_target })      │
│   ├─ current_dir: FilesPath (POSIX "/" 或 Windows "C:/..." 或 VirtualDrives) │
│   ├─ stage: FolderStage (Idle | Loading { ticket } | Loaded | Failed(err))   │
│   ├─ entries: Vec<FileEntry> (单目录 ≤ 10,000, 已排序)                        │
│   ├─ filter: SingleLineInput + filtered_indices: Vec<usize> (fuzzy::rank)    │
│   ├─ lru: FolderLruCache (≤ 16 dirs, ≤ 20,000 total entries)                 │
│   ├─ workspace_memory: HashMap<String, FilesPath> (按 persistence_key 记忆)   │
│   ├─ preview: Option<FilePreviewState> (只读预览, ≤ 64 KiB)                   │
│   └─ pending_request: Option<FilesIoRequest> (待事件层取走的异步 I/O 意图)     │
└──────────────────┬───────────────────────────────────────┬───────────────────┘
                   │ 1. 事件循环泵取 pending_request         │ 4. 只读渲染 (&AppState)
                   ▼                                       ▼
┌───────────────────────────────────────────┐  ┌───────────────────────────────┐
│  异步 I/O 调度层 (src/event/files/)        │  │  UI 渲染层                     │
│  FilesBrowserManager                      │  │  src/ui/right_panel/files/    │
│   ├─ active_list_task: Option<(ticket,    │  │   ├─ geometry.rs (布局矩形)    │
│   │      CancellationToken, JoinHandle)>  │  │   ├─ mod.rs (面包屑/搜索栏/空态)│
│   ├─ active_preview_task: Option<...>     │  │   ├─ list.rs (虚拟滚动列表)    │
│   ├─ remote_pool: HashMap<host_id,        │  │   └─ preview.rs (64KiB 预览)  │
│   │      CachedRemoteClient> (按需建连)    │  └───────────────────────────────┘
│   └─ tx/rx: mpsc::Receiver<FilesIoEvent>  │
│                                           │
│  本地执行: tokio::fs::read_dir 流式分批    │
│  远端执行: 优先复用 PaneSession::Remote    │
│           的 RemoteExecHandle，无则走      │
│           remote_pool → exec_stream       │
│           (POSIX sh/py3 | Win PowerShell) │
└──────────────────┬────────────────────────┘
                   │ 2. FilesIoEvent::Part { ticket, batch } (每 500 条)
                   │    FilesIoEvent::Done { ticket, resolved_dir, truncated }
                   │    FilesIoEvent::Fail { ticket, error }
                   │    FilesIoEvent::PreviewReady / PreviewFail
                   ▼
┌──────────────────────────────────────────────────────────────────────────────┐
│  事件回投: event/mod.rs → update::files::apply_io_event(state, ev)            │
│  • 校验 ticket == current_ticket，过期事件 O(1) 静默丢弃                       │
│  • 追加批次 → 增量排序/重算 fuzzy 过滤 → 完成时写入 FolderLruCache             │
└──────────────────────────────────────────────────────────────────────────────┘
```

---

## 5. Yazi 风格防 OOM 遍历与内存安全设计（核心重点）

参考 `yazi-core/src/tab/folder.rs`、`yazi-vfs/src/entries.rs` 与 `yazi-fs/src/stage.rs`，通过 **五道硬防线** 保证在任何操作系统磁盘（包括百万级文件的目录或高延迟远端 SSH）下都不会出现 OOM 或 UI 卡死：

### 5.1 五道内存与并发硬防线

| 防线 | 常量/机制 | 具体数值与语义 |
|---|---|---|
| **1. 单层非递归读取** | `read_dir` / `scandir` / `EnumerateFileSystemInfos` | 永远只枚举**当前目录直接子项**，绝不递归遍历子目录，也不计算子目录递归体积 |
| **2. 流式分批 + 单目录硬截断** | `FILES_CHUNK_SIZE = 500`<br>`FILES_MAX_DIR_ENTRIES = 10_000` | 本地与远端均流式读取，每累计 `500` 条（或经过 `40ms`）发送一批 `FilesIoEvent::Part`，读到第 `10_001` 条立即设置 `truncated = true` 并**提前终止迭代与关闭句柄/SSH 通道** |
| **3. Ticket 代号 + 立即取消** | `ticket: u64`<br>`CancellationToken` | 每次跳转目录、刷新或切换工作区立即递增 `ticket` 并调用旧任务的 `token.cancel()`；后台任务通过 `tokio::select!` 立即中断并释放 `ReadDir` / 关闭 SSH `Channel`；主线程收到旧 `ticket` 事件直接丢弃 |
| **4. 有界 LRU 目录缓存** | `FILES_LRU_MAX_DIRS = 16`<br>`FILES_LRU_MAX_TOTAL_ENTRIES = 20_000` | 仅缓存完整加载的目录（按 `(scope_key, normalized_dir)` 索引）；插入新目录前若超过目录数或总条目数上限，按 LRU 顺序循环淘汰最久未访问目录；单目录本身条目超过 10,000 时最多占用 ~1.2 MB，全局缓存严格封顶 **~2.5 MB** |
| **5. 远端通道输出与预览硬上限** | `REMOTE_FILES_MAX_BYTES = 2 * 1024 * 1024` (2 MiB)<br>`REMOTE_FILES_TIMEOUT = 8s`<br>`FILES_PREVIEW_MAX_BYTES = 64 * 1024` (64 KiB) | 远端列目录超过 2 MiB 或 8s 立即 `CloseChannelOnDrop` 关闭 SSH 通道并返回已解析的前缀 + `truncated = true`；文件预览严格只读前 `65_537` 字节（多读 1 字节用于判定是否截断） |

### 5.2 紧凑条目数据结构（`src/app/files/entry.rs`）

为控制内存占用，条目仅保存展示与排序所需的最小元数据（**不保存完整绝对路径**，完整路径在需要时由 `current_dir.join(&entry.name)` 即时拼接）：

```rust
/// 条目类型（按排序优先级排列：驱动器/目录在前，文件在后）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileEntryKind {
    /// Windows 盘符根条目（仅在 `FilesPath::WindowsDrives` 虚拟目录下出现，如 `C:\`）。
    Drive,
    /// 普通目录。
    Directory,
    /// 指向目录的符号链接。
    SymlinkDir,
    /// 普通文件。
    File,
    /// 指向文件的符号链接（或悬空链接）。
    SymlinkFile,
}

impl FileEntryKind {
    pub fn is_navigable_dir(self) -> bool {
        matches!(self, Self::Drive | Self::Directory | Self::SymlinkDir)
    }
}

/// 单个目录条目（紧凑结构，单条堆内存 ~80-120 B）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    /// 直接文件名（或 Windows 驱动器标签如 `C:\`），不含父路径。
    pub name: String,
    pub kind: FileEntryKind,
    /// 文件字节大小（目录/驱动器为 `None`）。
    pub size: Option<u64>,
    /// Unix 时间戳（秒），可选，用于展示或扩展。
    pub modified_secs: Option<i64>,
    /// 是否为隐藏项（POSIX 以 `.` 开头；Windows 以 `.` 开头或含 `FILE_ATTRIBUTE_HIDDEN`）。
    pub is_hidden: bool,
    /// 目录是否不可读或元数据获取降级（参考 Yazi `File::from_dummy`）。
    pub is_dummy: bool,
}
```

### 5.3 状态机（对齐 Yazi `FolderStage`）

```rust
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FolderStage {
    /// 尚未加载任何目录（例如首次切入前）。
    #[default]
    Idle,
    /// 正在流式接收目录条目（`ticket` 为当前有效请求代号）。
    Loading { ticket: u64 },
    /// 当前目录已完整加载（或达到硬上限后正常截断）。
    Loaded { truncated: bool },
    /// 加载失败（权限不足、路径不存在、SSH 断开或超时）。
    Failed(FilesError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilesError {
    NotFound(String),
    PermissionDenied(String),
    RemoteDisconnected(String),
    RemoteConnecting,
    HostUnavailable(String),
    Timeout,
    Other(String),
}
```

### 5.4 有界 LRU 目录缓存（`src/app/files/cache.rs`）

```rust
/// 缓存键：`(作用域键, 规范化路径)`。
/// - 本地固定为 `"local"`；
/// - 远端为 `"remote://<host_id>"`。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FolderCacheKey {
    pub scope_key: String,
    pub dir: FilesPath,
}

#[derive(Debug, Clone)]
pub struct CachedFolder {
    pub entries: Vec<FileEntry>,
    pub truncated: bool,
    pub cached_at: Instant,
}

/// 有界 LRU 目录缓存：
/// - 目录数上限 `FILES_LRU_MAX_DIRS = 16`
/// - 全局条目总上限 `FILES_LRU_MAX_TOTAL_ENTRIES = 20_000`
/// - TTL `FILES_LRU_TTL = 30s`（命中缓存立即展示，过期则后台静默或手动刷新）
pub struct FolderLruCache {
    order: VecDeque<FolderCacheKey>,
    map: HashMap<FolderCacheKey, CachedFolder>,
    total_entries: usize,
}
```

- **淘汰策略**：`insert(key, folder)` 时若 `key` 已存在则先扣除旧条目数并移至队尾；若新 `entries.len() > FILES_LRU_MAX_TOTAL_ENTRIES` 则直接不缓存；否则在 `self.map.len() >= FILES_LRU_MAX_DIRS || self.total_entries + new_len > FILES_LRU_MAX_TOTAL_ENTRIES` 时从 `order.pop_front()` 循环淘汰直到满足双上限。
- **切目录命中缓存**：优先从 LRU 取出立刻渲染（0ms 响应），如果 `cached_at.elapsed() > 30s` 则同时在后台触发带新 `ticket` 的静默刷新，加载完成后平滑替换。

---

## 6. 跨 OS 路径模型与根导航（`src/app/files/path.rs`）

为同时支持 **macOS / Linux（POSIX）** 与 **Windows（含多盘符）**，且在本地 macOS 运行 `lx-tui` 时也能无损处理远端 `win-box` 的 Windows 路径，**禁止在 `app/files/` 中使用 `std::path::PathBuf` 做跨平台拼接**（因为 macOS 上的 `PathBuf` 不认识 `C:\Users` 的盘符语义）。

定义纯语义路径类型 `FilesPath`：

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathStyle {
    Posix,
    Windows,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FilesPath {
    /// POSIX 绝对路径（始终以 `/` 开头，除根 `/` 外无尾斜杠，如 `/Users/yonah/projects`）。
    Posix(String),
    /// Windows 虚拟盘符根目录（列出 `C:\`、`D:\` 等逻辑驱动器）。
    WindowsDrives,
    /// Windows 绝对路径（统一使用 `/` 内部规范化存储，展示时转为 `\`，如 `C:/Users/yonah` -> `C:\Users\yonah`；盘符根规范为 `C:/`）。
    Windows(String),
}
```

关键纯函数与边界用例：
1. **`FilesPath::parse(raw: &str, style: PathStyle) -> Option<Self>`**：
   - POSIX：折叠重复 `/`、剥离尾 `/`（保留 `/` 本身）；
   - Windows：将 `\` 统一为 `/`；`""` 或 `"drives://"` → `WindowsDrives`；`"C:"` / `"C:/"` / `"C:\\"` → `Windows("C:/")`；`"C:/Users/foo/"` → `Windows("C:/Users/foo")`；保留大小写但比较盘符时统一大写（`"c:/"` → `"C:/"`）。
2. **`FilesPath::parent(&self) -> Option<Self>`**：
   - `Posix("/")` → `None`（已是顶层根，不显示 `..`）；
   - `Posix("/Users/yonah")` → `Some(Posix("/Users"))`；`Posix("/Users")` → `Some(Posix("/"))`；
   - `WindowsDrives` → `None`（已是顶层根，不显示 `..`）；
   - `Windows("C:/")` → `Some(WindowsDrives)`（从盘符根再向上即进入盘符选择列表！）；
   - `Windows("C:/Users/yonah")` → `Some(Windows("C:/Users"))`；`Windows("C:/Users")` → `Some(Windows("C:/"))`。
3. **`FilesPath::join(&self, name: &str) -> Self`**：
   - `WindowsDrives.join("C:\\")` → `Windows("C:/")`；
   - `Windows("C:/").join("Users")` → `Windows("C:/Users")`；
   - `Posix("/").join("etc")` → `Posix("/etc")`。
4. **`FilesPath::display(&self) -> String`**：
   - `WindowsDrives` → `"Drives"`；
   - `Windows(s)` → 将 `/` 转为 `\` 显示（如 `C:\Users\yonah`），复制路径时同样输出原生分隔符！
   - `Posix(s)` → 原样显示（如 `/Users/yonah`）。
5. **`FilesPath::breadcrumbs(&self) -> Vec<(String, FilesPath)>`**：
   - 供顶部路径栏渲染与点击直达任意祖先目录；窄宽时左侧自动以 `…/` 省略前段，保留尾部 2-3 段完整可点。

---

## 7. 本地与远端流式目录读取设计

### 7.1 本地目录流式读取（`src/event/files/local.rs`）

- **OS 驱动器根（Windows 本地运行时）**：在 `#[cfg(windows)]` 下当目标为 `FilesPath::WindowsDrives` 时遍历 `A..=Z` 检查 `format!("{drive}:\\")` 是否存在（放在 `src/platform/` 下按 `#[cfg(windows)]` 门控，遵守项目规范“OS 专属代码只允许出现在 `src/platform/`”）。
- **常规目录流式分批**：
  - 使用 `tokio::fs::read_dir(&dir)` 异步逐条迭代；
  - 对每条 `DirEntry` 获取 `file_type().await` 与 `metadata().await`（失败时降级为 `is_dummy = true`，绝不因单个无权限文件中断整目录）；
  - 通过 `tokio::select! { biased; _ = token.cancelled() => return, next = rd.next_entry() => ... }` 保证切目录时 **0ms 取消**；
  - 每累计 `500` 条（或距上次 flush 超过 `40ms`）立即通过 `tx.send(FilesIoEvent::Part { ticket, entries })` 推送到主循环；
  - 当总计数达到 `FILES_MAX_DIR_ENTRIES (10_000)` 后若仍能 `next_entry()` 读出下一条，则标记 `truncated = true` 并立即 `break` 发送 `Done`，彻底封顶内存。

### 7.2 远端 SSH 流式读取与多 OS 适配（`src/remote/fs.rs` + `src/remote/files.rs`）

#### A. 流式 SSH `exec_stream` 能力（`src/remote/fs.rs`）
现有 `exec_capture` 会把全部 stdout 攒成完整 `String` 才返回。为对齐 Yazi 的流式分批与即时取消，在 `src/remote/fs.rs` 新增通用流式执行函数：

```rust
/// 在已有 SSH Handle 上打开独立 `exec` 通道，按行流式回调 stdout；
/// 支持 `CancellationToken` 即时中止、字节硬上限与超时硬上限，退出时由 `CloseChannelOnDrop` 保证发送 `CHANNEL_CLOSE`。
pub(crate) async fn exec_stream_lines<F>(
    handle: &client::Handle<SshClientHandler>,
    command: &str,
    timeout: Duration,
    max_stdout_bytes: usize,
    cancel: CancellationToken,
    mut on_line: F,
) -> Result<RemoteStreamSummary, RemoteScanError>
where
    F: FnMut(&str) -> ControlFlow<()>,
```

- 当 `on_line` 返回 `ControlFlow::Break(())`（例如已收到 `10_001` 条触发截断）或 `cancel.cancelled()` 触发时，循环立即退出并触发 `close_guard.close_now().await`，不会继续拉取远端剩余输出。
- 复用 `CloseChannelOnDrop`，绝不泄漏 SSH `MaxSessions`。

#### B. 三类远端 OS 的精确列目录命令（`src/remote/files.rs`）

统一输出协议（TSV，单行一条，避免换行/制表符注入）：
- 第 1 行：`ROOT\t<resolved_path>`（Windows 虚拟根为 `ROOT\tDRIVES`）
- 数据行：`<KIND>\t<SIZE>\t<MTIME>\t<HIDDEN>\t<NAME_ESC>`
  - `KIND`：`V`（Drive）/ `D`（Dir）/ `LD`（Symlink→Dir）/ `F`（File）/ `LF`（Symlink→File）
  - `SIZE`：字节数或 `-`
  - `MTIME`：Unix 秒或 `-`
  - `HIDDEN`：`1` 或 `0`
  - `NAME_ESC`：文件名（若含 `\t`/`\r`/`\n` 则进行 `\t`→`\\t`、`\n`→`\\n` 等转义，防止破坏 TSV 协议）

1. **Windows 远端（`win-box`，`os == Some(RemoteOs::Windows)`）**：
   - 沿用 `encode_powershell_utf16le` + `-NoProfile -NonInteractive -EncodedCommand` + Base64 传参，零注入风险；
   - **当目标为 `WindowsDrives`**：
     ```powershell
     [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
     [Console]::Out.WriteLine("ROOT`tDRIVES")
     foreach ($d in [System.IO.DriveInfo]::GetDrives()) {
       if ($d.IsReady) {
         [Console]::Out.WriteLine("V`t-`t-`t0`t$($d.Name)")
       }
     }
     ```
   - **当目标为具体目录（或 `None` 回退 `$HOME`）**：
     ```powershell
     [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
     $raw = [System.Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('<root_b64>')).Trim()
     if ([string]::IsNullOrEmpty($raw)) { $raw = $HOME }
     if ($raw -match '^[A-Za-z]:$') { $raw = $raw + '\' }
     if (-not (Test-Path -LiteralPath $raw -PathType Container)) { exit 2 }
     $di = [System.IO.DirectoryInfo]::new($raw)
     $root = $di.FullName.TrimEnd('\','/')
     if ($root -match '^[A-Za-z]:$') { $root = $root + '\' }
     [Console]::Out.WriteLine("ROOT`t$($root -replace '\\','/')")
     $n = 0; $limit = 10001
     foreach ($it in $di.EnumerateFileSystemInfos()) {
       $attrs = $it.Attributes
       $isDir = (($attrs -band [System.IO.FileAttributes]::Directory) -ne 0)
       $isLink = (($attrs -band [System.IO.FileAttributes]::ReparsePoint) -ne 0)
       $isHid = if ((($attrs -band [System.IO.FileAttributes]::Hidden) -ne 0) -or $it.Name.StartsWith('.')) { '1' } else { '0' }
       $kind = if ($isLink -and $isDir) { 'LD' } elseif ($isLink) { 'LF' } elseif ($isDir) { 'D' } else { 'F' }
       $size = if ($isDir) { '-' } else { try { [string]$it.Length } catch { '-' } }
       $mt = try { [string][DateTimeOffset]::new($it.LastWriteTimeUtc).ToUnixTimeSeconds() } catch { '-' }
       $name = $it.Name.Replace('\', '\\').Replace("`t", '\t').Replace("`r", '\r').Replace("`n", '\n')
       [Console]::Out.WriteLine("$kind`t$size`t$mt`t$isHid`t$name")
       $n++; if ($n -ge $limit) { break }
     }
     ```
   - 关键点：`EnumerateFileSystemInfos()` 为惰性流式枚举（不一次性加载数组），到达 `10_001` 条立即 `break`。

2. **Linux (`yonha-ubuntu`) 与 macOS (`mac-deploy`) 远端（POSIX 统一方案）**：
   - 采用 **`python3` 优先 + 纯 `/bin/sh` 兜底** 的单条复合命令（兼容 BSD/macOS 与 GNU/Linux，零外部依赖）：
     - 若远端有 `python3`（macOS 与 Ubuntu 几乎标配）：执行内联 `os.scandir(abs_root)`，单进程直接读 `d_type` + `lstat`/`stat`，单目录 10,000 条仅需 ~15ms，逐行 `flush` 输出，达到 `10_001` 条立即 `break`；
     - 若远端无 `python3`：自动回退纯 POSIX `/bin/sh`（`ls -1A "$abs"` + `[ -L ]`/`[ -d ]` 分流 + `head -n 10001`），保证最小化容器也能正常浏览。
   - 路径参数经 `posix_single_quote` 严格转义，杜绝任意命令注入。

#### C. 远端文件只读预览命令（`64 KiB` 硬上限）
- **POSIX（Linux / macOS）**：
  - 先检查 `[ -f "$p" ] && [ -r "$p" ]`，再通过 `head -c 65537 -- "$p"` 经 `exec_capture_bytes` 读取原始字节（兼容 macOS BSD `head` 与 Linux GNU `head`）。
- **Windows**：
  - PowerShell 打开 `[System.IO.File]::OpenRead($p)`，读取最多 `65537` 字节并输出 Base64，Rust 端解码为 `Vec<u8>`。
- **二进制检测与截断判定（本地与远端完全统一）**：
  - 读取长度 `> 65536` → 截取前 `65536` 字节并标记 `truncated = true`；
  - 检查前 `8192` 字节是否含 `\0`（NUL 字节）或非 UTF-8 比例过高 → 标记 `PreviewContent::Binary { size }`，拒绝乱码渲染，展示友好的英文提示（如 `Binary file (1.2 MB) — preview not available`）；
  - UTF-8 文本 → 按扩展名推断语言（`.rs`/`.ts`/`.py`/`.json`/`.toml`/`.md`/`.sh`/`.ps1` 等），渲染时调用已有 `ui::markdown_render::highlight::highlight_line` 逐行着色。

#### D. 远端连接复用与按需建连（`src/event/files/remote.rs`）

```rust
/// 为远端文件浏览获取可用的 SSH Handle 与 Windows Shell 类型：
/// 1. 优先扫描当前激活远端工作区中任意 `PaneSession::Remote` 已连接窗格，直接克隆其 `Arc<RemoteExecHandle>`（零额外握手）；
/// 2. 若无已连接窗格，则查询 `FilesRemotePool`（按 `host_id` 缓存的轻量 SSH 控制连接）；
/// 3. 若池中无存活连接，则在后台任务中调用既有 `remote::client::connect_ssh` 建连（复用 TOFU 主机指纹校验与 Password/Publickey/Keyboard-Interactive 认证），成功后写入池中并执行本次列目录。
```

- 池生命周期清理：当用户在 Web 设置中删除/修改某个 `RemoteHostConfig`、或退出应用时，自动关闭对应 `host_id` 的池连接。

---

## 8. 顶部模糊匹配对齐方案

严格对齐项目现有 `src/app/markdown/fuzzy.rs`：

1. **复用方式**：
   - 当顶部搜索框 `filter.text().trim()` 为空时：按当前排序规则直接展示可见条目（遵循 `show_hidden` 开关，目录在前、文件在后、同类按名称不区分大小写字典序）；
   - 当搜索词非空时：先按 `show_hidden` 筛选基础集合（若搜索词以 `.` 开头，自动临时包含隐藏项以便直接搜 `.env` / `.gitignore`，对齐 Yazi 体验），再调用 `crate::app::markdown::fuzzy::rank_paths`：
     ```rust
     let ranked = crate::app::markdown::fuzzy::rank_paths(
         &visible_candidates,
         query,
         visible_candidates.len(), // 单目录已封顶 10,000，O(N) 毫秒级完成
         |entry| entry.name.as_str(),
         |entry| entry.kind.is_navigable_dir(),
     );
     ```
   - 保持与 `@` Mention / `/cd` / `/move` **完全一致的打分权重**：
     - 32 位字符位掩码 $O(1)$ 剪枝；
     - 词边界（`/`、`_`、`-`、`.`、驼峰大写）跳跃回溯；
     - 前缀命中 `2.0x`、文件名精确 `1.5x` / 前缀 `1.25x`。
2. **输入控件复用**：
   - 直接复用项目现有单行输入框组件 `SingleLineInput`（与 `Prompt` 树搜索框、`Docs` 树搜索框、`Todo` 作用域搜索框同款），支持光标移动、选区、退格、清空与硬件光标定位。
3. **过滤结果与选中态同步**：
   - 输入变化时自动将 `selected` 归零、重置 `scroll`；
   - 每次流式 `FilesIoEvent::Part` 到达时若搜索框非空，增量重算 `filtered_indices`；
   - 进入子目录或返回上级时自动清空搜索框并恢复完整目录列表。

---

## 9. UI 布局、交互与文案规范（`src/ui/right_panel/files/` & `src/ui/text/files.rs`）

### 9.1 容器顶栏与底栏

- **顶边框 Tab 顺序**（`src/ui/right_panel/mod.rs`）：
  `Prompt │ Docs │ Todo │ Preview │ Web │ Files`
  标签常量定义在 `src/ui/text/files.rs`：`pub const RIGHT_TAB_FILES_LABEL: &str = "Files";`。
- **底边框信息**（`src/ui/right_panel/mod.rs::render_bottom`）：
  - 隐藏 `[pin]`（仅保留右侧 `[▶]` 折叠按钮）；
  - 左侧显示当前目标身份：本地显示 `Local`，远端显示 `◈ <display_target>`（如 `◈ win-box`、`◈ mac-deploy`、`◈ yonha-ubuntu`），与左侧栏远端配色 `style::workspace_remote()` 一致。

### 9.2 面板内部布局（列表模式 vs 预览模式）

**列表模式（`FilesViewMode::List`）**：
```text
┌ Prompt │ Docs │ Todo │ Preview │ Web │ Files ─┐
│ /Users/yonah/projects/lx-tui      [H] [↻]     │  ← 行 0: 面包屑路径栏 + Hidden 开关 + 刷新按钮
│ ───────────────────────────────────────────── │  ← 行 1: 分割线
│ 🔍 Filter files...                            │  ← 行 2: 顶部模糊匹配输入框（占位 muted）
│ ───────────────────────────────────────────── │  ← 行 3: 分割线
│  ↩ ..                                         │  ← 行 4+: 目录列表（非根时首行固定为 `..`）
│  ▸ src/                                       │     选中行 `style::selection()`，悬停 `style::hover()`
│  ▸ docs/                                      │     右侧压暗对齐显示文件大小（如 `4.2K`）
│    Cargo.toml                          2.8K   │     右缘复用无轨道 thumb `▐` 滚动条
│    README.md                           6.1K   │
│                                               │
│ 42 items · truncated (10,000+)                │  ← 末行（可选状态条：加载中 spinner / 截断提示 / 条目数）
└ Local ─────────────────────────────────── [▶] ┘
```

**只读预览模式（`FilesViewMode::Preview`）**：
```text
┌ Prompt │ Docs │ Todo │ Preview │ Web │ Files ─┐
│ ← Cargo.toml                  2.8K  [Copy]    │  ← 行 0: 返回按钮 + 文件名 + 大小 + Copy Path
│ ───────────────────────────────────────────── │  ← 行 1: 分割线
│   1 │ [package]                               │  ← 行 2+: 行号 + 语法高亮正文（复用 highlight_line）
│   2 │ name = "lx-tui"                         │     支持上下滚动 / 鼠标滚轮 / PageUp / PageDown
│   3 │ version = "0.1.0"                       │     超过 64 KiB 时底部显示截断提示行
│ ...                                           │
└ ◈ yonha-ubuntu ────────────────────────── [▶] ┘
```

### 9.3 键盘与鼠标交互表

| 场景 | 按键 / 鼠标 | 行为 |
|---|---|---|
| **列表模式 — 焦点在搜索框/列表** | 字符输入 / `Backspace`(搜索词非空) | 编辑顶部模糊搜索框并实时过滤 |
| **列表模式 — 导航** | `Up` / `Down` / `PageUp` / `PageDown` / `Home` / `End` | 移动选中行并自动滚动视口 |
| **列表模式 — 进入/打开** | `Enter` / 鼠标双击行 | `..` 返回上级；目录/驱动器进入子目录；普通文件打开 64 KiB 只读预览 |
| **列表模式 — 返回上级** | `Backspace`（搜索词为空时）/ `Alt+Up` / 点击面包屑祖先段 | 返回父目录（Windows 盘符根向上进入 `Drives` 列表） |
| **列表模式 — 清空/快捷** | `Esc`（搜索词非空时） | 清空模糊搜索词 |
| **列表模式 — 隐藏文件** | `Ctrl+H` / 点击顶栏 `[H]` | 切换 `show_hidden`（隐藏/显示点文件与 Windows 隐藏项） |
| **列表模式 — 刷新** | `Ctrl+R` / 点击顶栏 `[↻]` | 清除当前目录 LRU 缓存并重新流式加载 |
| **列表模式 — 鼠标** | 左键单击行 / 右键单击行 / 滚轮 | 单击选中并聚焦 `FocusedContainer::Files`；右键弹出上下文菜单（`Copy Path`、`Refresh`、`Toggle Hidden`）；滚轮仅滚动视口不改选中行 |
| **预览模式** | `Esc` / `Backspace` / 点击顶栏 `←` | 退出预览返回目录列表（保留原选中行与滚动位置） |
| **预览模式** | `Up` / `Down` / `PageUp` / `PageDown` / `Home` / `End` / 滚轮 | 滚动预览正文 |
| **预览模式** | 点击顶栏 `[Copy]` / `Ctrl+C` | 复制当前文件完整路径（触发 `Effect::CopyText` + 右栏容器 Toast） |

### 9.4 英文文案常量（全部收敛在 `src/ui/text/files.rs`）

严格遵守项目规范“所有用户可见文案一律英文，禁止中文泄漏到界面”：
- `RIGHT_TAB_FILES_LABEL = "Files"`
- `FILES_SEARCH_PLACEHOLDER = "Filter files..."`
- `FILES_SCOPE_LOCAL = "Local"`
- `FILES_DRIVES_ROOT = "Drives"`
- `FILES_EMPTY_DIR = "Empty directory"`
- `FILES_NO_MATCHES = "No matching files"`
- `FILES_LOADING = "Loading..."`
- `FILES_CONNECTING = "Connecting to remote host..."`
- `FILES_TRUNCATED_FMT` (`"Truncated at 10,000 entries"`)
- `FILES_PREVIEW_TRUNCATED = "Preview truncated at 64 KiB"`
- `FILES_PREVIEW_BINARY = "Binary file — preview not available"`
- `FILES_PREVIEW_EMPTY = "Empty file"`
- `FILES_ACTION_COPY_PATH = "Copy Path"`
- `FILES_ACTION_REFRESH = "Refresh"`
- `FILES_ACTION_SHOW_HIDDEN = "Show Hidden Files"`
- `FILES_ACTION_HIDE_HIDDEN = "Hide Hidden Files"`
- `FILES_ACTION_RETRY = "Retry"`
- `FILES_TOAST_PATH_COPIED = "Path copied"`

---

## 10. 测试与验证计划

### 10.1 单元测试（全离线、零网络依赖）
1. **路径模型单测（`src/app/files/tests.rs`）**：
   - POSIX 根 `/`、多层路径、`parent`、`join`、面包屑生成；
   - Windows `C:\` → `parent` → `WindowsDrives` → `join("D:\\")` → `Windows("D:/")`；
   - 特殊字符路径（空格、中文、单引号、`$(whoami)`）。
2. **LRU 缓存与防 OOM 边界单测（`src/app/files/tests.rs`）**：
   - 写入 17 个目录验证第 1 个被 LRU 淘汰；
   - 写入总条目超过 `20_000` 验证按最久未访问淘汰直至 `total_entries <= 20_000`；
   - 过期 `ticket` 的 `Part`/`Done`/`Fail` 事件被严格忽略。
3. **模糊过滤对齐单测（`src/app/files/tests.rs`）**：
   - 复用 `fuzzy::rank_paths` 验证前缀优先、文件名精确命中加权、输入 `.` 自动匹配隐藏文件、切目录清空搜索词。
4. **远端命令构造与解析单测（`src/remote/files.rs`）**：
   - Windows PowerShell 脚本 Base64 路径注入防护、盘符根命令、TSV 转义解析（含 `\t`/`\n`/中文/符号链接/`Hidden` 标记）；
   - POSIX `python3` + `/bin/sh` 双轨命令转义与 TSV 解析、截断行安全忽略；
   - 二进制 NUL 检测与 `64 KiB` 截断判定。
5. **UI 渲染与交互单测（`src/ui/right_panel/files/tests.rs`）**：
   - 顶栏 `Files` Tab 渲染与命中、窄宽尾部丢弃行为不变；
   - 面包屑、搜索框、列表虚拟滚动、`..` 首行、空态、加载态、截断提示、预览态渲染；
   - 切换工作区（Local ↔ Remote）保留各自上次浏览路径。

### 10.2 真实远端主机集成测试（`win-box` / `mac-deploy` / `yonha-ubuntu`）

编写可按需运行的 live 集成测试（`#[ignore]` 标记，读取 `~/.lx-t-dev/config/remote.json`）：
- **`win-box`（Windows）**：
  - 连接并列出默认 `$HOME`、进入子目录、向上回退至 `C:\`、再向上列出 `WindowsDrives`（`C:\` 等盘符）、预览一个文本文件、校验 10,000 条硬上限与 8s 超时保护。
- **`mac-deploy`（macOS / BSD）**：
  - 连接并列出 `$HOME`、向上回退至 `/`、切换 `show_hidden` 验证 `.zshrc`/`.ssh` 可见性、预览文本文件。
- **`yonha-ubuntu`（Linux / GNU）**：
  - 连接并列出 `$HOME`、进入 `/usr/bin` 或 `/etc` 验证大目录流式分批加载与模糊过滤响应、验证预览与二进制文件拦截（如 `/bin/ls`）。

### 10.3 常规质量门禁
- `rtk cargo fmt --check`
- `rtk cargo clippy --all-targets -- -D warnings`
- `rtk cargo test`（针对受影响模块精准运行 + 回归）

---

## 11. 二期增强设计（交互打磨、路径直达/跨目录模糊搜索、底部收藏栏与完整右键菜单）

### 11.1 已确认的二期边界（Grill Me 决策记录）

| 序号 | 决策项 | 已确认结论 |
|---|---|---|
| 1 | **返回上级单击生效** | 点击 `↩ ..` 行**单击一次**立即返回上级目录（无需双击） |
| 2 | **Hover 与选中视觉对齐** | 完全对齐 `src/ui/right_panel/prompt/tree.rs`：悬停行整行铺 `style::selection()`；选中行不铺底色，仅左侧显示 `text::AGENT_SELECTED_MARKER` |
| 3 | **路径快捷跳转 + 跨目录模糊搜索** | **双模融合**：① 输入含 `/`、`\`、`~` 或盘符（如 `C:`）时拆分 `(dir_prefix, leaf_filter)`，防抖 150ms 按需单层拉取目标目录并模糊过滤，回车直达目录或打开命中项；② 输入纯关键词时先 0ms 过滤当前目录，防抖 200ms 后在当前目录向下触发有界子目录搜索（深度 ≤ 4、根目录自动降为 1、上限 2,000 条、超时 3s、随时可取消） |
| 4 | **底部收藏栏（Favorites）** | 参考 Prompt `[rec]` 抽屉交互（`├favorites───[x]┤`）；通过 `Ctrl+F` 或顶栏 `[fav]` 开关；展开后原文件列表仍可点击，子焦点在 `List` ↔ `Favorites` 间自由切换；双击收藏项快速打开；按主机作用域（`local` / `remote://<host_id>`）隔离并持久化至 `<user-data-root>/config/files_favorites.json` |
| 5 | **完整右键菜单（只读）** | 文件列表项：`Open`、`Add/Remove Favorite`、`Copy Path`、`Copy Name`、`Refresh`、`Show/Hide Hidden Files`；收藏栏项：`Open`、`Open Parent Folder`、`Copy Path`、`Remove from Favorites` |

