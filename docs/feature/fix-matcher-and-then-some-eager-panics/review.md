# Feature Code Review：`fix-matcher-and-then-some-eager-panics`

> 审查基线：`dev...HEAD`（merge-base `0f857bb1`..`375ba3e8`；已修复于 `b40b57dd` / `320ada50` / `c882e86b`，合并入 `dev` 提交 `8dadad05`）
> 审查日期：2026-11-30
> 审查范围：
> 1. 本分支已实施的 5 处 `.then_some` 急求值修复（`src/agent_session/matcher.rs`、`src/app/prompt/template.rs`、`src/app/prompt/geometry.rs`、`src/ui/right_panel/prompt/geometry.rs`、`src/ui/main_content/lx/history/sticky.rs`）及对应 5 组新增回归测试；
> 2. 与本次线上故障链路紧邻的关键机制（`src/tui/mod.rs` panic 钩子、`src/event/agent_session.rs` 后台会话同步单飞行状态）；
> 3. 全库 `src/` 剩余 314 处 `.then_some(`、15 处含表达式 `.unwrap_or(`、142 处 `.ok_or(`、3 处 `.map_or(` 及 `src/app/prompt/template.rs` 全部 8 处字节切片的复扫；
> 4. `docs/feature/fix-matcher-and-then-some-eager-panics/{design.md,task.md}` 与实际实现的一致性。

---

## 审查结论概览

| 优先级 | 数量 | 状态 | 说明 |
| --- | --- | --- | --- |
| **P0** | 0 | — | 本分支未引入新的崩溃、越界或数据损坏；全库剩余 `.then_some` / `.unwrap_or` / `.ok_or` / `.map_or` 复扫零残留崩溃点 |
| **P1** | 2 | **已修复** | P1-1（`b40b57dd`）：`src/tui/mod.rs` 引入线程归属与 `Alternate`/`Inline` 模式分类，后台线程 panic 仅写日志不破坏主线程终端；P1-2（`320ada50`）：`src/event/agent_session.rs` 新增 `SyncCompletionGuard` 兜底复位 `inflight_sync` |
| **P2** | 2 | **已修复** | P2-1：修正 `sticky` 测试注释如实说明未分区冒烟校验；P2-2：更新 `design.md` 区分公开入口必崩与上游 `x >= 1` 隐式不变量解耦 |
| **P3** | 4 | **已修复** | P3-1：`geometry.rs` 复用 `body_text_rect` 并统一饱和算术；P3-2：`todo_open` 统一更名为 `todo_collapsed`；P3-3：同步修正 `design.md` 路径与行号；P3-4：`supple_body_at_start` 补充 `from == to` 临界断言 |

---

## P0（阻断性缺陷）

无。

---

## P1（高优先级：直接放大故障影响的相邻缺陷）

### P1-1：进程级 `install_panic_hook` 在后台线程 panic 时无条件恢复终端并写 stderr，直接撕毁仍在运行的主 TUI 线程界面

- **关键位置**：`src/tui/mod.rs:40-74, 94-115, 160-189`
- **错误原因**：
  1. `std::panic::set_hook` 是进程级全局钩子。当 `tokio::task::spawn_blocking` 或任意后台 worker 线程发生 panic 时，Tokio 会捕获 unwind 而不退出主线程；
  2. 但当前钩子不区分线程归属，直接从后台线程调用 `restore_raw()`（关闭鼠标/焦点上报、与主事件循环并发 `drain_pending_input()` 争抢 stdin、发送 `LeaveAlternateScreen`、调用 `disable_raw_mode()`）并执行 `default_hook(panic_info)` 向主屏幕 stderr 打印文本；
  3. 存活的主 TUI 线程浑然不知，继续通过 ratatui 向主屏幕做差分重绘，导致“退出备用屏 + shell 提示符露出 + panic 文本叠加 + 局部 UI 残留花屏 + 键鼠失效”（即本次两张现场截图的放大器根因）；
  4. 附带缺陷：当处于启动信任页行内会话（`Tui::init_inline()`，`alternate = false`）时，若主线程 panic，`restore_raw()` 仍硬编码走 `restore_terminal` 发送 `LeaveAlternateScreen` 而非 `restore_inline`。
