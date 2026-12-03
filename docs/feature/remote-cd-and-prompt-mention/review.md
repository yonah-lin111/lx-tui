# Remote 终端 `cd` 修复与 Prompt `@` 远程目录选择 — 代码审查报告

> **审查分支**：`feat/remote-cd-and-prompt-mention`（基线 `dev`，审查起点 commit `f58cdbae`）  
> **审查方式**：3 路并行只读 `explore` subagent 分层深度审查（Terminal/Remote SSH & FS、App/Mention/Update、Event/UI/Feature Docs）  
> **总体结论**：无 P0（无 panic/崩溃、无命令注入、无生产代码 `unwrap()`/`expect()`）；发现 **4 项 P1**、**6 项 P2**、**8 项 P3**（其中 P1–P2 全部与 P3-1..P3-7 纳入本轮立即修复，P3-8 为跨模块架构演进项留作后续跟踪）。

---

## P0（阻塞级 / 安全 / 崩溃 / 数据损坏）

- 无。
  - 已确认 Windows 扫描路径经 Base64 + `-EncodedCommand` 传递、POSIX 路径经单引号转义 + `$1` 位置参数传递，无命令注入；
  - 已确认生产代码零新增 `unwrap()`/`expect()`，无 DB schema 变更，UI 新增文案全英文且渲染严格只读。

---

## P1（严重功能缺陷 / 规范红线 / 交付缺失）

### P1-1：未知 `base_cwd` 时发起非空相对 scope 扫描，会将 `$HOME` 内容错误挂载到子路径下，且后续抑制根补扫
- **位置**：`src/app/prompt/mention/remote.rs`（`take_remote_scan_request`、`needs_remote_relative_rescan`、`apply_remote_entries`）、`src/remote/fs.rs`（`scan_remote_dir`）
- **关键点**：`join_remote_dir(None, "src/")` 返回 `None`，导致请求携带 `base_dir: None, mount_prefix: "src/"`。
- **错误原因**：
  1. `scan_remote_dir` 将 `base_dir == None` 解析为远端 `$HOME`，`parse_remote_scan_output` 又把 `$HOME` 条目加上 `mount_prefix`（如 `src/Desktop`），生成伪造的远端路径；
  2. 首次扫描若为子目录，`apply_remote_entries` 刷新了 `cached_at` 且 `cache_dirty = false`，但 `needs_remote_relative_rescan` 未校验 `scanned_scopes.contains_key("")`，导致用户删回 `@` 时不会补扫根目录。
- **修复方案**：
  - `take_remote_scan_request` 在 `base_cwd.is_none()` 且相对 `scope` 非空时先发根扫描（`mount_prefix = ""`）；
  - `scan_remote_dir` 入口防御性拒绝 `base_dir.is_none() && !mount_prefix.is_empty()`；
  - `needs_remote_relative_rescan` 增加 `!self.remote.scanned_scopes.contains_key("")` 判定。

### P1-2：Remote 工作区 `@` 未校验窗格 `host_id == workspace.remote.host_id`，跨主机连接后串主机与错 OS 扫描
- **位置**：`src/app/update/remote_mention.rs`（`resolve_remote_mention_pane`、`resolve_remote_mention_context`）、`src/event/remote_mention.rs`（`spawn_remote_mention_scan`）、`src/event/commands.rs`（丢弃 `host_id: _`）
- **关键点**：Remote 工作区窗格仍可通过右键 `Remote terminal` 连接到另一台主机 B。
- **错误原因**：`resolve_remote_mention_pane` 仅检查 `pane.is_remote_connected()`，未比对 `pane.remote.host_id == workspace.remote.host_id`；扫描上下文使用工作区主机 A 的 `host_id`/`os`，却复用连在主机 B 上的 SSH 会话，导致跨主机污染或在 Linux 主机上发送 PowerShell 命令。
- **修复方案**：
  - `resolve_remote_mention_pane` 严格按 `pane.remote.host_id == workspace.remote.host_id` 过滤已连接窗格；
  - `commands.rs` 透传 `host_id` 到 `spawn_remote_mention_scan` 并在取会话前二次校验。

