# 多 Agent 并发下 `matcher.rs` 越界 Panic 根因分析与全库 `.then_some` 急求值风险治理设计

> 目录：`docs/feature/fix-matcher-and-then-some-eager-panics/`
> 关联任务清单：`docs/feature/fix-matcher-and-then-some-eager-panics/task.md`
> 审查报告：`docs/feature/fix-matcher-and-then-some-eager-panics/review.md`
> 验证报告：`docs/feature/fix-matcher-and-then-some-eager-panics/verification.md`
> 状态：**已合并入 `dev`（提交 `8dadad05`），Phase 1–5 全部完成，worktree 与特性分支已清理**

---

## 1. 背景与现场取证

### 1.1 问题现象

用户在同一工作区同时启动多个 `opencode` 窗格执行长任务，以及在 `lx` 窗格向当前会话发送内容时，TUI 界面突然错乱：

- 终端退出备用屏并露出外层 shell 启动记录（`yonah@Mac-mini-40 lx-tui % lx`）；
- 左上角直接输出红色/白色 stderr panic 文本，并与持续刷新的窗格差分绘制重叠；
- 主程序并未退出，但原始模式与鼠标/焦点上报已被关闭，界面不可用。

### 1.2 日志实锤与提交溯源

本机日志 `~/.lx-t-dev/logs/lx-tui.log.2026-11-30` 完整记录了两次复现（分别对应两张现场截图）：

```text
1627: role=tui pid=3574  2026-11-30T09:00:12.620564Z ERROR lx::panic: panic; restoring terminal panic=panicked at src/agent_session/matcher.rs:341:51:
1628: index out of bounds: the len is 0 but the index is 0 location="src/agent_session/matcher.rs:341:51"

1640: role=tui pid=59241 2026-11-30T09:18:48.987422Z ERROR lx::panic: panic; restoring terminal panic=panicked at src/agent_session/matcher.rs:341:51:
1641: index out of bounds: the len is 0 but the index is 0 location="src/agent_session/matcher.rs:341:51"
```

**排除“合并资源释放分支导致”的结论：**

- 经 `git log -L 335,345:src/agent_session/matcher.rs` 与 `git show --stat bd7296e7` 核查：
  - `src/agent_session/matcher.rs:341` 的问题代码最早引入于 `4fa777db`（`feat(agent_session): add read-only session discovery, resume command builder, and session switch matcher`），并在 `97fb042b` 中调整为当前写法；
  - 近期合并的 `bd7296e7`（`feat/agent-worktree-binding-cleanup-and-lx-usage`）**未修改** `src/agent_session/matcher.rs`，仅在 `src/agent_session/discovery.rs` 新增了目录发现辅助函数；
  - 因此这是既有潜伏缺陷，在“同工作区多路 `opencode` 并发 + 焦点切离未绑定窗格”的场景下必然触发，与资源释放合并无因果关系。

---

## 2. 完整根因与现象放大链路

### 2.1 直接根因：Rust `bool::then_some` 急求值陷阱

`src/agent_session/matcher.rs:328-343` 原代码：

```rust
    // 归属仲裁：唯一候选窗格 > 唯一 working 窗格（多路 working 并发时严格不动）> 唯一 focused 窗格。
    let target = if panes.len() == 1 && pool.len() == 1 {
        Some(pool[0])
    } else {
        let working: Vec<&PaneProbeInput> = pool.iter().copied().filter(|p| p.is_working).collect();
        if working.len() > 1 {
            // 多路同时 working 且无标题/PID 区分：存在并发歧义，保持不动且不吞掉时间戳。
            return updates;
        } else if working.len() == 1 {
            Some(working[0])
        } else {
            let focused: Vec<&PaneProbeInput> =
                pool.iter().copied().filter(|p| p.is_focused).collect();
            (focused.len() == 1).then_some(focused[0]) // <-- line 341:51 PANIC!
        }
    };
```

在 Rust 标准库中：

- `bool::then_some<T>(self, t: T) -> Option<T>` 是普通函数调用，**实参 `t` 会在函数调用前被无条件急求值（eager evaluation）**；
- `bool::then<T, F: FnOnce() -> T>(self, f: F) -> Option<T>` 才是惰性求值。

