# 右侧容器新增 `Files` Tab — 执行任务清单 (`task.md`)

- **关联设计**：[`design.md`](design.md)
- **当前状态**：**已完成 T1–T9 全部实现、单元测试与三端远端实机测试（待用户确认是否合并至 `dev`）**
- **硬性规范约束**：
  1. 所有新增及修改的生产代码文件严格 **`< 1000` 行**（单测文件建议 `≤ 1000` 行，按 `tests.rs` 独立挂载）；
  2. 生产代码严禁 `unwrap()` / `expect()`，错误统一 `Result` 传播；日志统一 `tracing`；
  3. 所有 TUI 用户可见文案一律**英文**，集中收敛在 `src/ui/text/files.rs`；
  4. OS 专属代码（如 Windows 本地盘符枚举）仅允许放在 `src/platform/` 并加 `#[cfg(...)]` 门控；
  5. `app/` 纯状态与纯更新（零 IO/线程），`ui/` 纯只读渲染，`event/` 唯一异步泵。

---

## 任务总览表

| 任务 ID | 任务名称 | 核心涉及文件 | 预计行数（新文件） | 状态 |
|---|---|---|---:|---|
| **T1** | 核心路径、条目模型与有界 LRU 缓存 | `src/app/files/{mod,entry,path,cache,preview}.rs` | ~580 | 已完成 |
| **T2** | 右侧 Tab 枚举、焦点与纯状态更新 | `src/app/state/interaction.rs`, `src/app/state.rs`, `src/app/update/{right_panel,files,workspace}.rs` | ~420 | 已完成 |
| **T3** | 远端流式 SSH `exec_stream_lines` 与跨 OS 命令层 | `src/remote/fs.rs`, `src/remote/files.rs` | ~420 | 已完成 |
| **T4** | 本地流式读取、远端按需连接池与异步事件泵 | `src/platform/`, `src/event/files/{mod,local,remote,preview}.rs`, `src/event/mod.rs` | ~520 | 已完成 |
| **T5** | 键盘输入路由（`FocusedContainer::Files`） | `src/input/files.rs`, `src/input/mod.rs` | ~180 | 已完成 |
| **T6** | UI 文案与右侧 `Files` 面板渲染（列表 + 预览） | `src/ui/text/files.rs`, `src/ui/right_panel/mod.rs`, `src/ui/right_panel/files/*.rs` | ~680 | 已完成 |
| **T7** | 鼠标点击、双击、右键菜单、悬停与滚轮交互 | `src/event/mouse/files.rs`, `src/event/mouse/{press,hover,wheel}.rs`, `src/app/overlay/` | ~360 | 已完成 |
| **T8** | 单元测试全覆盖（路径/LRU/模糊/远端解析/UI） | `src/app/files/tests.rs`, `src/remote/files.rs`, `src/ui/right_panel/files/tests.rs` | ~550 | 已完成 |
| **T9** | 三端真实远端主机集成测试与全量门禁校验 | `tests/remote_files_live.rs`（`win-box` / `mac-deploy` / `yonha-ubuntu`） | ~220 | 已完成 |
| **T10** | 收藏栏 JSON 持久化与双模搜索状态模型 | `src/config/files_favorites.rs`, `src/app/files/{favorites,search,mod}.rs` | ~420 | 已完成 |
| **T11** | 跨目录路径直达 + 本地/远端有界递归搜索后端 | `src/remote/files.rs`, `src/event/files/{search,mod}.rs`, `src/event/mod.rs` | ~420 | 已完成 |
| **T12** | 路径跳转、收藏栏命令与完整右键菜单更新层 | `src/app/update/files.rs`, `src/app/overlay/mod.rs`, `src/app/update/menu/mod.rs`, `src/input/files.rs` | ~360 | 待执行 |
| **T13** | Prompt 风格 Hover 配色、跨目录命中与底部收藏抽屉渲染 | `src/ui/right_panel/files/{geometry,list,favorites,mod}.rs`, `src/ui/text/files.rs` | ~420 | 待执行 |
| **T14** | 单击 `..` 返回、收藏栏鼠标交互、单测与三端实机验证 | `src/event/mouse/files.rs`, `tests/remote_files_live.rs` | ~280 | 待执行 |

