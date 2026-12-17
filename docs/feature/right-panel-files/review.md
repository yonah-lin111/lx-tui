# 右侧 `Files` Tab 功能 Review 报告

- **审查分支**：`feat/right-panel-files`（已通过 `8d1c8827` 合并至 `dev`）
- **审查范围**：`T1–T19` 新增与修改代码，含状态模型、异步 IO/远端命令、持久化、UI/几何、输入、鼠标、Tooltip、紧凑布局与测试文档。
- **审查方式**：
  - 按计划并行发起 3 个 `explore` 只读子代理（state/IO、UI/输入/鼠标、文档/测试/集成）；子代理服务多次返回 `Timed out waiting for response headers`，未产生有效结果。
  - 主会话随后逐文件人工复核 `git diff dev...HEAD` 与关键实现，并用 `codegraph`/源码阅读交叉验证；以下问题均已定位到具体文件与根因。
- **严重度定义**：
  - **P0**：可直接导致崩溃/数据不可用，阻断使用。
  - **P1**：核心交互失效、错误被吞、并发竞态或明显状态/布局回归。
  - **P2**：边界行为错误、功能不完整或明显体验缺陷。
  - **P3**：死代码、文档与实现漂移。

---

## P0

### P0-1 收藏抽屉在最小可用高度下触发 `clamp` panic

- **位置**：`src/ui/right_panel/files/geometry.rs` (`compute_list_layout`)
- **现象**：右侧面板内高 `inner.height = 10`（`body_h = 6`，即恰好允许展开收藏抽屉的最小高度）时，按 `Ctrl+F` 或点击 `[fav]` 打开收藏抽屉直接 panic，进程崩溃。
- **错误原因**：
  ```rust
  let max_fav_body = body_h.saturating_sub(MIN_LIST_ROWS_WITH_FAV + 2).min(6); // body_h=6 -> 1
  u16::try_from(favorites_count.max(1))
      .unwrap_or(6)
      .clamp(2, max_fav_body.max(1)); // clamp(2, 1) -> min > max panic
  ```
  下限写死 `2` 未与实际上限 `max_fav_body.max(1)` 协调；`Ord::clamp` 在 `min > max` 时 panic。
- **修复**：下限改为 `1`，确保 `desired_body = clamp(1, max_fav_body.max(1))`；在最小高度下 `list_h = 3` 仍满足保留 `MIN_LIST_ROWS_WITH_FAV` 行。
- **回归测试**：`ui::right_panel::files::tests::favorites_drawer_handles_drawer_layout_at_minimum_height`
- **状态**：已修复

---

## P1

### P1-1 搜索框拖拽选区、滚动条拖拽与点击定位未接通

- **位置**：`src/event/mouse/files.rs`、`src/event/mouse/drag.rs`、`src/event/mouse/press/right_click.rs`
- **现象**：
  - 在顶部过滤框点击/拖选无法选中文本；双击/三击无效，拖拽时没有任何选区延伸。
  - 列表右缘滚动条 thumb 按下后拖动不滚动，且拖拽状态残留到下一次点击。
  - 长输入超出视口横向滚动后，点击可见尾部仍按全文列从 0 定位，光标落到错误字符。
- **错误原因**：
  - `handle_files_mouse_down_left` 对 `FilesHit::SearchInput` 只做 `set_cursor` + 置 `search_drag = true`，既不调用 `begin_selection_with_clicks`，也没有被 `handle_mouse_drag` / `handle_mouse_up_left` 消费；`scroll_drag` 同样从未被拖拽/释放路径处理。
  - 手写 `char_index_at_col` 未复用 `ui::widgets::input::char_index_at_col` 的水平滚动视口换算。
- **修复**：
  - 新增 `event::mouse::files::handle_files_drag`，在 `drag.rs::handle_mouse_drag` 中分派搜索框拖选（`filter.drag_selection`）与滚动条 thumb 拖拽（`scrollbar::offset_from_drag_row` 更新 `scroll` 并同步 hover）。
  - 在 `handle_mouse_up_left` 中清理 `scroll_drag`/`search_drag`（空选区清空），右击时一并取消；搜索框按下改为多击计数 + `begin_selection_with_clicks`，字符定位复用 `ui::widgets::input::char_index_at_col`。