因此，第 341 行在判断 `focused.len() == 1` 之前，会先执行 `focused[0]`：当 `focused.is_empty()`（`len == 0`）时，无论 Debug 还是 Release 构建都会立即触发 `index out of bounds: the len is 0 but the index is 0`。

### 2.2 多 OpenCode 长任务下的精确触发条件

当以下条件同时满足时，100% 触发该 panic：

1. 同一 `(workspace_cwd, AgentKind::OpenCode)` 下存在 **2 个及以上** 窗格（`panes.len() > 1`，例如 3 个 `opencode` 窗格）；
2. 存在至少 1 个未被 Level 1（PID/argv）与 Level 2（OSC 标题）解析、且 `manual == false` 的窗格（进入 Level 3，`unresolved` 非空）；
3. `discover_sessions` 发现某会话活跃时间戳严格大于基线（`max_ts > prev_ts`），且存在未被其他窗格占用的 `newest` 会话（长任务流式落库或切会话时频繁发生）；
4. 候选池 `pool`（优先 `unassigned`，否则 `unresolved`）中：
   - 没有任何窗格处于 `is_working == true`（`working.len() == 0`，例如任务短暂等待/刚结束，或 `pool` 被收窄为未绑定的空闲窗格）；
   - 也没有任何窗格处于 `is_focused == true`（`focused.len() == 0`，例如用户焦点在另一个已绑定的窗格、在 `lx` 窗格发消息、或在另一标签页/右侧面板）。

### 2.3 后台线程 Panic 如何演变为“TUI 花屏叠加 shell 提示符”

```text
主事件循环 src/event/agent_session.rs::maybe_schedule_sync (L250-L284)
  ├─ tracker.inflight_sync = true
  └─ tokio::task::spawn_blocking(move || { ... match_workspace_sessions(...) ... })
         │  (运行在 thread 'tokio-rt-worker')
         ▼
src/agent_session/matcher.rs:341:51
  └─ focused[0] 越界 panic（len == 0）
         │
         ▼
进程级 panic hook：src/tui/mod.rs::install_panic_hook (L160-L180)
  ├─ 1. tracing::error!(target: "lx::panic", ...) 落盘
  ├─ 2. restore_raw() -> 关闭鼠标/焦点上报 -> LeaveAlternateScreen -> disable_raw_mode()
  └─ 3. default_hook(panic_info) -> 向主屏幕 stderr 打印 "thread 'tokio-rt-worker' panicked..."
         │
         ▼
Tokio runtime 捕获 spawn_blocking 任务内的 unwind（主线程不退出）
  ├─ 副作用 A：主线程仍在运行，ratatui 按差分缓冲区持续把后续局部变化绘制到「主屏幕」上，
  │           直接叠画在 shell 提示符与 stderr panic 文本之上（形成截图所示花屏）；
  └─ 副作用 B：AppEvent::AgentSessionSynced 永不回传，tracker.inflight_sync 永久为 true。
```

---

## 3. 已确认的需求与设计边界（Grill Me 决策汇总）

| 决策项 | 已确认结论 | 说明 |
|---|---|---|
| D1：修复范围 | **修复 `matcher.rs` + 全库排查同类 `.then_some` 急求值越界/下溢风险** | 覆盖全部 323 处 `.then_some(` 调用，收敛同类隐蔽崩溃点 |
| D2：Level 3 时间戳策略 | **保持现有推进策略不变** | `working.len() == 0 && focused.len() != 1` 时 `target = None`，照常推进 `*last_seen_activity_ts = Some(max_ts)`；仅 `working.len() > 1` 提前 `return` |
| D3：修复写法与验收标准 | **用 `match` / `if` / `.then(\|\| ...)` 消除急求值 + 补边界复现单测 + 精确 lint/test 校验** | `matcher.rs:341` 使用模式匹配消除下标；所有改动点均补齐边界单测，并执行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 与对应单测 |

---

## 4. 全库 `.then_some(` 323 处系统性审计结果

### 4.1 编译器溢出策略核查

