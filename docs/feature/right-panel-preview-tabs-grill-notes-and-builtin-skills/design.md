# Right Panel Preview 子 Tab、Grill Me 底部补充说明与内置 System Skills 设计方案

> **当前状态**：已完成全部 T1–T11 及 `review.md` P1–P3 审查修复与验证（工作区分支 `right-panel-preview-tabs-grill-notes-and-builtin-skills`，待用户确认是否合并）  
> **关联任务**：[`task.md`](./task.md) | **审查记录**：[`review.md`](./review.md)  
> **参考规范**：
> - `docs/standards/project-directory-structure.md`
> - `docs/standards/code-writing-standards.md`
> - `docs/standards/tui-design-requirements.md`
> - `docs/standards/html-assets.md`
> - `docs/feature/right-panel-preview-and-global-btw/design.md`

---

## 1. 背景、代码现状核实与目标

### 1.1 现状核实（经 `codegraph` / `codebase-memory-mcp` 与源码确认）

1. **右侧 Preview 面板（`src/ui/right_panel/preview.rs` + `src/app/state/lx/preview.rs`）**：
   - `src/ui/right_panel/preview.rs` 当前已超过 800 行，直接在 `RightTab::Preview` 下渲染单一 `GrillMe` 视图，顶栏（`inner.y`）左侧仅展示 `lx · <session_id>`，右侧展示轮次进度，下接 `inner.y + 1` 分割线，**无内部子 Tab 切换架构**。
   - `LxPreviewState` 挂在 `Lx.preview`（按 `lx` 窗格/会话隔离），目前只有一个标量 `scroll: usize` 与 `rounds: Vec<PreviewRoundState>`。
   - `PreviewHit` 仅有 `ToggleRound` / `FocusQuestion` / `SelectOption` / `AcceptRec` / `AcceptAll` / `SubmitRound`。
2. **Grill Me 作答与提交链路（`src/app/update/preview.rs` + `src/chat/tools/preview.rs` + `src/db/preview.rs`）**：
   - `PreviewRoundState` 仅有每题草稿 `drafts: Vec<QuestionDraft>` 与单标量焦点 `focused_question: usize`，**无轮次级补充说明输入框**。
   - `PreviewSubmission` 结构为 `{ format, round_index, answers: Vec<GrillMeAnswer> }`，通过 `db.lock_preview_submitted(call_id, &answers_json)` 序列化存入 `agent_preview_item.answers_json`（JSON 对象）。
   - `PreviewRoundState::from_record` 支持同时反序列化 `PreviewSubmission` 与旧版 `Vec<GrillMeAnswer>`，且 `/rewind` 解锁回 `pending` 时会利用 `answers_json` 回填草稿。
   - 提交后由 `format_wakeup_report` 生成 `<preview-result ...>` 唤醒主 Agent，由 `format_report_for_ui` 生成主消息流的 `Preview report` 卡片。
3. **内置 Skill 存放机制（`src/skills/system.rs` + `src/skills/discover.rs`）**：
   - 主流单二进制 Rust Coding Agent（如 **Codex**）采用**编译期 `include_str!` 内嵌源码 + 运行时按内容指纹原子镜像到 `<user_data_root>/skills/.system/`**，使其拥有真实文件路径供 `read` 工具读取，同时保持只读、最低优先级、支持用户禁用或同名覆盖。
   - **`lx-tui` 已在 `src/skills/system.rs` 完整实现了该机制**（`install_system_skills()` + FNV-1a 指纹 `.lx-system-skills.marker` + `<user_root>/.system/`，即开发 `~/.lx-t-dev/skills/.system/`、生产 `~/.lx-t/skills/.system/`），**绝不依赖 `~/.lx-dev/` 等外部目录**。
   - 目前 `src/skills/system.rs` 仅硬编码了 `LX_GUIDE_FILES`（`src/skills/assets/lx-guide/`），尚未内置 `grill-me`。
4. **Web 设置页 Skills 视图（`assets/web.html` + `assets/settings_skills.js` + `assets/i18n_dict.js`）**：
   - `#view-skills` 目前将 `system` skill 与 `lx` / `.agents` 混排在同一个 `#skill-list` 中（分组头为 `User · system (built-in)`，排在底部）；
   - 选中只读内置 skill 时，编辑器标题仍显示 `Edit {name}`、无只读说明横幅、`Delete` 按钮仅置灰未隐藏。

### 1.2 本期目标

1. **Preview 子 Tab 架构**：将 `src/ui/right_panel/preview.rs` 拆分为 `src/ui/right_panel/preview/{mod,grill,selection,tests}.rs`，在顶栏首行引入可扩展的 `PreviewTab` 切换栏（本期仅展示 `Grill` 真实 Tab），并实现 per-pane 激活态、按 Tab 隔离的滚动状态与新 payload 到达自动切换。
2. **Grill Me 底部补充说明**：在每个 `Pending` 轮次问题列表最底部新增可选的 `Additional notes (optional)` 暗底多行输入框卡片，完整打通焦点切换、硬件光标、选区复制、提交校验、`answers_json` 零迁移持久化、`<preview-result>` 唤醒汇报、主消息流 `Preview report` 卡片、历史只读展示与 `/rewind` 草稿回填。
3. **内置 System Skills 规范化与 `grill-me` 内置化**：将 `src/skills/system.rs` 抽象为通用的 `SYSTEM_SKILL_FILES` 注册表，内置 `lx-guide` 与 `grill-me`（`src/skills/assets/grill-me/SKILL.md`，全英文），同步优化 `assets/web.html` + `assets/settings_skills.js` + `assets/i18n_dict.js` 中内置 Skill 的置顶分组与只读查看体验。

---

## 2. 已确认的设计边界（Grill Me 决策矩阵）