- **回归测试**：`event::mouse::files::tests::search_drag_selects_text_and_scrollbar_drag_scrolls_list`
- **状态**：已修复

### P1-2 远端路径直达/递归搜索失败被静默吞成空结果

- **位置**：`src/remote/files.rs` (`stream_remote_search_common`)
- **现象**：远端输入不存在或无权限的路径（如 `/no/such/dir`）时，命令以退出码 `2`/`13` 结束，但前端只收到 `SearchDone`（无错误），界面显示空结果而不是 `Path not found` / `Permission denied`；其他非零退出只输出 stderr 也被丢弃。
- **错误原因**：`stream_remote_search_common` 只处理 SSH 传输错误（`Err(RemoteScanError)`），未检查 `RemoteStreamSummary.exit_status` 与 `stderr`；与 `stream_remote_dir` 的错误映射逻辑不一致。
- **修复**：抽取 `remote_search_exit_error`，对 `exit_status == 2`/`13` 映射 `Path not found`/`Permission denied`，其他非零且未解析出 ROOT 的输出带回 stderr 并发送 `FilesIoEvent::SearchFail`。
- **回归测试**：`remote::files::tests::remote_search_exit_error_surfaces_not_found_permission_and_generic_failure`；live 测试覆盖三端真实目录（`tests/remote_files_live.rs`）。
- **状态**：已修复

### P1-3 Files 远端连接池并发首次建连竞态会杀死彼此连接，配置变更指纹不完整

- **位置**：`src/event/files/remote.rs` (`FilesRemotePool::get_or_connect` / `host_config_signature`)
- **现象**：首次进入远端 `Files`（或同时触发列表 + 搜索、打开文件预览）时，多个后台任务同时发现池为空并各自 `connect_ssh`；后写入者插入池时调用 `old.session.kill()`，把先前任务正在使用的 SSH 会话杀掉，导致列表/预览随机出现 `RemoteDisconnected`。
- **错误原因**：
  - `get_alive` 与 `connect_ssh` 之间无串行化，`insert` 无条件 kill 旧连接。
  - `host_config_signature` 仅包含 `ip/username/auth_type/os/fingerprint`，遗漏 `password`/`private_key_path`/`passphrase`，用户修改凭据后池中旧连接仍被判定为“配置未变”。
- **修复**：
  - 连接池增加 `connect_lock: Arc<Mutex<()>>`，`get_or_connect` 在锁内二次 `get_alive`，避免并发重复建连与互相覆盖。
  - 指纹改为覆盖地址、用户名、认证方式、OS、主机指纹及密码/私钥路径/口令哈希（不将明文口令存入签名字段）。
- **回归测试**：编译与状态层单测；实机走三端 live 测试（`win-box` / `mac-deploy` / `yonha-ubuntu`）。
- **状态**：已修复（配置删除/变更时的池连接采用下次访问懒失效 + 退出统一 `shutdown_all`，不再宣称立即主动回收）

### P1-4 紧凑布局遗漏 `Files` 焦点映射与状态清理

- **位置**：`src/app/update/compact_layout.rs`、`src/app/update/selection/mod.rs`
- **现象**：
  - 在 `Files` 面板聚焦时退出紧凑布局（终端变宽）会恢复 `compact_restore.prompt_collapsed`，把正在查看的右栏重新折叠；焦点仍停在 `Files`。
  - 紧凑模式同步 `focused -> right_tab` 的 match 漏掉 `FocusedContainer::Files`，直接设置焦点（非点击 tab）时可能出现 `right_tab` 与焦点不一致。
  - 进入/退出紧凑或点击右栏按钮回 Chat 时未清理 Files 拖拽/瞬态状态。