### P1-3：`src/app/prompt.rs` 超过 1000 行生产代码红线（当前 1021 行）
- **位置**：`src/app/prompt.rs:826-879`
- **关键点**：本分支新增远端 mention 透传方法使文件从 982 行膨胀到 1021 行。
- **错误原因**：违反 `AGENTS.md` 与 `design.md` 的单生产文件 ≤ 1000 行规范。
- **修复方案**：将 `Prompt` 的远端 mention 透传方法迁入 `src/app/prompt/mention/remote.rs`（作为 `impl Prompt` 块），使 `src/app/prompt.rs` 回落至 ≤ 970 行。

### P1-4：Feature 文档（`design.md`、`task.md`）滞留在主工作区未入库，且与实际实现存在漂移
- **位置**：主仓库 `/Users/yonah/projects/agent/lx-tui/docs/feature/remote-cd-and-prompt-mention/{design.md,task.md}`（未跟踪）；当前 worktree 缺失该目录。
- **错误原因**：设计文档在创建 worktree 前生成，未合入分支，且状态/文件表/数据结构（如 `types.rs`、`ChannelMsg::Close`、`tests/remote_windows_live.rs`、任务完成态）未回写。
- **修复方案**：在当前分支补齐并同步更新 `docs/feature/remote-cd-and-prompt-mention/{design.md,task.md,review.md}` 并提交入库。

---

## P2（中危功能缺陷 / 资源泄漏 / 缓存失真）

### P2-1：Windows 扫描脚本 `EnumerateFileSystemInfos()` 惰性枚举位于 `try/catch` 之外，遇不可读目录会中止脚本并静默返回半截结果
- **位置**：`src/remote/fs.rs`（`build_windows_list_command`、`scan_remote_dir`）
- **错误原因**：`try { $items = ...EnumerateFileSystemInfos() }` 仅捕获构造异常，真正触发 `UnauthorizedAccessException` 的 `MoveNext` 发生在 `foreach ($it in $items)` 内（`try` 外），导致脚本中止；而 `scan_remote_dir` 在非零退出但 stdout 非空时仍视为成功。
- **修复方案**：将 `foreach ($it in $items)` 完整包裹进 `try { ... } catch { continue }`，并为单项访问加异常容错。

### P2-2：`exec_capture` 超时或任务被 `abort()` 时不会发送 `CHANNEL_CLOSE`，远端进程与 SSH session channel 滞留
- **位置**：`src/remote/fs.rs`（`exec_capture`）
- **错误原因**：`russh::Channel` 未实现 `Drop` 关闭语义；`tokio::time::timeout` 超时或 `JoinHandle::abort()` 中断时，函数末尾的 `channel.close().await` 永不执行，反复超时可能耗尽服务端 `MaxSessions`（Windows OpenSSH 默认 10）。
- **修复方案**：在 `exec_capture` 中 `split()` 通道并引入轻量 `Drop` 守卫，退出或被取消时若未显式关闭则通过 `tokio::spawn` 异步发送 `write_half.close()`。

### P2-3：PowerShell 非 FileSystem provider（`HKLM:\`、`Env:`）会伪造 POSIX 绝对路径污染 `remote_cwd`，且覆盖用户原有 `prompt`
- **位置**：`src/remote/shell.rs`（`build_windows_interactive_ps_command`）、`src/terminal/mod.rs`（`parse_osc7_uri`）
- **错误原因**：`global:prompt` 未检查 `(Get-Location).Provider.Name -eq 'FileSystem'`，切换到注册表/环境变量驱动器时发出 `file:///HKEY_LOCAL_MACHINE/...`，被 `parse_osc7_uri` 误判为 POSIX 路径；同时直接覆盖 `global:prompt` 会顶掉用户的 Starship/oh-my-posh 提示符。
- **修复方案**：仅在 `Provider.Name -eq 'FileSystem'` 时输出 OSC 9;9 / OSC 7；预先保存旧 `$function:prompt` 并在新 prompt 末尾调用，保留原有提示符样式。