| # | 决策主题 | 已确认方案 | 明确不做 / 边界约束 |
|---|---------|-----------|-------------------|
| 1 | Preview 子 Tab 布局与可见范围 | 复用 `inner.y` 顶栏首行左侧展示子 Tab（`Grill`），右侧保留当前 Tab 状态摘要，下接 `inner.y + 1` 分割线（零额外垂直行开销）；本期仅展示 `Grill` 一个真实 Tab，底层用 `PreviewTab` 枚举 + 模块分派预留扩展 | 不新增独立第三行表头；不添加无实际功能的占位/假 Tab |
| 2 | Preview 子 Tab 状态归属与自动切换 | `active_tab: PreviewTab` 与按 Tab 隔离的 `scroll` 挂在 `LxPreviewState`（per-pane）；新 `preview` 工具调用到达时自动切到对应 `PreviewTab`（并为未来非活跃 Tab 预留待处理徽标渲染接口） | 不放在全局 `AppState`（避免多 `lx` 窗格串扰） |
| 3 | Grill Me 底部补充说明形态与校验 | 作为当前 `Pending` 轮次问题列表最底部的独立卡片（紧跟最后一题、随列表滚动），复用暗底多行 `TextInput`；**纯选填**（留空不影响提交），保持现有全题必答校验 `first_unanswered()`；提交后写入 `PreviewSubmission.notes`、`answers_json`、`<preview-result>` 与 `Preview report` 卡片；历史轮次非空时只读展示、为空隐藏；`/rewind` 自动回填 | 不钉死在 footer 上方常驻占高；不放开全题必答校验；**不做 DB Schema 版本迁移** |
| 4 | 内置 Skill 存放架构与清单 | 复用 `src/skills/system.rs`（`include_str!` 内嵌 `src/skills/assets/` + FNV-1a 指纹原子镜像到 `~/.lx-t[-dev]/skills/.system/`）；泛化为 `SYSTEM_SKILL_FILES` 注册表，内置 **`lx-guide`** 与 **`grill-me`**（英文编写，符合 AGENTS.md） | 不引入 `~/.lx-dev/` 外部目录；不新增独立 `skill` 工具或纯内存虚拟文件系统 |
| 5 | Web 设置页调整范围（`assets/web.html`） | 仅优化 **Settings → Skills (`#view-skills`)**：置顶独立 `Built-in` 分组；选中只读内置 Skill 时标题显示 `View {name}`、展示只读提示横幅 `#skill-readonly-note`、隐藏 `Delete` 按钮，保留 `Enabled` 开关 | 不在左侧 `Right Panel` 分组新增空 Preview 设置页；不把 Skills 拆成多套独立子 Tab 列表 |

---

## 3. 总体架构与模块拆分

### 3.1 文件变更清单与行数预算（严格满足单文件 `< 1000` 行红线）

| 层级 | 文件路径 | 变更类型 | 职责说明 | 预估行数 |
|------|---------|---------|---------|---------|
| **Tool / 协议** | `src/chat/tools/preview.rs` | 修改 | `PreviewSubmission` 增加 `notes: Option<String>`；更新 `format_wakeup_report` 与 `format_report_for_ui`；新增单测 | ~410 行 |
| **App 状态** | `src/app/state/lx/preview.rs` | 修改 | 新增 `PreviewTab`、`GrillFocusTarget`；`PreviewRoundState` 增加 `focus`、`notes_input`、`submitted_notes`；`LxPreviewState` 增加 `active_tab` 与按 Tab 滚动槽 | ~430 行 |
| **App 更新** | `src/app/update/preview.rs` | 修改 | 新增 `select_preview_tab`、`focus_notes`；所有文本编辑/粘贴/选区复制函数按 `GrillFocusTarget` 分派到单题或 `notes_input`；提交时组装 `notes` | ~430 行 |
| **Event 交互** | `src/event/mouse/press.rs` | 修改 | 处理 `PreviewHit::SwitchTab(tab)` 立即切换子 Tab（清选区、标脏） | 局部 +10 行 |
| **Event 交互** | `src/event/mouse/drag.rs` | 修改 | 松开无拖拽时处理 `PreviewHit::FocusNotes` | 局部 +4 行 |
| **Event 同步** | `src/event/chat/preview.rs` | 修改 | `lock_submitted` 传入 `submission.notes`；支持 `active_tab` 自动切换 | 局部 +15 行 |
| **Event 同步** | `src/event/daemon.rs` | 修改 | Daemon 模式提交回执同步传入 `submission.notes` | 局部 +8 行 |
| **UI 文案** | `src/ui/text/preview.rs` | 修改 | 新增英文常量：`PREVIEW_TAB_GRILL`、`PREVIEW_NOTES_TITLE`、`PREVIEW_NOTES_PLACEHOLDER`、`PREVIEW_NOTES_LABEL` | ~35 行 |
| **UI 渲染（拆分）** | `src/ui/right_panel/preview/mod.rs` | 新增（替代原 `preview.rs`） | Preview 顶栏子 Tab 渲染 + 命中（`tab_rects` / `PreviewHit::SwitchTab`）+ 按 `PreviewTab` 分派 `render` / `hit_at` / `max_scroll` / `preview_body_geometry` | ~340 行 |
| **UI 渲染（拆分）** | `src/ui/right_panel/preview/grill.rs` | 新增（从原 `preview.rs` 迁出） | Grill Me 轮次列表、题卡、底部 `Additional notes (optional)` 卡片（编辑态 + 只读态）、多行暗底输入框、footer 按钮 | ~520 行 |
| **UI 渲染** | `src/ui/right_panel/preview/selection.rs` | 适配 | 适配模块路径（`super::preview_body_geometry`） | ~140 行 |
| **UI 测试** | `src/ui/right_panel/preview/tests.rs` | 扩展 | 补充子 Tab 渲染/命中、底部补充说明卡片渲染/焦点/光标/只读回显单测 | ~320 行 |
| **内置 Skills** | `src/skills/assets/grill-me/SKILL.md` | 新增 | 英文内置 `grill-me` Skill（指导模型使用 `preview` 工具 `format="grill_me"` 并解析含 `<notes>` 的 `<preview-result>`） | ~90 行 |
| **内置 Skills** | `src/skills/system.rs` | 修改 | `LX_GUIDE_FILES` 泛化为 `SYSTEM_SKILL_FILES`（含 `lx-guide/*` 与 `grill-me/SKILL.md`），按文件路径动态 `create_dir_all(parent)` | ~110 行 |
| **Web 设置页** | `assets/web.html` | 修改 | `#skill-editor` 头部下方新增 `#skill-readonly-note` 只读提示横幅 | 局部 +2 行 |
| **Web 设置页** | `assets/settings_skills.js` | 修改 | `renderSkillList` 置顶 `Built-in` 分组；`applySkillRecordToEditor` 支持 `View {name}`、只读提示切换、隐藏 `Delete` 按钮 | 局部 +35 行 |
| **Web 设置页** | `assets/i18n_dict.js` | 修改 | 补充 `Built-in`、`View {name}` 与只读提示的中英文词条 | 局部 +6 行 |

