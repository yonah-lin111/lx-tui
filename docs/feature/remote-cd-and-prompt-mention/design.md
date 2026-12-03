# Remote 终端 `cd` 路径切换修复与 Prompt `@` 远程目录选择详细设计

> **状态：已实现并完成 Review 修复（分支 `feat/remote-cd-and-prompt-mention`）**  
> **任务目录**：`docs/feature/remote-cd-and-prompt-mention/`  
> **关联文档**：[task.md](task.md) · [review.md](review.md)  
> **依据**：用户需求 + Grill Me 8 轮边界确认（D1–D8）+ 当前 `remote.json` Windows 主机（`win-box` / `192.168.210.61`）实测验证 + `codegraph` / `codebase-memory-mcp` 架构核验。

---

## 1. 背景、问题实测与总体目标

### 1.1 原始需求

在 `src/ui/main_content/` 及关联的 `remote/`、`terminal/`、`app/`、`event/`、`ui/right_panel/prompt/` 全链路中完成两项能力建设与修复：

1. **修复 Remote 终端无法使用 `cd` 切换路径、始终停留在初始路径的问题**（结合当前 `remote.json` 中的 Windows 主机实测验证）；
2. **为 Remote 工作区（侧栏 `◈` remote item）的右侧 `Prompt` 编辑器 `@` 命令添加远程目录与文件选择支持**。

### 1.2 Windows 主机实测复现与根因结论（`win-box` / `192.168.210.61`）

通过连接 `~/.lx-t-dev/config/remote.json` 中配置的 Windows 主机（`id = "windows-box"`, `name = "win-box"`, `os = "windows"`, `ip = "192.168.210.61"`, `username = "Lenovo"`, `SSH-2.0-OpenSSH_for_Windows_9.5`）进行只读实测，定位到完整根因链路：

1. **根因 1：Windows OpenSSH 默认壳为 `cmd.exe`，跨盘 `cd` 静默失效**
   - 实测 `reg query "HKLM\SOFTWARE\OpenSSH" /v DefaultShell` 不存在，OpenSSH 默认进入 `C:\WINDOWS\system32\cmd.exe`，初始目录为 `C:\Users\Lenovo>`。
   - 该主机存在 `C:\` 与 `D:\` 两个盘符（项目目录 `project`、`my project`、`workspace`、`app` 均位于 `D:\`）。
   - 在 `cmd.exe` 中执行同盘 `cd Desktop` / `cd ..` 可以切换，但**直接执行 `cd D:\` 或 `cd D:\project` 时 `cmd.exe` 既不报错也不切盘符，提示符始终停留在 `C:\Users\Lenovo>`**（必须输入 `cd /d D:\...`）。
2. **根因 2：Windows ConPTY 不上报目录，且 `lx-tui` 未追踪远端 `remote_cwd`**
   - 实测 `conhost.exe` 持续发送固定标题 `OSC 0;管理员: C:\WINDOWS\system32\conhost.exe`，切换目录后也不会更新。
   - `src/event/session.rs::poll_process_cwds` 对远程窗格直接 `continue`，`Terminal` 未解析 `OSC 7` / `OSC 9;9`，`PaneRemoteState` 无当前远端目录字段。
3. **根因 3：Remote 工作区右侧 `Prompt` 的 `@` 提及缺少远端数据源**
   - `Workspace::single_remote` 按设计保持 `cwd = None`、`git = None`；`src/app/update/editor.rs::sync_mention_root` 将 `state.prompt.set_mention_root(None)`，导致 Remote 工作区在 `Prompt` 敲 `@` 时 `Files` Tab 恒为空态。
4. **实测验证通过的关键技术前提（已于 `192.168.210.61` 跑通）**：
   - `where.exe pwsh` 返回未安装，`where.exe powershell.exe` 命中 `C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe`（Windows PowerShell 5.1）。
   - 通过 SSH PTY + `exec` 启动 `powershell.exe -NoLogo -NoExit -EncodedCommand <utf16le_b64>` 并包裹 `global:prompt` 输出 `OSC 9;9;<path>` 与 `OSC 7;file:///<path>`，**实测两种 OSC 序列均完整穿透 Windows ConPTY 抵达客户端**，且 `cd D:\`、`cd D:\project`、`cd ..` 全部即时生效并输出最新路径：
     ```text
     INIT:         \x1b]9;9;C:\Users\Lenovo\x07\x1b]7;file:///C:/Users/Lenovo\x07PS C:\Users\Lenovo>
     cd D:\:       \x1b]9;9;D:\x07\x1b]7;file:///D:/\x07PS D:\>
     cd D:\project:\x1b]9;9;D:\project\x07\x1b]7;file:///D:/project\x07PS D:\project>
     cd ..:        \x1b]9;9;D:\x07\x1b]7;file:///D:/\x07PS D:\>
     ```
   - 通过 PowerShell `-NoProfile -NonInteractive -EncodedCommand` 执行 BFS 受限深度目录列举（跳过 `.git`/`node_modules`/`AppData`/`'$RECYCLE.BIN'` 等重目录，上限 2000 条），实测耗时：
     - `C:/Users/Lenovo`（`depth=2`）：**150 ms**
     - `D:/`（`depth=2`）：**118 ms**
     - `D:/project`（`depth=3`）：**116 ms**
   - 实测发现坑点：**PowerShell 双引号里的 `"$RECYCLE.BIN"` 会把 `$RECYCLE` 当变量展开导致跳过失效，必须使用单引号 `'$RECYCLE.BIN'`**。

---

## 2. 已确认的设计边界（Grill Me 决策记录 D1–D8）