- **错误原因**：新增 `FocusedContainer::Files` 时只改了 `compact_panel()`/`toggle_compact_right()`，遗漏 `sync_compact_layout` 中的 `matches!`、`right_tab` 映射、`clear_compact_transition_drags` 与 `back_to_compact_chat`。
- **修复**：四处均补齐 `FocusedContainer::Files` / `files_panel.clear_transient()`；`clear_selection` 同步清理 `files_panel.filter` 选区与拖拽标记（同时修复 Esc 清选区被吞）。
- **回归测试**：`app::update::compact_layout::tests::sync_exit_keeps_panel_expanded_when_focus_files`；既有紧凑布局测试全绿。
- **状态**：已修复

### P1-5 跨目录搜索生命周期：旧任务不取消、旧查询结果串入新目录、切换工作区遗留预览任务

- **位置**：`src/app/update/files/mod.rs` (`on_filter_changed` / `fire_debounced_search` / `sync_active_workspace`)、`src/app/files/mod.rs`、`src/event/files/mod.rs`
- **现象**：
  - 快速把路径查询从 `/etc/` 改为 `/var/`（防抖 140ms 内）时，旧 `/etc` 的流式命中/完成事件仍被接受并显示在新查询下；清空搜索只递增 ticket 但不取消后台任务，任务继续扫描直到自然结束。
  - 关闭预览/清空搜索/切换工作区时虽然递增 ticket，但 `FilesBrowserManager` 没有 ticket 校验，旧后台任务不被主动取消。
  - 切换工作区只清空 `preview = None`，未清 `pending_preview` / 递增 `active_preview_ticket`，旧作用域预览任务仍被泵取。
- **错误原因**：
  - `on_filter_changed` 没有按搜索根目录判断是否复用命中，也未在切目录时作废旧 ticket；`FilesBrowserManager::ActiveTask` 不记录 ticket，无法在 pump 时发现“无新请求但旧 ticket 已失效”。
- **修复**：
  - `FilesPanel` 新增 `search_root_key` 与 `discard_cross_dir_search_results()`；`on_filter_changed` 在路径直达目录键或递归根变化时丢弃旧命中、清空 `pending_search` 并推进 `active_search_ticket`。
  - `fire_debounced_search` 记录根键；`sync_active_workspace` 切换作用域时清理 `pending_list`/`pending_preview` 并推进对应 ticket。
  - `event/files/mod.rs` 的 `ActiveTask` 增加 `ticket`，`pump` 中检测 activity ticket 不匹配即 `cancel_and_abort`。
- **回归测试**：`app::update::files::tests::path_browse_change_discards_stale_hits_and_cancels_ticket`
- **状态**：已修复

---

## P2

### P2-1 递归搜索把符号链接目录误判为文件（本机 + 远端 POSIX）

- **位置**：`src/event/files/search.rs` (local recursive)、`src/remote/files.rs` (`build_posix_recursive_search_command`)
- **现象**：跨目录搜索结果里指向目录的符号链接 `kind = SymlinkFile`，按回车打开只读预览而不是进入目录；本机与远端 POSIX 均有此问题。
- **错误原因**：本地 `ignore::DirEntry::file_type()` 对 symlink 返回 symlink 类型，`is_dir` 直接为 false；远端 Python 递归脚本使用 `e.is_dir(follow_symlinks=False)`。
- **修复**：本地对 symlink 额外 `std::fs::metadata(path)` 跟随判断 `is_dir`；远端 Python 改为 `is_dir(follow_symlinks=True)`（然后保持 `is_link and is_dir -> LD`，队列只加入非 symlink 目录防环），文件大小 `stat(follow_symlinks=True)` 失败回退。
- **回归测试**：`remote::files::tests::posix_recursive_search_follows_symlink_dirs_and_filters_hidden_fallback`；本机逻辑通过编译与既有搜索测试覆盖。
- **状态**：已修复

### P2-2 Windows 本机目录未识别 `FILE_ATTRIBUTE_HIDDEN`，隐藏文件默认泄漏

