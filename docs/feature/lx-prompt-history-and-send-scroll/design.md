# `lx` 输入框提示词历史规则对齐 `opencode-v2` 与发送后滚动到底部修复 — 设计文档

- **特性目录**：`docs/feature/lx-prompt-history-and-send-scroll/`
- **关联任务**：`docs/feature/lx-prompt-history-and-send-scroll/task.md`
- **关联审查**：`docs/feature/lx-prompt-history-and-send-scroll/review.md`
- **参考实现**：`/Users/yonah/projects/agent/opencode-v2`（`packages/tui/src/prompt/history.tsx`、`packages/tui/src/component/prompt/index.tsx`、`packages/cli-rs/crates/tui/src/prompt/history.rs`、`packages/cli-rs/crates/tui/src/prompt/editor.rs`）
- **当前状态**：T1–T7 全部完成并通过 Review 与测试验证，待用户确认合并至 `dev`

---

## 0. 代码库现状核验与文件行数红线检查

生产文件红线 `<= 1000` 行，测试文件红线 `<= 1500` 行。改动前核验目标文件真实路径与当前行数：

| 文件路径 | 当前行数 | 预计改动量 | 改动后预计行数 | 红线策略 |
| --- | ---: | ---: | ---: | --- |
| `src/app/markdown/refer.rs` | ~180 | +2 行（`Serialize, Deserialize`） | ~182 | 安全 |
| `src/app/markdown/spans.rs` | 434 | +20 行（`Serialize, Deserialize` + `from_validated` / `shift_for_trim`） | ~454 | 安全 |
| `src/app/state/prompt_history.rs` | 78 | +70 行（`PromptHistoryEntry`、上限 50、仅相邻去重） | ~148 | 安全 |
| `src/app/state/lx/history.rs` | 120 | +45 行（`draft: PromptHistoryEntry`、编辑锁校验） | ~165 | 安全 |
| `src/app/state/lx.rs` | 921 | +15 行（`serialized_entry`、`apply_history` 恢复 spans） | ~936 | 安全（< 1000） |
| `src/app/state/lx/edit.rs` | 608 | +15 行（`apply_history_entry` 支持恢复 `TrackedSpans`） | ~623 | 安全 |
| `src/app/update/pane/history.rs` | 95 | +65 行（移除 `ClearBrowse`、新增 `retain_draft_on_clear` 与 `record_main_history` 公共辅助） | ~160 | 安全 |
| `src/app/update/pane.rs` | 965 | +8 行（`LxInput::Clear` 调用 `retain_draft_on_clear`、删除 `ClearBrowse` 分支） | ~973 | 安全（< 1000，逻辑下沉到 `pane/history.rs`） |
| `src/app/update/pane/task_page.rs` | 994 | +4 行（复用 `pane/history.rs` 新口径） | ~998 | 严控（< 1000，不膨胀） |
| `src/app/update/chat/btw/input.rs` | 436 | +4 行 | ~440 | 安全 |
| `src/app/update/chat/btw/events.rs` | 567 | +4 行 | ~571 | 安全 |
| `src/app/update/chat/mod.rs` | 986 | +10 行（`try_send_internal` 设 `follow_bottom = true`、`on_turn_committed` 写结构化条目） | ~996 | 严控（< 1000） |
| `src/app/update/chat/daemon.rs` | 986 | +12 行（`TurnSubmitted` 补 `follow_bottom = true`、调用 `record_main_history`、`end_history_browse()`） | ~998 | 严控（< 1000） |
| `src/app/update/chat/steer.rs` | 450 | +6 行（`try_submit` 设 `follow_bottom = true`、暂存 `spans`） | ~456 | 安全 |
| `src/app/effects.rs` | 1015 | +2 行（`RecordPromptHistory` 携带 `entry: PromptHistoryEntry`） | ~1017 | 原已微超，只改 1 个枚举变体，不新增代码 |
| `src/db/mod.rs` | 918 | +1 行（`SCHEMA_VERSION: i64 = 52`） | ~919 | 安全 |
| `src/db/migration.rs` | ~380 | +5 行（注册并调用 `migrate_v52_prompt_history_spans`） | ~385 | 安全 |
| `src/db/migration/v52_prompt_history_spans.rs` | 新增 | ~95 行（重建 `prompt_history` 去 `UNIQUE` 加 `spans_json`） | ~95 | 新增独立迁移文件 |
| `src/db/history.rs` | 84 | +45 行（读写 `PromptHistoryRecord`、仅相邻去重 SQL、裁剪 50） | ~129 | 安全 |
| `src/db/service.rs` & `src/db/service/workspace.rs` | 569 | +15 行（载入/落库 `(text, spans_json)`） | ~584 | 安全 |