| 编号 | 决策主题 | 已确认结论 | 关键约束与不变量 |
|---|---|---|---|
| **D1** | **Windows 远程 `cd` 修复与路径追踪** | 对 `os == Windows` 的远程 SSH 连接默认优先拉起 PowerShell（探测 `pwsh` → 回退 `powershell.exe` → 均缺失时回退 `request_shell` 即 `cmd.exe`），并在 PowerShell prompt 中注入 `OSC 9;9` + `OSC 7` 实时上报当前路径；终端仿真层同时解析 `OSC 7`（兼容 Linux/macOS/Windows）与 `OSC 9;9`（兼容 Windows Terminal/PowerShell）写入 `PaneRemoteState.remote_cwd`。 | 不篡改用户按键流；PowerShell 不存在或 `exec` 被拒绝时无损回退 `cmd.exe`，绝不导致连接失败；Linux/macOS 保持原生 `request_shell` 不变并自动消费其 `OSC 7`。 |
| **D2** | **Remote `@` 扫描起点与跨根浏览** | 默认跟随所属 Remote 工作区当前聚焦远程窗格的实时 `remote_cwd`（若聚焦窗格未连则回退同工作区其他存活远端窗格，仍无 `remote_cwd` 时由远端解析用户主目录 `$HOME`/`%USERPROFILE%`）；同时支持用户在 `@` 后直接输入绝对前缀（如 Windows `@D:/`、`@C:/Users/`，Linux/macOS `@/`、`@/var/`）跨盘/跨根浏览。 | 允许 Windows 盘符冒号 `[A-Za-z]:`（仅首字符字母 + 紧随 `:` 且位于结尾或 `/` 之前）不打断 `@` 触发；普通自然语言 `@user: hi` 仍被拦截。 |
| **D3** | **Remote `@` 候选条目范围** | 与本地 `@` 保持一致：**同时列出远程目录与文件**；按 `Enter` 确认插入当前高亮目录或文件，按 `Ctrl+Enter`（或输入 `/`）逐级钻入子目录。 | 目录末尾保留 `/` 标识；远程深度边界上的目录即使当前缓存尚未拉取其子项，也允许 `Ctrl+Enter` 进入并触发按需补扫。 |
| **D4** | **Prompt 插入路径格式** | 按触发方式保持自然语义且**统一使用 `/` 分隔符**：默认 `remote_cwd` 下选中插入相对路径（如 `@src/ `、`@src/main.rs `）；通过显式绝对前缀跨盘/跨根选中插入远端绝对路径（如 `@D:/project/app/ `、`@/var/log/ `）。 | 绝不向正文插入 Windows 反斜杠 `\`，避免 Markdown 转义冲突；`Backspace` 整块删除同步识别 `@D:/... `。 |
| **D5** | **远端扫描通道、深度与性能保护** | **复用存活 SSH 连接的 `client::Handle` 多路复用新开 `exec` 通道**（零重新握手、不干扰交互 shell I/O）；采用**分层受限 BFS 扫描 + 钻入按需补扫**：盘符根/文件系统根（`C:/`、`D:/`、`/`）初始 `depth = 1`，用户主目录初始 `depth = 2`，普通项目/子目录 `depth = 3`；过滤重目录与符号链接/重解析点；条目硬上限 `2000`、单次超时 `5s`、原始输出硬上限 `1 MiB`；按作用域缓存并支持过期/目录切换刷新。 | 任意路径参数经 Base64（Windows）或严格单引号转义（POSIX）传递，**彻底杜绝远程命令注入**；新扫描请求自动中止同 Prompt 旧在途扫描任务。 |
| **D6** | **未连接 / 断连 / 配置失效边界** | 仅复用当前工作区已建立的存活 SSH 会话，**断连/未连接时绝不在后台私自建连或重试密码**；`@` 面板 `Files` Tab 按状态展示清晰英文提示（`Connecting remote…` / `Remote disconnected (reconnect terminal)` / `Remote host unavailable` / 扫描失败提示），`Skills`/`MCP` 等非远端 Tab 仍可正常切换；终端重连成功后自动置脏缓存立即恢复可用。 | 避免断开后偷偷重连或密码错误引发 Windows/PAM 账户锁定。 |
| **D7** | **实时 `remote_cwd` 界面展示位置** | **主区域远程窗格顶边框**：连接态下当 `remote.remote_cwd` 非空时优先展示实时远端路径（如 `SSH win-box · D:/project`，窄屏走中间省略 `compact_path_middle`），取代 Windows 无意义的 `管理员: C:\WINDOWS\system32\conhost.exe`；`remote_cwd == None` 时回退现有 OSC 0 标题。**右栏底边框**保持 `remote: <display_target>` 不变；**`@` 面板**按现有风格展示当前目录 scope。 | 渲染层严格只读，零 IO；全部可见文案保持英文。 |
| **D8** | **工作区归属隔离与 Pin 语义** | Prompt `@` 严格按 `state.prompt_owner()` 是否为 Remote 工作区决定：归属 Remote 工作区（含右栏 Pin 钉住该 Remote）时扫描远端；本地工作区即便某个分屏右键临时连了 `Remote terminal`，右侧 Prompt `@` 仍扫描本地工作区，但该临时远程窗格本身照样享有 Windows PowerShell `cd` 修复与顶边框实时 `remote_cwd` 展示。 | 不破坏本地工作区 + 临时远程日志窗格的日常协同，且完全兼容右栏 Pin 钉住语义。 |

---

## 3. 总体架构、模块依赖与行数红线控制

### 3.1 端到端数据流全景

```text
[1. Windows SSH 启动 & 实时远端目录追踪]
src/event/remote.rs::start_remote_connect (携带 host.os)
        │
        ▼
src/remote/client.rs::connect_ssh_inner
  ├── 复用已认证 Arc<client::Handle<SshClientHandler>>
  ├── os == Windows ──► src/remote/shell.rs::probe_windows_shell(&handle)
  │                      ├── 探测 pwsh → powershell.exe → cmd.exe (回退)
  │                      └── open_windows_powershell_pty(&handle, shell, cols, rows)
  │                          (PTY + exec -NoLogo -NoExit -EncodedCommand <OSC 9;9 + OSC 7 prompt>)
  └── Linux/macOS/None ─► open_posix_shell_pty(&handle, cols, rows) (原 request_shell)
        │  PtyEvent::Output(bytes)
        ▼
src/terminal/mod.rs::ClearWatcher (旁观 VTE Parser)
  ├── 解析 OSC 7;file://host/path (UTF-8 %XX 解码 + Windows /C:/ 归一)
  └── 解析 OSC 9;9;<path> (Windows Terminal CWD 序列)
        │  terminal.take_osc_cwd_update() -> Option<String>
        ▼
src/app/update/pane/runtime.rs::feed_pane
  ├── 仅对 pane.is_remote_connected() 更新 pane.remote.remote_cwd
  └── 若该窗格归属 prompt_owner，调用 sync_mention_root(state) 同步远端默认 cwd
        │
        ▼
src/ui/main_content/panes.rs::render_panes
  └── 顶边框渲染: SSH <display_target> · <compact(remote_cwd)> (无 remote_cwd 时回退 OSC 0)

[2. Remote 工作区 Prompt `@` 远程目录/文件选择]
用户在 Remote 工作区右侧 Prompt 输入 `@` / `@src` / `@D:/` / `Ctrl+Enter` 钻入目录
        │
        ▼
src/app/update/editor.rs::apply_editor ──► sync_mention_root(state)
  └── src/app/update/remote_mention.rs::sync_remote_mention_context(state)
      按 prompt_owner(支持 Pin) 读取 host_id / os / 存活连接态 / 聚焦窗格 remote_cwd
        │
        ▼
src/app/prompt/mention/{mod.rs,remote.rs}
  ├── 解析 query:
  │     ├── 相对模式 (默认 remote_cwd): mount_prefix = "", base_dir = remote_cwd
  │     ├── 深层子目录钻入 (如 @a/b/c/): 若作用域未扫过 → 产出补扫请求 (mount_prefix = "a/b/c/")
  │     └── 绝对跨根 (如 @D:/ 或 @/var/): 切绝对作用域 → 产出远端扫描请求 (mount_prefix = "D:/")
  └── take_scan_request() -> Option<MentionScanRequest::{Local | Remote}>
        │
        ▼
src/event/commands.rs::pump_mention_scan
  └── Remote 分支 ──► src/event/remote_mention.rs::spawn_remote_mention_scan
      ├── 查找 prompt_owner 存活的 RemoteSshSession (优先聚焦窗格，其次同工作区任意存活远端窗格)
      ├── 取消该 prompt 旧的在途远程扫描任务 (RemoteMentionScanManager)
      └── 后台 tokio::spawn 调用 src/remote/fs.rs::scan_remote_dir(handle, ...)
          ├── Windows: powershell.exe / pwsh -NoProfile -NonInteractive -EncodedCommand (BFS + 过滤 + 2000 上限)
          └── POSIX:   /bin/sh -c 'find ...' (BSD/GNU 通用 + 过滤 + 2000 上限)
              (硬超时 5s + 输出上限 1 MiB)
        │  AppEvent::RemoteMentionScanned { prompt, generation, mount_prefix, resolved_root, result }
        ▼
src/event/dispatch.rs ──► app::update::apply_remote_mention_entries
  └── 校验 generation → 合并/去重写入缓存 → 标记 mount_prefix 已覆盖 → refresh_if_active
        │
        ▼
src/ui/right_panel/prompt/panels.rs::mention_panel_data
  ├── 有候选: 展示目录/文件列表 + 顶栏 scope + 高亮/滚动条
  ├── 加载中: "Loading…"
  ├── 非连接态: "Connecting remote…" / "Remote disconnected (reconnect terminal)" / "Remote host unavailable"
  └── 扫描报错: "Remote scan failed" (不卡死在 Loading)
