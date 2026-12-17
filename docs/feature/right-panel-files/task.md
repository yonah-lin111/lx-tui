# 右侧容器新增 `Files` Tab — 执行任务清单 (`task.md`)

- **关联设计**：[`design.md`](design.md) · **Review 报告**：[`review.md`](review.md)
- **当前状态**：**已完成 T1–T19（Phase 1 + Phase 2 + T15–T18 打磨 + Review 修复与三端远端实机验证），已通过 `8d1c8827` 合并至 `dev`，原 `.worktrees/right-panel-files` 工作树/分支与隔离开发库已清理**
- **硬性规范约束**：
  1. 所有新增及修改的生产代码文件严格 **`< 1000` 行**；
  2. 生产代码严禁 `unwrap()` / `expect()`，错误统一 `Result` 传播；日志统一 `tracing`；
  3. 所有 TUI 用户可见文案一律**英文**，集中收敛在 `src/ui/text/`；
  4. OS 专属代码（Windows 盘符枚举、隐藏属性读取）仅允许放在 `src/platform/` 并加 `#[cfg(...)]` 门控；
  5. `app/` 纯状态与纯更新（零 IO/线程），`ui/` 纯只读渲染，`event/` 唯一异步泵；
  6. 完成修改后按影响范围执行 `cargo fmt`、`clippy --all-targets -D warnings` 与定向测试/三端 live 测试。

---

## 任务总览表

| 任务 ID | 任务名称 | 核心涉及文件 | 状态 |
|---|---|---|---:|
| **T1** | 核心路径、条目模型、有界 LRU 缓存与预览解码 | `src/app/files/{mod,entry,path,cache,preview}.rs` | 已完成 |
| **T2** | 右侧 Tab 枚举、焦点与纯状态更新 | `src/app/state.rs`, `src/app/update/{right_panel,files,workspace}.rs`, `src/app/state/compact.rs` | 已完成 |
| **T3** | 远端流式 SSH `exec_stream_lines`/`exec_capture_bytes` 与跨 OS 命令层 | `src/remote/fs.rs`, `src/remote/files.rs` | 已完成 |
| **T4** | 本地流式读取、远端按需连接池与异步事件泵 | `src/platform/mod.rs`, `src/event/files/{mod,local,remote,preview}.rs`, `src/event/mod.rs` | 已完成 |
| **T5** | 键盘输入路由（`FocusedContainer::Files`） | `src/input/files.rs`, `src/input/mod.rs`, `src/event/input.rs` | 已完成 |
| **T6** | UI 文案与右侧 `Files` 面板渲染（列表 + 预览） | `src/ui/text/files.rs`, `src/ui/right_panel/files/{mod,geometry,list,preview}.rs` | 已完成 |
| **T7** | 鼠标点击、双击、右键菜单、悬停与滚轮交互 | `src/event/mouse/files.rs`, `src/event/mouse/{press,hover,wheel}.rs`, `src/app/overlay/mod.rs` | 已完成 |
| **T8** | 单元测试覆盖（路径/LRU/模糊/远端解析/UI） | `src/app/files/tests.rs`, `src/remote/files.rs`, `src/ui/right_panel/files/tests.rs` | 已完成 |
| **T9** | 三端真实远端主机集成测试与本机校验 | `tests/remote_files_live.rs`（`win-box` / `mac-deploy` / `yonha-ubuntu`） | 已完成 |
| **T10** | 收藏栏 JSON 持久化与双模搜索状态模型 | `src/config/files_favorites.rs`, `src/app/files/{mod,search}.rs` | 已完成 |
| **T11** | 跨目录路径直达 + 本地/远端有界递归搜索后端 | `src/remote/files.rs`, `src/event/files/{search,mod}.rs`, `src/app/update/files/mod.rs` | 已完成 |
| **T12** | 路径跳转、收藏栏命令与完整右键菜单更新层 | `src/app/update/files/{mod,favorites}.rs`, `src/app/overlay/mod.rs`, `src/app/update/menu/mod.rs` | 已完成 |
| **T13** | Prompt 风格 Hover 配色、跨目录命中与底部收藏抽屉渲染 | `src/ui/right_panel/files/{geometry,list,favorites,mod}.rs`, `src/ui/text/files.rs` | 已完成 |
| **T14** | 单击 `..` 返回、收藏栏鼠标交互、单测与三端实机验证 | `src/event/mouse/files.rs`, `tests/remote_files_live.rs` | 已完成 |
| **T15** | 全局 ASCII 图标统一、1 列对称边距、面包屑修复、状态行位置 | `src/ui/text/{workspace,files}.rs`, `src/ui/right_panel/files/{geometry,list}.rs` | 已完成 |
| **T16** | Filter 输入框 Prompt 对齐全套快捷键、三态 `Ctrl/Cmd+C`、括号粘贴 | `src/input/files.rs`, `src/app/update/files/mod.rs`, `src/event/input.rs` | 已完成 |
| **T17** | 全按钮 Tooltip 覆盖（`Files` 面板 + Todo 顺延横幅） | `src/app/tooltip.rs`, `src/ui/tooltip.rs`, `src/ui/text/tooltip.rs` | 已完成 |
| **T18** | 收藏栏快捷键改为 `Ctrl+F`（tooltip/文档/测试同步） | `src/input/files.rs`, `src/ui/text/tooltip.rs`, `docs/feature/right-panel-files/design.md` | 已完成 |
| **T19** | Review 报告与 P0–P3 修复（并发/拖拽/跨平台/生命周期/文档） | `docs/feature/right-panel-files/review.md` + 各修复文件 | 已完成 |