### 3.2 端到端数据流图

```text
[Model invokes preview(format="grill_me")]
        │
        ▼
event::chat::preview::request / daemon::engine
  ├─ db.insert_preview_pending(...)
  └─ pane.lx.preview.push_pending(call_id, round_index, payload)
       └─ 自动切换 pane.lx.preview.active_tab = PreviewTab::from_payload(&payload)
          并重置对应 Tab 滚动位置
        │
        ▼
ui::right_panel::preview::mod.rs (纯只读渲染 &AppState)
  ├─ Row 0 (inner.y): 左侧 PreviewTab 子 Tab 栏 (` Grill `) + 右侧状态摘要 (`● Round 1 (0/3)`)
  ├─ Row 1 (inner.y + 1): 横向分割线
  └─ Body + Footer: 按 preview.active_tab 分派到 preview::grill::*
       ├─ Question 1..N (单选槽 + 暗底多行 Custom answer)
       └─ 轮次底部独立卡片: Additional notes (optional) + 暗底多行 TextInput
        │
        ▼
用户点击 / 输入 / 粘贴 / 提交
  ├─ 点子 Tab → PreviewHit::SwitchTab(tab) → update::preview::select_preview_tab
  ├─ 点补充说明卡片 → PreviewHit::FocusNotes → update::preview::focus_notes
  ├─ 键盘输入 / Enter / Cmd+V / Cmd+C → 按 round.focus (Question(i) | Notes) 分派
  └─ 点 Submit Round → update::preview::submit_current_round
       ├─ 校验 session 非 busy + first_unanswered().is_none()
       ├─ 收集 answers + notes (trim 后非空则 Some，否则 None)
       └─ 产出 Effect::SubmitPreview { submission: PreviewSubmission { ..., notes } }
        │
        ▼
event::chat::preview::submit / event::daemon
  ├─ db.lock_preview_submitted(call_id, &serde_json::to_string(&submission))
  ├─ round.lock_submitted(answers, notes, submitted_at_ms)  // 清空 drafts & notes_input
  ├─ format_wakeup_report(&submission) → <preview-result> (含 <notes>...</notes>)
  └─ format_report_for_ui(&submission, questions) → 主消息流 Preview report 卡片 (含 Additional notes 段)
```

---

## 4. 模块一：Preview 内部可扩展子 Tab 架构

### 4.1 状态模型（`src/app/state/lx/preview.rs`）

```rust
/// 右侧 Preview 面板内部子 Tab 类型。
///
/// 后续新增 Preview 形态（如 Plan / Diff / Diagram 等）只需：
/// 1. 在此枚举增加变体并加入 `ALL`；
/// 2. 在 `PreviewPayload` 增加对应变体并在 `from_payload` 映射；
/// 3. 在 `src/ui/right_panel/preview/` 新增对应子模块并在 `mod.rs` 分派。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PreviewTab {
    #[default]
    Grill,
}

impl PreviewTab {
    /// 全部可见子 Tab（按顶栏从左到右展示顺序）。
    pub const ALL: [Self; 1] = [Self::Grill];

    /// 从 `PreviewPayload` 映射到所属子 Tab。
    pub const fn from_payload(payload: &PreviewPayload) -> Self {
        match payload {
            PreviewPayload::GrillMe(_) => Self::Grill,
        }
    }

    /// 顶栏显示的英文短标签（由 `ui::text::preview` 提供时亦可委托，此处提供纯数据标识）。
    pub const fn label(self) -> &'static str {
        match self {
            Self::Grill => "Grill",
        }
    }
}
```

在 `LxPreviewState` 中增加按 Tab 管理的激活态与滚动位置：

```rust
#[derive(Debug, Default, Clone)]
pub struct LxPreviewState {
    pub session_id: Option<String>,
    /// 当前激活的 Preview 子 Tab（per-pane，避免多 `lx` 窗格互相串扰）。
    pub active_tab: PreviewTab,
    pub rounds: Vec<PreviewRoundState>,
    /// Grill 子 Tab 的垂直滚动偏移（后续新增子 Tab 时按 Tab 独立存储或使用小数组/字段隔离）。
    pub scroll: usize,
    pub loaded: bool,
    pub pending_open_round: Option<u32>,
    pub pending_open_call_id: Option<String>,
}

impl LxPreviewState {
    /// 获取指定子 Tab 的当前滚动偏移。
    pub const fn scroll_for(&self, tab: PreviewTab) -> usize {
        match tab {
            PreviewTab::Grill => self.scroll,
        }
    }

    /// 获取指定子 Tab 的可变滚动偏移。
    pub fn scroll_mut_for(&mut self, tab: PreviewTab) -> &mut usize {
        match tab {
            PreviewTab::Grill => &mut self.scroll,
        }
    }

    /// 指定子 Tab 是否存在待处理项（供非活跃子 Tab 渲染琥珀 `?` 徽标）。
    pub fn has_pending_in(&self, tab: PreviewTab) -> bool {
        match tab {
            PreviewTab::Grill => self.has_pending(),
        }
    }

    /// 切换子 Tab；状态有变化时返回 `true`。
    pub fn select_tab(&mut self, tab: PreviewTab) -> bool {
        if self.active_tab == tab {
            return false;
        }
        self.active_tab = tab;
        true
    }
}
```

**自动切换不变量**：
- `push_pending(&mut self, call_id, round_index, payload)` 在推入新轮次后，立即执行：
  ```rust
  self.active_tab = PreviewTab::from_payload(&payload);
  *self.scroll_mut_for(self.active_tab) = 0;
  ```
- `open_round_target(&mut self, round_index, call_id)` 命中目标轮次后，同步设置 `self.active_tab = PreviewTab::from_payload(&self.rounds[idx].payload)` 并将对应 Tab 滚动归零。
- `clear(&mut self)` 重置 `self.active_tab = PreviewTab::default()` 与 `self.scroll = 0`。

### 4.2 顶栏渲染与命中（`src/ui/right_panel/preview/mod.rs`）