- **位置**：`src/event/files/local.rs` (`read_local_entry`)、`src/platform/mod.rs`
- **现象**：Windows 本机 `Files` 默认只隐藏 `.` 开头项，带 Windows `Hidden` 属性的文件仍显示；与远端 Windows PowerShell `Hidden` 判定及设计不一致。
- **错误原因**：本机 `FileEntry.is_hidden` 只检查 `name.starts_with('.')`，未读取 Windows 文件属性；OS 专属判断也不能写在 `event/`。
- **修复**：按规范在 `src/platform/mod.rs` 新增 `metadata_is_hidden`（`#[cfg(windows)]` 读取 `MetadataExt::file_attributes() & FILE_ATTRIBUTE_HIDDEN`，POSIX 恒 false），`read_local_entry` 对普通项与 symlink 目标元数据合并隐藏标记。
- **回归测试**：受影响层编译与既有本机流式浏览测试。
- **状态**：已修复

### P2-3 远端预览错误被误报为空文件，Windows 单次 `Read` 可能只读部分

- **位置**：`src/remote/files.rs` (`build_windows_preview_command` / `read_remote_file_preview`)
- **现象**：
  - 远端 Windows 无权读取文件时命令未处理 `UnauthorizedAccessException`，非零退出且 stdout 为空被当成 `Ok(Vec::new())`，UI 显示 `Empty file`。
  - POSIX 预览除 `2`/`13` 外的非零退出（如 head 失败）也返回空字节。
  - Windows PowerShell 预览只调用一次 `$fs.Read(...)`，不保证填满 64 KiB 缓冲。
- **错误原因**：缺少异常捕获和退出码核对；`FileStream.Read` 在部分场景可能短读。
- **修复**：PowerShell 脚本捕获 `UnauthorizedAccessException` 退出 13、循环读取直到读满缓冲或 EOF；Rust 侧对 Windows `13`/非零且无输出、POSIX 任意非零退出均返回可读错误，不再伪装空文件。
- **回归测试**：`remote::files::tests::windows_preview_reads_full_cap_and_maps_permission_errors`
- **状态**：已修复

### P2-4 远端 POSIX 递归搜索 shell 兜底忽略隐藏过滤、隐藏标记恒为 0、目录 symlink 分类错

- **位置**：`src/remote/files.rs` (`build_posix_recursive_search_command` fallback)
- **现象**：远端无 `python3` 时，纯 `/bin/sh` 兜底会返回隐藏路径且 `hid` 写死 `0`；`[ -d ]` 跟随 symlink 导致 symlink dir 被标为 `D`。
- **错误原因**：脚手架 fallback 仅考虑了基本枚举，未实现与 Python 优先路径一致的 hidden/链接语义。
- **修复**：fallback 对相对路径按 `.*|*/.*` 计算 `hid`，`inch=0` 时跳过隐藏段；通过 `-L`/`-d` 区分 `LD`/`LF`/`D`/`F`；`head -n "$lim"` 移到管道末端限制输出条目数。
- **回归测试**：`remote::files::tests::posix_recursive_search_follows_symlink_dirs_and_filters_hidden_fallback`
- **状态**：已修复

### P2-5 右键菜单在列表空白/头部区域误作用于旧选中项

- **位置**：`src/event/mouse/files.rs` (`open_files_right_click_menu`)、`src/app/update/files/favorites.rs`
- **现象**：右键点击列表空白处、面包屑/搜索框/按钮/预览区时，`_` 分支直接调用 `open_context_menu`，菜单里的 `Open`/`Copy Path`/`Copy Name` 等指向上一次选中的文件，而不是当前目录/无操作；预览区右键也会弹出文件列表菜单。
- **错误原因**：所有非收藏分支统一落入 `_`；`open_context_menu` 隐式读取 `selected_target`，没有“空白区仅作用于当前目录”的入口。
- **修复**：`favorites.rs` 拆分 `open_context_menu` 与 `open_blank_list_context_menu`（后者忽略旧选中项，仅针对当前目录）；右键分派只为收藏条目/列表行/列表空白打开菜单，头部控件与预览区返回 `Some(false)` 吞掉，并聚焦 `Files`。
- **回归测试**：既有右键菜单状态单测与编译检查；鼠标分支通过代码路径核对。
- **状态**：已修复