### P2-4：在途远端 `@` 扫描未在断连/关窗/工作区关闭时取消，且已完成 `JoinHandle` 永不清理
- **位置**：`src/event/remote_mention.rs`、`src/event/cleanup.rs`、`src/event/remote.rs`、`src/event/dispatch.rs`、`src/app/update/workspace.rs`
- **错误原因**：
  1. `RemoteMentionScanManager` 仅在替换或退出时移除条目，已完成句柄滞留 map；
  2. `spawn_remote_mention_scan` 无存活会话早退前未 `cancel(prompt)`；
  3. 断连、`ReleasePanes`、关闭 pane/tab 时未取消在途扫描或同步 `sync_mention_root`。
- **修复方案**：
  - `RemoteMentionScanManager` 新增 `finish(prompt, generation)` 在 `RemoteMentionScanned` 到达时回收句柄；
  - 早退、断连、`ReleasePanes` 主动调用 `cancel`；
  - `close_pane` / `close_tab` 在关闭后同步调用 `sync_mention_root(state)`。

### P2-5：`RemoteScanResult.truncated` 在事件层被丢弃，截断目录被误记为已完整覆盖导致无法 `Ctrl+Enter` 补扫
- **位置**：`src/event/remote_mention.rs`、`src/event/app_event.rs`、`src/app/update/remote_mention.rs`、`src/app/prompt/mention/remote.rs`
- **错误原因**：事件未透传 `truncated`，`apply_remote_entries` 仍按 `inflight_depth` 写入 `scanned_scopes`，使被 2000 条/1 MiB 截断的深度边界目录被判定为“已扫描”，`Ctrl+Enter` 无反应。
- **修复方案**：将 `truncated: bool` 透传至 `AppEvent::RemoteMentionScanned` 与 `apply_remote_entries`；截断时覆盖深度记为 `0`（不标为完整覆盖），保证后续仍可按需钻入补扫。

### P2-6：相对与绝对缓存共用单一 `cached_at` / `abs_cached_at`，跨作用域扫描会无限期延缓根或其他盘的 TTL 刷新
- **位置**：`src/app/prompt/mention/remote.rs`
- **错误原因**：任意子目录扫描成功都会覆盖 `cached_at`，任意盘符扫描成功都会覆盖 `abs_cached_at`。
- **修复方案**：改为按作用域记录 `scope_cached_at: HashMap<String, Instant>` 与 `abs_scope_cached_at: HashMap<String, Instant>`，TTL 检查仅对照目标作用域自身时间戳。

---

## P3（边界健壮性 / 交互细节 / 架构留存项）

### P3-1：SSH 连接早退、TOFU 冲突与 `remote.json` 热更新漏掉 `sync_mention_root`
- **位置**：`src/event/remote.rs`、`src/event/inventory.rs`、`src/event/config_reload/mod.rs`、`src/app/prompt/mention/remote.rs`
- **错误原因**：配置缺失、地址非法、TOFU 冲突及 `RemoteChanged` 重载后未同步 prompt 远端上下文；`os` 变更未失效旧缓存。
- **修复方案**：上述分支统一补调 `sync_mention_root(state)`；`set_remote_context` 在 `os` 变化时清缓存并递增 generation。

### P3-2：`@D:` 未完成盘符中间态触发多余根扫描；非 `Files` Tab 仍发远端 SSH 扫描
- **位置**：`src/app/prompt/mention/mod.rs`、`src/app/prompt/mention/remote.rs`
- **错误原因**：`parse_remote_absolute_scope("D:")` 返回 `None` 落入相对根扫描；`take_scan_request` 未判断 `self.tab == MentionTab::Files`。
- **修复方案**：远端模式下仅 `MentionTab::Files` 产出扫描请求，且识别 `^[A-Za-z]:$` 中间态直接返回 `None` 等待 `/` 输入。

### P3-3：`last_error` 全局禁用所有作用域的 TTL 自动重扫
- **位置**：`src/app/prompt/mention/remote.rs`
- **错误原因**：`remote_next_rescan_deadline` 只要 `last_error.is_some()` 即返回 `None`，跨盘访问一个不存在的路径后会影响正常相对目录的 TTL 刷新。
- **修复方案**：仅当当前 query 所在作用域与 `last_error_scope` 匹配时才抑制 TTL，且成功时仅清理同作用域错误。