**视觉布局（复用 `inner.y` 顶栏首行，零额外垂直行开销）**：
- `inner.y`（1 行）：
  - **左侧**：按 `PreviewTab::ALL` 从 `inner.x + 1` 起依次绘制子 Tab：
    - 激活 Tab 使用 `style::right_tab_active()`（深青蓝底 Indexed 24 + 白字加粗，与右侧容器顶边框 Tab 及 Command Panel Tab 样式完全一致），标签格式 `format!(" {} ", tab_label(tab))`；
    - 若某非活跃 Tab 满足 `preview.has_pending_in(tab)`，在其标签右侧附加琥珀 `?` 徽标（`Color::Indexed(173)`）；
    - 相邻子 Tab 之间用 1 列 `│`（`style::border(false)`）分隔；
    - 宽度不足时优先保证激活 Tab 完整，尾部 Tab 截断/省略（不越界写入）。
  - **右侧**：保留当前激活 Tab 的状态摘要（如 Grill Tab 下有 Pending 时显示 `● Round 1 (0/3) `，全锁定时显示 `2 rounds [Locked] `，无轮次时显示 `lx · <sid>` 简短会话标识）；仅当剩余宽度足够（`tabs_end + 1 < sx`）时绘制，防止与左侧子 Tab 重叠。
- `inner.y + 1`（1 行）：全宽横向分割线 `─`（`draw_divider`）。
- **空态处理优化**：
  - 当 `state.active_pane()` 不是 `lx` 窗格时：整区显示居中空态（`No active lx session`）；
  - 当是 `lx` 窗格但当前子 Tab 暂无内容（如 `Grill` 下 `preview.rounds.is_empty()`）时：**依然渲染顶栏子 Tab 栏与分割线**，仅在 `body_rect` 内渲染居中空态（`No preview rounds yet`），确保未来多 Tab 时用户在空态下也能自由切到其他 Tab！

**统一 `PreviewHit` 与命中逻辑**：

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewHit {
    SwitchTab(PreviewTab),
    ToggleRound(usize),
    FocusQuestion(usize),
    SelectOption(usize, usize),
    FocusNotes,
    AcceptRec,
    AcceptAll,
    SubmitRound,
}
```

- `tab_rects(inner: Rect, preview: &LxPreviewState) -> Vec<(PreviewTab, Rect)>`：同时被 `render_header` 与 `hit_at` 共用，确保渲染位置与点击命中严格 1:1 对齐。
- `hit_at(panel, state, column, row)`：
  1. 若 `row == inner.y`，先遍历 `tab_rects(inner, preview)`，命中即返回 `Some(PreviewHit::SwitchTab(tab))`；
  2. 否则按 `preview.active_tab` 分派到子模块（`PreviewTab::Grill => grill::hit_at(...)`）。
- `src/event/mouse/press.rs` 中新增分支：
  ```rust
  Some(PreviewHit::SwitchTab(tab)) => {
      update::clear_selection(state);
      if update::preview::select_preview_tab(state, tab) {
          *dirty = true;
      }
  }
  ```

---

## 5. 模块二：Grill Me 轮次底部补充说明

### 5.1 协议与零迁移持久化（`src/chat/tools/preview.rs` & `src/db/preview.rs`）

1. **`PreviewSubmission` 向后兼容扩展**：
   ```rust
   #[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
   pub struct PreviewSubmission {
       pub format: String,
       pub round_index: u32,
       pub answers: Vec<GrillMeAnswer>,
       /// 本轮底部可选补充说明（面向主 Agent；空串不序列化，兼容旧版 `answers_json`）。
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub notes: Option<String>,
   }
   ```
   - **数据库零迁移**：`agent_preview_item.answers_json` 原本就存 `serde_json::to_string(&submission)`；反序列化旧记录时 `#[serde(default)]` 自动得到 `notes: None`，无需修改 `SCHEMA_VERSION` 或表结构。
   - **字符上限**：复用 `MAX_ANSWER_CHARS`（4000 字符），提交前执行 `trim()`，若为空则置为 `None`。

2. **`<preview-result>` 唤醒主 Agent 汇报格式（`format_wakeup_report`）**：
   ```rust
   pub fn format_wakeup_report(submission: &PreviewSubmission) -> String {
       let mut out = format!(
           "<preview-result round=\"{}\" format=\"{}\" status=\"submitted\">\n",
           submission.round_index, submission.format
       );
       for ans in &submission.answers {
           let tag = if ans.accepted_recommended {
               " [accepted recommended]"
           } else {
               ""
           };
           out.push_str(&format!("- {}{tag}: {}\n", ans.id, ans.answer));
       }
       if let Some(notes) = submission.notes.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
           out.push_str("<notes>\n");
           out.push_str(notes);
           out.push_str("\n</notes>\n");
       }
       out.push_str("</preview-result>");
       out
   }
   ```
   - 原因：使用独立 `<notes>...</notes>` 块，能清晰承载多行补充说明，且与单题 `- q1: ...` 列表天然隔离，模型极易解析；无补充说明时输出与改动前**逐字节一致**。

3. **主消息流 `Preview report` 卡片摘要（`format_report_for_ui`）**：
   - 在全部题目的 Markdown 块末尾，若 `submission.notes` 非空，追加独立块：
     ```rust
     if let Some(notes) = submission.notes.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
         let note_lines: Vec<String> = notes
             .lines()
             .map(|line| format!("   {}", line.trim_end()))
             .collect();
         blocks.push(format!("**Additional notes**\n{}", note_lines.join("\n")));
     }
     ```
   - 保持折叠态前 2 行依然直读第 1 题标题与答案，展开后在末尾可见用户补充说明。

### 5.2 焦点模型与草稿生命周期（`src/app/state/lx/preview.rs` & `src/app/update/preview.rs`）

1. **焦点枚举 `GrillFocusTarget`**：
   ```rust
   /// Grill Me 当前 `Pending` 轮次的聚焦目标。
   #[derive(Debug, Clone, Copy, PartialEq, Eq)]
   pub enum GrillFocusTarget {
       /// 聚焦第 `usize` 道题。
       Question(usize),
       /// 聚焦轮次底部的补充说明输入框。
       Notes,
   }
   ```