```

### 3.2 模块边界铁律（严格遵守 `docs/standards/project-directory-structure.md`）

- `src/remote/`：**唯一允许直接引用 `russh`**；不依赖 `app/`、`ui/`、`event/`、`db/`（仅使用 `config::remote::{ParsedRemoteAddr, RemoteOs}`、`pty::PtyEvent` 与 `base64`）。
- `src/terminal/`：纯内存仿真，零 IO；`osc_cwd` 使用 `String` 存储，绝不把远端 Windows/Linux 路径传给本机 `std::fs`。
- `src/app/`：纯状态机与纯函数，零网络、零磁盘 IO；通过 `MentionScanRequest` 枚举把本地/远程扫描意图交由 `event/` 执行。
- `src/ui/`：纯只读渲染，不修改状态、不执行 IO；所有用户可见文案统一收敛在 `src/ui/text/remote.rs`（英文）。
- `src/event/`：唯一调度异步 `tokio::spawn` 与 `RemoteSshSession` 句柄生命周期的模块；退出/切换工作区/断开时取消在途扫描任务。
- **数据库 Schema 零变更**：不修改 `SCHEMA_VERSION`，无需迁移。

### 3.3 文件改动规划与 1000 行红线预算

经 `wc -l` 实测，`src/app/prompt/mention.rs` 已达 **996 行**、`src/app/update/editor.rs` 已达 **966 行**、`src/app/state/workspace.rs` 已达 **901 行**。本次主动将 `mention.rs` 拆为目录模块并抽取新子模块，确保**每一个生产文件均严格 ≤ 1000 行，测试文件 ≤ 1500 行**：

| 模块层 | 文件路径 | 变更类型 | 现有行数 | 预计改后 | 核心职责 |
|---|---|---|---|---|---|
| **Remote** | `src/remote/shell.rs` | **新建** | 0 | ~180 | `WindowsShellKind`、`probe_windows_shell`、PowerShell `OSC 9;9` + `OSC 7` prompt 引导脚本与 UTF-16LE Base64 编码、交互式 shell 启动与回退 |
| **Remote** | `src/remote/fs.rs` | **新建** | 0 | ~290 | `RemoteScanEntry`、`RemoteScanResult`、`RemoteScanError`、`exec_capture`（带超时与字节上限）、Windows PowerShell / POSIX `find` 命令构造与 TSV 输出解析、路径归一化 |
| **Remote** | `src/remote/client.rs` | 修改 | 700 | ~735 | `handle` 包装为 `Arc<client::Handle<SshClientHandler>>`；接入 `shell::open_interactive_shell`；向 `RemoteSshSession` 暴露 `handle` 与 `windows_shell` |
| **Remote** | `src/remote/mod.rs` | 修改 | 274 | ~330 | 声明并重导出 `shell` / `fs`；`RemoteConnectTarget` 新增 `os: Option<RemoteOs>`；`RemoteSshSession` 新增 `exec_handle()`、`windows_shell()` 与 `is_closed()` |
| **Remote 测试** | `src/remote/tests.rs` | 修改 | — | 增量拆测 | 覆盖 PowerShell 引导命令构造、TSV 解析、路径归一化、错误码/超时/截断与注入字符安全 |
| **Terminal** | `src/terminal/mod.rs` | 修改 | 526 | ~645 | `ClearWatcher` 增 `OSC 7` 与 `OSC 9;9` 解析；`Terminal` 增 `osc_cwd` / `take_osc_cwd_update` / `clear_osc_cwd`；percent-decode 与路径清洗纯函数 |
| **App 状态** | `src/app/state/pane.rs` | 修改 | 522 | ~545 | `PaneRemoteState` 增 `pub remote_cwd: Option<String>`；`Pane::remote_cwd()` 只读访问器 |
| **App Markdown** | `src/app/markdown.rs` | 修改 | 734 | ~790 | `is_valid_mention_query` 放行 Windows 盘符 `[A-Za-z]:(?:/.*)?`；`mention_token_ranges` 同步支持 `@D:/...` 整块删除；新增 `parse_remote_absolute_scope` |
| **App Prompt** | `src/app/prompt/mention/{mod.rs,remote.rs,types.rs}` | **拆分迁移** | 996 (原文件) | ≤ 960 / ≤ 660 / ≤ 140 | 从 `mention.rs` 拆分核心 `MentionState`、公共类型 `types.rs` 与远端多作用域缓存/按需补扫/截断与断连状态机 `remote.rs`（含 `impl Prompt` 透传方法，保持 `prompt.rs` ≤ 1000 行） |
| **App 更新** | `src/app/update/remote_mention.rs` | **新建** | 0 | ~140 | `resolve_remote_mention_pane`（严格校验 `host_id` 与连接态）、`resolve_remote_mention_context`、`sync_remote_mention_context`、`apply_remote_mention_entries`（在 `src/app/update.rs` 重导出） |
| **App 更新** | `src/app/update/editor.rs` | 修改 | 966 | ~970 | `sync_mention_root` 极薄分派本地 vs `remote_mention::sync_remote_mention_context` |
| **App 更新** | `src/app/update/pane/runtime.rs` | 修改 | 392 | ~410 | `feed_pane` 消费 `pane.terminal.take_osc_cwd_update()` 更新 `pane.remote.remote_cwd`；若变更且命中 `prompt_owner` 则触发 `sync_mention_root` |
| **Event** | `src/event/remote_mention.rs` | **新建** | 0 | ~200 | `RemoteMentionScanManager`（`spawn_or_replace` / `cancel` / `finish` / `reconcile` / `abort_all`）、`spawn_remote_mention_scan`（校验主机匹配、调用 `remote::fs::scan_remote_dir` 并透传 `truncated`） |
| **Event** | `src/event/app_event.rs` | 修改 | 237 | ~246 | 新增 `AppEvent::RemoteMentionScanned`（含 `truncated: bool`） |
| **Event** | `src/event/commands.rs` | 修改 | 371 | ~406 | `pump_mention_scan` 接收 `&HashMap<PaneId, PaneSession>` 与 `&mut RemoteMentionScanManager`，透传 `host_id` 分发 `Local` 与 `Remote` 扫描 |
| **Event** | `src/event/remote.rs` | 修改 | 820 | ~846 | 透传 `host.os` 到 `RemoteConnectTarget`；建连/断连/失败/TOFU 冲突/退出均同步调用 `update::sync_mention_root`（建连成功额外 `mark_mention_cache_dirty`） |
| **Event** | `src/event/dispatch.rs` | 修改 | 346 | ~361 | 处理 `AppEvent::RemoteMentionScanned` |
| **Event** | `src/event/mod.rs` | 修改 | 830 | ~845 | 持有 `remote_mention_mgr`，到件时 `finish()`、清理/断连后 `reconcile()`、退出时 `abort_all()` |
| **实机测试** | `tests/remote_windows_live.rs` | **新建** | 0 | ~172 | `#[ignore]` Windows 实机端到端测试：PowerShell 升级、跨盘 `cd` OSC 9;9/7 实时捕获与同连接多路复用 `exec` 目录扫描 |
| **UI 主区** | `src/ui/main_content/panes.rs` | 修改 | 761 | ~800 | `pane_display_title` 在 `Connected` 且 `remote.remote_cwd` 存在时展示 `SSH <target> · <compact_cwd>`（超宽中间省略），取代 `conhost.exe` |
| **UI 右栏** | `src/ui/right_panel/prompt/panels.rs` | 修改 | 668 | ~715 | `mention_panel_data` 在 Remote 非连接态/错误态展示清晰英文状态行；跨根或子目录浏览正确渲染 `scope` |
| **UI 文案** | `src/ui/text/remote.rs` | 修改 | 67 | ~92 | 新增 `REMOTE_MENTION_CONNECTING`、`REMOTE_MENTION_DISCONNECTED`、`REMOTE_MENTION_HOST_UNAVAILABLE`、`REMOTE_MENTION_SCAN_FAILED` 英文常量 |

---

## 4. 模块一详细设计：Windows 远程 `cd` 修复与跨平台 `remote_cwd` 追踪

### 4.1 Windows 交互式 Shell 自动升级（`src/remote/shell.rs`）

#### 4.1.1 为什么不依赖 `cmd.exe` 字符串拦截，而是在 SSH 会话层启动 PowerShell

- Windows OpenSSH Server（`OpenSSH_for_Windows_9.5`）在未设置注册表 `DefaultShell` 时默认启动 `cmd.exe`。
- 如果只做“拦截用户键盘写入并把 `cd D:\foo` 改成 `cd /d D:\foo`”，会在终端行编辑（退格、左右移动光标、历史命令 `↑`、Tab 补全、粘贴多行脚本、交互式程序内输入）中产生大量误改与状态错乱。
- 改为在 `os == Some(RemoteOs::Windows)` 时由客户端直接通过 SSH `exec`（带 PTY）拉起交互式 PowerShell，具备四大优势：
  1. 原生支持 `cd D:\project`、`cd D:/project`、`cd ..`、`cd ~`、相对与跨盘路径；
  2. 原生支持 `global:prompt` 钩子输出 `OSC 9;9` 与 `OSC 7`，每执行完一条命令即精准上报当前工作目录（包括 `cd`、`pushd`、`popd`、`sl`、子脚本改变目录等所有路径变化）；
  3. 完整支持 PowerShell 彩色语法高亮、Tab 补全与 UTF-8 输出；
  4. 无论远端注册表 `DefaultShell` 配的是 `cmd.exe` 还是 `powershell.exe`，`powershell.exe -NoLogo -NoExit -EncodedCommand ...` 均可直接执行，且不会依赖 `&&`/`||` 跨壳语法差异。