### P2-6 列表/收藏栏滚轮滚动后 hover 停留在旧行号

- **位置**：`src/event/mouse/files.rs` (`handle_files_wheel`)
- **现象**：滚轮滚动文件列表或收藏栏后，指针位置没动但高亮仍停在滚动前的行下标，实际高亮到了另一条目。
- **错误原因**：`handle_files_wheel` 只更新 `scroll`/`favorites_scroll`，没有像工作区/Todo 滚轮那样按新视口重算 hover。
- **修复**：新增 `sync_files_hover`，滚轮产生位移后按当前指针重新 `hit_at` 更新 `hover`/`favorites_hover` 并置脏；拖拽滚动条时同样同步。
- **回归测试**：`event::mouse::files::tests::search_drag_selects_text_and_scrollbar_drag_scrolls_list`（覆盖滚动后状态）；hover 重算由同一 helper 保障。
- **状态**：已修复

### P2-7 收藏栏键盘 End/Page 不按真实抽屉视口滚动，选中项不可见

- **位置**：`src/app/update/files/mod.rs` (`move_selection` / `select_edge`)
- **现象**：收藏栏展开时按 `End` 选中最后一条但 `favorites_scroll` 不动；方向键移动视口按固定 5 行计算，与实际 1–6 行抽屉高度不符。
- **错误原因**：`move_selection` 硬编码 `move_favorites_selection(state, delta, 5)`；`select_edge` 对收藏分支只改 `favorites_selected`，未调整 `favorites_scroll`。
- **修复**：按事件层传入的 `page_rows` 用与几何同口径的 `favorites_drawer_rows` 推导抽屉可见行数（`min(count.max(1), page_rows-4 夹在 1..=6)`）；`select_edge` 同步把 `favorites_scroll` 夹到首/尾可见窗口。
- **回归测试**：`app::update::files::tests::favorites_end_scrolls_to_selected_entry_with_drawer_height`
- **状态**：已修复

### P2-8 本机递归搜索缺少 3s 超时且根路径不存在时静默空结果

- **位置**：`src/event/files/search.rs` (`run_local_search`)
- **现象**：本机有界递归搜索只有 2,000 条上限，没有设计要求的 3s 时间上限；当前目录在扫描期间被删除/不可访问时 `WalkBuilder` 只产出错误项，最终返回 `SearchDone` 空结果而非 `SearchFail`。
- **错误原因**：超时只在远端 `exec_stream_lines` 实现；本地任务直接 `WalkBuilder::build()` 迭代，未维护 deadline，也未预检根路径。
- **修复**：本地路径直达与递归分支都引入 `LOCAL_SEARCH_TIMEOUT = 3s` deadline（超时以 `truncated = true` 结束并保留前缀结果）；递归启动前 `tokio::fs::metadata` 校验目录并发送 `SearchFail`。
- **回归测试**：本地搜索相关单测与 `event::files` 测试编译/通过。
- **状态**：已修复

### P2-9 路径直达目录列表在无 leaf 过滤时保持文件系统枚举顺序