2. **`PreviewRoundState` 新增字段**：
   ```rust
   pub struct PreviewRoundState {
       // ... 既有字段 ...
       pub submitted_answers: Vec<GrillMeAnswer>,
       /// 已提交的轮次级补充说明（只读展示 & `/rewind` 回填）。
       pub submitted_notes: Option<String>,
       pub submitted_at_ms: Option<i64>,
       pub drafts: Vec<QuestionDraft>,
       /// 当前聚焦目标（替代或同步 `focused_question`）。
       pub focus: GrillFocusTarget,
       /// 轮次底部补充说明的多行输入草稿（仅 `Pending` 态有效）。
       pub notes_input: TextInput,
       pub submitting: bool,
   }
   ```
   - 为避免破坏既有调用点与测试，可提供便捷方法 `pub fn focused_question(&self) -> Option<usize>`（或保留 `focused_question` 的语义通过 `focus` 统一驱动）。建议直接以 `pub focus: GrillFocusTarget` 作为单一真源（避免两个字段不同步），并在需要题号时显式匹配 `GrillFocusTarget::Question(idx)`。
3. **生命周期与不变量**：
   - `new_pending`：`focus = GrillFocusTarget::Question(0)`，`notes_input = TextInput::new("")`，`submitted_notes = None`。
   - `from_record`：从 `answers_json` 解析 `PreviewSubmission` 时一并取出 `submitted_notes: Option<String>`；若 `record.status == PreviewStatus::Pending`（即 `/rewind` 解锁回 `pending`），将 `submitted_notes` 逐字符预填回 `notes_input`！
   - `lock_submitted(&mut self, answers, notes, submitted_at_ms)`：保存 `submitted_notes = notes`，清空 `drafts` 并 `self.notes_input.clear()`，置 `collapsed = true`。
   - `mark_cancelled(&mut self)`：清空 `drafts` 并 `self.notes_input.clear()`，置 `collapsed = true`。
4. **编辑与快捷键路由（`src/app/update/preview.rs`）**：
   - `focus_question(state, q_idx)` → 设 `round.focus = GrillFocusTarget::Question(q_idx)`；
   - `focus_notes(state)` → 设 `round.focus = GrillFocusTarget::Notes`；
   - `select_option_slot(state, q_idx, opt_idx)` → 同步将 `round.focus = GrillFocusTarget::Question(q_idx)`；
   - `active_input_selected_text` / `insert_char` / `paste_text` / `apply_edit_key` / `insert_newline`：
     - 当 `round.focus == GrillFocusTarget::Notes` 时，直接操作 `round.notes_input`（同样遵守 `MAX_ANSWER_CHARS` 与 `\r\n`/`\r` 规范化）；
     - 当 `round.focus == GrillFocusTarget::Question(idx)` 时，保持原有逻辑操作 `round.drafts[idx].input`。
   - `submit_current_round`：
     - 校验 `first_unanswered()`：若有未答题，将 `round.focus = GrillFocusTarget::Question(missing)` 并返回 `Err("Answer all questions before submitting")`；
     - 收集 `notes = { let t = round.notes_input.text().trim(); (!t.is_empty()).then(|| t.to_string()) }`，构造 `PreviewSubmission { format, round_index, answers, notes }`。

### 5.3 UI 卡片布局与硬件光标（`src/ui/right_panel/preview/grill.rs`）

在 `build_lines` 中，紧跟该轮次最后一道题（`for (q_idx, q) in grill.questions.iter().enumerate()`）之后：

1. **`Pending` 态（可编辑）**：
   - 先插入 1 行空行（与题卡间距一致）；
   - 渲染与题卡同款缩进（`pad = "   "`）的顶部 `▂` 强调条：当 `is_notes_focused`（`is_pending && round.focus == GrillFocusTarget::Notes`）为 `true` 时使用暖琥珀橙 `Color::Indexed(173)`，否则用 `style::border(false)`；
   - 标题行：`Additional notes (optional)`（`style::muted().add_modifier(Modifier::BOLD)`），点击命中 `PreviewHit::FocusNotes`；
   - 复用 `push_multiline_input_rows` 渲染整行暗底多行输入框：
     - 占位文案：`PREVIEW_NOTES_PLACEHOLDER`（`"Add extra context or constraints for the main agent..."`）；
     - 传入 `is_focused = is_notes_focused`、`is_custom_active = is_notes_focused`、`hit = PreviewHit::FocusNotes`；
     - 当 `state.preview_focused() && is_notes_focused` 时，自动通过 `line.input_cursor` 交出唯一终端硬件光标！
2. **`Submitted` 态（只读历史轮次）**：
   - 仅当 `round.submitted_notes.as_deref().map(str::trim).is_some_and(|s| !s.is_empty())` 时渲染：
     - 空一行 + 顶部暗灰分割条 + `Additional notes:` 标题（`style::muted().add_modifier(Modifier::BOLD)`）+ 折行后的正文（`Style::default().fg(Color::Indexed(72))` 或 `style::text()`，支持文本拖拽选区复制）；
   - 若 `submitted_notes` 为空，则不占任何行（保持历史轮次紧凑）。
3. **鼠标点击命中**：
   - `src/event/mouse/press.rs` 中 `PreviewHit::FocusNotes` 落入内容区统一分支（支持单击拖拽选区/双击选词/三击选行，单击未拖动松手时 `drag.rs` 触发 `update::preview::focus_notes(state)`），与题卡自定义输入框体验完全一致。

---

## 6. 模块三：内置 System Skills 架构与 `grill-me` 内置化

### 6.1 存放方案结论（对标主流 Coding Agent）

- **结论**：不存放在 `~/.lx-dev/` 等外部目录；严格遵循 **Codex 同款的编译期 `include_str!` 内嵌 + 运行时指纹同步到 `<user_data_root>/skills/.system/`** 方案（开发态 `~/.lx-t-dev/skills/.system/`，生产态 `~/.lx-t/skills/.system/`）。
- **原因**：
  1. `lx-tui` 是 Rust 单二进制交付，内置资源必须编进二进制（随版本自动升级、离线可用、不依赖外部手工拷贝）；
  2. `lx` 模型侧无独立 `skill` 工具，通过 `read` 工具直接读 `## Skills` 目录列出的绝对路径 `SKILL.md`（及其 `references/`）；镜像到 `.system/` 后既有真实文件路径，又能无缝复用现有的 `SkillSource::System` 只读标识、最低优先级、用户禁用（`skills.json`）与同名覆盖机制；
  3. 64 位 FNV-1a 指纹 `.lx-system-skills.marker` 保证二进制内容未变时**零写盘**。

### 6.2 `src/skills/system.rs` 泛化改造

将 `LX_GUIDE_FILES` 重构为通用的 `SYSTEM_SKILL_FILES` 注册表，按需为每个目标文件的父目录执行 `create_dir_all`（不再硬编码 `lx-guide/references`）：