#### 4.1.2 关键代码设计（`src/remote/shell.rs`）

```rust
use std::time::Duration;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use russh::client;

use crate::config::remote::RemoteOs;
use super::client::SshClientHandler;
use super::fs::exec_capture;
use super::RemoteConnectError;

/// 探测远端 Windows PowerShell 的单次超时（局域网约 30-100ms）。
const SHELL_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const SHELL_PROBE_MAX_BYTES: usize = 4 * 1024;

/// 远端 Windows 可用壳类型（建连时探测一次，交互 shell 与 `@` 远程扫描共用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsShellKind {
    /// PowerShell 7+ (`pwsh`)
    Pwsh,
    /// Windows 内置 PowerShell 5.1 (`powershell.exe`)
    WindowsPowerShell,
    /// 兜底：原生 `request_shell`（通常为 `cmd.exe`）
    Cmd,
}

impl WindowsShellKind {
    pub fn executable(self) -> Option<&'static str> {
        match self {
            Self::Pwsh => Some("pwsh"),
            Self::WindowsPowerShell => Some("powershell.exe"),
            Self::Cmd => None,
        }
    }
}

/// 编码 UTF-16LE Base64，供 PowerShell `-EncodedCommand` 使用（完全免疫引号/转义问题）。
pub fn encode_powershell_utf16le(script: &str) -> String {
    let mut bytes = Vec::with_capacity(script.len().saturating_mul(2));
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    BASE64.encode(bytes)
}

/// 构造 Windows 交互式 PowerShell 启动命令：
/// - `-NoLogo -NoExit` 保持干净首屏并进入交互循环；
/// - 重定义 `global:prompt`，每次渲染提示符时通过 `[Console]::Write` 发出
///   `OSC 9;9;<ProviderPath>`（Windows Terminal 标准）与 `OSC 7;file:///<slash-path>`；
/// - 提示符正文显示 `PS <ProviderPath>> `。
pub fn build_windows_interactive_ps_command(shell: WindowsShellKind) -> Option<String> {
    let exe = shell.executable()?;
    let script = concat!(
        "function global:prompt { ",
        "$p = (Get-Location).ProviderPath; ",
        "$e = [char]27; $b = [char]7; ",
        "$u = $p -replace '\\\\','/'; ",
        "[Console]::Write(\"$e]9;9;$p$b$e]7;file:///$u$b\"); ",
        "\"PS $p> \" ",
        "}"
    );
    let encoded = encode_powershell_utf16le(script);
    Some(format!("{exe} -NoLogo -NoExit -EncodedCommand {encoded}"))
}

/// 在已认证的 SSH Handle 上探测远端 Windows 可用的 PowerShell 可执行文件。
/// 优先 `pwsh`，其次 `powershell.exe`，均不可用或探测失败时安全回退 `WindowsShellKind::Cmd`。
pub async fn probe_windows_shell(
    handle: &client::Handle<SshClientHandler>,
) -> WindowsShellKind {
    for (cmd, kind) in [
        ("where.exe pwsh", WindowsShellKind::Pwsh),
        ("where.exe powershell.exe", WindowsShellKind::WindowsPowerShell),
    ] {
        if let Ok(output) = exec_capture(handle, cmd, SHELL_PROBE_TIMEOUT, SHELL_PROBE_MAX_BYTES).await
            && output.exit_status == Some(0)
            && !output.stdout.trim().is_empty()
        {
            return kind;
        }
    }
    WindowsShellKind::Cmd
}
```

#### 4.1.3 `open_interactive_shell` 升级与无损回退（`src/remote/client.rs`）

- 当 `target.os == Some(RemoteOs::Windows)` 时：
  1. 调用 `let win_shell = shell::probe_windows_shell(&handle).await;`
  2. 打开 `channel = handle.channel_open_session()` 并完成 `request_pty(true, "xterm-256color", cols, rows, 0, 0, &[])` + `wait_channel_request_success`。
  3. 若 `let Some(cmd) = shell::build_windows_interactive_ps_command(win_shell)`：
     - 调用 `channel.exec(true, cmd.as_bytes()).await` 并 `wait_channel_request_success(&mut channel, "exec", &mut early_output).await`。
     - 若远端拒绝 `exec`（极少数受限 sshd 配置），释放旧通道、重新开一个 session channel + `request_pty` + `request_shell(true)`，并将 `win_shell` 记为 `WindowsShellKind::Cmd` 兜底！
  4. 否则直接 `request_shell(true)`。
- 当 `target.os != Some(RemoteOs::Windows)` 时：
  - 完全沿用现有 `request_pty` + `request_shell(true)`，零额外往返，`windows_shell = None`。

> **关键健壮性点**：`where.exe` 在 `cmd.exe` 与 PowerShell 中均可直接执行（带 `.exe` 后缀避开 PowerShell 内置 `where` = `Where-Object` 别名！这是一个极易踩坑的细节——在 PowerShell 里敲 `where pwsh` 会调 `Where-Object` 而不是 `where.exe`，显式写 `where.exe` 在 `cmd.exe`、`powershell.exe`、`pwsh` 三种 `DefaultShell` 下全部正确工作）。

---

### 4.2 终端仿真层解析 `OSC 7` 与 `OSC 9;9`（`src/terminal/mod.rs`）

#### 4.2.1 协议格式与解析规则

`ClearWatcher::osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool)` 新增两个分支：

1. **`OSC 9;9;<path>`**（Windows Terminal / ConPTY / 本项目 PowerShell prompt 钩子）：
   - `params` 形态为 `[b"9", b"9", path_bytes]`（若路径含 `;`，兼容 `params.len() >= 3 && params[0] == b"9" && params[1] == b"9"` 并用 `;` 拼回）。
   - 解析 `parse_osc_cwd_raw(payload)`：UTF-8 校验 → `trim()` → 非空、≤ 4096 字节、无控制字符 → `normalize_remote_cwd`。
2. **`OSC 7;<file-uri>`**（xterm / macOS Terminal / zsh / bash / fish / PowerShell 通用标准）：
   - `params` 形态为 `params.len() >= 2 && params[0] == b"7"`（拼接 `params[1..]`）。
   - 解析 `parse_osc7_uri(payload)`：
     - 剥离前缀 `file://`（忽略大小写）；
     - 跳过 `authority`（主机名，直到第一个 `/`）：如 `file://mac-deploy/Users/beyondpower/app` → `/Users/beyondpower/app`；`file:///C:/Users/Lenovo` → `/C:/Users/Lenovo`；
     - 执行 RFC 3986 `%XX` 百分号解码（处理空格 `%20` 与中文 UTF-8 字节序列）；
     - 若解码后形如 `/[A-Za-z]:/...` 或 `/[A-Za-z]:`（Windows `file:///C:/...`），剥离前导 `/` 得 `C:/...`；
     - 校验非空、≤ 4096 字节、无控制字符 → `normalize_remote_cwd`。

#### 4.2.2 统一规范化函数 `normalize_remote_cwd(raw: &str) -> Option<String>`

