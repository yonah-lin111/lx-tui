# Right Panel Preview (`grill-me`) 详细设计

- **状态**：已合并进 `dev`（合并提交 `9bda12c1`），分支与 worktree 已清理
- **目标目录**：`docs/feature/right-panel-preview-and-global-btw/`
- **关联文档**：[`task.md`](./task.md) · [`review.md`](./review.md)
- **参考规范**：
  - `docs/standards/project-directory-structure.md`
  - `docs/standards/code-writing-standards.md`
  - `docs/standards/tui-design-requirements.md`
  - `/Users/yonah/.lx-dev/skills/grill-me/skill.md`（Matt Pocock Frontier Round 协议）

---

## 1. 背景与已确认边界

### 1.1 背景与目标

`lx` 在执行类似 `grill-me` 的结构化多轮盘问时，若全部混在主对话流里展示，用户在阅读多个 frontier 问题（`Q1..Qn`）、对照推荐答案与示例并逐题作答时体验割裂。因此需要在右侧容器 `src/ui/right_panel/` 新增绑定当前 `lx` 会话（含终端托管的嵌套 `lx-native` / `lxc` 会话）的 `Preview` Tab，并为 `lx` agent 提供可扩展格式的**非阻塞** `preview` 内置工具（首期支持 `grill_me` 格式）。

> **范围变更说明**：早期草案包含右侧全局 `Btw` Tab；经评审确认后，右栏移除全局 `Btw` Tab（保持 5-Tab：`Prompt │ Docs │ Todo │ Preview │ Web`），`lx` 窗格内原有 `/btw` 与 `TaskTab::Btw` 保持不变。

### 1.2 核心决策矩阵

| 决策项 | 最终实现结论 | 关键约束 / 排除范围 |
| :--- | :--- | :--- |
| D1 · Preview 内容边界 | **仅承载新 `preview` 工具输出**（首期 `grill_me`） | **不镜像、不接管**内置 `update_plan` / `approval` / `ask`；数据结构预留 `PreviewPayload` 枚举扩展位 |
| D2 · `grill-me` 非阻塞协议 | **发布即返回 + 提交自动唤醒主 Agent** | `preview` 仅在嵌套 `lx-tui`/`lxc`（`LX_TUI_PANE=1`）暴露；工具调用立即落库并广播到右栏，返回发布回执让主 Agent 结束本轮；用户在右栏作答并点击 `Submit Round` 后锁定为只读，自动以 `<preview-result>` + `▲ Preview report · submitted` 唤醒主会话 |
| D3 · 持久化与 `/rewind` | **SQLite v51（`agent_preview_item`，含 `submit_message_id`）** | 按 `(session_id, call_id)` 存盘；新轮次到达自动作废同会话旧 `Pending` 轮次为 `Cancelled`（折叠）；`/rewind` 级联删除被撤回发布轮次，并解锁被撤回提交轮次回到 `Pending` 且预填上次答案草稿 |
| D4 · 右栏布局与交互 | **纯鼠标点选 + 多行暗底输入框 + 选区复制** | 顶部无 `Tab`/`↑`/`↓` 面板级快捷键与快捷键提示行、无 `Cancel` 按钮、无切题自动滚动、无选项行背景高亮；滚轮钳制在 `0..=max_scroll`；仅展开的 `Pending` 轮次显示底栏 `Accept All` + `Submit Round`；支持拖拽/双击/三击选区与 `Cmd/Ctrl+C` 复制 |
| D5 · 主对话流集成 | **独立紧凑卡片 + 无按钮整行跳转（含跨进程 OSC 777）** | `preview` 排除出工具大折叠与同名工具合并组，固定 2 行展示且不露原始 JSON；`■ Preview` 与 `▲ Preview report` 图标和标题严格同色；点击链接行在原生 `PaneView::Lx` 内直接跳转，在嵌套 `lxc` 终端中经 `OSC 777;lx-open-preview;<round>|<call_id>` 通知外层 `lx-tui` 展开对应轮次 |

---

## 2. 总体架构与模块拆分