```rust
/// 全部内嵌系统 skill 文件：相对 `<user_root>/.system` 的路径与正文。
const SYSTEM_SKILL_FILES: &[(&str, &str)] = &[
    (
        "lx-guide/SKILL.md",
        include_str!("assets/lx-guide/SKILL.md"),
    ),
    (
        "lx-guide/references/tools.md",
        include_str!("assets/lx-guide/references/tools.md"),
    ),
    (
        "lx-guide/references/subagents.md",
        include_str!("assets/lx-guide/references/subagents.md"),
    ),
    (
        "lx-guide/references/commands-and-mentions.md",
        include_str!("assets/lx-guide/references/commands-and-mentions.md"),
    ),
    (
        "grill-me/SKILL.md",
        include_str!("assets/grill-me/SKILL.md"),
    ),
];
```

在 `install_system_skills` 中：
```rust
for (relative, content) in SYSTEM_SKILL_FILES {
    let target = dest_system.join(relative);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    crate::platform::write_file_atomic(&target, content.as_bytes())?;
}
```

- 指纹 `fingerprint()` 遍历 `SYSTEM_SKILL_FILES` 计算，新增 `grill-me/SKILL.md` 后指纹自动变化，老用户的 `.system/` 会在下次启动/刷新时自动原子补齐 `grill-me/SKILL.md`，且不删除 `.system/` 中其他条目。

### 6.3 新增内置 `src/skills/assets/grill-me/SKILL.md`（全英文）

遵循 `AGENTS.md`（模型可见提示词与技能一律英文）及 `src/skills/parse.rs` frontmatter 校验规则（`name` 小写连字符、`description` 简洁准确）：

- **Frontmatter**：
  ```yaml
  ---
  name: grill-me
  description: Relentlessly interview the user about a plan, architecture, or feature design to resolve every ambiguity and edge case using the interactive Preview panel before implementation.
  ---
  ```
- **核心正文要点**：
  1. **Codebase-first verification**：Before asking a question that can be answered by reading code, explore the codebase first; never guess existing APIs, state, or files.
  2. **Decision-tree interviewing via `preview` tool (`format: "grill_me"`)**：
     - Group closely related open decisions (or walk branch by branch) into structured `grill_me` rounds using the `preview` tool (`format: "grill_me"`, `title`, `questions` with `id`, `title`, `body`, `recommended`, optional `example`, and `options`).
     - Provide a concrete `recommended` answer with a concise rationale for every question.
     - After calling `preview`, **stop the turn immediately** and wait for the user's `<preview-result>` submission (never fabricate answers or proceed before submission).
  3. **Handling `<preview-result>` and `<notes>`**：
     - Treat every `- <id>: <answer>` as a confirmed decision.
     - Always inspect `<notes>...</notes>` when present in `<preview-result>`: it carries additional user context, constraints, or scope adjustments that apply to the whole round and must be integrated into subsequent rounds or the final design.
  4. **Closing**：
     - Once all high-risk decisions are resolved, summarize confirmed decisions, rejected assumptions, remaining low-risk items, and verification criteria before writing design docs or implementing.

---

## 7. 模块四：Web 设置页 Skills 视图调整

### 7.1 `assets/web.html`

在 `#view-skills` 的 `#skill-editor` 中，紧跟 `.editor-head` 之后新增只读提示横幅（复用 `view-hooks` 既有的 `.hooks-readonly-note` 样式，遵循 `docs/standards/html-assets.md` 零内联样式与 `data-i18n` 规范）：

```html
<div class="editor-head">
  <h3 id="skill-legend">Edit skill</h3>
  <div class="actions">
    <button class="ghost" onclick="hideSkillEditor()" data-i18n>Cancel</button>
    <button id="skill-delete-btn" class="danger" onclick="deleteSkill()" data-i18n>Delete</button>
  </div>
</div>
<p id="skill-readonly-note" class="hooks-readonly-note hidden" data-i18n>Built-in system skill (read-only). You can enable/disable it or override it with a same-named user/project skill.</p>
```

### 7.2 `assets/settings_skills.js`

1. **置顶 `Built-in` 分组（`renderSkillList`）**：
   - 将 `entry.source === 'system'` 的条目统一归入独立的 `Built-in` 分组，并在 `groups` 迭代时**优先排在最顶部**（其后依次为 User / Project 的 `lx` 与 `.agents (read-only)` 分组）；
   - 确保 `grill-me` 与 `lx-guide` 在列表顶部一目了然。
2. **只读查看体验（`applySkillRecordToEditor`）**：
   - 保留 `record.source` 在 `entryToSkillRecord` 中（`source: entry.source || 'lx'`）；
   - 当 `!isNew && !record.editable` 时：
     - `#skill-legend` 文案切换为 `tf('View {name}', {name: record.name})`（可编辑项保持 `Edit {name}`）；
     - 显示 `#skill-readonly-note`：
       - `record.source === 'system'` → `t('Built-in system skill (read-only). You can enable/disable it or override it with a same-named user/project skill.')`
       - `record.source === 'agents'` → `t('Read-only .agents skill. You can enable/disable it here.')`
     - 隐藏 `#skill-delete-btn`（`remove.classList.toggle('hidden', isNew || !record.editable)`）；
   - 保留 `#skill-enabled` 复选框可用，允许用户启用/禁用任意内置 skill。

### 7.3 `assets/i18n_dict.js`

补充对应简体中文翻译词条：
- `'Built-in': '内置'`（如已存在则复用，避免重复 key）
- `'View {name}': '查看 {name}'`
- `'Built-in system skill (read-only). You can enable/disable it or override it with a same-named user/project skill.': '内置系统技能（只读）。你可以在此启用/禁用，或创建同名用户/项目技能将其覆盖。'`
- `'Read-only .agents skill. You can enable/disable it here.': '只读 .agents 技能。你可以在此启用/禁用。'`

---

## 8. 边界条件、失败模式与兼容性