核查 `Cargo.toml`：无自定义 `[profile.release]`，因此：
- **索引/切片越界**：Debug 与 Release 构建**均直接 panic**；
- **无符号整数减法下溢**：Debug 构建（`cargo run` / `cargo test`）**直接 panic**；Release 构建回绕为极大值（如 `u16::MAX = 65535`），可能造成后续布局/绘制异常。

### 4.2 审计分级清单（全库 `src/` 共 323 处 `.then_some(`）

| 等级 | 文件与行号 | 原表达式 | 风险机制与触发条件 | 处理策略 |
|---|---|---|---|---|
| **P0（Release+Debug 必崩）** | `src/agent_session/matcher.rs:341` | `(focused.len() == 1).then_some(focused[0])` | `focused.is_empty()` 时急求值 `focused[0]` → `index out of bounds`（本次线上崩溃） | **本次修复（M1）** |
| **P0（Release+Debug 必崩）** | `src/app/prompt/template.rs:60` | `(from <= to && to <= self.text.len()).then_some(self.text[from..to].to_string())` | 当 `+++` 补充块为空闭合块（`start_end + 1 > end_start - 1`）或位于文档末行且未闭合（`from = len + 1 > to = len`）时，`from > to`，急求值 `self.text[from..to]` → `slice index starts at ... but ends at ...` panic | **本次修复（M2）** |
| **P1（公开入口 Debug 必崩 / Release 回绕）** | `src/ui/right_panel/prompt/geometry.rs:155` | `(inner.width >= 2 && inner.height > PROMPT_TREE_HEADER_HEIGHT).then_some(Rect::new(inner.right() - 1, inner.y + PROMPT_TREE_HEADER_HEIGHT, 1, inner.height - PROMPT_TREE_HEADER_HEIGHT))` | **`inner.height < 2` 时急求值 `inner.height - PROMPT_TREE_HEADER_HEIGHT` 下溢**（经公开入口 `Rect::new(0, 0, 20, 3)` / `20x5` / `0x0` 均直接触发；现有测试 `20x6` 恰好 `inner.height == 2` 擦边逃过），同时解耦 `inner.right() - 1` 隐式不变量 | **本次修复（M4）** |
| **P1（依赖上游 `x >= 1` 隐式不变量 / 内部直调下溢）** | `src/app/prompt/geometry.rs:301, 364, 378, 400` | `(body.width >= 2).then_some(Rect::new(body.right() - 1, ...))` | 公开入口经 `pane_inner_rect` 隐含 `inner.x >= 1`（`right() >= 1`），但直接调用内部 helper `suppressed_split` / `split_main_and_recent`（或未来无边框调用）传入 `x = 0, width = 0` 时 `0u16 - 1` 下溢 | **本次修复（M3）** |
| **P1（依赖上游 `x >= 1` 隐式不变量）** | `src/ui/right_panel/prompt/geometry.rs:144` | `(inner.width >= 2 && inner.height > 0).then_some(Rect::new(inner.right() - 1, ...))` | 同上，解除对 `pane_inner_rect` 恒返回 `x >= 1` 的隐式耦合 | **本次修复（M4）** |
| **P2（隐式契约防御）** | `src/ui/main_content/lx/history/sticky.rs:39` | `(scroll < range.end).then_some((index, scroll - range.start))` | 防御 `slice::partition_point` 文档中“未分区切片返回值未指定”的契约边界（当前 stdlib 二分实现保证返回值 `> 0` 时 `start <= scroll`），改用 `if` + `checked_sub` | **本次顺手加固（M5）** |
| **安全（已逐项核验）** | 其余 ~314 处 | 如 `&data.tabs[..]`、`area.height / 2`、`display - 1`（`match` 守卫 `display > at` 在前）、`&source_lines[body_start..body_end]`（前置保证 `body_start <= body_end <= len`）、纯值/布尔/`saturating_*` | 均无急求值越界或下溢可能 | 保持不动 |

### 4.3 `src/agent_session/matcher.rs` 整文件 Panic 复核