---

## 1. 目标与非目标

### 1.1 目标（Goals）
1. **提示词历史规则完全对齐 `opencode-v2`**：
   - 容量上限 `50` 条（`PROMPT_HISTORY_LIMIT = 50`）；
   - 去重改为**仅相邻去重**（仅当新条目与当前最新一条完全相同时跳过；非相邻重复保留）；
   - 每条历史保存结构化数据 `(text, spans)`（文本为含 `!` shell 前缀的序列化文本 + `TrackedSpans` 高亮/原子删除区间），召回与草稿恢复时一并还原 `input_mode`、`<pasted-...>` 芯片与 `TrackedSpans`；
   - 浏览态采用 **`opencode-v2` 编辑锁**：浏览期间修改召回文本不再立刻丢弃 `index` 与 `draft`，只要当前输入非空且与所处历史条目文本不一致即锁定禁止 `↑`/`↓` 切换历史（回落光标移动）；删空或恢复原文本后可继续翻历史并 `↓` 回到原 `draft`；保留现有 `Esc` 退出浏览安全阀；
   - **`Ctrl+C`（`LxInput::Clear`）清空保留**：清空非空草稿前，若 `trim().chars().count() >= 20`（`DRAFT_RETENTION_MIN_CHARS = 20`）或含富内容（`!spans.is_empty()` 或含 `<pasted-{text|code|log}>` 折叠芯片），自动写入历史并落库；
   - **修复共享 Daemon 模式历史丢失**：`DaemonClientEvent::TurnSubmitted` 补齐记录历史（`record_main_history`）与 `end_history_browse()`；
   - `agent_detail_history` / `btw_detail_history` 继续共用同一套纯状态实现（仅内存、不写 DB）。
2. **修复“发送消息后没有滚动到底部” Bug**：
   - 当用户上滚离开底部（`follow_bottom == false`）后发送消息：
     - `try_send_internal` 进入 `RequestState::Committing` 时**立即**置 `follow_bottom = true` 且 `jump_bottom_hover = false`；
     - `DaemonClientEvent::TurnSubmitted`（非 `promoting_steers` 后台自动提升）显式置 `follow_bottom = true` 且 `jump_bottom_hover = false`；
     - 流式期间 `steer::try_submit` 提交 steer 时立即置 `follow_bottom = true` 且 `jump_bottom_hover = false`；
     - 本地 DB `on_turn_committed`、`user_shell`、`openclaw`、`web` 保持现有 `follow_bottom = true` 兜底。

### 1.2 非目标（Non-Goals）
- 不引入独立 `prompt-history.jsonl` 文件存储（坚持 SQLite 统一持久层，遵守 `docs/standards/project-directory-structure.md`）；
- 不改变右侧 Prompt 面板（`src/app/prompt.rs`）的撤销/重做栈语义；
- 不改变 `↑`/`↓` 两段式视觉行边界行为（`lx-tui` 现有 `move_up`/`move_down` + `cursor == 0`/`cursor == input.len()` 已与 `opencode-v2` 完全一致）；
- 不持久化剪贴板二进制图片附件到 `prompt_history`（仅保留文本、`!` shell 模式、`<pasted-...>` 芯片与 `TrackedSpans`）。

---

## 2. Grill Me 已确认决策汇总表