| 场景 | 处理策略 |
|------|---------|
| 旧数据库 `answers_json` 无 `notes` 字段或为旧版 `Vec<GrillMeAnswer>` 数组 | `PreviewSubmission.notes` 使用 `#[serde(default)]`；`from_record` 保留数组兜底反序列化，`submitted_notes` 平滑降级为 `None` |
| `/rewind` 撤回提交消息，将轮次解锁回 `pending` | `from_record` 从 `answers_json` 同时恢复单题草稿与 `notes_input`，用户无需重写补充说明 |
| 用户在补充说明框聚焦时点击 `Submit Round`，但前面还有未答题 | `submit_current_round` 将 `round.focus` 切回 `GrillFocusTarget::Question(missing)` 并弹出右侧面板锚定 Toast `"Answer all questions before submitting"` |
| 用户在补充说明框聚焦时按 `Cmd/Ctrl+C` | 若 `notes_input` 有选区则复制输入框选区；否则若 `preview_selection` 有选区则复制面板选区；不清空输入 |
| 极窄右侧面板（如宽度 18 列） | 顶栏子 Tab 优先保留激活 Tab，状态摘要仅在剩余宽度足够时绘制；`body_rect` 与多行输入按 `unicode_width` 安全折行不越界 |
| 已有用户手动创建了同名 `~/.lx-t[-dev]/skills/grill-me/SKILL.md` | 现有 `discover()` 优先级规则自动生效：用户 `lx` skill 覆盖 `.system/grill-me`（后者标记 `shadowed_by`），不覆盖用户文件 |
| `tests/web_assets.rs` 静态资源契约校验 | 所有新增 DOM ID、脚本引用、i18n 词条严格遵循 `docs/standards/html-assets.md`，改动后跑 `tests/web_assets.rs` 验证 |

---

## 9. 验证计划

1. **单元测试**：
   - `src/chat/tools/preview/tests.rs`：`PreviewSubmission` 含/不含 `notes` 序列化兼容性、`format_wakeup_report`（含 `<notes>` 与无 `<notes>`）、`format_report_for_ui`（含 `Additional notes` 与无补充说明）。
   - `src/app/state/lx/preview.rs` / `src/app/update/preview.rs`：`PreviewTab` 切换与 `push_pending` 自动切换、`GrillFocusTarget::Notes` 输入/粘贴/换行/选区复制/提交/`lock_submitted` 清空与 `/rewind` 回填。
   - `src/ui/right_panel/preview/tests.rs`：顶栏子 Tab 渲染与 `PreviewHit::SwitchTab` 命中、空态仍显示顶栏子 Tab、底部 `Additional notes (optional)` 卡片渲染与硬件光标定位、已提交轮次只读补充说明回显与空 notes 隐藏。
   - `src/skills/discover/tests.rs`：`install_system_skills` 同时安装 `lx-guide` 与 `grill-me` 且幂等、`SkillSource::System` 只读且可被用户同名 skill 覆盖。
   - `tests/web_assets.rs`：验证 `assets/web.html` / `assets/settings_skills.js` / `assets/i18n_dict.js` 契约完整。
2. **代码质量门禁**：
   - `rtk cargo fmt --check`
   - `rtk cargo clippy --all-targets -- -D warnings`
   - `rtk cargo test`（按影响模块精确测试 + Web 资产测试）
3. **手工 TUI / Web 确认（由用户执行）**：
   - `cargo run` 验证右侧 Preview 顶栏 `Grill` 子 Tab、底部 `Additional notes (optional)` 多行输入/换行/提交唤醒与主消息流卡片展示；
   - 打开 Web 设置页 `Skills` 验证 `Built-in` 置顶分组（`lx-grill`、`lx-guide`）及只读查看横幅与 `Delete` 隐藏。

---

## 10. 补充需求设计（T7–T9，经第二轮 Grill Me 确认）

### 10.1 已确认的补充边界决策矩阵

| # | 决策主题 | 已确认方案 |
|---|---------|-----------|
| 1 | 跳过 Preview 自动作废 + `/rewind` 恢复 + `Preview report` 单独撤回 | 用户在 `lx` 输入框发送普通用户消息（非 Preview 唤醒）时，自动将该会话所有 `pending` Preview 置为 `cancelled` 并复用 `submit_message_id` 绑定该绕过用户消息 `external_id`（零 DB 迁移），立即同步内存态清除 `Preview?` 徽标；`/rewind` 撤回该绕过消息时，`reconcile_preview_on_rewind` 自动将 `cancelled` 解锁回 `pending` 供重新作答；`Preview report` 作为独立撤回目标 `RewindTargetKind::PreviewReport`（2 项面板：`Rewind preview report` / `Cancel`，不向输入框回填 `<preview-result>` XML），并在 `handle_rewind_finished` 后同步重载 `pane.lx.preview` 内存态 |
| 2 | 内置 Skill 改名 `lx-grill` & `@` 提及去路径 | 将内置 `grill-me` 改名为 `lx-grill`（`src/skills/assets/lx-grill/SKILL.md`）；`lx` 与 `prompt` 的 `@` 提及选中 `SkillSource::System` 时插入 `@[refer-skill](lx-grill)` / `@[refer-skill](lx-guide)`（不再插入 `~/.lx-t-dev/...` 路径）；`event::chat::skills::reference_blocks` 命中内置 skill 名时直接从 Rust 内嵌 `SYSTEM_SKILL_FILES` 读取正文注入；Web 设置页只读内置 skill 的 Path 栏显示 `Built-in (embedded)` |
| 3 | Preview 底部滚动占位 | 对齐 `Prompt` 编辑器底部滚动体验，在 `grill::body_geometry` / `max_scroll` / `render_body` / `hit_at` 中统一增加约 `body_h / 2` 行的底部滚动留白（overscroll padding），使最底部的最后一题和 `Additional notes` 输入框可顺滑滚到视野中上部编辑 |
| 4 | 题卡段落隔行 | 单道题卡内 `Recommended:`、`Example:`（存在时）、`Answer:` 三个区块之前各空 1 行，小标题紧贴自身正文/选项 |

### 10.2 关键实现点

1. **T7（UI 隔行 + 底部滚动留白）**：
   - `src/ui/right_panel/preview/grill.rs`：
     - 在 `Recommended:`、`Example:`、`Answer:` 标题行之前各插入一行 `RenderLine::plain("", Style::default(), q_hit.clone())`。
     - 新增 `bottom_padding(body_h: u16) -> usize { usize::from(body_h / 2) }`，在 `max_scroll` / `body_geometry` / `render_body` / `hit_at` 中统一使用 `virtual_total = lines.len().saturating_add(bottom_padding(body_h))` 计算 `max_scroll = virtual_total.saturating_sub(visible)`，并传给 `widgets::scrollbar::layout`。