- 将反斜杠 `\` 统一为 `/`；
- 去除尾随多余 `/`：
  - POSIX 根 `/` 保持 `"/"`；
  - Windows 盘符根 `D:/`、`D:` 规范为 `"D:/"`（盘符字母统一大写如 `d:/` → `D:/`）；
  - 其余路径如 `D:/project/` 去除尾 `/` 得 `"D:/project"`，`/Users/foo/` 得 `"/Users/foo"`。
- 合法性校验：必须以 `/` 开头或匹配 `^[A-Za-z]:/`（防止错误序列污染状态）。

#### 4.2.3 `Terminal` 新增字段与方法

```rust
pub struct Terminal {
    // ... 现有字段 ...
    /// 远端或本地 shell 经 OSC 7 / OSC 9;9 上报的最新工作目录（统一 `/` 分隔）。
    osc_cwd: Option<String>,
    /// 最近一次 `feed` 捕获到的 `osc_cwd` 变更，供应用层同步 `PaneRemoteState.remote_cwd`。
    osc_cwd_update: Option<String>,
}
```

- 在 `Terminal::feed` 中：
  - 若 `clear_watcher.osc_cwd_update` 返回 `Some(next)` 且与 `self.osc_cwd` 不同（避免每次按空回车重复置脏），更新 `self.osc_cwd = Some(next.clone())` 且设置 `self.osc_cwd_update = Some(next)`。
  - **注意**：与 `lx_cwd` 不同，`osc_cwd` **不随备用屏退出清空**（用户在远端打开 `vim`/`htop` 再退出回到 shell，所在目录并未消失）。
- 暴露 `pub fn osc_cwd(&self) -> Option<&str>` 与 `pub fn take_osc_cwd_update(&mut self) -> Option<String>`。

---

### 4.3 状态同步与主区域窗格顶边框展示

#### 4.3.1 `PaneRemoteState` 扩展（`src/app/state/pane.rs`）

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneRemoteState {
    pub host_id: String,
    pub display_target: String,
    pub status: PaneRemoteStatus,
    /// 远端交互 shell 经 OSC 7 / OSC 9;9 实时上报的当前工作目录（统一 `/` 分隔，如 `D:/project` 或 `/Users/foo`）。
    pub remote_cwd: Option<String>,
}
```

#### 4.3.2 `feed_pane` 实时回写（`src/app/update/pane/runtime.rs`）

- 在 `feed_pane(state, id, bytes)` 末尾消费 `pane.terminal.take_osc_cwd_update()`：
  - 仅当 `pane.is_remote_connected()` 时，将 `cwd` 写入 `pane.remote.as_mut().remote_cwd = Some(cwd)`；
  - 若该窗格属于 `state.prompt_owner()`（支持 Pin！），立即调用 `super::super::editor::sync_mention_root(state)`，保证远程终端 `cd` 一完成，右侧 `Prompt` 的默认远端根立即同步、旧相对缓存自动作废！

#### 4.3.3 窗格顶边框渲染（`src/ui/main_content/panes.rs`，落实 D7）

修改 `pane_display_title` 与 `render_panes`：
- 当 `pane.remote` 为 `Connected`：
  - 若 `let Some(remote_cwd) = remote.remote_cwd.as_deref()`：
    - 左侧标题主干为 `SSH <display_target>`（青色 `SSH ` + `border_title` 目标名），右侧（或 `· ` 后）展示实时 `remote_cwd`；
    - 为与现有 `top_border_budgets(available, title_w, raw_path_w)` 高度统一且充分利用窗格宽度：
      - 当 `remote.remote_cwd` 存在时，左侧显示 `SSH <display_target>`，**复用窗格右上角路径槽 `render_border_right_label`**（或紧跟 `·` 且对路径使用 `text::compact_path_middle`），让路径超宽时优雅中间省略为 `D:/.../my-app`（保留盘符和末段目录名），且彻底屏蔽 Windows `管理员: C:\WINDOWS\system32\conhost.exe`！
      - 具体展示效果：
        - 宽窗格：`┌SSH win-box ─────────────── D:/project/my-app ─┐`（或 `┌SSH win-box · D:/project/my-app ───────────────┐`，两种方式中，**复用现有右对齐路径槽 `render_border_right_label` 与本地 Agent 窗格顶边框 100% 同构**，而且左侧永远完整保留 `SSH win-box`，右侧自动执行 `compact_path_middle` 永不把 `SSH win-box` 挤掉！且只需调整 `render_panes` 现有 `hide_local_path` 分支即可复用到整套 `top_border_budgets` 逻辑）。
      - 当 `remote.remote_cwd` 为 `None`（如某些不发 OSC 7 的精简 Linux 容器）时：保持现有回退逻辑 `SSH <display_target> · <osc>` / `SSH <display_target>`，零退化！

---

## 5. 模块二详细设计：Remote 工作区 Prompt `@` 远程目录与文件选择

### 5.1 SSH 多路复用 `exec_capture` 与跨平台远端目录扫描（`src/remote/fs.rs`）

#### 5.1.1 复用现有 SSH `client::Handle`（零额外握手）

在 `src/remote/client.rs` 中：
- `connect_ssh_inner` 将 `client::Handle<SshClientHandler>` 包装为 `let handle = Arc::new(handle);`；
- `run_io_pump` 持有 `Arc::clone(&handle)`，负责正常读写与退出时 `handle.disconnect(...)`；
- `RemoteSshSession` 持有 `handle: Option<Arc<client::Handle<SshClientHandler>>>` 与 `windows_shell: Option<WindowsShellKind>`：
  - 新增 `pub fn exec_handle(&self) -> Option<Arc<client::Handle<SshClientHandler>>>`（仅在 `!self.closed.load(Ordering::Acquire)` 时返回 `Some`）；
  - `kill()` / `shutdown()` / `Drop` 时同步 `self.handle = None` 释放引用。

#### 5.1.2 受控 `exec_capture` 实现（防挂死、防 OOM）

```rust
pub const REMOTE_SCAN_TIMEOUT: Duration = Duration::from_secs(5);
pub const REMOTE_SCAN_LIMIT: usize = 2_000;
pub const REMOTE_SCAN_MAX_OUTPUT_BYTES: usize = 1024 * 1024; // 1 MiB

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteExecOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit_status: Option<u32>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteScanError {
    Timeout,
    NotFound,
    Disconnected,
    Failed(String),
}
```

`exec_capture(handle, command, timeout, max_bytes)` 执行流程：
1. 在 `tokio::time::timeout(timeout, async { ... })` 内：
   - `let channel = handle.channel_open_session().await?;`
   - `channel.exec(true, command.as_bytes()).await?;`
   - `let (mut read_half, write_half) = channel.split();` 并挂接 `CloseChannelOnDrop` 守卫（超时或 `abort()` 丢弃时通过 `tokio::spawn` 主动发送 `CHANNEL_CLOSE`，避免滞留会话占满 `MaxSessions`）；
   - 循环 `read_half.wait().await`：
     - `ChannelMsg::Data { data }`：追加到 `stdout`（超出 `max_bytes` 时置 `truncated = true` 并立即 `break` + 关闭通道）；
     - `ChannelMsg::ExtendedData { data, .. }`：追加到 `stderr`（上限 16 KiB）；
     - `ChannelMsg::ExitStatus { exit_status }`：记录退出码；
     - `ChannelMsg::Close`：退出循环（**不在 `ChannelMsg::Eof` 提前 `break`**，因 Windows OpenSSH 先发 `Eof` 再发 `ExitStatus`）；
   - 结束前 `close_guard.close_now().await`。
2. 超时返回 `Err(RemoteScanError::Timeout)`，Drop 守卫自动关闭临时 exec 通道，**绝不影响同一 SSH 连接上的交互式终端通道**。

#### 5.1.3 Windows 与 POSIX 远端目录扫描命令（安全防注入 + 实测高性能）

**1. Windows 扫描器（PowerShell BFS，单引号 skip 集 + Base64 传参）：**
- 执行程序：优先会话探测到的 `WindowsShellKind`（`pwsh` → `powershell.exe`）；若会话回退为 `Cmd` 也仍尝试 `powershell.exe`（仅当明确探测失败再报错）。
- `base_dir` 参数处理：将 `base_dir.unwrap_or("")` 的 UTF-8 字节编码为 Base64 字符串 `root_b64`，脚本内用 `[System.Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('<root_b64>'))` 解码。**任何空格、中文、单双引号、`$()`、`&`、`;` 都 100% 当作字面路径，彻底杜绝注入**。
- 跳过目录集（大小写不敏感 `HashSet`，全部**单引号**字面量）：
  `'.git'`, `'node_modules'`, `'target'`, `'dist'`, `'build'`, `'coverage'`, `'.next'`, `'.nuxt'`, `'AppData'`, `'$RECYCLE.BIN'`, `'System Volume Information'`, `'.cargo'`, `'.rustup'`, `'.cache'`, `'.npm'`, `'.pnpm-store'`, `'Windows'`，以及任意 `.` 开头的隐藏目录。
