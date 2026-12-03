# Remote 终端 `cd` 路径切换修复与 Prompt `@` 远程目录选择任务清单

> **状态：已完成（T1–T7 实现 + T8 Review 修复全部落地）**  
> **关联文档**：[design.md](design.md) · [review.md](review.md)  
> **执行约束**：严守单文件生产代码 ≤ 1000 行、测试文件 ≤ 1500 行、生产代码禁 `unwrap()`/`expect()`、TUI 可见文案全英文、无 DB Schema 变更。

---

## 任务总览与状态

- [x] **T1**：终端仿真层 `OSC 7` / `OSC 9;9` 解析与 `PaneRemoteState.remote_cwd`（`81fd3462`）
- [x] **T2**：Remote SSH Windows PowerShell 引导、Handle 复用与远端目录扫描（`ee8402b9`）
- [x] **T3**：Markdown 盘符查询兼容与 Prompt `MentionState` 拆分（`mod.rs` / `remote.rs` / `types.rs` / `tests.rs`）+ 远端状态机（`0468f914`、`0851ec50`）
- [x] **T4**：App Update 层接线（`remote_mention.rs`、`editor.rs`、`pane/runtime.rs`、`focus.rs`、`workspace.rs`）（`b07af20c`）
- [x] **T5**：UI 渲染层（主区域远程窗格顶边框 `remote_cwd` + 右栏 `@` 远端状态行与英文文案）（`2054eb00`）
- [x] **T6**：事件循环层接线（`RemoteMentionScanManager` 异步调度、任务取消与 SSH 生命周期同步）（`62eaa601`）
- [x] **T7**：`exec_capture` `ChannelMsg::Close` 修复、`tests/remote_windows_live.rs` 实机 Windows 端到端验证与质量门禁（`f58cdbae`）
- [x] **T8**：按 [review.md](review.md) 修复 P1-1..P1-4、P2-1..P2-6 与 P3-1..P3-7（含 `prompt.rs` ≤ 1000 行回落、主机匹配校验、未知 `base_cwd` 根回落、`truncated` 透传、按作用域 TTL、`CloseChannelOnDrop`、`EnumerateFileSystemInfos` 异常防护、`FileSystem` provider 守卫与 `prompt` 保留、任务 `finish`/`reconcile` 生命周期闭环与文档入库）

---

## T1–T7 交付要点摘要

1. **Terminal & State（`src/terminal/mod.rs`、`src/app/state/pane.rs`）**：解析 `OSC 9;9` / `OSC 7`（含 `%XX` UTF-8 解码、Windows `/C:/` 前导斜杠剥离与 UNC 双斜杠归一），备用屏退出保留 `osc_cwd`，落地 `PaneRemoteState.remote_cwd`。
2. **Remote SSH & FS（`src/remote/{shell.rs,fs.rs,client.rs,mod.rs}`）**：`os == Windows` 自动探测 `where.exe pwsh` → `where.exe powershell.exe` → 回退 `cmd.exe`，通过 `-NoLogo -NoExit -EncodedCommand` 保留原 `prompt` 并在 `FileSystem` provider 下注入 `OSC 9;9` + `OSC 7`；复用 `Arc<RemoteExecHandle>` 多路复用 `exec` 通道执行分层深度 BFS 扫描（`CloseChannelOnDrop` 防泄漏、`ChannelMsg::Close` 收口、`5s` / `1 MiB` / `2000` 条硬上限）。
3. **Markdown & Prompt Mention（`src/app/markdown.rs`、`src/app/prompt/mention/{mod.rs,remote.rs,types.rs,tests.rs}`、`src/app/prompt.rs`）**：放行 `[A-Za-z]:` 盘符触发与整块退格删除；多作用域相对/绝对隔离缓存、独立 TTL、截断深度 `0` 保持可钻入、`@D:` 中间态静默等待、快速切换作用域立即替换在途任务。
4. **App Update & Event（`src/app/update/{remote_mention.rs,editor.rs,pane/runtime.rs,workspace.rs}`、`src/event/{remote_mention.rs,app_event.rs,commands.rs,dispatch.rs,remote.rs,inventory.rs,config_reload/mod.rs,mod.rs}`）**：`feed_pane` 实时同步 `remote_cwd`；严格校验 `prompt_owner().remote` 与窗格 `host_id`；`RemoteMentionScanManager` 支持 `spawn_or_replace` / `cancel` / `finish` / `reconcile` / `abort_all`。
5. **UI & Live Verification（`src/ui/{main_content/panes.rs,right_panel/prompt/panels.rs,text/remote.rs}`、`tests/remote_windows_live.rs`）**：远程窗格连接态顶边框展示中间省略的 `remote_cwd`；`@` 面板 `Files` Tab 展示全英文状态占位行；实机验证 `win-box`（`192.168.210.61`）PowerShell 跨盘 `cd D:\project` 与同连接 `exec` 扫描全绿。