| 行号 | 表达式 | 复核结论 |
|---|---|---|
| L73 | `text[first.map(char::len_utf8).unwrap_or(0)..]` | 安全：前一行 `first.is_some_and(...)` 保证了 `first` 为 `Some(ch)` 且 `ch.len_utf8()` 必为首字符 UTF-8 边界 |
| L246 | `let matched = candidates[0];` | 安全：L229 已 `if candidates.is_empty() { continue; }` |
| L308 | `unresolved.len() == 1 && unresolved[0]...` | 安全：`&&` 短路求值 |
| L330 | `Some(pool[0])` | 安全：分支条件已校验 `pool.len() == 1` |
| L337 | `Some(working[0])` | 安全：分支条件已校验 `working.len() == 1` |
| L341 | `(focused.len() == 1).then_some(focused[0])` | **越界崩溃点（M1 修复目标）** |

---

## 5. 各模块详细修复方案与关键代码

### M1：`src/agent_session/matcher.rs`（核心线上崩溃修复）

**改前（L338-L343）：**

```rust
        } else {
            let focused: Vec<&PaneProbeInput> =
                pool.iter().copied().filter(|p| p.is_focused).collect();
            (focused.len() == 1).then_some(focused[0])
        }
```

**改后：**

```rust
        } else {
            let focused: Vec<&PaneProbeInput> =
                pool.iter().copied().filter(|p| p.is_focused).collect();
            match focused.as_slice() {
                [only] => Some(*only),
                _ => None,
            }
        }
```

**关键点说明：**
- 使用切片模式匹配 `[only] => Some(*only)`，由编译器静态保证仅在长度严格等于 1 时解构元素，彻底杜绝运行期索引越界；
- 语义上对 `focused.len() == 0`、`focused.len() == 1`、`focused.len() >= 2` 完全忠实原意；
- 随后 L345 继续执行 `*last_seen_activity_ts = Some(max_ts)`，满足 D2 决议。

---

### M2：`src/app/prompt/template.rs`（`supple_body_at_start` 切片越界修复）

**问题推演：**
- 场景 A（空闭合补充块）：
  ```text
  +++ supplement --start
  +++ supplement --end
  ```
  - `start_line = 0`：`line_bounds(0)` → `(0, 22)`，`start_end = 22`；
  - `end_line = 1`：`line_bounds(1)` → `(23, 43)`，`end_start = 23`；
  - `to = end_start.checked_sub(1)? = 22`，`from = start_end + 1 = 23`；
  - `from (23) > to (22)`，原代码中 `self.text[from..to]` 在 `then_some` 判假前直接 panic！
- 场景 B（文档末行未闭合补充块）：
  ```text
  +++ supplement --start
  ```
  - `start_end = 22`，`closed = false`，`to = self.text.len() = 22`，`from = 23`；
  - `from (23) > to (22)`，原代码同样直接 panic！

**改前（L59-L60）：**

```rust
        let from = start_end + 1;
        (from <= to && to <= self.text.len()).then_some(self.text[from..to].to_string())
```

**改后：**

```rust
        let from = start_end + 1;
        if from <= to && to <= self.text.len() {
            self.text.get(from..to).map(str::to_string)
        } else {
            None
        }
```

**关键点说明：**
- 同时使用 `if` 短路与 `str::get(from..to)`，既消除急求值切片越界，又在极端非字符边界情况下返回 `None` 而非 panic；
- 当 `from <= to <= self.text.len()`（正常非空/空行补充块）时，返回值与原实现完全一致。

---

### M3：`src/app/prompt/geometry.rs`（4 处滚动条矩形 `body.right() - 1` 下溢修复）

涉及行号：L301（`prompt_body_split_with_todo`）、L364 & L378（`split_main_and_recent`）、L400（`suppressed_split`）。

**改前（4 处统一模式）：**

```rust
(body.width >= 2).then_some(Rect::new(
    body.right() - 1,
    y,
    1,
    height,
))
```

**改后（统一提取私有小 helper 或直接改用惰性求值/条件构造）：**

推荐在 `src/app/prompt/geometry.rs` 内收口一个极薄的私有纯函数（消除 4 处重复并杜绝未来新增处再写错）：

```rust
/// 右缘 1 列滚动条矩形；正文区宽度不足 2 列时返回 None（避免零宽 `right() - 1` 下溢）。
fn right_scrollbar_rect(body: Rect, y: u16, height: u16) -> Option<Rect> {
    (body.width >= 2).then(|| Rect::new(body.right().saturating_sub(1), y, 1, height))
}
```