- 跳过重解析点/符号链接（`ReparsePoint`），防止符号链接环。
- 输出协议（UTF-8，LF/CRLF 均兼容）：
  - 第 1 行：`ROOT\t<normalized_root>`（如 `ROOT\tD:/project` 或 `ROOT\tC:/Users/Lenovo`）；
  - 后续行：`D\t<relative_path>`（目录）或 `F\t<relative_path>`（文件），`relative_path` 统一 `/` 分隔；
  - 目标目录不存在或非目录时退出码 `2` → 映射为 `RemoteScanError::NotFound`。

**2. POSIX（Linux / macOS）扫描器（兼容 BSD `find` 与 GNU `find`）：**
- 路径参数通过 POSIX 单引号安全转义（`'` → `'\''`），通过 `/bin/sh -c '...' _ <escaped_root>` 的位置参数 `$1` 传入。
- 若 `$1` 为空则取 `$HOME`（为空再回退 `/`）。
- 校验 `[ -d "$root" ] || exit 2`，首行打印 `printf 'ROOT\t%s\n' "$(cd "$root" 2>/dev/null && pwd -P)"`。
- 兼容 macOS BSD `find` 与 Linux GNU `find` 的受限深度遍历：
  ```sh
  find -H "$root" -mindepth 1 -maxdepth "$depth" \
    \( -type d \( -name '.*' -o -name node_modules -o -name target -o -name dist -o -name build -o -name coverage \) -prune \) \
    -o \( -type d -exec printf 'D\t%s\n' {} + \) \
    -o \( -type f -exec printf 'F\t%s\n' {} + \) 2>/dev/null | head -n "$limit"
  ```
  - `-exec printf ... {} +` 批量输出，避免每个文件 fork 一次子进程；
  - 解析端自动剥离 `resolved_root` 前缀（兼容 `find` 输出的绝对路径或带尾 `/` 的路径），转为相对路径再按 `mount_prefix` 挂载。

#### 5.1.4 分层深度策略（落实 D5）

```rust
/// 根据目标远端目录特征选择扫描深度：
/// - 盘符根（`C:/`、`D:/`）或 POSIX 根（`/`）：`depth = 1`（防止扫爆系统盘，毫秒级返回）；
/// - 未知目录（回退远端家目录）或典型家目录（`C:/Users/<x>`、`/Users/<x>`、`/home/<x>`）：`depth = 2`；
/// - 普通项目/子目录：`depth = 3`（支持项目内直接模糊搜索下层文件）。
pub fn choose_remote_scan_depth(base_dir: Option<&str>, is_drilldown: bool) -> u8 {
    let Some(dir) = base_dir else {
        return 2; // 家目录默认 2 层
    };
    if is_remote_filesystem_root(dir) {
        return 1;
    }
    if is_drilldown {
        return 2;
    }
    if is_likely_home_dir(dir) {
        return 2;
    }
    3
}
```

---

### 5.2 Markdown `@` 触发与跨盘/跨根路径语法（`src/app/markdown.rs`）

#### 5.2.1 放行 Windows 盘符冒号，同时不破坏自然语言

目前 `is_mention_query_char` 禁止 `:`，导致用户输入 `@D:/` 时敲到 `:` 面板立刻关闭。修改为基于位置的纯函数校验：

```rust
/// 判断 `@` 后查询串是否合法：
/// - 普通字符须满足 `is_mention_query_char`；
/// - 特例：允许 Windows 盘符前缀 `[A-Za-z]:`（`:` 位于第 1 字节、前接 ASCII 字母、后接结尾或 `/`）。
///   自然语言如 `@user: hi` 或 `@a:b` 仍会被拒绝，不影响现有语义。
pub(crate) fn is_valid_mention_query(query: &str) -> bool {
    let bytes = query.as_bytes();
    for (idx, ch) in query.char_indices() {
        if ch == ':' {
            let is_drive_colon = idx == 1
                && bytes[0].is_ascii_alphabetic()
                && matches!(bytes.get(2), None | Some(b'/'));
            if !is_drive_colon {
                return false;
            }
            continue;
        }
        if !is_mention_query_char(ch) {
            return false;
        }
    }
    true
}
```

- `mention_trigger` 改用 `is_valid_mention_query(query)`；
- `mention_token_ranges` 同步在扫描 token 时，对 `at + 2` 处且满足 `bytes[at + 1].is_ascii_alphabetic() && matches!(bytes.get(at + 3), Some(b'/'))` 的 `:` 放行，使 `@D:/project/ ` 后按 `Backspace` 能像本地 `@src/ ` 一样整块删净！

#### 5.2.2 远端绝对前缀解析器 `parse_remote_absolute_scope`

```rust
/// 识别远端 `@` 查询中的显式绝对路径作用域：
/// - Windows 盘符：`"D:/"` -> `Some(("D:/", "D:/"))`；`"D:/project/ap"` -> `Some(("D:/project", "D:/project/"))`；
///   `"d:/"` -> 自动大写盘符为 `"D:/"`；
/// - POSIX 根：`"/"` -> `Some(("/", "/"))`；`"/var/log/ng"` -> `Some(("/var/log", "/var/log/"))`；
/// - 相对查询（如 `""`、`"src"`、`"src/ui/"`）-> `None`。
pub fn parse_remote_absolute_scope(query: &str) -> Option<(String, String)> {
    let normalized = query.replace('\\', "/");
    let bytes = normalized.as_bytes();
    // Windows 盘符前缀: [A-Za-z]:/...
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
        let drive = (bytes[0] as char).to_ascii_uppercase();
        let rest = &normalized[3..];
        let scope_rel = match rest.rfind('/') {
            Some(pos) => &rest[..=pos],
            None => "",
        };
        let mount_prefix = format!("{drive}:/{scope_rel}");
        let base_dir = if scope_rel.is_empty() {
            format!("{drive}:/")
        } else {
            format!("{drive}:/{}", scope_rel.trim_end_matches('/'))
        };
        return Some((base_dir, mount_prefix));
    }
    // POSIX 绝对路径: /...
    if let Some(rest) = normalized.strip_prefix('/') {
        let scope_rel = match rest.rfind('/') {
            Some(pos) => &rest[..=pos],
            None => "",
        };
        let mount_prefix = format!("/{scope_rel}");
        let base_dir = if scope_rel.is_empty() {
            "/".to_string()
        } else {
            format!("/{}", scope_rel.trim_end_matches('/'))
        };
        return Some((base_dir, mount_prefix));
    }
    None
}
```

---

### 5.3 Prompt `MentionState` 拆分与远端缓存/按需钻入状态机（`src/app/prompt/mention/`）

为严守 1000 行红线，将 `src/app/prompt/mention.rs`（原 996 行）拆分为：
- `src/app/prompt/mention/mod.rs`（~760 行）：保留全部既有公共类型与本地逻辑，并接入 `remote: Option<RemoteMentionState>`；
- `src/app/prompt/mention/remote.rs`（~280 行）：完整承载远端上下文、状态机、多作用域缓存合并、深层钻入补扫触发、跨盘切换与错误降级；
- `src/app/prompt/mention/tests.rs`：保留原测试并新增远端状态机全量单测。

#### 5.3.1 核心数据结构（`src/app/prompt/mention/remote.rs`）