| 编号 | 决策主题 | 已确认结论 |
| --- | --- | --- |
| **D1** | 持久化载体与容量/去重规则 | 沿用 SQLite `prompt_history` 表；容量上限改为 `50`；去重改为**仅相邻相同才跳过**（保留非相邻重复）；补齐 Daemon `TurnSubmitted` 落库。 |
| **D2** | 历史条目结构与 `TrackedSpans` | 单次 Schema V52 迁移中去掉 `text UNIQUE` 并增加 `spans_json TEXT NOT NULL DEFAULT '[]'`；历史条目存 `(text, spans)`，召回/草稿还原同步恢复 `TrackedSpans`，相邻去重比较 `(text, spans)`。 |
| **D3** | 浏览态编辑与 `Esc` 行为 | 移除 `edits_text` → `ClearBrowse`；采用 `opencode-v2` **编辑锁**（浏览态下当前输入非空且与所处历史条目文本不同则锁定禁止 `↑`/`↓` 切换、不丢 `draft`；删空或改回原样恢复可翻）；保留 `Esc` → `EndBrowse` 安全阀。 |
| **D4** | `Ctrl+C` 清空草稿保留 | 无选区按 `Ctrl+C`（`LxInput::Clear`）清空前，若 `trim().chars().count() >= 20` 或 `!spans.is_empty()` 或含折叠 `<pasted-...>` 芯片，先记录到 `PromptHistory` 并派发 `Effect::RecordPromptHistory`，再清空并重置浏览游标。 |
| **D5** | 详情追问框范围 | `agent_detail_history` / `btw_detail_history` 继续共用同一套 `PromptHistory` / `HistoryBrowse` / `history_route_for`（自动继承新规则，维持仅内存、不写 DB）。 |
| **D6** | 发送消息后滚动到底部范围 | 全路径即时 + 落库兜底：`try_send_internal` 进入 `Committing` 立即置 `follow_bottom = true`；`DaemonClientEvent::TurnSubmitted`（非 `promoting_steers` 后台提升）置 `follow_bottom = true`；`steer::try_submit` 置 `follow_bottom = true`；同步清 `jump_bottom_hover = false`。 |

---

## 3. 架构与模块详细设计（含关键代码）

### 3.1 `PromptHistoryEntry` 与 `PromptHistory`（`src/app/state/prompt_history.rs`）

#### 数据结构与不变量
- 为 `ReferKind`（`src/app/markdown/refer.rs`）、`TrackedSpanKind` / `TrackedSpan` / `TrackedSpans`（`src/app/markdown/spans.rs`）派生 `serde::Serialize, serde::Deserialize`（纯数据序列化，不引入任何 IO）。
- `TrackedSpans` 增加 `pub fn shifted_for_trim(&self, raw: &str) -> (String, TrackedSpans)` 与 `pub fn shift_bytes(&self, delta: isize, text: &str) -> TrackedSpans`：
  - **关键点（Shell 模式偏移对齐）**：`Lx::serialized_input()` 在 `LxInputMode::Shell` 下会在 `input` 前拼入 `"!"`（1 字节）。
  - 因此：
    - **存入历史时**：`Lx::serialized_history_entry()` 先计算 `(raw_text, shifted_spans)` —— 若为 Shell 模式，先将 `spans` 整体右移 `+1` 字节再拼 `"!"`，随后再做首尾 `trim()` 并按前导空白字节数左移，最后逐条经 `TrackedSpans::insert` 校验合法性（越界或语法破坏的 span 自动丢弃，绝不 panic）。
    - **召回/恢复草稿时**：`Lx::apply_history_entry(&entry)` 经 `resolve_input_mode(&entry.text)` 剥离前导 `!`/`！`（若有）得到 `(mode, body)`，剥离字节数为 `prefix_len = entry.text.len() - body.len()`，将 `entry.spans` 左移 `prefix_len` 并逐条经 `TrackedSpans::insert(..., &body)` 重建到 `self.spans`！
    - 这样无论普通模式还是 Shell 模式、无论 `@mention` 在行首还是行中，字节偏移 100% 精确闭合。