- **复现条件**：TUI 运行期间，任意后台线程（`tokio-rt-worker` / PTY / HTTP / SQLite / 第三方依赖）发生一次可捕获的 panic。
- **修复方案**：
  - 在 `src/tui/mod.rs` 引入进程内活跃 TUI 会话登记（`ACTIVE_TUI: Mutex<Option<ActiveTuiSession>>`，记录 `owner: ThreadId` 与 `mode: ActiveTuiMode::{Alternate, Inline}`）：
    - `Tui::init()` 登记 `Alternate`，`Tui::init_inline()` 登记 `Inline`，`Tui::restore()` 正常恢复时清空登记；
  - 抽取纯分类函数 `classify_panic(active, panicking_thread) -> PanicDisposition`：
    - `RestoreAndDefault(mode)`：当前线程即 TUI 主线程 → 先落盘 `ERROR lx::panic`，清空活跃登记，按 `mode` 严格沿既有不可交换顺序恢复终端（`Alternate` 走 `restore_raw()`，`Inline` 走 `restore_inline_raw()`），再调 `default_hook(panic_info)`；
    - `LogOnlyBackground`：主 TUI 仍存活于另一线程 → 仅记录 `ERROR lx::panic`（含线程名、位置、原因），**严禁**动 stdout/stdin/raw mode/stderr；
    - `DefaultOnly`：当前无活跃 TUI（无头 CLI 或已退出恢复）→ 记录日志后交回 `default_hook(panic_info)`；
  - 在 `src/tui/tests.rs` 保留既有退出顺序回归测试，并新增 `classify_panic` 线程归属与 `Alternate`/`Inline`/`None` 分派单测。

### P1-2：`maybe_schedule_sync` 派发的 `spawn_blocking` 一旦 panic，`AgentSessionTracker::inflight_sync` 永久卡在 `true`

- **关键位置**：`src/event/agent_session.rs:90-98, 168-170, 250-298`
- **错误原因**：
  1. `maybe_schedule_sync` 在派发 `tokio::task::spawn_blocking` 前设置 `tracker.inflight_sync = true`，且直接丢弃 `JoinHandle`；
  2. `inflight_sync` 的唯一复位点位于事件循环的 `record_sync_tracker`（依赖后台任务末尾的 `sink.send(AppEvent::AgentSessionSynced { ... })`）；
  3. 只要后台任务内任意一步（如本地数据库读取、进程探测、匹配器）发生 panic/unwind，完成事件永远不会发出，`inflight_sync` 永久保持 `true`；
  4. 此后 `next_deadline()` 与 `maybe_schedule_sync()` 永久短路，进程生命周期内所有工作区的自动会话绑定与切会话跟随静默瘫痪。
- **复现条件**：`maybe_schedule_sync` 后台闭包内发生任意 unwind。
- **修复方案**：
  - 在 `src/event/agent_session.rs` 中新增 `SyncCompletionGuard`（`Drop` 守卫）：
    - 创建时保存 `sink`、`generation` 与初始 `initial_last_seen` 快照；
    - 正常完成时调用 `guard.finish(all_updates, last_seen)` 清除兜底槽并发送正常 `AppEvent::AgentSessionSynced`；
    - 异常 unwind 触发 `Drop` 时，记录 `ERROR lx::agent_session` 日志并回发 `AppEvent::AgentSessionSynced { generation, updates: Vec::new(), last_seen_ts: initial_last_seen }`，立即复位 `inflight_sync = false` 且不污染基线；
  - 按项目测试规范在 `src/event/agent_session/tests.rs` 新增 unwind 复位与正常完成不重复投递两个单测。

---

## P2（中优先级：本分支测试覆盖与设计文档表述缺陷）

### P2-1：`sticky::message_at` 新增单测的注释与实际执行路径不符（未命中 `checked_sub -> None` 分支）

- **关键位置**：`src/ui/main_content/lx/history/tests/sticky.rs:374-396`、`docs/feature/fix-matcher-and-then-some-eager-panics/design.md:142`
- **错误原因**：
  1. 单测 `message_at_guards_against_empty_and_unsorted_rows_without_underflow` 的注释声称：`unsorted = [(0, 2), (10, 20), (0, 1)]`、`scroll = 5` 会命中 `start > scroll` 从而验证不发生下溢；
  2. 实际执行时 `partition_point(|r| r.start <= 5)` 返回 `1`，`index = 0`，命中 `unsorted[0] = (0, 2)`，在 `if scroll < range.end`（`5 < 2`）即返回 `None`，从未进入 `checked_sub`；
  3. 更深层原因：Rust stdlib 当前 `partition_point` 实现的二分不变量保证了只要返回值 `> 0`，`rows[index].start <= scroll` 即便在未排序切片上也恒成立；`checked_sub` 的真正价值是防御 stdlib 文档对“未分区切片返回值未指定”的契约放宽，而非可在当前实现下构造出 `start > scroll` 下溢用例。