```rust
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Instant;

use crate::app::markdown::MentionEntry;
use crate::config::remote::RemoteOs;

/// 远端 `@` 面板当前连接可用性（由事件/状态层依据 `prompt_owner` 同步）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteMentionStatus {
    Connected,
    Connecting,
    Disconnected,
    HostUnavailable,
}

/// 同步到 `Prompt.mention` 的远端工作区上下文快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMentionContext {
    pub host_id: String,
    pub os: Option<RemoteOs>,
    pub status: RemoteMentionStatus,
    /// 当前活跃远程窗格的实时工作目录（统一 `/` 分隔）；未知时 `None`。
    pub cwd: Option<String>,
}

/// 统一的 `@` 后台扫描请求（本地走 `files::scan`，远程走 SSH `exec` 通道）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MentionScanRequest {
    Local {
        generation: u64,
        root: PathBuf,
    },
    Remote {
        generation: u64,
        host_id: String,
        os: Option<RemoteOs>,
        base_dir: Option<String>,
        mount_prefix: String,
        max_depth: u8,
    },
}

/// `MentionState` 内部持有的远端扫描状态。
#[derive(Debug, Default)]
pub(super) struct RemoteMentionState {
    pub context: Option<RemoteMentionContext>,
    /// 远端扫描返回的真实基准目录（当 `context.cwd == None` 时由首次扫描回填家目录）。
    pub resolved_base_cwd: Option<String>,
    /// 相对模式下已完成子项拉取的 `mount_prefix -> coverage_depth` 映射（截断时记为 0）。
    pub scanned_scopes: HashMap<String, u8>,
    /// 相对模式下按作用域独立记录的最近成功扫描时间。
    pub rel_scope_cached_at: HashMap<String, Instant>,
    /// 本轮在途扫描的目标 `mount_prefix` 与请求深度（作用域切换时可递增代号立即替换）。
    pub inflight_scope: Option<String>,
    pub inflight_depth: u8,
    /// 最近一次扫描失败的友好错误摘要与对应作用域。
    pub last_error: Option<String>,
    pub last_error_scope: Option<String>,
    /// 当前正在浏览的绝对根缓存（与相对缓存隔离，避免 `@D:/` 污染默认 `remote_cwd` 列表）。
    pub abs_cache: Option<Vec<MentionEntry>>,
    pub abs_scanned_scopes: HashMap<String, u8>,
    pub abs_scope_cached_at: HashMap<String, Instant>,
    pub abs_cache_dirty: bool,
}
```

#### 5.3.2 关键交互与边界行为矩阵

1. **相对模式 vs 绝对模式自动切换**：
   - `parse_remote_absolute_scope(&trigger.query)` 返回 `None` → 使用相对缓存（挂载在 `context.cwd` / `resolved_base_cwd` 下，结果路径为 `src`、`src/main.rs`）；
   - 返回 `Some((base_dir, mount_prefix))` → 使用绝对缓存（结果路径为 `D:/project`、`D:/project/src`，`filter_mentions` 原生匹配 `D:/project/...`）。
2. **深度边界目录可钻入 + 按需补扫**：
   - 在 `enter_folder` 中：
     - 本地模式保持原规则：`entry.is_directory && self.has_children(&entry.path)`；
     - 远端模式：`entry.is_directory && (self.has_children_in_active_cache(&entry.path) || !self.is_remote_scope_covered(&entry.path))`；
   - 确认钻入写回 `@<entry.path>/` 后，下一次 `take_scan_request` 检查 `scope = "<entry.path>/"` 是否已在 `scanned_scopes`（或已被父扫描深度覆盖）：
     - 若未覆盖，自动发出 `MentionScanRequest::Remote { base_dir: join(base_cwd, entry.path), mount_prefix: "<entry.path>/", max_depth: 2 }`；
     - 回投到达后，将新条目按 `path` 去重合并进缓存，把 `scope` 写入 `scanned_scopes`，面板无缝展示新子项！
3. **SWR 缓存过期与 `remote_cwd` 切换作废**：
   - 当 `context.host_id` 或 `context.cwd` 发生变化（例如用户在远程终端执行了 `cd D:\project`）：
     - 递增 `generation`（作废旧在途结果）；
     - 清空相对 `cache`、`scanned_scopes`、`resolved_base_cwd`、`last_error`（保留 `abs_cache` 仅当 `host_id` 未变）；
   - 当 `status` 从非 `Connected` 变为 `Connected`：置 `cache_dirty = true`、清空 `last_error`，下次敲 `@` 立即扫描；
   - 当 `status != Connected`：`take_scan_request` 直接返回 `None`（绝不发起 SSH 扫描），面板走状态提示文案（D6）。
4. **单字符 `@D:` 中间态体验**：
   - 当用户在 Windows Remote 下刚输入 `@D:`（还没敲 `/`）时，面板保持打开不闪退；一敲出 `@D:/`，`parse_remote_absolute_scope("D:/")` 立刻命中并触发扫描 `D:/`！

---

### 5.4 `prompt_owner` 远端上下文同步（`src/app/update/remote_mention.rs`，落实 D8）

```rust
/// 计算 `state.prompt_owner()` 的远端 `@` 上下文；本地工作区返回 `None`（严格遵循 D8）。
pub(crate) fn resolve_remote_mention_context(state: &AppState) -> Option<RemoteMentionContext> {
    let workspace = state.prompt_owner();
    let ws_remote = workspace.remote.as_ref()?;
    let host = state.remote_config.host(&ws_remote.host_id);
    let Some(host) = host else {
        return Some(RemoteMentionContext {
            host_id: ws_remote.host_id.clone(),
            os: None,
            status: RemoteMentionStatus::HostUnavailable,
            cwd: None,
        });
    };

    // 优先取该工作区当前激活 Tab 的焦点窗格；若其非 Connected，回退同工作区任意 Connected 窗格。
    let active_tab = workspace.tabs.get(workspace.active_tab);
    let focused_pane = active_tab.and_then(|tab| tab.pane(tab.layout.focus()));
    let connected_pane = focused_pane
        .filter(|pane| pane.is_remote_connected())
        .or_else(|| {
            workspace
                .tabs
                .iter()
                .flat_map(|tab| tab.panes_iter())
                .find(|pane| pane.is_remote_connected())
        });

    if let Some(pane) = connected_pane {
        let cwd = pane
            .remote
            .as_ref()
            .and_then(|r| r.remote_cwd.clone());
        return Some(RemoteMentionContext {
            host_id: host.id.clone(),
            os: host.os,
            status: RemoteMentionStatus::Connected,
            cwd,
        });
    }

    let any_connecting = workspace
        .tabs
        .iter()
        .flat_map(|tab| tab.panes_iter())
        .any(|pane| pane.is_remote_connecting());
    let status = if any_connecting {
        RemoteMentionStatus::Connecting
    } else {
        RemoteMentionStatus::Disconnected
    };
    Some(RemoteMentionContext {
        host_id: host.id.clone(),
        os: host.os,
        status,
        cwd: None,
    })
}
```

- 在 `src/app/update/editor.rs::sync_mention_root(state)` 中：
  - 若 `let Some(remote_ctx) = super::remote_mention::resolve_remote_mention_context(state)`：
    - `state.prompt.set_mention_root(None);`
    - `let _ = state.prompt.set_worktree_repo(None);`
    - `state.prompt.set_remote_mention_context(Some(remote_ctx));`
  - 否则（本地工作区）：
    - `state.prompt.set_remote_mention_context(None);`
    - 保持原有本地 `prompt_root.or(cwd)` 与 `git.repo_root` 逻辑不变。

---

### 5.5 事件层异步调度与任务取消（`src/event/remote_mention.rs`）

```rust
/// 在途远程 `@` 扫描任务管理器：每个 prompt 编辑器至多 1 个在途远端扫描任务，
/// 新请求/切工作区/关闭/退出时立即中止旧任务，杜绝并发堆积与迟到回写。
#[derive(Default)]
pub(crate) struct RemoteMentionScanManager {
    inflight: HashMap<PaneId, (u64, tokio::task::JoinHandle<()>)>,
}
```