#### 关键代码：`src/app/state/prompt_history.rs`
```rust
/// 全局保留的历史条数上限（对齐 opencode-v2 `MAX_HISTORY_ENTRIES = 50`）。
pub const PROMPT_HISTORY_LIMIT: usize = 50;

/// 单条历史文本字节上限；超限的 prompt 不写入历史（仍正常发送）。
pub const PROMPT_HISTORY_MAX_BYTES: usize = 32 * 1024;

/// `Ctrl+C` 清空草稿时自动写入历史的最小字符数（对齐 opencode-v2 `DRAFT_RETENTION_MIN_CHARS = 20`）。
pub const DRAFT_RETENTION_MIN_CHARS: usize = 20;

/// 单条历史记录：序列化原文（含 `!` shell 前缀与 `<pasted-...>` 芯片）及对应的追踪高亮区间。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PromptHistoryEntry {
    pub text: String,
    pub spans: TrackedSpans,
}

impl PromptHistoryEntry {
    /// 仅文本构造（无追踪区间；供纯文本调用方与测试使用）。
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            spans: TrackedSpans::default(),
        }
    }

    /// 按首尾 trim 规范化文本并同步平移校验 `spans`；空白或超长返回 `None`。
    pub fn normalized(text: &str, spans: &TrackedSpans) -> Option<Self> {
        let trimmed_start = text.trim_start();
        let leading_bytes = text.len() - trimmed_start.len();
        let trimmed = trimmed_start.trim_end();
        if trimmed.is_empty() || trimmed.len() > PROMPT_HISTORY_MAX_BYTES {
            return None;
        }
        let mut normalized_spans = TrackedSpans::default();
        for span in spans.as_slice() {
            if span.range.start >= leading_bytes {
                let start = span.range.start - leading_bytes;
                let end = span.range.end.saturating_sub(leading_bytes);
                if end <= trimmed.len() {
                    normalized_spans.insert(start..end, span.kind, trimmed);
                }
            }
        }
        Some(Self {
            text: trimmed.to_string(),
            spans: normalized_spans,
        })
    }
}

/// 全局 prompt 历史；末尾为最近使用的一条。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PromptHistory {
    entries: Vec<PromptHistoryEntry>,
}

impl PromptHistory {
    /// 记录一条历史（对齐 opencode-v2：仅相邻完全相同才跳过，非相邻重复保留，超出 50 裁剪最旧）。
    pub fn record_entry(&mut self, text: &str, spans: &TrackedSpans) -> Option<PromptHistoryEntry> {
        let entry = PromptHistoryEntry::normalized(text, spans)?;
        if self.entries.last() == Some(&entry) {
            return None;
        }
        self.entries.push(entry.clone());
        if self.entries.len() > PROMPT_HISTORY_LIMIT {
            let excess = self.entries.len() - PROMPT_HISTORY_LIMIT;
            self.entries.drain(..excess);
        }
        Some(entry)
    }

    /// 便捷入口：记录纯文本条目（返回是否写入）。
    pub fn record(&mut self, text: &str) -> bool {
        self.record_entry(text, &TrackedSpans::default()).is_some()
    }

    /// 用启动时载入的条目整体替换（保持传入顺序，末尾最新）。
    pub fn replace_all(&mut self, entries: Vec<PromptHistoryEntry>) {
        self.entries.clear();
        for entry in entries {
            let _ = self.record_entry(&entry.text, &entry.spans);
        }
    }
}
```

---

### 3.2 浏览状态机与编辑锁（`src/app/state/lx/history.rs`）

#### 与 `opencode-v2` 逐项对齐
`opencode-v2` 核心逻辑（`packages/tui/src/prompt/history.tsx:155-165`）：
```ts
const next = index + direction
if (next < -history.entries.length || next > 0) return
if (index < 0 && input && history.entries.at(index)?.text !== input) return
if (index === 0) draft = structuredClone({ ...currentDraft(), text: input })
index = next
```

映射至 `lx-tui`（`src/app/state/lx/history.rs`）：
- `HistoryBrowse.draft` 从 `String` 升级为 `PromptHistoryEntry`（保留进入浏览前草稿的 `text` + `spans` + `!` mode）。
- `decide()` 增加 `serialized_input: &str`（通过 `lx.serialized_input()` 传入，包含 `!` 前缀，避免普通模式与 Shell 模式同正文误判一致）：
  - 若 `browse.index() == Some(current)`：
    - 若 `!serialized_input.is_empty()` 且 `entries.get(current).map(|e| e.text.as_str()) != Some(serialized_input)`：
      - **触发编辑锁**：直接返回 `None`（不切换历史、不清空 `browse.index` 与 `browse.draft`，调用方回落正常光标上下移动）！
    - 若 `serialized_input.is_empty()`（用户删空了文本）或文本与 `entries[current].text` 相等：
      - 允许继续 `↑`/`↓` 切换历史！
  - `HistoryMove::Entry` 携带 `entry: PromptHistoryEntry`。
  - **光标位置规则**（维持与 `opencode-v2` 一致）：
    - `↑` 仅在 `cursor == 0` 时接管，召回后光标置 `0`；
    - `↓` 仅在 `cursor == input.len()` 且 `browse.browsing()` 时接管，召回（或恢复草稿）后光标置 `input.len()`；
    - 光标在首视觉行但 `cursor > 0` 按 `↑` → `move_up()` 先贴到 `0`，再按 `↑` 才翻历史；
    - 光标在末视觉行但 `cursor < input.len()` 按 `↓` → `move_down()` 先贴到 `input.len()`，再按 `↓` 才翻历史。