4 处调用简化为：
- L301：`let scrollbar = right_scrollbar_rect(body, content.y, content.height);`
- L364：`let scrollbar = right_scrollbar_rect(body, content.y, content.height);`
- L378：`main_scrollbar: right_scrollbar_rect(body, main.y, main.height.saturating_sub(drawer_height)),`
- L400：`main_scrollbar: right_scrollbar_rect(body, main.y, main.height),`

---

### M4：`src/ui/right_panel/prompt/geometry.rs`（滚动条与树视图滚动条下溢修复）

**改前（L142-L161）：**

```rust
pub fn prompt_scrollbar_rect(panel: Rect) -> Option<Rect> {
    let inner = prompt_body_rect(pane_inner_rect(panel));
    (inner.width >= 2 && inner.height > 0).then_some(Rect::new(
        inner.right() - 1,
        inner.y,
        1,
        inner.height,
    ))
}

pub fn prompt_tree_scrollbar_rect(panel: Rect) -> Option<Rect> {
    let inner = prompt_body_rect(pane_inner_rect(panel));
    (inner.width >= 2 && inner.height > PROMPT_TREE_HEADER_HEIGHT).then_some(Rect::new(
        inner.right() - 1,
        inner.y + PROMPT_TREE_HEADER_HEIGHT,
        1,
        inner.height - PROMPT_TREE_HEADER_HEIGHT,
    ))
}
```

**改后：**

```rust
pub fn prompt_scrollbar_rect(panel: Rect) -> Option<Rect> {
    let inner = prompt_body_rect(pane_inner_rect(panel));
    (inner.width >= 2 && inner.height > 0).then(|| {
        Rect::new(
            inner.right().saturating_sub(1),
            inner.y,
            1,
            inner.height,
        )
    })
}

pub fn prompt_tree_scrollbar_rect(panel: Rect) -> Option<Rect> {
    let inner = prompt_body_rect(pane_inner_rect(panel));
    (inner.width >= 2 && inner.height > PROMPT_TREE_HEADER_HEIGHT).then(|| {
        Rect::new(
            inner.right().saturating_sub(1),
            inner.y.saturating_add(PROMPT_TREE_HEADER_HEIGHT),
            1,
            inner.height - PROMPT_TREE_HEADER_HEIGHT,
        )
    })
}
```

**关键点说明：**
- `.then(|| ...)` 保证仅在守卫为 `true` 时才计算 `Rect::new(...)`，`inner.height > PROMPT_TREE_HEADER_HEIGHT` 与 `inner.width >= 2` 严格成立；
- `inner.y.saturating_add(...)` 与 `inner.right().saturating_sub(1)` 双重兜底，防止极端 `u16::MAX` 坐标溢出。

---

### M5：`src/ui/main_content/lx/history/sticky.rs`（隐式单调契约防御）

**改前（L34-L40）：**

```rust
pub(super) fn message_at(rows: &[MessageRows], scroll: usize) -> Option<(usize, usize)> {
    let index = rows
        .partition_point(|range| range.start <= scroll)
        .checked_sub(1)?;
    let range = rows.get(index)?;
    (scroll < range.end).then_some((index, scroll - range.start))
}
```

**改后：**

```rust
pub(super) fn message_at(rows: &[MessageRows], scroll: usize) -> Option<(usize, usize)> {
    let index = rows
        .partition_point(|range| range.start <= scroll)
        .checked_sub(1)?;
    let range = rows.get(index)?;
    if scroll < range.end {
        scroll.checked_sub(range.start).map(|offset| (index, offset))
    } else {
        None
    }
}
```

---

## 6. 回归测试设计（遵循“先复现、再修复”）