2. **T8（自动作废 + `Preview report` 单独撤回 + `/rewind` 恢复）**：
   - `src/db/preview.rs`：
     - 新增 `cancel_pending_previews_by_message(&self, session_id: &str, message_id: &str) -> Result<usize>`：将同会话 `status = 'pending'` 置为 `status = 'cancelled', submitted_at_ms = COALESCE(submitted_at_ms, ?1), submit_message_id = ?2`。
     - 更新 `reconcile_preview_on_rewind`：将 `AND status = 'submitted'` 扩展为 `AND status IN ('submitted', 'cancelled')`（仅针对绑定了已删除 `submit_message_id` 或时间晚于剩余最大消息时间的行解锁回 `pending`）。
   - `src/event/chat/stream_start.rs`：普通用户轮次（`!synthetic_report`）启动前，若当前会话存在 `pending` Preview 且最新用户消息有 `id`，调用 `db.cancel_pending_previews_by_message(&session_id, &user_msg_id)` 并同步标记内存 `pane.lx.preview` 中 `Pending` 轮次为 `mark_cancelled()`。
   - `src/app/state/lx/rewind.rs` + `src/app/update/chat/rewind.rs` + `src/ui/text/agent.rs`：
     - `RewindTargetKind` 新增 `PreviewReport`；`RewindAction` 新增 `RestorePreviewReport`；`RewindPanel::for_preview_report()` 提供两项（`Rewind preview report` / `Cancel`）。
     - `select_latest` 识别最新 `role == "user"` 消息若为 `Preview report`（`message.subagent_reports.iter().any(|r| r.background_kind() == BackgroundResultKind::Preview)`），走 `LatestKind::PreviewReport` → `select_preview_report`（`user_text = String::new()`，避免 raw XML 污染输入框）。
     - `apply_enter` 中 `RewindTargetKind::PreviewReport` 执行 `Effect::ExecuteRewind`（动作 `RestoreCodeAndConversation`，删除该条 `Preview report` 及其后续回复并触发 `reconcile_preview_on_rewind`）。
   - `src/event/chat/rewind.rs`：`handle_rewind_finished` 成功后调用 `super::preview::load_session(state, persistence, pane, &session_id)` 立即刷新内存 `pane.lx.preview`。
3. **T9（`grill-me` → `lx-grill` & `@[refer-skill]` 去路径）**：
   - `src/skills/assets/grill-me/SKILL.md` → `src/skills/assets/lx-grill/SKILL.md`（frontmatter `name: lx-grill`）。
   - `src/skills/system.rs`：更新 `SYSTEM_SKILL_FILES` 注册 `lx-grill/SKILL.md`；新增 `pub fn builtin_skill_body(name: &str) -> Option<&'static str>`（直接从 `SYSTEM_SKILL_FILES` 按 `<name>/SKILL.md` 解析返回正文，零磁盘读取）。
   - `src/app/state/lx/mention.rs` & `src/app/prompt/mention/mod.rs`：`MentionTab::Skills` 确认插入时，若 `skill.source == SkillSource::System`，插入 `@[refer-skill](<skill.name>)` 而非文件系统路径。
   - `src/event/chat/skills.rs`：`reference_blocks` 解析 `ReferKind::Skill` 时优先检查 `crate::skills::builtin_skill_body(&reference.path)`，命中时直接内嵌注入（路径显示 `builtin://<name>`），无需读盘。
   - `assets/settings_skills.js`：只读 `system` skill 在 `#skill-path` 中显示 `Built-in (embedded)`。
4. **T10（嵌套 `lx-native` 同步、`Preview report` 专属 Rewind 提示、无 Preview Toast 与 Daemon `@` 附件即时显示）**：
   - `RewindAction::RestorePreviewReport` 对齐 `/compact`：不依赖文件快照（`reverts_files = false`、`fills_draft = false`、不发 `PrepareRewind`），通过 `notice_kind() -> "delete_only"` 满足 `agent_session_notice` 的 SQLite `CHECK` 约束；`db::chat::rewind::load_notices` 左连接 `agent_rewind_operation` 识别 `action = 'restore_preview_report'`，在界面渲染专属文案 `"Preview submission undone; reopened to re-answer."`（零 DB 迁移）。
   - 嵌套 `lx-native` (`lxc`) 同步：`DaemonEvent::SessionExecutionStarted` / `TurnSubmitted` / `TurnSegmentStarted` 覆盖 `panes_bound_to_lx_preview`（含终端托管的 `lx-native` 窗格）；`/rewind` 完成后通过 `OSC 777;lx-open-preview`（有解锁 `Pending` 轮次带出 `(round_index, call_id)` 自动展开，否则 `__sync__` 静默刷新）触发外层 TUI 强制失效 `preview.loaded` 并入队 `Effect::LoadPreview`。
   - `DaemonEvent::AttentionRaised` 对 `AttentionPrompt::Preview` 跳过 toast 提醒（非阻塞产出仅由右侧 `Preview` Tab 徽标指示）。
   - `src/chat/prepare.rs` 对 `ReferKind::Skill` 优先走 `crate::skills::builtin_skill_body(&reference.path)`，消除内置 skill 读盘报错与标签回退为 `"skill"`。
   - Daemon 协议（`StartTurnResponse`、`TurnSubmitted`、`SessionExecutionStarted`、`TurnSegmentStarted`、`LiveTurnSnapshot`）全链路透传 `user_attachments` 并补齐开轮状态复位，发送 `@` 引用后首帧即在用户消息下方展示。
5. **T11（3 路并行对抗审查与 P1–P3 加固，详见 [`review.md`](./review.md)）**：
   - 提前在 `daemon/coordinator/engine.rs` `pump_chat_streams` 之前挂载 `subagent_report_json`；收紧 `TurnSubmitted` 请求态校验防 SSE 先行结束导致的 `Streaming` 卡死；补齐流中 `Steer` 绕过作废；`mark_preview_cancelled` 使用 `__manual_cancel__` 哨兵防止后续 `/rewind` 误解锁手动取消项；`install_system_skills` 自动清理退役 `.system/grill-me/`；补齐 Web 切语言只读态刷新、`Submitted` 多行答案折行、Preview 多行 `Cut` 剪贴板与 `↑`/`↓` 跨行光标导航，以及滚动条列点击拦截与删空会话清理 `lx.preview`。