#### 关键代码：`src/app/state/lx/history.rs`
```rust
#[derive(Debug, Default)]
pub(crate) struct HistoryBrowse {
    index: Option<usize>,
    draft: PromptHistoryEntry,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HistoryMove {
    Entry {
        index: usize,
        entry: PromptHistoryEntry,
        cursor_at_start: bool,
    },
    Draft,
}

pub(super) fn decide(
    browse: &HistoryBrowse,
    entries: &[PromptHistoryEntry],
    direction: i8,
    input: &str,
    serialized_input: &str,
    cursor: usize,
) -> Option<HistoryMove> {
    if entries.is_empty() {
        return None;
    }
    let up = direction < 0;
    if up && cursor != 0 {
        return None;
    }
    if !up && cursor != input.len() {
        return None;
    }
    match browse.index() {
        None if !up => None,
        None => {
            let index = entries.len() - 1;
            Some(HistoryMove::Entry {
                index,
                entry: entries[index].clone(),
                cursor_at_start: true,
            })
        }
        Some(current) => {
            // opencode-v2 编辑锁：浏览态下若当前输入非空且与所处历史条目文本不同，
            // 阻止 ↑/↓ 切换历史以保护未提交修改，且不丢弃 index 与 draft。
            if !serialized_input.is_empty()
                && entries.get(current).map(|e| e.text.as_str()) != Some(serialized_input)
            {
                return None;
            }
            let next = current as isize + direction as isize;
            if next < 0 {
                return None;
            }
            if next as usize >= entries.len() {
                return Some(HistoryMove::Draft);
            }
            let index = next as usize;
            Some(HistoryMove::Entry {
                index,
                entry: entries[index].clone(),
                cursor_at_start: up,
            })
        }
    }
}
```

#### 边界场景核对
- **场景 1**：在浏览态下按 `↑` 召回 `"foo"`，输入 `"bar"` 变成 `"foobar"`，再按 `↑` 或 `↓` → 命中编辑锁，不切历史，仅执行光标移动；此时 `draft` 仍在。
- **场景 2**：承上，把 `"bar"` 退格删回 `"foo"`（或全删成 `""`），再按 `↓` → 编辑锁解除，顺利恢复最初的 `draft`（含原 `spans` 和 `mode`）。
- **场景 3**：浏览态下按 `Esc`（且 `escape_allowed`）→ 触发 `LxHistoryRoute::EndBrowse`，显式退出浏览态、保留当前文本、不误触停止。
- **场景 4**：外部发送新消息或 `Ctrl+C` 清空后，`PromptHistory` 长度变化导致旧 `index` 越界？
  - 每次发送成功后都会调用 `end_history_browse()`，且 `entries.get(current)` 使用安全索引，绝无越界风险。

---

### 3.3 路由与 `Ctrl+C` 清空保留（`src/app/update/pane/history.rs` & `pane.rs`）

#### 路由变更
- `LxHistoryRoute` 移除 `ClearBrowse` 变体与 `edits_text()` 函数（遵守 D3，编辑不再清浏览态）。
- `history_route_for` 只返回 `Move(HistoryMove)`、`EndBrowse` 或 `None`。
- **关键点（`LxInput::Clear` 处理）**：
  - 在 `pane.rs` 中，当 `command == LxInput::Clear` 且无选区、无浮层拦截、准备清空主 `Lx` 输入框时（即走入 `apply_editor_edit` 前或专门拦截 `LxInput::Clear`）：
    1. 检查 `should_retain_on_clear(lx)`：
       ```rust
       /// 对齐 opencode-v2 `clearPrompt`：正文 trim 后字符数 >= 20，或含 TrackedSpans / 折叠粘贴芯片时保留进历史。
       pub(crate) fn should_retain_on_clear(lx: &Lx) -> bool {
           let trimmed_chars = lx.input.trim().chars().count();
           trimmed_chars >= crate::app::state::DRAFT_RETENTION_MIN_CHARS
               || !lx.tracked_spans().is_empty()
               || !crate::app::paste::folded_tokens(&lx.input).is_empty()
       }
       ```
    2. 若满足 `should_retain_on_clear(lx)`，通过 `record_main_history(state, entry)` 写入 `state.prompt_history` 并派发 `Effect::RecordPromptHistory { entry }`；
    3. 调用 `lx.clear()` 与 `lx.end_history_browse()`。
  - **详情框（`agent_detail` / `btw`）**：在 `task_page.rs` 与 `btw/input.rs` 处理 `LxInput::Clear` 时，同样调用 `should_retain_on_clear(editor)` 决定是否记入对应内存历史（`agent_detail_history` / `btw_detail_history`，不派发 DB Effect），并调用 `editor.end_history_browse()`。