1. **`src/agent_session/tests.rs`**：
   - 新增 `matcher_level3_handles_zero_or_multiple_focused_idle_panes_without_panicking`：
     - **用例 A（精准复现现场）**：同工作区 3 个 `OpenCode` 窗格（其中 1 个已通过 OSC 标题在 Level 2 解析，另 2 个未绑定且均 `is_working == false`、`is_focused == false`，例如焦点在别的窗格/标签页）；`last_ts = Some(1000)`，新会话活跃 `ts = 2000`。断言不 panic、返回空更新（或仅含已解析项）、且 `last_ts` 推进为 `Some(2000)`；
     - **用例 B（`focused.len() == 1` 正向保持）**：同工作区 2 个未绑定空闲 `OpenCode` 窗格，其中仅 1 个 `is_focused == true`，断言正常绑定到该聚焦窗格且 `last_ts` 推进；
     - **用例 C（`focused.len() == 2` 防御性多焦点）**：2 个未绑定空闲窗格均标记 `is_focused == true`，断言不 panic、不产生歧义绑定、`last_ts` 推进。

2. **`src/app/prompt/block/tests.rs`**：
   - 新增 `supple_body_at_start_returns_none_for_empty_closed_or_trailing_unclosed_block`：
     - 空闭合块 `"+++ supplement --start\n+++ supplement --end"` → `supple_body_at_start(0)` 返回 `None` 且不 panic；
     - 文档末行未闭合块 `"+++ supplement --start"` → `supple_body_at_start(0)` 返回 `None` 且不 panic；
     - 正常正文块 `"+++ supplement --start\nhello\n+++ supplement --end"` → 仍返回 `Some("hello".into())`。

3. **`src/app/prompt/geometry/tests.rs`**：
   - 新增 `prompt_body_split_handles_zero_and_narrow_rects_without_underflow`：
     - 对 `Rect::new(0, 0, 0, 0)`、`Rect::new(0, 0, 1, 1)`、`Rect::new(0, 0, 2, 10)`、`Rect::new(0, 0, 3, 20)` 分别调用 `prompt_body_split` 与 `prompt_body_split_with_todo`（覆盖 `recent_open = false/true`、`todo_collapsed = false/true`），并直接覆盖内部 helper `suppressed_split` / `split_main_and_recent` 传入 `x = 0, width = 0`，断言均不 panic 且窄于 2 列时各类 scrollbar 均为 `None`。

4. **`src/ui/right_panel/prompt/geometry/tests.rs`**：
   - 新增 `prompt_scrollbars_handle_zero_and_short_panels_without_underflow`：
     - 对 `Rect::new(0, 0, 0, 0)`、`Rect::new(0, 0, 1, 1)`、`Rect::new(0, 0, 20, 3)`、`Rect::new(0, 0, 20, 5)` 调用 `prompt_scrollbar_rect` 与 `prompt_tree_scrollbar_rect`，断言不 panic 且高度 ≤ `PROMPT_TREE_HEADER_HEIGHT` 时 `prompt_tree_scrollbar_rect` 返回 `None`。

5. **`src/ui/main_content/lx/history/tests/sticky.rs`**：
   - 新增 `message_at_guards_against_empty_and_unsorted_rows_without_underflow`，覆盖空切片与未分区乱序切片的防御性冒烟校验。

6. **Review P1 补充回归测试**：
   - `src/tui/tests.rs`：保留既有恢复顺序回归测试，并新增 `classify_panic_isolates_background_threads_from_active_tui_restore`（覆盖主线程 `Alternate`/`Inline` 恢复、后台线程仅落盘日志、无活跃 TUI 走默认钩子）；
   - `src/event/agent_session/tests.rs`：新增 `sync_completion_guard_resets_inflight_sync_and_preserves_baseline_on_unwind` 与 `sync_completion_guard_finish_sends_single_normal_event_without_duplicate_fallback`。

---

## 7. 风险评估与 Review 闭环（P1 故障放大器治理）

### 7.1 本次改动风险

- **低**：原 M1–M5 均为纯逻辑/纯几何安全改写；Review 阶段纳入的 P1-1（`src/tui/mod.rs` 线程归属判定）与 P1-2（`src/event/agent_session.rs` `Drop` 兜底守卫）均未改变既有退出恢复顺序（`tui::tests` 顺序断言保持全绿）与正常路径行为，且单文件行数均远低于规范上限。

### 7.2 Review 阶段已闭环的故障放大器加固（原架构观察项已落实）