- **位置**：`src/app/files/mod.rs` (`recompute_search_filter`)、`src/app/files/entry.rs`
- **现象**：输入 `/etc/`、`C:\` 等以目录结尾的路径直达查询时，结果按 `read_dir`/`os.scandir` 原始顺序展示，与常规目录视图“驱动/目录优先、同类名称排序”不一致；模糊过滤输入时顺序稳定。
- **错误原因**：`leaf_query.is_empty()` 分支只收集可见下标，未排序；`SearchHit` 没有复用 `FileEntry` 排序逻辑。
- **修复**：抽出 `compare_kind_and_name` 供 `compare_entries` 与 `SearchHit` 共用；空 leaf 分支按目录优先 + 大小写不敏感名称排序。
- **回归测试**：`app::files::tests::path_browse_empty_leaf_sorts_hits_directory_first`
- **状态**：已修复

### P2-10 全局 Esc 清选区对 Files 搜索框选区失效

- **位置**：`src/app/update/selection/mod.rs` (`has_visible_selection` / `clear_selection` / `stop_active_selection_drags`)
- **现象**：Files 搜索框存在选区时按裸 `Esc`，全局 `escape_clear_selection` 认为有选区并吞掉按键，但 `clear_selection` 没有清除 `files_panel.filter` 选区，导致 Esc 看起来无反应。
- **错误原因**：新增 `has_visible_selection` 的 `RightTab::Files` 分支后，遗漏同步扩展 `clear_selection` 与拖拽清理函数。
- **修复**：`clear_selection` 清 `files_panel.filter.clear_selection()`；`stop_active_selection_drags` 清 `files_panel.search_drag`/`scroll_drag`。
- **回归测试**：`event::mouse::files::tests::search_drag_selects_text_and_scrollbar_drag_scrolls_list` 相关状态清理；Esc 全局流程由 `selection` 既有测试覆盖。
- **状态**：已修复

---

## P3

### P3-1 未使用的 `FILES_TOAST_PATH_COPIED` 与设计文档/任务清单漂移

- **位置**：`src/ui/text/files.rs`、`docs/feature/right-panel-files/design.md`、`docs/feature/right-panel-files/task.md`
- **现象**：
  - `FILES_TOAST_PATH_COPIED` 无引用；复制路径实际复用统一 `Effect::CopyToClipboard` 剪贴板 Toast（`Copied: <path>`），与设计文档 9.4 的专属文案不一致。
  - `design.md` 顶部仍写“已完成 T1–T9”“不做全盘/递归搜索”，与二期实现（路径直达/递归搜索、收藏栏、上下文菜单、快捷键、tooltip、Ctrl+F）矛盾；布局/图标文案仍写 `[↻]`、`↩ ..` 等旧值。
  - `task.md` 顶部仍写 T1–T9 待确认合并，缺少 T15–T19 记录与 Phase 2/3 完成状态。
- **修复**：删除死常量；重写/更新 `design.md` 与 `task.md` 使状态、功能边界、布局快捷键与实现一致；新增本 `review.md`。
- **状态**：已修复

---

## 修复执行顺序与校验

1. P0-1 收藏抽屉最小高度 panic。
2. P1-1 ~ P1-5：鼠标拖拽/选择、远端搜索错误、连接池竞态、紧凑布局、搜索生命周期。
3. P2-1 ~ P2-10：跨平台隐藏/链接/预览/右键/hover/收藏栏视口/超时/排序/选区清理。
4. P3-1：死常量和设计/任务文档同步。

**校验结果**（修复后执行）：

- `cargo fmt`：通过。
- `rtk cargo clippy --all-targets -- -D warnings`：**0 errors**（保留 2 条既有 warning）。
- 定向单测全部通过：
  - `ui::right_panel::files`：5 passed
  - `ui::tooltip`：20 passed
  - `input::files`：1 passed
  - `event::mouse`（含新增搜索拖拽/滚动条拖拽测试）：20 passed
  - `event::files`：1 passed
  - `app::files`（含路径直达排序测试）：7 passed
  - `app::update::files`（含旧搜索结果丢弃、收藏栏 End 滚动测试）：7 passed
  - `app::update::compact_layout`（含 Files 聚焦退出紧凑测试）：15 passed
  - `remote::files`（含 Windows 预览/远端错误映射/POSIX 递归脚本测试）：7 passed
  - `event::tests::mouse_click`（含 Files 按钮 tooltip 测试）：23 passed
- 三端远端 live 测试：本次运行 `rtk cargo test --test remote_files_live -- --ignored --nocapture` 时三台主机均在 `connect_ssh` 阶段返回 `Timeout`（`win-box`/`mac-deploy`/`yonha-ubuntu`，网络不可达），未进入远端命令层；此前 T9/T14 基线实机验证已通过，待网络恢复后需重跑确认本次远端命令修改。