#### 统一主历史记录辅助函数（`src/app/update/pane/history.rs`）
```rust
/// 记录主 Lx 提示词历史并派发落库 Effect（消除各发送路径重复代码）。
pub(crate) fn record_main_history(state: &mut AppState, text: &str, spans: &TrackedSpans) {
    if let Some(entry) = state.prompt_history.record_entry(text, spans) {
        state
            .effects
            .push(crate::app::effects::Effect::RecordPromptHistory { entry });
    }
}
```
所有主 `Lx` 写入历史的入口统一走 `record_main_history`：
1. `src/app/update/chat/daemon.rs` — `DaemonClientEvent::TurnSubmitted`（**本次补齐缺失路径**；`promoting_steers == 0` 时使用发送冻结的 `(text, spans)`，否则由 steer 落库路径负责）
2. `src/app/update/chat/mod.rs` — `on_turn_committed`（本地 DB 路径，使用冻结的 `(draft, spans)`）
3. `src/app/update/chat/user_shell.rs` — `!cmd` 本地命令提交（带 `!` 前缀与平移后的 `spans`）
4. `src/app/update/chat/openclaw.rs` — Automation 入口发送
5. `src/app/update/chat/web.rs` — AiWeb 入口发送
6. `src/event/chat/steer.rs` — steer 真正消费落库时记录
7. `src/app/update/pane.rs` — `LxInput::Clear` 长草稿/富内容清空保留

> **细节注意**：在 `RequestState::Committing`（`src/app/state/lx/chat.rs`）中增加 `spans: TrackedSpans` 字段（随 `draft: String` 一同冻结），这样无论走本地 DB `on_turn_committed` 还是共享 Daemon `TurnSubmitted`，都能精确拿到按下 `Enter` 瞬间的原始 `TrackedSpans`！若期间用户修改了输入框，不会污染冻结的 `spans`；且清空输入框前仍校验是否仍是冻结草稿（或沿用现有 `target.lx.clear()` + `target.lx.end_history_browse()`）。

---

### 3.4 SQLite Schema V52 迁移与 `src/db/history.rs`

#### 当前表结构（`src/db/migration/schema/legacy.rs:274`）
```sql
CREATE TABLE IF NOT EXISTS prompt_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    text TEXT NOT NULL UNIQUE,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_prompt_history_updated
    ON prompt_history(updated_at_ms DESC, id DESC);
```

#### Schema V52 迁移设计（`src/db/migration/v52_prompt_history_spans.rs`）
- `src/db/mod.rs`：`pub const SCHEMA_VERSION: i64 = 52;`
- 迁移目标：重建 `prompt_history` 表，**移除 `text` 上的 `UNIQUE` 约束**（支持仅相邻去重、保留非相邻重复），并新增 `spans_json TEXT NOT NULL DEFAULT '[]'` 列。
- 注意：`prompt_history` 无任何外键被其他表引用，重建安全且可单事务原子完成：
```sql
CREATE TABLE prompt_history_v52 (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    text TEXT NOT NULL,
    spans_json TEXT NOT NULL DEFAULT '[]',
    updated_at_ms INTEGER NOT NULL
);

INSERT INTO prompt_history_v52 (id, text, spans_json, updated_at_ms)
SELECT id, text, '[]', updated_at_ms
FROM prompt_history
ORDER BY updated_at_ms DESC, id DESC
LIMIT 50;

DROP TABLE prompt_history;
ALTER TABLE prompt_history_v52 RENAME TO prompt_history;

CREATE INDEX IF NOT EXISTS idx_prompt_history_updated
    ON prompt_history(updated_at_ms DESC, id DESC);
```
- 迁移后更新 `PRAGMA user_version = 52`。
- 兼容旧库与幂等：新库从 v0 跑全量迁移链到 v52，v51 旧库平滑升级到 v52 并保留最近 50 条历史（`spans_json = '[]'`）；升级前若存在旧开发库，按项目规范先在副本上验证 `user_version`、记录数与 `PRAGMA integrity_check`。

#### `src/db/history.rs` 读写与仅相邻去重 SQL
```rust
/// 数据库持久化的单条 prompt 历史记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptHistoryRecord {
    pub text: String,
    pub spans_json: String,
}
```
- `load_prompt_history(&self, limit: usize) -> Result<Vec<PromptHistoryRecord>>`：
  - `SELECT text, spans_json FROM prompt_history ORDER BY updated_at_ms DESC, id DESC LIMIT ?1`，反转返回 **旧 → 新**。