1. **`src/tui/mod.rs::install_panic_hook` 线程归属与模式隔离（Review P1-1，已实现）**：
   - 通过 `ACTIVE_TUI: Mutex<Option<ActiveTuiSession>>` 记录当前持有终端的 `owner: ThreadId` 与 `mode: ActiveTuiMode::{Alternate, Inline}`（`Tui::init` / `Tui::init_inline` 登记，`Tui::restore` 清空）；
   - 经 `classify_panic` 分派：仅主 TUI 线程 panic 时按 `Alternate`/`Inline` 对应恢复终端并调用 `default_hook`；后台线程 panic 时仅写入 `ERROR lx::panic` 日志，不再从后台线程破坏主线程的 raw mode / 备用屏或向 stderr 输出花屏；无活跃 TUI 时维持默认钩子。
2. **`src/event/agent_session.rs::maybe_schedule_sync` `inflight_sync` 异常复位（Review P1-2，已实现）**：
   - 新增 `SyncCompletionGuard`：正常结束经 `finish` 消费并发送结果；异常 unwind 触发 `Drop` 时记录 `ERROR lx::agent_session` 并回投空更新 + 原始基线的 `AppEvent::AgentSessionSynced`，立即复位 `inflight_sync = false`。

---

## 8. 追加修复（Phase 5）：会话 `sess-18eccea8fc8da878-0` 上下文认知错乱与关闭子代理残留报告

### 8.1 现场取证（来自隔离库 `~/.lx-t-dev/db/worktrees/fix-matcher-and-then-some-eager-panics-b9fd5534/lx.db` 与日志）

1. **Bug 1（`AutoBeforeWrite` 跨轮 `<system-update>` 时序倒置 + Prompt Cache 失效）**：
   - Turn 2（`MSG seq=4/5`）执行 `TOOL pos=5`（`write ~/Desktop/lx-tool-test/notes.md`）触发 `AutoBeforeWrite`：
     - 当轮已经 `auto_switch_model_note`（`src/chat/agent_loop/cwd_switch.rs:358`）在父 `write` 工具的 `model_output` 尾注告知模型；
     - 同时 `src/event/chat/cwd_switch.rs:433-442` 往 `agent_cwd_switch` 落了一条 `sequence = 6`（大于整条 `MSG seq=5`）且携带非空 `injected_prompt` 的 `source = 'tool'` 记录；
   - 同轮 `TOOL pos=74` 删除 `~/Desktop/lx-tool-test`，`TOOL pos=77` 显式调用 `change_directory` 切回 `/Users/yonah/projects/agent/lx-tui`，落库 `sequence = 7`、`source = 'tool'`、`injected_prompt = ''`；
   - 进入 Turn 3（`MSG seq=8`）时，`src/chat/context/mod.rs:366-374` 先完整重放 `MSG seq=5`（含 `rm -rf` 与切回项目根），再冲刷 `sequence = 6`（切到已删桌面目录，非空 → 注入 `<system-update>`）并跳过 `sequence = 7`（空串），导致模型看到时间线倒流为“删目录 → 切回项目根 → `<system-update>` 自动切回桌面目录”，同时触发 `WARN lx::cache: prompt cache prefix changed ... diff_item_index=Some(68)`。
2. **Bug 2（`close_agent` 未完结历史未投递报告，导致关闭后的子代理唤醒新轮）**：
   - Turn 2 `pos=29` 启动的 `Gauss`（`/root/queuer`）在 3.4s 后完成并在 `agent_subagent_report` 写入 `delivered_at_ms = NULL` 的报告；
   - 主 Agent 未调用 `wait_agent`，随后执行 `resume_agent` → `send_input(trigger_turn=false)` → `cancel_agent_input` → `close_agent`；
   - `Database::close_idle_subagent`（`src/db/chat/subagent.rs:1048-1077`）仅把 `agent_subagent` 与 `agent_subagent_input` 置 `cancelled`，未标结 `agent_subagent_report.delivered_at_ms` 与 `agent_subagent.report_delivered`；
   - Turn 2 结束 40ms 后，`drain_reports` 从 `pending_reports()` 捞出已关闭子代理的旧报告自动触发 Turn 3（`MSG seq=8`）。

### 8.2 详细修复设计（关键代码）

#### M6（Bug 1）：双端消除 `AutoBeforeWrite` 重复 `<system-update>` 注入