---

## Phase 1：基础架构与浏览/预览（T1–T9）

- [x] **路径与条目模型**：`FilesPath` 支持 POSIX、Windows 盘符根与虚拟 `WindowsDrives` 根；`parent`/`join`/`breadcrumbs`/`display` 纯字符串跨 OS 语义；`FileEntry` 紧凑结构与目录优先排序。
- [x] **防 OOM 硬防线**：`FILES_CHUNK_SIZE = 500`、`FILES_MAX_DIR_ENTRIES = 10_000`、`FILES_LRU_MAX_DIRS = 16`、`FILES_LRU_MAX_TOTAL_ENTRIES = 20_000`、`FILES_LRU_TTL = 30s`；流式 `Part/Done/Fail` 事件 + ticket 丢弃过期批次；本地/远端超限提前终止并关闭句柄/SSH 通道。
- [x] **远端多 OS 命令**：Windows PowerShell `EnumerateFileSystemInfos()`/`GetDrives()`/`OpenRead` Base64 传参防注入；POSIX `python3 os.scandir` 优先 + 纯 `/bin/sh` 兜底；TSV 转义协议与 `64 KiB` 预览读取。
- [x] **只读预览**：NUL/非法控制字符二进制嗅探、UTF-8 截断安全解码、64 KiB 硬上限、扩展名高亮语言推断与 `highlight_line` 着色。
- [x] **远端连接复用**：优先复用活动/全局远端窗格 `RemoteExecHandle`；无连接则按 `host_id` 连接池按需建连；退出时 `shutdown_all`。
- [x] **UI / 输入 / 鼠标基础**：右侧 Tab 顺序 `Prompt │ Docs │ Todo │ Preview │ Web │ Files`；列表虚拟滚动、面包屑、搜索框、预览视图；键盘路由与点击/双击/滚轮/右键/悬停。
- [x] **测试与三端验证**：核心单测 + `tests/remote_files_live.rs`（默认 `#[ignore]`）覆盖 `win-box`、`mac-deploy`、`yonha-ubuntu`。

---

## Phase 2：路径直达、递归搜索、收藏抽屉与完整右键菜单（T10–T14）

- [x] **双模搜索模型（T10）**：`parse_search_query` 区分 `PathBrowse`（`/`、`\`、`~`、盘符、相对路径拆分 `(dir_prefix, leaf_query)`）与 `Recursive`（纯词有界递归）；`FILES_PATH_DEBOUNCE = 140ms`、`FILES_RECURSIVE_DEBOUNCE = 220ms`、深度 ≤ 4（根降为 1）、最多 `2,000` 条、超时 `3s`。
- [x] **收藏 JSON 持久化（T10）**：`<user-data-root>/config/files_favorites.json` 原子写（临时文件 + rename），按 `local` / `remote://<host_id>` 作用域隔离；无 SQLite 迁移。
- [x] **搜索后端（T11）**：本机 `ignore::WalkBuilder` + `spawn_blocking`（含 3s deadline 与取消检查）；远端 Windows PowerShell BFS / POSIX Python BFS + 兜底；`SearchPart`/`SearchDone`/`SearchFail` 回投与错误映射。
- [x] **更新层（T12）**：路径快捷跳转（回车直达/预览）、收藏增删/双击/打开父目录/复制路径、列表与收藏完整只读右键菜单，空 leaf 结果目录优先排序。
- [x] **UI（T13）**：Prompt 风格悬停 `style::selection()` + 选中行左侧标记；跨目录命中展示；底部 `├favorites───[x]┤` 抽屉与空态/滚动条。
- [x] **鼠标与收藏交互（T14）**：`..` 单击即返回；收藏栏独立子焦点、双击打开、右键菜单、滚轮独立滚动；三端 live 测试扩展至递归搜索。