严格遵守单向数据流（`input/` → `event/` → `app/` → `ui/`）与单文件 `< 1000` 行约束：

| 模块层 | 核心文件 | 职责 |
| :--- | :--- | :--- |
| **DB** | `src/db/migration/v51_preview_and_global_btw.rs`、`src/db/preview.rs`、`src/db/chat/rewind.rs` | `agent_preview_item` 表及 `submit_message_id` 列；`IMMEDIATE` 写事务 CRUD（发布自动作废旧 pending、锁定提交、绑定提交消息 ID、`/rewind` 对账） |
| **Tools** | `src/chat/tools/preview.rs`、`src/chat/tools/schema.rs`、`src/chat/agent/mod.rs`、`src/chat/agent/report.rs` | `PREVIEW_TOOL = "preview"`、`PreviewPayload::GrillMe`、严格参数校验、`format_published_for_model` / `format_wakeup_report` / `format_report_for_ui`、`SubagentReportView::preview_report` |
| **Loop & Daemon** | `src/chat/agent_loop/mod.rs`、`src/daemon/coordinator.rs`、`src/daemon/coordinator/engine.rs`、`src/daemon/protocol.rs` | `AgentHostRequest::PreviewPrompt` 非阻塞发布；Daemon 通过非阻塞事件广播通知客户端（不挂 `pending_attentions`，不误报 `NeedsInput`），回合提交后挂载 `subagent_report_json` 并绑定 `submit_message_id` |
| **State & Update** | `src/app/state/lx/preview.rs`、`src/app/update/preview.rs`、`src/app/update/right_panel.rs`、`src/app/update/pane/runtime.rs` | `LxPreviewState`、`PreviewRoundState`、`pending_open_round`/`pending_open_call_id`、只读锁定不变量、回滚解锁预填草稿、跨进程 OSC 消费 |
| **Event & Input** | `src/event/chat/preview.rs`、`src/event/daemon.rs`、`src/event/input.rs`、`src/event/mouse/{press,drag,wheel}.rs`、`src/event/standalone_osc.rs`、`src/terminal/mod.rs` | 自动回填（`sync_active_pane`）、Standalone/Daemon 双模式提交与忙态保护、粘贴路由、选区拖拽/释放与 `Cmd/Ctrl+C` 复制、`OSC 777;lx-open-preview` 发射与解析 |
| **UI** | `src/ui/right_panel/{mod,preview}.rs`、`src/ui/right_panel/preview/selection.rs`、`src/ui/text/preview.rs`、`src/ui/main_content/lx/history/{tool/preview,report}.rs` | 5-Tab 顶栏 + 琥珀 `?` 徽标；顶边 `▂` 卡片流、3 列缩进、`Question N` + 右上 `[✓]`/`[○]`、黄粗标题、`Recommended:`/`Example:`/`Answer:`、多行暗底输入框、选区高亮与复制；主对话流紧凑卡片与可折叠 `▲ Preview report` |

---

## 3. SQLite Schema v51 与生命周期不变量

### 3.1 `agent_preview_item` 表

```sql
CREATE TABLE IF NOT EXISTS agent_preview_item (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id        TEXT    NOT NULL,
    call_id           TEXT    NOT NULL UNIQUE,
    format            TEXT    NOT NULL,
    round_index       INTEGER NOT NULL DEFAULT 1,
    title             TEXT    NOT NULL DEFAULT '',
    payload_json      TEXT    NOT NULL,
    answers_json      TEXT,
    status            TEXT    NOT NULL DEFAULT 'pending'
                      CHECK (status IN ('pending', 'submitted', 'cancelled')),
    created_at_ms     INTEGER NOT NULL,
    submitted_at_ms   INTEGER,
    submit_message_id TEXT,
    FOREIGN KEY (session_id) REFERENCES chat_session(id) ON DELETE CASCADE
);
```