- `record_prompt_history(&self, text: &str, spans_json: &str, limit: usize) -> Result<()>`：
  1. 校验 `!text.trim().is_empty()` 与 `text.len() <= MAX_HISTORY_TEXT_BYTES`；
  2. 开启写事务，先查询最新一条：
     ```sql
     SELECT text, spans_json FROM prompt_history
     ORDER BY updated_at_ms DESC, id DESC
     LIMIT 1
     ```
  3. 若最新一条的 `(text, spans_json)` 与新条目完全相等 → **直接跳过（仅相邻去重）**，commit 返回 `Ok(())`；
  4. 否则 `INSERT INTO prompt_history (text, spans_json, updated_at_ms) VALUES (?1, ?2, ?3)`；
  5. 执行裁剪 SQL 保留最近 `limit`（50）条：
     ```sql
     DELETE FROM prompt_history WHERE id NOT IN (
         SELECT id FROM prompt_history
         ORDER BY updated_at_ms DESC, id DESC
         LIMIT ?1
     )
     ```
- 容错：反序列化 `spans_json` 失败时（如损坏 JSON），静默回退为空 `TrackedSpans::default()` 并记 `tracing::warn!`，绝不阻断历史载入（对齐 `opencode-v2` 自愈策略）。

---

### 3.5 Bug 修复：发送消息后滚动到底部

#### 根因复盘
1. 聊天区渲染（`src/ui/main_content/lx/history.rs:395-408`）按 `follow_bottom` 决定滚到底部（`max_top`）或停留阅读位置（`history_scroll.min(max_top)`）。
2. 每帧渲染前 `resolve_lx_history`（`src/app/update/chat/viewport.rs:140-157`）在 `!follow_bottom` 时通过锚点补偿维持用户阅读位置不变，**永不自动改 `follow_bottom`**。
3. 当用户向上滚动历史（`follow_bottom = false`）后发送消息：
   - **主路径缺口**：共享 Daemon 模式下，`Effect::BeginChatTurn` 由 `src/event/daemon.rs` 转发给 Daemon，回执走 `DaemonClientEvent::TurnSubmitted`（`src/app/update/chat/daemon.rs:142-225`），**全程未设置 `follow_bottom = true`**；
   - **即时反馈缺口**：`try_send_internal`（`src/app/update/chat/mod.rs:396-430`）进入 `Committing` 时未设 `follow_bottom = true`；
   - **流中 Steer 缺口**：`steer::try_submit`（`src/app/update/chat/steer.rs:173-204`）推入 `pending_steers` 时未设 `follow_bottom = true`。

#### 修复方案（D6）
在 `src/app/state/lx/chat.rs` 提供一个小方法（避免散落重复赋值）：
```rust
/// 主动发送消息时恢复跟底，并清除「回到底部」按钮悬停态。
pub fn snap_follow_bottom(&mut self) {
    self.follow_bottom = true;
    self.jump_bottom_hover = false;
}
```
在以下全部主动发送路径调用 `target.lx.chat.snap_follow_bottom()`：
1. **`src/app/update/chat/mod.rs` — `try_send_internal`**（约 405 行，进入 `RequestState::Committing` 时）：
   - 按下 `Enter` 通过校验进入 `Committing` 时立即 `target.lx.chat.snap_follow_bottom()`，用户零延迟看到底部新状态与 loading。
2. **`src/app/update/chat/daemon.rs` — `DaemonClientEvent::TurnSubmitted`**（约 204 行，`promoting_steers == 0` 分支）：
   - 仅当 `promoting_steers == 0`（用户本次主动发送，非后台队列自动提升）时调用 `target.lx.chat.snap_follow_bottom()`，并记录历史与调用 `target.lx.end_history_browse()`。
   - 保持 `promoting_steers > 0` 不抢占用户翻看历史时的视口。
3. **`src/app/update/chat/steer.rs` — `try_submit`**（约 190 行，接受 steer 后）：
   - 调用 `target.lx.chat.snap_follow_bottom()`，让用户在翻看历史时发 steer 也能立即回到对话底部。