1. **写入侧对齐 `ExplicitTool`**（`src/event/chat/cwd_switch.rs` 与 `src/chat/agent/exec/cwd_switch.rs`）：
   - `ChangeDirectoryTrigger::AutoBeforeWrite` 与 `ExplicitTool` 统一落库 `(CwdSwitchSource::Tool, String::new())`，保留 `agent_cwd_switch` 路径审计与 `/rewind` 恢复能力，不再重复写入跨轮 `injected_prompt`；
   - 删除失去全部调用方的死代码 `render_auto_cwd_switch_update`（`src/chat/agent/cwd_switch.rs` 与 `src/chat/agent/mod.rs` 重导出）。
2. **回放侧仅注入 `CwdSwitchSource::User`**（`src/chat/context/switches.rs`）：
   - `collect_retained_updates` 在 `omitted_turns > 0` 前置保留分支与常规保留循环两处，均增加 `sw.source == CwdSwitchSource::User` 过滤：
     ```rust
     if let Some(prior) = cwd_switches
         .iter()
         .rfind(|sw| {
             sw.source == CwdSwitchSource::User
                 && sw.sequence > start_after
                 && sw.sequence < min_sequence
         })
     { ... }

     for sw in cwd_switches
         .iter()
         .filter(|sw| sw.source == CwdSwitchSource::User && sw.sequence > min_sequence)
     { ... }
     ```
   - 效果：新会话不再产生多余 `<system-update>`，且无需 DB 迁移即可立即治愈 `sess-18eccea8fc8da878-0` 等历史会话；当轮继续由父工具 `model_output` 尾注通知，跨轮真实目录变化继续由 `<turn_context>` 的 `<environment_context>` 增量精确同步。

#### M7（Bug 2）：`close_idle_subagent` 同事务完结未投递旧报告

- 修改 `src/db/chat/subagent.rs::Database::close_idle_subagent`：
  ```rust
  let updated = transaction.execute(
      r#"UPDATE agent_subagent
         SET status = 'cancelled', completed_at_ms = ?1, updated_at_ms = ?1, report_delivered = 1
         WHERE external_id = ?2 AND parent_session_id = ?3"#,
      params![now, agent_id, parent_session_id],
  )?;
  ...
  transaction.execute(
      r#"UPDATE agent_subagent_report
         SET delivered_at_ms = ?1
         WHERE agent_id = ?2 AND delivered_at_ms IS NULL"#,
      params![now, agent_id],
  )?;
  ```
- 关键点：
  - 保留 `agent_subagent_report.report_json` 原文，子代理历史面板查看不受影响；
  - 写入 `delivered_at_ms = now` 与 `report_delivered = 1`，使 `pending_reports()` 与 `drain_reports()` 不再因已关闭子代理的旧报告自动唤醒主代理；
  - TUI（`src/event/chat/subagent/mod.rs:469`）与无头 `exec`（`src/chat/agent/exec/subagent/mod.rs:648`）共同调用该方法，且级联覆盖整棵关闭子树；`interrupt_agent` 不走该方法，半程报告不受影响。

### 8.3 Phase 5 回归测试设计

1. `src/chat/context/tests/model_switch.rs`：新增 `tool_source_cwd_switches_are_never_replayed_as_system_updates`（覆盖常规回放与历史裁剪 `omitted_turns > 0`，验证即便库中存在非空 `injected_prompt` 的 `CwdSwitchSource::Tool` 旧记录也不会被注入 `<system-update>`，同时 `CwdSwitchSource::User` 正常注入）；
2. `src/event/chat/tests/cwd_switch/auto_before_write.rs` 与 `src/chat/agent/exec/tests/runner_tests.rs`：同步更新断言为 `switches[0].injected_prompt.is_empty()`，继续锁定 `■ Change directory` 内联卡与写前切换结果；
3. `src/db/chat/subagent/tests/close.rs`：新增 `close_idle_subagent_dismisses_pending_reports_while_preserving_report_json`；
4. `src/event/chat/tests/subagent_stop.rs`：新增 `close_agent_after_resume_suppresses_stale_undelivered_report_from_waking_parent`（完整复现 `Gauss`：完成未 `wait_agent` → `resume_agent` → `close_agent` → `drain_reports` 返回 `false`）。