- 已有 v51 库通过 `ensure_preview_submit_message_column()` 幂等补齐 `submit_message_id` 列，不递增 `SCHEMA_VERSION`。
- 全部写操作统一使用 `self.write_transaction()`（`TransactionBehavior::Immediate`），避免并发下 `SQLITE_BUSY_SNAPSHOT`。

### 3.2 关键状态流转

1. **新轮次到达**：`insert_preview_pending` 在同一写事务内将同会话此前所有 `status = 'pending'` 记录置为 `cancelled`，再插入新轮次（`round_index` 递增），UI 同步将旧 `Pending` 折叠作废。
2. **提交与唤醒**：
   - 先校验目标会话非忙态（避免先锁库后唤醒被拒导致答案丢失）；
   - 原子执行 `lock_preview_submitted`（`WHERE call_id = ? AND status = 'pending'`）；
   - 生成 `<preview-result>` 提示词 + 人类可读编号 Q&A 的 `▲ Preview report`（`subagent_report_json`），以当前会话所选模型发起唤醒回合，并在用户消息落库后调用 `bind_preview_submit_message`。
3. **`/rewind` 对账（`reconcile_preview_on_rewind`）**：
   - 发布该轮次的工具调用 `call_id` 已被级联删除 → 删除对应 `agent_preview_item`；
   - 发布轮次仍存在但 `submit_message_id` 对应的提交消息已消失 → 将该轮次从 `submitted` 解锁回 `pending`，保留 `answers_json` 供 UI 预填为可编辑草稿；
   - 已作废的 `cancelled` 轮次不复活。

---

## 4. UI 布局与交互规格

### 4.1 顶栏（5-Tab）

- 顺序：`Prompt │ Docs │ Todo │ Preview │ Web`（尾部依次丢弃）。
- 当当前激活 `lx` / 嵌套 `lx-native` 窗格存在 `Pending` 轮次时，`Preview` 标签显示琥珀色 `?` 徽标（`Preview ?`）。

### 4.2 Preview 内容区排版

- **两段式折行 Round 头**：`▾ Round N · x/y status` + 完整标题自动折行；首个题卡紧贴 Round 头下方（无顶部空行），题卡间空 1 行。
- **3 列缩进对齐**：题卡内容与 `Round` 文字左对齐（`▾` 右侧）；仅顶边绘制 `▂` 分隔线（激活题为琥珀色 `Color::Indexed(173)`，非激活为 muted）。
- **题卡内部**：
  - 首行：`Question N`（muted 粗体）+ 右上角单个 `[✓]` / `[○]` 徽标；
  - 次行：黄粗 `title`；
  - 正文：Markdown 折行渲染；
  - `Recommended:` / `Example:` / `Answer:` 标签采用 muted 粗体（无 `→` 箭头）；
  - 自定义回答框：全宽 `style::modal_input()` 暗底多行输入框，支持 `Enter` 换行、`overlay_text_edit_key` 编辑快捷键及粘贴；满宽行尾时自动折到下一行行首显示硬件光标。
- **底栏**：仅当存在展开的 `Pending` 轮次时显示 `Accept All` 与 `Submit Round`（无 `Cancel` 按钮）。
- **文本选区**：支持鼠标拖拽选区、双击选词、三击选行、`Cmd/Ctrl+C` 复制、`Esc` 清除选区；切走 Tab 自动清理选区。

### 4.3 `lx` 对话流卡片与跨进程跳转

- `preview` 工具调用排除出工具大折叠与同名工具合并组，固定渲染 2 行（`■ Preview` + `  └─ Round N · Title · K questions`），图标与动词经 `header::header_with_verb` 严格同色。
- `▲ Preview report` 图标与动词严格同色，移除独立跳转按钮，点击 `├─ preview · Round N ...` 整行即可跳转。
- 嵌套 `lxc`（`standalone_lx && nested_in_tui`）点击链接行时发射 `OSC 777;lx-open-preview;<round>|<call_id>`，外层 `lx-tui` 仅在目标窗格为当前激活窗格时消费并展开右侧 `Preview` 定位到目标轮次（含 `pending_open_round` / `pending_open_call_id` 抗异步加载竞态）。