---

## T1. 核心路径、条目模型与有界 LRU 缓存（`src/app/files/`）

**目标**：建立纯内存、零 IO、防 OOM 的文件浏览核心数据模型与状态结构。

- [ ] `src/app/files/path.rs`（新建，~180 行）：
  - 定义 `PathStyle { Posix, Windows }` 与 `FilesPath { Posix(String), WindowsDrives, Windows(String) }`；
  - 实现 `parse(raw, style)`、`parent()`、`join(name)`、`display()`、`copy_string()`、`breadcrumbs()`、`style()`；
  - 关键边界：
    - `Posix("/")` 的 `parent()` 为 `None`；
    - `Windows("C:/")` 的 `parent()` 为 `Some(WindowsDrives)`；
    - `WindowsDrives` 的 `parent()` 为 `None`，`join("C:\\")` → `Windows("C:/")`；
    - `Windows` 内部统一 `/` 存储，`display()` 与 `copy_string()` 输出 `\`。
- [ ] `src/app/files/entry.rs`（新建，~120 行）：
  - 定义 `FileEntryKind { Drive, Directory, SymlinkDir, File, SymlinkFile }` 与 `FileEntry { name, kind, size, modified_secs, is_hidden, is_dummy }`；
  - 实现标准目录排序比较函数 `compare_entries(a, b)`（目录/驱动器优先，同类按 `name.to_ascii_lowercase()` 升序，同音按原始 `name` 升序）；
  - 实现文件大小紧凑格式化 `format_file_size(bytes: u64) -> String`（`B` / `K` / `M` / `G`）。
- [ ] `src/app/files/cache.rs`（新建，~130 行）：
  - 定义常量：
    - `FILES_CHUNK_SIZE: usize = 500`
    - `FILES_MAX_DIR_ENTRIES: usize = 10_000`
    - `FILES_LRU_MAX_DIRS: usize = 16`
    - `FILES_LRU_MAX_TOTAL_ENTRIES: usize = 20_000`
    - `FILES_LRU_TTL: Duration = Duration::from_secs(30)`
  - 实现 `FolderCacheKey { scope_key, dir }`、`CachedFolder`、`FolderLruCache`（`get`、`insert`、`invalidate`、`clear_scope`、`len`、`total_entries`），严格保证任何时候 `map.len() <= 16 && total_entries <= 20_000`。
- [ ] `src/app/files/preview.rs`（新建，~100 行）：
  - 定义 `FILES_PREVIEW_MAX_BYTES: usize = 64 * 1024`；
  - 定义 `PreviewContent { Loading { ticket }, Text { lines: Vec<String>, lang: Option<String>, truncated: bool }, Binary { size: Option<u64> }, Empty, Failed(String) }`；
  - 定义 `FilePreviewState { path: FilesPath, file_name: String, size: Option<u64>, content: PreviewContent, scroll: usize }`；
  - 实现 `decode_preview_bytes(bytes: &[u8], size: Option<u64>, file_name: &str) -> PreviewContent`（NUL 字节检测 + UTF-8 校验 + `64 KiB` 截断判定 + 扩展名到 `highlight_line` 语言标签映射）。
- [ ] `src/app/files/mod.rs`（新建，~260 行）：
  - 定义 `FilesScope { Local, Remote { host_id, os, display_target } }`、`FolderStage`、`FilesError`、`FilesViewMode { List, Preview }`、`FilesIoRequest`、`FilesIoEvent`；
  - 定义 `FilesPanel`：持有 `scope`、`current_dir`、`stage`、`entries`、`filter: SingleLineInput`、`filtered_indices: Vec<usize>`、`selected: usize`、`scroll: usize`、`show_hidden: bool`、`lru: FolderLruCache`、`workspace_memory: HashMap<String, FilesPath>`、`view_mode`、`preview: Option<FilePreviewState>`、`next_ticket: u64`、`pending_list: Option<FilesIoRequest>`、`pending_preview: Option<FilesPreviewRequest>`、`hover: Option<usize>`、`row_click: Option<(usize, Instant)>`、`scroll_drag: Option<u16>`、`search_drag: bool`；
  - 实现 `visible_rows(&self)`（考虑 `has_parent` 的 `..` 首行 + `filtered_indices`）与 `recompute_filter(&mut self)`（复用 `crate::app::markdown::fuzzy::rank_paths`；搜索词以 `.` 开头时临时包含隐藏项）。
- [ ] `src/app/mod.rs`：声明 `pub mod files;`。

**验收**：`rtk cargo test app::files` 编译并全绿。

---

## T2. 右侧 Tab 枚举、焦点与纯状态更新（`src/app/state/` & `src/app/update/`）

**目标**：将 `Files` Tab 接入全局状态机、焦点模型、右侧 Tab 切换与工作区切换联动。

- [ ] `src/app/state/interaction.rs`：
  - `RightTab` 末尾新增 `Files`；
  - `FocusedContainer` 新增 `Files`。
- [ ] `src/app/state.rs`：
  - `AppState` 新增 `pub files_panel: crate::app::files::FilesPanel`（仅加 1 字段，保持 `< 950` 行）；
  - 新增 `files_focused(&self) -> bool` 与 `files_panel_visible(&self) -> bool`；
  - `compact_panel()` 将 `FocusedContainer::Files` 映射至 `Some(CompactPanel::Right)`。
- [ ] `src/app/update/right_panel.rs`：
  - `focus_right_tab` 新增 `RightTab::Files => FocusedContainer::Files`；
  - `select_right_tab`：
    - 切走 `Files` 时清理瞬态 `hover` / `row_click` / `scroll_drag` / `search_drag`（保留目录位置、缓存与预览状态）；
    - 切入 `Files` 时调用 `super::files::sync_active_workspace(state, false)`（若尚未加载或工作区已变则触发加载）。
  - 新增 `files_panel_active(state) -> bool`。
- [ ] `src/app/update/files.rs`（新建，~350 行）：
  - `sync_active_workspace(state, force_reload)`：
    - 解析当前激活工作区是 Local 还是 Remote（读取 `workspace.remote` + `state.remote_config.host(id)` + 激活窗格 `remote_cwd`）；
    - 保存旧工作区当前路径到 `workspace_memory`；
    - 查新工作区记忆路径 → 无记忆则本地取 `workspace.cwd`（回退本机 `$HOME`）、远端取激活窗格 `remote_cwd`（回退远端 `$HOME` 传 `None` 由远端解析）；
    - 仅当 `right_tab == RightTab::Files` 且面板可见时立即派发加载（不可见时标记脏，切入再加载，避免浪费后台扫描）。
  - `navigate_to(state, dir)` / `go_parent(state)` / `activate_selected(state)` / `open_preview(state, entry)` / `close_preview(state)`；
  - `set_filter_text` / `edit_filter` / `clear_filter` / `toggle_hidden(state)` / `refresh_current(state)`；
  - `move_selection(state, delta)` / `scroll_viewport(state, delta, visible_rows)`；
  - `copy_selected_or_current_path(state)`（产出 `Effect::CopyText` + 通过 `show_toast_at(state, Some(state.prompt.id()), ...)` 弹出右栏容器 Toast）；
  - `apply_io_event(state, event)`：校验 `ticket`，处理 `Part`（追加 + 排序 + 重算过滤）、`Done`（写回 `resolved_dir` + 写入 LRU + 更新 `workspace_memory`）、`Fail`、`PreviewReady`、`PreviewFail`。
- [ ] `src/app/update/workspace.rs`：在 `switch_workspace` 与远端工作区切换路径末尾调用 `super::files::sync_active_workspace(state, false)`。

**验收**：`rtk cargo test app::update::right_panel`、`rtk cargo test app::update::files` 全绿。

---

## T3. 远端流式 SSH 通道与跨 OS 列目录/预览命令（`src/remote/`）

**目标**：提供低内存流式 SSH `exec_stream_lines`、`exec_capture_bytes`，以及覆盖 Windows（`win-box`）、macOS（`mac-deploy`）、Linux（`yonha-ubuntu`）的列目录与 64 KiB 预览命令。

- [ ] `src/remote/fs.rs`：
  - 新增 `pub(crate) async fn exec_stream_lines<F>(handle, command, timeout, max_stdout_bytes, cancel, on_line) -> Result<RemoteStreamSummary, RemoteScanError>`：
    - 使用 `tokio::select! { biased; _ = cancel.cancelled() => ..., msg = read_half.wait() => ... }`；
    - 按行切分流式数据块（保留跨 chunk 残缺行缓冲），每完整一行立即回调 `on_line`；
    - 收到 `ControlFlow::Break(())` 或超过 `max_stdout_bytes (2 MiB)` 或超时 `8s` 立即 `close_guard.close_now().await` 退出；
  - 新增 `pub(crate) async fn exec_capture_bytes(handle, command, timeout, max_stdout_bytes, cancel) -> Result<RemoteBytesOutput, RemoteScanError>`（供远端文件 64 KiB 原始字节读取）。
- [ ] `src/remote/files.rs`（新建，~380 行）：
  - 常量：`REMOTE_FILES_TIMEOUT = Duration::from_secs(8)`、`REMOTE_FILES_MAX_OUTPUT_BYTES = 2 * 1024 * 1024`、`REMOTE_PREVIEW_TIMEOUT = Duration::from_secs(6)`；
  - 命令构造（全纯函数，便于单测）：
    - `build_windows_drives_command(shell) -> String`
    - `build_windows_browse_command(shell, dir: Option<&str>, limit: usize) -> String`（PowerShell `EnumerateFileSystemInfos()`，Base64 传参，`limit + 1` 截断检测）
    - `build_posix_browse_command(dir: Option<&str>, limit: usize) -> String`（`python3` `os.scandir` 优先 + 纯 `/bin/sh` 兜底，兼容 BSD/macOS 与 GNU/Linux）
    - `build_windows_preview_command(shell, path: &str, max_bytes: usize) -> String`（`FileStream::OpenRead` + Base64）
    - `build_posix_preview_command(path: &str, max_bytes: usize) -> String`（`head -c <max_bytes+1>`）
  - 协议解析（纯函数）：
    - `parse_remote_browse_line(line: &str) -> Option<RemoteBrowseLine>`（`Root(String)` | `Entry(FileEntry)`，含 `\t`/`\n`/`\\` 反转义）；
  - 异步执行入口：
    - `stream_remote_dir(handle, os, windows_shell, dir: Option<&FilesPath>, cancel, tx_batch)`：每 500 条或 40ms 发送 `Part`，达到 `10_000` 条提前 `ControlFlow::Break(())` 并发送 `Done { truncated: true }`；
    - `read_remote_file_preview(handle, os, windows_shell, path: &FilesPath, cancel) -> Result<Vec<u8>, RemoteScanError>`。
- [ ] `src/remote/mod.rs`：声明 `pub mod files;`。

**验收**：`rtk cargo test remote::files` 全绿。

---

## T4. 本地流式读取、远端按需连接池与异步事件泵（`src/event/files/` & `src/platform/`）

**目标**：把 `FilesPanel` 的 `pending_list` / `pending_preview` 意图在后台异步执行，支持本地流式读取、优先复用窗格 SSH 句柄与按需建连保活。

- [ ] `src/platform/`：新增 `list_local_drives() -> Vec<String>`（`#[cfg(windows)]` 扫描盘符；非 Windows 返回空 `Vec`），严守 OS 代码隔离规范。
- [ ] `src/event/files/local.rs`（新建，~160 行）：
  - `spawn_local_list(ticket, dir: Option<FilesPath>, cancel, tx)`：
    - `dir == None` 解析本机 `$HOME`（回退 `/` 或 `C:\`）；
    - `WindowsDrives` 走 `platform::list_local_drives()`；
    - 常规目录用 `tokio::fs::read_dir` + `tokio::select!` 支持即时取消，每 500 条/40ms 发送 `FilesIoEvent::Part`，超 10,000 条标记 `truncated = true` 立即停止并发送 `Done`。
- [ ] `src/event/files/remote.rs`（新建，~220 行）：
  - 定义 `FilesRemotePool`（`HashMap<String, PooledRemoteHandle>`，保存 `Arc<RemoteExecHandle>`、`Option<WindowsShellKind>`、`RemoteHostConfig` 指纹用于配置变更失效）；
  - `resolve_or_connect_remote(sessions, pool, host_config, cancel)`：
    1. 优先查找当前工作区已有 `PaneSession::Remote` 且 `host_id` 匹配的存活 `exec_handle`；
    2. 其次复用 `pool` 中存活且未断开的连接；
    3. 均无则调用 `remote::client::connect_ssh` 建连（Windows 时探测 `probe_windows_shell`）并存入 `pool`；
  - `evict_host(host_id)` / `shutdown_all()` 在配置变更或退出时清理连接。
- [ ] `src/event/files/preview.rs`（新建，~100 行）：
  - `spawn_file_preview(ticket, scope, path, remote_ctx, cancel, tx)`：本地用 `tokio::fs::File` 读取最多 `65_537` 字节，远端调用 `remote::files::read_remote_file_preview`，发送 `PreviewReady` / `PreviewFail`。
- [ ] `src/event/files/mod.rs`（新建，~160 行）：
  - 定义 `FilesBrowserManager`：管理 `active_list: Option<(u64, CancellationToken, JoinHandle<()>)>`、`active_preview: Option<...>`、`remote_pool: FilesRemotePool`、`tx/rx: mpsc::UnboundedSender/Receiver<FilesIoEvent>`；
  - `pump(state, sessions)`：取走 `state.files_panel.take_pending_list()` / `take_pending_preview()`，取消旧任务并启动新任务；
  - `drain(state) -> bool`：`try_recv` 回投所有 `FilesIoEvent` 到 `update::files::apply_io_event`。
- [ ] `src/event/mod.rs`：
  - 持有 `files_browser: FilesBrowserManager`；
  - 在事件循环每轮调用 `files_browser.pump(state, &sessions)` 与 `files_browser.drain(state)`；
  - 退出清理时调用 `files_browser.shutdown_all()`。

**验收**：`rtk cargo test event::files` 编译并通过。

---

## T5. 键盘输入路由（`src/input/files.rs` & `src/input/mod.rs`）

**目标**：实现 `FocusedContainer::Files` 的全键盘操作路由，不向主区 PTY 泄漏按键。

- [ ] `src/input/files.rs`（新建，~150 行）：
  - 定义 `FilesCommand` 枚举：`Move(isize)`、`Page(isize)`、`Home`、`End`、`Activate`、`GoParent`、`Escape`、`ToggleHidden`、`Refresh`、`CopyPath`、`SearchInput(char)`、`SearchBackspace`、`SearchDelete`、`SearchLeft`、`SearchRight`、`SearchHome`、`SearchEnd`；
  - 实现 `files_key(key: KeyEvent) -> Option<FilesCommand>`：
    - `Up`/`Down`/`PageUp`/`PageDown`/`Home`/`End`、`Enter`、`Esc`、`Alt+Up`、`Ctrl+H`（切换隐藏）、`Ctrl+R`（刷新）、`Ctrl+C`（复制路径）、`Backspace`（由 update 层按搜索框是否为空决定删除字符或返回上级）、普通字符输入。
- [ ] `src/input/mod.rs`：
  - `Routed` 新增 `Files(files::FilesCommand)`；
  - `route_for_pane` 在 `FocusedContainer::Files` 分支路由到 `files::files_key(key)`，未映射按键返回 `Routed::Swallowed`。
- [ ] `src/event/input.rs`：消费 `Routed::Files(cmd)` 分发到 `update::files::handle_command(state, cmd)`。

**验收**：`rtk cargo test input::files` 全绿。

---

## T6. UI 文案与右侧 `Files` 面板渲染（`src/ui/text/files.rs` & `src/ui/right_panel/files/`）

**目标**：纯只读渲染 `Files` Tab 的顶栏面包屑、模糊输入框、虚拟滚动目录列表、状态条与 64 KiB 只读预览。

- [ ] `src/ui/text/files.rs`（新建，~45 行）：定义全部英文文案常量（见 `design.md §9.4`）。
- [ ] `src/ui/text.rs`：仅加 1 行 `pub mod files;`。
- [ ] `src/ui/right_panel/mod.rs`：
  - `mod files;`；
  - `tab_label`、`tab_rects` 末尾追加 `RightTab::Files`；
  - `render` 分发 `RightTab::Files => files::render(...)`；
  - `render_bottom`：`RightTab::Files` 隐藏 `[pin]`，左侧显示 `Local` 或 `◈ <display_target>`。
- [ ] `src/ui/right_panel/files/geometry.rs`（新建，~150 行）：
  - 定义 `FilesLayout { breadcrumb_bar, hidden_btn, refresh_btn, divider1, search_row, divider2, list_area, status_bar }` 与 `FilesPreviewLayout { header_bar, back_btn, copy_btn, divider, body_area }`；
  - 定义 `FilesHit` 枚举（`Breadcrumb(FilesPath)`、`ToggleHidden`、`Refresh`、`SearchInput`、`ListRow(usize)`、`Scrollbar`、`PreviewBack`、`PreviewCopy`、`PreviewBody`）；
  - 实现 `compute_list_layout(inner)`、`compute_preview_layout(inner)`、`hit_at(panel, state, col, row) -> Option<FilesHit>`（渲染与鼠标命中严格共享同一套几何计算）。
- [ ] `src/ui/right_panel/files/list.rs`（新建，~220 行）：
  - 渲染面包屑栏（宽字符安全截断，右侧渲染 `[H]` 与 `[↻]` 按钮）；
  - 渲染顶部模糊搜索框（复用 `SingleLineInput` 绘制样式，返回硬件光标坐标）；
  - 虚拟滚动渲染 `list_area`（仅绘制当前可见视口行）：`..` 首行、目录 `▸ name/`、符号链接 `↪ name`、文件 `  name` + 右对齐 `size`（`style::muted()`）、选中行 `style::selection()`、悬停行 `style::hover()`、右缘无轨道 thumb `▐` 滚动条；
  - 渲染空态 / 加载中 / 失败态（含 `[Retry]` 提示）/ 底部状态条（条目数 + `Truncated at 10,000 entries`）。
- [ ] `src/ui/right_panel/files/preview.rs`（新建，~180 行）：
  - 渲染预览顶栏（`← <filename>` + 文件大小 + `[Copy]`）；
  - 渲染行号列 + 正文（调用 `ui::markdown_render::highlight::highlight_line` 着色）；
  - 渲染 Binary / Empty / Loading / Failed / 64 KiB 截断提示与滚动条。
- [ ] `src/ui/right_panel/files/mod.rs`（新建，~60 行）：按 `FilesViewMode` 分发 `list::render` 或 `preview::render`。

**验收**：`rtk cargo test ui::right_panel::files`、`rtk cargo test ui::right_panel::tests` 全绿。

---

## T7. 鼠标交互与右键上下文菜单（`src/event/mouse/files.rs`）

**目标**：实现完整的鼠标单击、双击、滚轮、悬停、滚动条拖拽与右键菜单（`Copy Path`、`Refresh`、`Toggle Hidden`）。

- [ ] `src/app/overlay/`（轻量扩展右键菜单项枚举）：
  - 新增 `FilesContextMenu` 动作变体（`FilesCopyPath(FilesPath)`、`FilesRefresh`、`FilesToggleHidden`），复用现有 `Overlay::Menu` 绘制与点击消费链路。
- [ ] `src/event/mouse/files.rs`（新建，~280 行）：
  - `handle_files_mouse_down_left(state, area, col, row)`：
    - 聚焦 `FocusedContainer::Files`；
    - 命中 `Breadcrumb(path)` → `navigate_to`；
    - 命中 `ToggleHidden` / `Refresh` / `PreviewBack` / `PreviewCopy`；
    - 命中 `SearchInput` → 定位输入框光标并置 `search_drag = true`；
    - 命中 `ListRow(idx)` → 单击选中，350ms 内双击同一行调用 `activate_selected`；
    - 命中 `Scrollbar` → 记录 `scroll_drag`。
  - `handle_files_mouse_down_right(state, area, col, row)`：
    - 命中列表行时先选中该行，弹出右键菜单（`Copy Path`、`Refresh`、`Show/Hide Hidden Files`）。
  - `handle_files_wheel(state, area, col, row, delta_lines)`：
    - 列表模式仅滚视口不动选中行、不抢焦点；预览模式滚动正文。
  - `handle_files_hover(state, area, col, row)`：更新 `files_panel.hover`。
- [ ] `src/event/mouse/{press,hover,wheel}.rs`：在 `RightTab::Files` 处各加薄分派调用（每处 ≤ 10 行）。

**验收**：`rtk cargo test event::mouse` 全绿。

---

## T8. 单元测试全覆盖

**目标**：覆盖所有核心纯逻辑、防 OOM 边界、模糊匹配与 UI 渲染回归。

- [ ] `src/app/files/tests.rs`（新建，~250 行）：
  - `FilesPath` POSIX / Windows / `WindowsDrives` 全量转换与 `parent`/`join`/`breadcrumbs`；
  - `FolderLruCache` 16 目录上限与 20,000 总条目上限淘汰测试；
  - `FilesPanel` 流式 `Part` + `Done` + 过期 `ticket` 丢弃；
  - 模糊过滤对齐 `fuzzy::rank_paths`、前缀加权、点号触发隐藏文件匹配、切目录清空搜索词；
  - `decode_preview_bytes`：UTF-8 文本、`64 KiB` 截断、NUL 二进制检测、空文件。
- [ ] `src/remote/files.rs`（内嵌 `#[cfg(test)] mod tests` 或 `tests.rs`）：
  - Windows `EnumerateFileSystemInfos` / `GetDrives` 命令构造（含特殊字符 Base64 防注入）；
  - POSIX `python3` + `/bin/sh` 命令构造（含单引号/`$()` 转义）；
  - TSV 协议解析（常规/隐藏/符号链接/转义字符/末尾截断行忽略）。