`spawn_remote_mention_scan(...)` 调度步骤：
1. 在 `state.prompt_owner()` 内按与 `resolve_remote_mention_context` 一致的优先级（聚焦窗格优先，其次同工作区任意存活远端窗格）找到 `PaneId`；
2. 从 `sessions.get(&pane_id)` 提取 `PaneSession::Remote(session)` 的 `session.exec_handle()` 与 `session.windows_shell()`；
3. 若此时会话已关闭（竞态），立即向 `sender` 发送 `AppEvent::RemoteMentionScanned { prompt, generation, mount_prefix, resolved_root: None, result: Err(RemoteScanError::Disconnected) }` 清除 `pending`；
4. 否则 `tokio::spawn` 执行 `crate::remote::fs::scan_remote_dir(handle, os, windows_shell, base_dir, mount_prefix, max_depth)` 并把 `JoinHandle` 登记入 `RemoteMentionScanManager`（自动 `abort()` 该 prompt 的旧扫描任务）；
5. 完成后通过 `AppEvent::RemoteMentionScanned` 回投主事件循环 → `update::apply_remote_mention_entries`。

---

### 5.6 UI 渲染与英文文案（`src/ui/right_panel/prompt/panels.rs` & `src/ui/text/remote.rs`）

在 `src/ui/text/remote.rs` 新增英文常量：
```rust
pub const REMOTE_MENTION_CONNECTING: &str = "Connecting remote…";
pub const REMOTE_MENTION_DISCONNECTED: &str = "Remote disconnected (reconnect terminal)";
pub const REMOTE_MENTION_HOST_UNAVAILABLE: &str = "Remote host unavailable";
pub const REMOTE_MENTION_SCAN_FAILED: &str = "Remote scan failed";
```

在 `src/ui/right_panel/prompt/panels.rs::mention_panel_data` 中处理 `MentionTab::Files`：
- 当 `prompt.mention()` 为 `Some(panel)` 时：正常渲染条目列表，并设置 `scope`（相对模式为末段目录名，绝对模式如 `D:/project/` 时显示 `D:/project` 或末段目录名）；
- 当 `prompt.mention()` 为 `None` 且 `prompt.mention_active()` 为 `true` 时，按优先级选择空态提示行：
  1. `prompt.remote_mention_status()` 为 `Some(Connecting)` → `REMOTE_MENTION_CONNECTING`
  2. `Some(Disconnected)` → `REMOTE_MENTION_DISCONNECTED`
  3. `Some(HostUnavailable)` → `REMOTE_MENTION_HOST_UNAVAILABLE`
  4. `prompt.mention_loading()` → `LX_MENTION_LOADING` (`"scanning…"`)
  5. `prompt.remote_mention_error().is_some()` → `REMOTE_MENTION_SCAN_FAILED`
  6. 其余 → `LX_MENTION_EMPTY` (`"no matches"`)

---

## 6. 失败模式、并发竞态与安全校验清单

| 场景 | 潜在风险 | 防护机制 |
|---|---|---|
| **Windows 未安装 `pwsh` 或连 `powershell.exe` 也被禁用** | 启动 PowerShell 失败导致无法连上主机 | `probe_windows_shell` 逐级降级 `pwsh` → `powershell.exe` → `cmd.exe`；`channel.exec` 被拒时回退 `request_shell(true)`。 |
| **Windows `DefaultShell` 已被用户改成 PowerShell** | `cmd` 专属命令语法（`&&`/`||`）报错 | 探测使用独立 `where.exe pwsh` / `where.exe powershell.exe`（显式 `.exe` 规避 PowerShell `where` 别名），启动命令 `powershell.exe -NoLogo -NoExit -EncodedCommand ...` 在 `cmd` 与 `PowerShell` 中均合法。 |
| **恶意或含特殊字符的远端目录名（空格、中文、`$()`、`;`、`'`）** | 远端命令注入或路径解析错乱 | Windows 用 UTF-16LE Base64 `-EncodedCommand` + 内嵌 Base64 UTF-8 路径参数；POSIX 用严格单引号转义 + `$1` 位置参数传值。 |
| **扫 `C:/`、`/`、`C:/Users/Lenovo` 等超大目录** | 扫描卡死或 OOM | 根目录 `depth=1`、家目录 `depth=2`、普通目录 `depth=3`；跳过系统/构建/隐藏重目录与符号链接；硬上限 `2000` 条、`5s` 超时、`1 MiB` 输出上限。 |
| **用户快速连敲 `@D:/pro` 触发多次扫描** | 并发 SSH exec 通道堆积、旧结果覆盖新结果 | `RemoteMentionScanManager` 按 `PaneId` 立即 `abort()` 旧任务；`generation` 严格校验丢弃迟到回投。 |
| **远程窗格在扫描中途断网或切换工作区** | `pending` 永远卡在 `Loading…` 或污染其他工作区 | `apply_remote_mention_entries` 按 `PaneId` + `generation` 路由；断网事件立即更新 `RemoteMentionStatus::Disconnected` 并清除在途态。 |
| **本地工作区临时右键连 `Remote terminal`** | 本地 Prompt `@` 被劫持扫远端 | `resolve_remote_mention_context` 严格检查 `state.prompt_owner().remote`，本地工作区恒返回 `None`。 |
| **生产文件超 1000 行规范红线** | `mention.rs`（996 行）/ `editor.rs`（966 行）溢出 | `mention.rs` 拆目录模块 `mention/{mod.rs,remote.rs,tests.rs}`；新逻辑下沉 `remote/shell.rs`、`remote/fs.rs`、`app/update/remote_mention.rs`、`event/remote_mention.rs`。 |

---

## 7. 验证与验收标准

### 7.1 自动化单元测试与集成测试
1. **`src/remote/` 单测**：
   - `build_windows_interactive_ps_command` UTF-16LE Base64 解码断言包含 `OSC 9;9`、`OSC 7`、`global:prompt`；
   - `build_windows_list_command` 含特殊字符路径（空格 `my project`、中文 `「开始」菜单`、`$(whoami)`、`'; rm -rf /`）安全编码与单引号 skip 列表断言；
   - `build_posix_list_command` 单引号转义与 `depth`/`limit` 断言；
   - `parse_remote_scan_output` 覆盖 Windows/POSIX 输出、空目录、`ROOT\t` 解析、尾 `/` 清洗、去重与上限截断。
2. **`src/terminal/` 单测**：
   - `OSC 9;9;C:\Users\Lenovo`、`OSC 9;9;D:\project` 解析与归一化；
   - `OSC 7;file://host/Users/foo/my%20app`、`OSC 7;file:///D:/my%20project` 百分号解码与 Windows 盘符前导 `/` 剥离；
   - 切目录多次上报去重、退出备用屏不清空 `osc_cwd`、非法/超长/含控制字符载荷安全忽略。
3. **`src/app/markdown` & `src/app/prompt/mention` 单测**：
   - `@D:`、`@D:/`、`@D:/project/src` 触发与 `@D:/project/ ` 整块退格删除；`@user: hi` 与 `@a:b` 仍不触发；
   - Remote 相对模式 / 绝对跨盘模式切换、深度边界目录 `Ctrl+Enter` 钻入触发按需补扫并合并缓存；
   - `remote_cwd` 变化作废相对缓存、断连/连接中/失效主机不产出扫描请求且暴露正确状态；
   - `prompt_owner` 隔离（含 Pin 钉住在 Remote vs 本地工作区临时连 Remote terminal）。
4. **`src/ui/main_content/panes.rs` & `src/ui/right_panel/prompt/panels.rs` 渲染单测**：
   - 远程窗格有 `remote_cwd` 时顶边框展示 `SSH win-box` + 实时路径且隐藏 `conhost.exe`，窄屏走中间省略；无 `remote_cwd` 时回退 OSC 0；
   - Remote `@` 面板在连接中、断开、配置失效、扫描失败、有远端候选与跨盘 scope 下均正确渲染英文文案。

### 7.2 真实 Windows 主机端到端实测验证（`win-box` / `192.168.210.61`）
- 编写/执行针对 `connect_ssh` + `scan_remote_dir` 的验证（或 `#[ignore]` 实机验证用例 + 手工运行 `cargo run` 指导），验证：
  1. 连接 `win-box` 自动进入 PowerShell 并上报初始 `remote_cwd = C:/Users/Lenovo`；
  2. 执行 `cd D:\project` 立刻切换成功且 `remote_cwd` 实时更新为 `D:/project`；
  3. 复用同一 SSH 连接调用 `scan_remote_dir` 列举 `D:/project` 与跨盘 `C:/Users/Lenovo`，正确返回目录与文件；
  4. `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 及受影响模块 `cargo test` 全绿。