- **修复方案**：修正 `src/ui/main_content/lx/history/tests/sticky.rs` 的测试注释与 `design.md` / `task.md` 描述，如实说明该用例为“空切片 + 未分区防御性冒烟测试”，避免误导后续维护者。

### P2-2：`design.md` 两处 P1 触发条件判定失实（忽略 `pane_inner_rect` 隐式 `x >= 1` 不变量）

- **关键位置**：`docs/feature/fix-matcher-and-then-some-eager-panics/design.md:136-141`（关联 `src/tiling.rs:716-723`）
- **错误原因**：
  1. `pane_inner_rect(panel)` 恒返回 `x = rect.x.saturating_add(1) >= 1`，因此公开入口 `prompt_body_split(Rect::default(), ...)` 与 `prompt_scrollbar_rect(Rect::default())` 下 `right() >= 1`，`right() - 1` 不会经由公开 API 触发下溢；
  2. 公开入口真正必崩的下溢点是 `prompt_tree_scrollbar_rect` 的 `inner.height - PROMPT_TREE_HEADER_HEIGHT`（`Rect::new(0, 0, 20, 3)` / `20x5` / `0x0` 均直接下溢）；
  3. `app/prompt/geometry.rs` 4 处与 `ui/right_panel/prompt/geometry.rs:144` 的 `right() - 1` 修复实际价值在于**解除对上游 `pane_inner_rect` `+1` 隐式不变量的脆弱依赖**（以及保护直接调用内部 helper `suppressed_split` / `split_main_and_recent`）。
- **修复方案**：更新 `design.md` 第 4.2 节分级表，清晰区分“公开入口直接必崩”与“依赖上游隐式不变量/内部 helper 直调下溢”。

---

## P3（低优先级：相邻算术加固、命名与文档细节）

### P3-1：`geometry.rs` 相邻未饱和算术与重复文本区裁剪逻辑

- **关键位置**：
  - `src/app/prompt/geometry.rs:350`：`let divider_y = body.y + body.height - drawer_height;`
  - `src/app/prompt/geometry.rs:359-366`：`recent_text` 重复手写 `content.width - 1`，未复用同文件 `body_text_rect(content)`（若 `body.x == u16::MAX` 会将 `content.width` 钳为 0 导致下溢）
  - `src/app/prompt/geometry.rs:415`：`y: inner.y + PROMPT_HEADER_HEIGHT`
  - `src/ui/right_panel/prompt/geometry.rs:215-223, 231, 267-271`：同函数前后半段混用普通 `+` 与 `saturating_add`
- **修复方案**：`recent_text` 统一改调 `body_text_rect(content)`，`divider_y` 改为 `body.bottom().saturating_sub(drawer_height)`，其余坐标累加统一改用 `saturating_add`。

### P3-2：`prompt_body_split_with_todo` 测试循环变量与文档命名语义倒置

- **关键位置**：`src/app/prompt/geometry/tests.rs:312-313`、`design.md:363`、`task.md:27`
- **错误原因**：第 5 个参数定义是 `todo_collapsed: bool`，测试与文档写作 `todo_open`，易误导阅读。
- **修复方案**：统一改为 `todo_collapsed`。

### P3-3：`design.md` 文件路径与行号小偏差

- **关键位置**：`docs/feature/fix-matcher-and-then-some-eager-panics/design.md:94, 371`
- **修复方案**：`install_panic_hook` 修正为 `L160–L180`；历史测试路径修正为 `src/ui/main_content/lx/history/tests/sticky.rs`。

### P3-4：`supple_body_at_start` 单测缺少 `from == to` 临界用例

- **关键位置**：`src/app/prompt/block/tests.rs:1024-1043`
- **修复方案**：补充 `"+++ supplement --start\n\n+++ supplement --end"` → `Some("")` 断言，完整锁死 `from > to` / `from == to` / `from < to` 三段边界。