- [ ] `src/ui/right_panel/files/tests.rs`（新建，~180 行）：
  - `tab_rects` 含 `Files` 标签与窄宽尾部丢弃验证；
  - 列表渲染（含 `..`、目录/文件图标、大小右对齐、搜索过滤、截断提示条）；
  - 预览渲染（行号、高亮、二进制提示、`64 KiB` 截断提示）。

**验收**：`rtk cargo test app::files remote::files ui::right_panel::files` 全绿。

---

## T9. 三端真实远端主机集成测试与全量门禁校验

**目标**：使用当前配置的三个真实远端主机（`win-box`、`mac-deploy`、`yonha-ubuntu`）验证端到端 SSH 浏览与预览，并通过项目全部静态/测试门禁。

- [ ] `tests/remote_files_live.rs`（新建，`#[ignore]` 标记，读取 `~/.lx-t-dev/config/remote.json`）：
  - `live_win_box_browse_drives_and_preview`：连接 `win-box`（Windows），验证默认 `$HOME` 列表、父目录回退至盘符根、枚举 `WindowsDrives`、读取一个文本文件预览；
  - `live_mac_deploy_browse_posix_and_hidden`：连接 `mac-deploy`（macOS），验证 `$HOME`、`/` 根目录列举与隐藏文件标记；
  - `live_yonha_ubuntu_browse_large_dir_and_binary_preview`：连接 `yonha-ubuntu`（Linux），验证 `/usr/bin` 大目录流式列举（不 OOM、耗时 < 3s）与 `/bin/ls` 二进制预览拦截。
- [ ] 执行精确与全量门禁：
  - `rtk cargo fmt --check`
  - `rtk cargo clippy --all-targets -- -D warnings`
  - `rtk cargo test`
  - `rtk cargo test --test remote_files_live -- --ignored --nocapture`（联网实测三台远端主机）
  - 核查所有新增/修改生产文件行数均严格 `< 1000` 行，且无 `unwrap()`/`expect()` 与中文 UI 文案。