### P3-4：快速切换 `@` 作用域时未中止旧在途扫描，而是串行等待最多 5 秒
- **位置**：`src/app/prompt/mention/mod.rs`、`src/app/prompt/mention/remote.rs`
- **错误原因**：`take_scan_request` 在 `self.pending` 时直接返回 `None`，导致目标 scope 变化时无法触发 `spawn_or_replace` 取消旧任务。
- **修复方案**：远端模式下记录 `inflight_scope`，当 `pending` 为真但当前 query 的目标 scope 已变化时，递增 `generation` 并立即产出新请求以中止旧任务。

### P3-5：Windows 大小写敏感导致绝对缓存重复项与家目录误判；UNC 前导斜杠与 `clear_osc_cwd` 死代码
- **位置**：`src/app/prompt/mention/remote.rs`、`src/remote/fs.rs`、`src/terminal/mod.rs`
- **错误原因**：Windows 路径去重与 `is_likely_home_dir` 大小写敏感；UNC `file://///server/share` 未折叠多余斜杠；`Terminal::clear_osc_cwd` 无生产调用方。
- **修复方案**：Windows 下 `is_likely_home_dir` 与 `merge_remote_entries` 去重大小写不敏感；`normalize_remote_cwd` 折叠 UNC 多余前导斜杠（最多保留 2 个）；移除未使用的 `clear_osc_cwd`。

### P3-6：POSIX 根 `@/` 过滤时标题缺少 `/` 面包屑
- **位置**：`src/app/markdown.rs`、`src/ui/right_panel/prompt/panels.rs`
- **错误原因**：`scope_name` 对 `@/etc` 返回 `None`，仅对精确 `"/"` 特判，与 `@D:/Us` 显示 `D:` 不对称。
- **修复方案**：`scope_name` 对 scope `"/"` 返回 `Some("/")`。

### P3-7：`probe_windows_shell` 2s 探测超时偏紧与建连 `early_output` 无字节上限
- **位置**：`src/remote/shell.rs`、`src/remote/client.rs`
- **错误原因**：冷启动较慢的 Windows PowerShell 主机 2s 易误降级到 `cmd.exe`；`early_output` 缺少容量上限。
- **修复方案**：探测超时提升至 `4s`；`early_output` 增设 `256 KiB` 上限保护。

### P3-8：留存架构演进项（本轮记录，不纳入快速补丁）
1. **含空格路径的 `@` token 语法**：`@` 语法与本地提及、chat 引用解析共享空白分隔规则，需独立设计转义/引用规范；
2. **Linux/macOS 自动注入 OSC 7 钩子与 `os: None` 运行期 OS 探测**：按 D1 当前保留 POSIX 原生 `request_shell` 行为，后续可扩展 opt-in shell integration；
3. **`WindowsShellKind::Cmd` 降级扫描器**：无 PowerShell 环境下用 `cmd /c dir` 兜底；
4. **`tests/remote_windows_live.rs` 路径参数化**：支持通过环境变量覆盖 `D:/project` 等主机路径。

---

## 修复落地与验证记录

- **已修复项**：`P1-1`、`P1-2`、`P1-3`、`P1-4`、`P2-1`、`P2-2`、`P2-3`、`P2-4`、`P2-5`、`P2-6`、`P3-1`、`P3-2`、`P3-3`、`P3-4`、`P3-5`、`P3-6`、`P3-7` 全部完成修复并补齐单测。
- **留存项**：`P3-8`（跨模块架构演进项，按设计边界暂不纳入本分支）。
- **门禁与实机验证**：
  - 全量涉改生产文件 ≤ 984 行（`src/app/prompt.rs` = 984 行），生产代码零新增 `unwrap()`/`expect()`；
  - `cargo fmt --check` 通过；`cargo clippy --all-targets -- -D warnings` 0 错误；
  - 受影响模块单测全绿：`terminal::`（37）、`remote::`（59）、`app::markdown::`（154）、`app::prompt::`（306）、`app::update::`（1536）、`app::state::`（434）、`ui::main_content::panes`（14）、`ui::right_panel::prompt`（170）、`ui::text`（65）、`event::remote`（17）、`tests/prompt_editor.rs`（13）；
  - Windows 实机端到端测试（`cargo test --test remote_windows_live -- --ignored --nocapture`）在 `win-box`（`192.168.210.61`）通过（2.58s）。