---

## Phase 3：打磨与 Review 修复（T15–T19）

- [x] **T15 全局图标与边距统一**：`[↻]`→`[R]`、`↩ ..`→`◂ ..`、`↪`→`@ `、`▤`→`▪ `；Prompt 模板块 `[❐]/[⌫]/[✕]`→`[c]/[-]/[x]`，弹窗关闭 `[✕]`→`[x]`；`Files` 顶栏/搜索行/预览/收藏分割线左右 1 列对称边距；`N items` 状态行移至 `favorites` 上方；修复 POSIX 面包屑 `//Users` 双斜杠。
- [x] **T16 Prompt 对齐 Filter 快捷键**：`Ctrl/Cmd+A/E/Shift+A/U/K/W/X/Z/Y/Shift+Z`、`Alt+←/→/B/F/D/Backspace`、三态 `Ctrl/Cmd+C`，`handle_paste_event` 支持括号粘贴直写过滤框；全项目 `has_visible_selection`/`clear_selection` 接入 Files 选区。
- [x] **T17 全按钮 Tooltip**：`Files` 面板 `[fav]`、`[H]`/`[H*]`、`[R]`、收藏 `[x]`、预览 `←`、`[Copy]` 与 Todo 顺延横幅按钮纳入全局 `TooltipTarget`，提示文案随状态翻转；补充 UI 命中与鼠标 hover 回归测试。
- [x] **T18 收藏栏快捷键 `Ctrl+F`**：`FocusedContainer::Files` 下 `Ctrl/Cmd+F` 切换收藏抽屉；`Ctrl+B` 在该面板不再绑定；tooltip 显示 `show/hide favorites (^f)`；文档同步。
- [x] **T19 Review 修复（详见 `review.md`）**：
  - P0：收藏抽屉最小高度 `clamp` panic 修复；
  - P1：搜索框/滚动条拖拽与多击选择、远端搜索错误映射、远端连接池并发建连竞态与配置指纹、紧凑布局 `Files` 映射/清理、搜索/预览任务生命周期与旧结果隔离；
  - P2：本机/远端递归 symlink 目录识别、Windows 本机 `Hidden` 属性、远端预览错误与循环读满、POSIX 兜底隐藏过滤、右键空白/头部误选旧项、滚轮 hover 重算、收藏栏键盘视口、本地递归 3s 超时与根校验、路径直达排序、Esc 清 Files 选区；
  - P3：移除死常量 `FILES_TOAST_PATH_COPIED`，同步更新 `design.md` / `task.md` 并新增 `review.md`。

---

## 验收与验证记录

- 最新定向验证命令：
  - `cargo fmt`
  - `rtk cargo clippy --all-targets -- -D warnings`
  - 单元测试：`ui::right_panel::files`、`ui::tooltip`、`input::files`、`event::mouse`、`event::files`、`app::files`、`app::update::files`、`app::update::compact_layout`、`remote::files`
  - 远端 live：`cargo test --test remote_files_live -- --ignored --nocapture`
- 历史提交节点：T1 `a02b7dd1` → T9 `bd201f14` → T10 `e3f4e7c3` → T14 `d002419e` → T15 `b1cda18b` → T16 `8f7a44d9` → T17 `0f6b32fd` → T18 `64c03860` → T19 `2c5933ec` → 合并 `8d1c8827`（`Merge feat/right-panel-files into dev`）。
- 合并检查：`src/db/mod.rs` `SCHEMA_VERSION` 未变更（本功能无迁移）；原 `.worktrees/right-panel-files` 工作树、`feat/right-panel-files` 分支及隔离开发库 `~/.lx-t-dev/db/worktrees/right-panel-files-af01e690/` 已清理。