4. **既有路径核对**（已设 `follow_bottom = true`，同步改用 `snap_follow_bottom()` 或补清 `jump_bottom_hover = false`）：
   - `src/app/update/chat/mod.rs:578`（本地 DB `on_turn_committed`）
   - `src/app/update/chat/user_shell.rs:348`
   - `src/app/update/chat/openclaw.rs:527`
   - `src/app/update/chat/web.rs:315`

---

## 4. 风险与回归测试点

| 风险点 | 缓解措施 |
| --- | --- |
| `TrackedSpans` 字节偏移在 Shell 模式（`!` 前缀）与 `trim()` 下错位 | 在 `PromptHistoryEntry::normalized` 与 `Lx::apply_history_entry` 中统一做显式字节平移 + `TrackedSpans::insert` 合法性校验；补充 Shell 模式 + `@mention` + 前导空白的单测 |
| `src/app/update/pane/task_page.rs`（994 行）、`chat/mod.rs`（986 行）、`chat/daemon.rs`（986 行）逼近 1000 行红线 | 将共用逻辑（`should_retain_on_clear`、`record_main_history`、`snap_follow_bottom`）全部下沉到 `pane/history.rs` 与 `state/lx/chat.rs`，控制这 3 个文件净增 <= 10 行 |
| 旧库（v51）升级到 v52 丢失历史或破坏完整性 | 新增 `v52_prompt_history_spans` 迁移单测：覆盖 v51 → v52 数据保留、超 50 条裁剪、`UNIQUE` 约束解除、重复重开幂等与 `PRAGMA integrity_check` |
| 现有历史单测断言了旧的 100 上限 / 全局去重 / `ClearBrowse` 行为 | 同步更新既有测试（`prompt_history/tests.rs`、`db/history/tests.rs`、`update/tests.rs`、`chat/tests/prompt_history.rs`、`detail_history.rs`），并新增编辑锁、`Ctrl+C` 20 字/富内容保留、Daemon `TurnSubmitted` 记历史+滚底、Steer 滚底的完整回归测试 |

---

## 5. 补充设计：Daemon 后台汇报广播与 Review（P0–P2）收口

### 5.1 Daemon 后台汇报镜像（修复 `sess-18f101064fcf5d40-0`）
- **根因**：`AppEvent::SubagentFinished`（`engine.rs:898`）与 `AppEvent::HybridAcp`（`engine.rs:1009`）内部直接同步调用 `drain_if_idle`（不经 `Effect::DrainSubagentReports`），导致 `drain_daemon_background_reports`（`pane_lifecycle.rs:84-94`）因 `drained == false` 跳过 `mirror_background_started_runs`，TUI 客户端收不到 SSE `SessionExecutionStarted` / `TurnDelta` / `SessionExecutionSettled`。
- **修复**：
  1. 将 `mirror_background_started_runs` 移出 `if drained` 门控（其内部按 `!coordinator.has_active_run(sid)` 幂等），并改为从窗格读取真实 `effective_selection`、`cwd`、`entry_mode`、`sandbox_allow_all`、`preview_enabled`（修 P1-3）；
  2. `src/event/chat/hybrid/stream.rs` 的 `AcpEvent::ProcessExited` 补调 `drain_external_reports` 且 `Interrupted` 遵循 `!handle.wait_result_delivered`（修外部进程异常退出漏唤醒与重复标记）；
  3. `src/event/daemon.rs` 的 `Effect::SubmitPreview` 透传窗格真实 `model`、`entry_mode`、`sandbox_allow_all` 与 `preview_enabled`（修 P1-4）；
  4. `src/daemon/coordinator/engine/background.rs` 的 `StopSubagents` 补调 `chat::apply_subagent_effects`（修 P1-7）。

### 5.2 Review P0–P2 关键收敛点
- `TrackedSpans` 标注 `#[serde(transparent)]`，保证空集统一序列化为 `"[]"` 与 V52 `DEFAULT '[]'` 及 DB 相邻去重 100% 对齐（P0-1）；
- `migrate_v45_hook_event_anchor` / `migrate_v46_hook_event_detail` 补 `column_exists` 幂等守卫（P0-2）；
- `committing_spans` 在 `on_turn_failed` / `reset_session_view` / `on_session_loaded` / `daemon` 对账归位统一清理，`TurnSubmitted` 仅在 `Committing` 态读取且仅当输入未改写时才清草稿（P1-1 / P1-2）；
- `PendingSteer` / `SteerBatch` 携带并在合并时按偏移平移 `TrackedSpans`（P1-5）；
- `HistoryBrowse::decide` 补齐 `entries` 缩短时的越界保护（P1-6）。
