# Right Panel Preview (`grill-me`) 与全局 BTW 详细设计

- **状态**：待审核（Approved 后进入编码）
- **目标目录**：`docs/feature/right-panel-preview-and-global-btw/`
- **关联文档**：[`task.md`](./task.md)
- **参考规范**：
  - `docs/standards/project-directory-structure.md`
  - `docs/standards/code-writing-standards.md`
  - `docs/standards/tui-design-requirements.md`
  - `/Users/yonah/.lx-dev/skills/grill-me/skill.md`（Matt Pocock Frontier Round 协议）

---

## 1. 背景与已确认边界（Grill-Me 决策记录）

### 1.1 背景与目标

1. **`Preview` Tab 与 `preview` 工具**：`lx` 在执行类似 `grill-me` 的结构化多轮盘问时，若全部混在主对话流里展示，用户在阅读多个 frontier 问题（`Q1..Qn`）、对照推荐答案与示例并逐题作答时体验割裂。因此需要在右侧容器 `src/ui/right_panel/` 新增绑定当前 `lx` 会话的 `Preview` Tab，并为 `lx` agent 提供可扩展格式的 `preview` 内置工具（首期支持 `grill_me` 格式），用户在 `Preview` 中作答确认后返回给 agent，并立即锁定为不可二次编辑的只读查阅记录。
2. **右侧全局 `Btw` Tab**：现有 `/btw` 寄生在单个 `lx` 窗格内部的 `TaskTab::Btw` 下，强依赖 `lx` SQLite 的 `parent_session_id` 与 `qa_anchor_id`，外部终端 Agent（`Claude` / `Codex` / `OpenCode` / `Antigravity`）无法使用。本期在右侧容器新增全局 `Btw` Tab，自动跟随当前激活窗格，统一通过 `lx` 模型与只读工具面 `ToolSurface::Btw` 为全部 5 种受支持 Agent 提供旁路问答。

### 1.2 已确认决策矩阵

| 决策项 | 已确认结论 | 关键约束 / 排除范围 |
| :--- | :--- | :--- |
| D1 · Preview 内容边界 | **仅承载新 `preview` 工具输出**（首期 `grill_me`） | **不镜像、不接管**现有内置 `update_plan` / `approval` / `ask` 组件；数据结构预留 `PreviewFormat` 枚举以便后续扩展其他格式 |
| D2 · `grill-me` 协议与阻塞 | **Matt Pocock Frontier 多题轮次 + `oneshot::channel` 挂起** | 单次 `preview` 调用传入一轮 `Q1..Qn`（`id`/`title`/`body`/`recommended`/`example`/`options?`）；提交前可在题间自由修改；统一 `Submit` 或 `Accept All` 回传 `tool_result` 并**整轮永久锁定只读** |
| D3 · 持久化策略 | **落盘 SQLite（`SCHEMA_VERSION`: 50 → 51）** | 新增 `agent_preview_item` 表按 `(session_id, call_id)` 存盘；启动恢复将未提交的遗留挂起项标记为 `cancelled`（只读） |
| D4 · 到达提醒与焦点策略 | **不强抢焦点，徽标 + 主窗格工具卡片直达** | 右栏顶边框 `Preview` Tab 亮起琥珀 `?`；主窗格 `preview` 工具卡片显示 `Waiting in Preview`，点击展开右栏并切到 `Preview`；不打断用户正在编辑的 `Prompt` / `Docs` |
| D5 · 全局 `Btw` 范围 | **本期同步落地，接入全部 5 种 Agent** | 支持 `Lx`（复用现有 SQLite 线程）+ `Claude` / `Codex` / `OpenCode` / `Antigravity`（原生会话只读解析 + 终端滚屏缓冲兜底 + 无会话工作区降级） |
| D6 · 与 `lx` 原 `TaskTab::Btw` 关系 | **双视图并存、共享 `lx` 底层 BTW 线程** | 保留 `lx` 窗格内原有 `TaskTab::Btw` 与 `/btw` 交互不动；右栏全局 `Btw` 对 `lx` 窗格复用同一套线程数据，对外部 Agent 新增扩展归属键 |
| D7 · 选定字符布局方案 | **`TopBar-1` + `Preview-A` + `Btw-1`** | 顶栏 `Prompt │ Docs │ Todo │ Preview │ Btw │ Web`（尾部依次丢弃）；Preview 折叠历史时间线 + 当前轮次卡片流；Btw 顶部目标胶囊 + Chat-First 直聊（右上角 `[List]` 切历史） |

---

## 2. 总体架构与模块拆分

严格遵守单向数据流（`input/` → `event/` → `app/` → `ui/`）与**单文件 `< 1000` 行红线**，按职责拆分模块如下：

### 2.1 文件改动与新建矩阵

| 模块层 | 文件路径 | 类型 | 核心职责 | 预估行数 |
| :--- | :--- | :--- | :--- | :--- |
| **DB** | `src/db/mod.rs` | 修改 | `SCHEMA_VERSION` 50 → 51，暴露 `pub mod preview;` | ~20 |
| **DB** | `src/db/migration/schema/recent.rs`（及 `migration/mod.rs`） | 修改 | v51 迁移：建表 `agent_preview_item`，扩展 `agent_btw_thread` 外部目标列与索引 | ~95 |
| **DB** | `src/db/preview.rs` | 新建 | `PreviewItemRecord` CRUD（insert pending / lock submitted / mark cancelled / list by session / startup recover） | ~260 |
| **DB** | `src/db/chat/btw.rs`（现有 BTW 持久化模块） | 修改 | 新增按 `(target_kind, target_session_id, workspace_key)` 读写全局/外部 BTW 线程接口 | ~140 |
| **DB** | `src/db/external_agents.rs` | 修改 | 新增 OpenCode / Antigravity 单会话消息只读查询函数（复用 `open_read_only`） | ~160 |
| **Tools** | `src/chat/tools/preview.rs` | 新建 | `PREVIEW_TOOL = "preview"`、`PreviewFormat`、`GrillMeRound`、`GrillMeQuestion`、`PreviewSubmission`、参数校验与 JSON 结果格式化 | ~320 |
| **Tools** | `src/chat/tools/schema.rs` | 修改 | `TOOLS` 数组 19 → 20，注册 `preview` 工具英文描述与严格 JSON Schema | ~90 |
| **Tools** | `src/chat/agent/mod.rs` | 修改 | `MAIN_TOOLS` / `HYBRID_MAIN_TOOLS` 加入 `"preview"`（`EXEC_MAIN_TOOLS` / `BTW_TOOLS` / subagent 不暴露） | ~15 |
| **Loop** | `src/chat/agent_loop/mod.rs` | 修改 | `AgentHostRequest::PreviewPrompt`、`AgentHost::preview_prompt()`、`run_agent_turn` 拦截 `"preview"` | ~75 |
| **BTW** | `src/chat/btw/external_reader.rs` | 新建 | `BtwContextSource`、`ExternalMessageEntry`；只读解析 Claude JSONL / Codex JSONL / OpenCode SQLite / Antigravity SQLite+JSONL + 终端文本兜底 | ~420 |
| **BTW** | `src/chat/btw/reference.rs` | 修改 | 新增 `build_external_reference()` 生成带预算两级裁剪的 `<external-agent-context>` | ~150 |
| **State** | `src/app/state/interaction.rs` | 修改 | `RightTab` 新增 `Preview`、`Btw`；`FocusedContainer` 新增 `Preview`、`Btw` | ~25 |
| **State** | `src/app/state/lx/preview.rs` | 新建 | `LxPreviewState`、`PreviewRoundView`、`GrillMeDraft`、`QuestionDraft`、只读锁定不变量与折叠状态 | ~340 |
| **State** | `src/app/state/right_btw.rs` | 新建 | `RightBtwState`、`GlobalBtwTarget`、`GlobalBtwSourceKind`、`RightBtwMode`（Chat / List） | ~280 |
| **State** | `src/app/state.rs` & `src/app/effects.rs` | 修改 | `AppState` 挂载 `right_btw: RightBtwState`；`Lx` 挂载 `preview: LxPreviewState`；新增 `Effect::SubmitPreview` / `CancelPreview` / `LoadPreview` / `SendGlobalBtw` / `LoadGlobalBtw` | ~90 |
| **Update** | `src/app/update/right_panel.rs` | 修改 | `select_right_tab` / `focus_right_tab` 支持 `Preview` & `Btw`，切入时触发按需加载与目标同步 | ~70 |
| **Update** | `src/app/update/preview.rs` | 新建 | `Preview` 编辑态操作（切题、Accept Rec、Accept All、编辑输入、提交校验、锁定只读、折叠切换、禁止修改已锁定项） | ~350 |
| **Update** | `src/app/update/right_btw.rs` | 新建 | 全局 `Btw` 目标解析（跟随 `active_pane()` 或 `[Pin]`）、Chat/List 切换、发送/取消/流式事件归并 | ~320 |
| **Event** | `src/event/chat/preview.rs` | 新建 | `PendingPreview`（持有 `oneshot::Sender`）、请求入队落库、用户提交/取消唤醒 `agent_loop`、会话加载与启动恢复 | ~280 |
| **Event** | `src/event/chat/right_btw.rs` | 新建 | 后台 `spawn_blocking` 读取外部 Agent 原生会话 + 启动 `ToolSurface::Btw` 模型流并回投 `AppEvent` | ~340 |
| **Event** | `src/event/chat/host.rs` & `src/daemon/coordinator/engine.rs` | 修改 | 透传 `AgentHostRequest::PreviewPrompt`；Daemon 模式映射为扩展 `AttentionPrompt::Preview` | ~80 |
| **UI** | `src/ui/text/workspace.rs` & `src/ui/text/preview.rs` & `src/ui/text/btw.rs` | 修改/新建 | 全部英文常量（`RIGHT_TAB_PREVIEW_LABEL = "Preview"`、`RIGHT_TAB_BTW_LABEL = "Btw"` 及 Preview/Btw 按钮/空态文案） | ~120 |
| **UI** | `src/ui/right_panel/mod.rs` | 修改 | `TopBar-1` 6-Tab 顺序、尾部降级、`Preview ?` 琥珀徽标绘制、路由至 `preview::render` / `btw::render` | ~90 |
| **UI** | `src/ui/right_panel/preview.rs` + `preview/layout.rs` | 新建 | `Preview-A` 渲染：顶栏、折叠历史轮次、展开只读视图、当前轮次 `Q1..Qn` 卡片流、内联输入与光标、底栏按钮与命中几何 | ~650 |
| **UI** | `src/ui/right_panel/btw.rs` | 新建 | `Btw-1` 渲染：目标胶囊（`[Native]`/`[Term]`/`[Workspace]`/`[Pin]`/`[List]`）、Chat-First 对话流、List 切换视图、底部输入框与光标 | ~480 |
| **UI** | `src/ui/main_content/lx/history/tool/` | 修改 | `preview` 工具卡片显示 `Waiting in Preview` / `Submitted (N/N)` / `Cancelled`，支持点击跳转右侧 `Preview` | ~70 |
| **Input** | `src/input/mod.rs` & `src/event/input.rs` & `src/event/mouse/` | 修改 | `FocusedContainer::Preview` / `Btw` 键鼠路由、滚轮滚动、拖拽选区与复制、主窗格工具卡片点击直达 | ~240 |

### 2.2 端到端数据流图

#### A. `preview` 工具（`grill-me`）挂起与只读锁定链路

```text
  LLM tool_call("preview", { format: "grill_me", round, questions: [Q1..Qn] })
       │
       ▼
  chat/agent_loop/mod.rs :: run_agent_turn
       ├─ chat/tools/preview.rs :: parse_preview_input()  [严格校验失败 → 立即返回 tool_error]
       └─ host.preview_prompt(call_id, payload)           [创建 oneshot::channel 并 .await]
            │
            ▼ AgentHostEvent::PreviewPrompt
  event/chat/preview.rs :: request()
       ├─ db::preview::insert_pending(session_id, call_id, round, json)
       ├─ streams.previews.insert(call_id, PendingPreview { reply })
       └─ pane.lx.preview.push_pending(round_view)        [RightTab::Preview 顶栏亮起琥珀 ?]
            │
            ▼ 用户点击 Preview ? 或主窗格工具卡片
  ui/right_panel/preview.rs (Preview-A 纯渲染)
       ├─ 用户在 Q1..Qn 间自由 Accept Rec / 编辑文本 (app/update/preview.rs)
       └─ 点击 [Submit Round] / [Accept All]
            │
            ▼ Effect::SubmitPreview { pane, session_id, call_id, answers }
  event/chat/preview.rs :: submit()
       ├─ db::preview::mark_submitted(call_id, answers_json, submitted_at)
       ├─ pane.lx.preview.lock_submitted(call_id, answers) [status = Submitted, 永久只读]
       └─ reply.send(Ok(PreviewOutcome::Submitted(answers)))
            │
            ▼ 唤醒 run_agent_turn
  LLM 收到结构化 JSON tool_result → 计算下一轮 frontier → 下次调用追加 Round N+1
```

#### B. 右侧全局 `Btw` 多 Agent 上下文链路

```text
  Active Pane (Lx / Claude / Codex / OpenCode / Antigravity / Plain Terminal)
       │
       ▼ app/update/right_btw.rs :: resolve_target(state)
  GlobalBtwTarget { pane_id, kind, session_id, workspace_cwd, pinned }
       │
       ├─ kind == AgentKind::Lx (PaneView::Lx)
       │    └─ 共享现有 LxBtw 线程 (agent_btw_thread, parent_session_id)
       │       走现有 chat/btw/reference.rs :: build_reference()
       │
       └─ kind in {Claude, Codex, OpenCode, Antigravity} 或终端窗格
            └─ spawn_blocking: chat/btw/external_reader.rs :: load_external_context()
                 ├─ 1) 优先原生会话只读解析 → ContextOrigin::Native
                 │     • Claude:      ~/.claude/projects/<enc>/<sid>.jsonl
                 │     • Codex:       ~/.codex/sessions/**/rollout-*<sid>*.jsonl
                 │     • OpenCode:    ~/.local/share/opencode/opencode.db (SQLite RO)
                 │     • Antigravity: ~/.gemini/antigravity-cli/conversation_summaries.db + history.jsonl
                 ├─ 2) 原生文件不可达/未绑定 session → 读取 Pane.terminal 尾部快照 → ContextOrigin::Terminal
                 └─ 3) 无有效终端内容 → 工作区只读降级 → ContextOrigin::Workspace
                      │
                      ▼ chat/btw/reference.rs :: build_external_reference()
            <external-agent-context> (两级动态预算裁剪)
                      │
                      ▼ 复用 lx 已配置模型 + ToolSurface::Btw (read / search / curr_time)
            流式回投 AppEvent::RightBtw → ui/right_panel/btw.rs (Btw-1)
```

---

## 3. SQLite Schema v51 迁移与持久层设计

### 3.1 Schema 升级（`SCHEMA_VERSION: 50 -> 51`）

在 `src/db/mod.rs` 将 `pub const SCHEMA_VERSION: i64 = 51;`，在 `src/db/migration/schema/recent.rs` 新增 `MIGRATION_V51`（仅增表与 `ALTER TABLE ADD COLUMN`，**不执行整表重建**，零数据丢失风险）：

```sql
-- 1. Preview 持久化表：按 lx session_id + tool call_id 绑定
CREATE TABLE IF NOT EXISTS agent_preview_item (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id        TEXT    NOT NULL,
    call_id           TEXT    NOT NULL UNIQUE,
    format            TEXT    NOT NULL,              -- 'grill_me' (预留扩展)
    round_index       INTEGER NOT NULL DEFAULT 1,    -- 会话内递增轮次号
    title             TEXT    NOT NULL DEFAULT '',
    payload_json      TEXT    NOT NULL,              -- 序列化后的 PreviewPayload (如 GrillMeRound)
    answers_json      TEXT,                          -- 用户提交后的序列化答案 (NULL = 未提交)
    status            TEXT    NOT NULL DEFAULT 'pending'
                      CHECK (status IN ('pending', 'submitted', 'cancelled')),
    created_at_ms     INTEGER NOT NULL,
    submitted_at_ms   INTEGER,
    FOREIGN KEY (session_id) REFERENCES chat_session(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_agent_preview_session_order
    ON agent_preview_item (session_id, id ASC);

-- 2. 扩展 agent_btw_thread 支持外部 Agent 与工作区级全局 BTW
--    既有 lx 记录默认 target_kind = 'lx'，完全向后兼容原有查询
ALTER TABLE agent_btw_thread ADD COLUMN target_kind TEXT NOT NULL DEFAULT 'lx';
ALTER TABLE agent_btw_thread ADD COLUMN target_session_id TEXT NOT NULL DEFAULT '';
ALTER TABLE agent_btw_thread ADD COLUMN workspace_key TEXT NOT NULL DEFAULT '';
ALTER TABLE agent_btw_thread ADD COLUMN context_origin TEXT NOT NULL DEFAULT 'native';

CREATE INDEX IF NOT EXISTS idx_agent_btw_global_target
    ON agent_btw_thread (target_kind, target_session_id, updated_at_ms DESC);

CREATE INDEX IF NOT EXISTS idx_agent_btw_workspace
    ON agent_btw_thread (workspace_key, updated_at_ms DESC);
```

> **重要兼容性约束**：既有 `agent_btw_thread.parent_session_id` 若带 `FOREIGN KEY REFERENCES chat_session(id)`，则外部 Agent BTW 在插入时需检查外键约束。实施前需核实 `agent_btw_thread` 现有 DDL：若 `parent_session_id` 为 `NOT NULL` 外键，则新建独立轻量表 `external_btw_thread`（与 `agent_btw_thread` 同构但无 `chat_session` 外键，复共同的 `child_session_id` 存消息），避免对 `agent_btw_thread` 做整表重建；设计上优先采用**零重建方案**（若 `parent_session_id` 无外键则 `ALTER TABLE`，若有外键则新增 `external_btw_thread` 表，对外由 `db::chat::btw` 统一封装 `GlobalBtwThreadRow`）。

### 3.2 `src/db/preview.rs` 关键数据结构与接口

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewStatus {
    Pending,
    Submitted,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewItemRecord {
    pub id: i64,
    pub session_id: String,
    pub call_id: String,
    pub format: String,
    pub round_index: u32,
    pub title: String,
    pub payload_json: String,
    pub answers_json: Option<String>,
    pub status: PreviewStatus,
    pub created_at_ms: i64,
    pub submitted_at_ms: Option<i64>,
}

/// 插入新挂起的 Preview 轮次（幂等：call_id 冲突时返回已有记录）。
pub fn insert_pending(
    conn: &Connection,
    session_id: &str,
    call_id: &str,
    format: &str,
    title: &str,
    payload_json: &str,
    now_ms: i64,
) -> Result<PreviewItemRecord, DbError>;

/// 原子锁定为已提交状态（严格校验 WHERE call_id = ? AND status = 'pending'，
/// 防止二次编辑或重复提交；受影响行数为 0 返回 DbError::PreviewAlreadyLocked）。
pub fn lock_submitted(
    conn: &Connection,
    call_id: &str,
    answers_json: &str,
    now_ms: i64,
) -> Result<bool, DbError>;

/// 取消挂起项（用户点 Cancel / Esc / 切会话 / 关闭窗格）。
pub fn mark_cancelled(conn: &Connection, call_id: &str, now_ms: i64) -> Result<bool, DbError>;

/// 按 session_id 顺序加载全部 Preview 历史（供切窗格/恢复会话渲染）。
pub fn list_by_session(conn: &Connection, session_id: &str) -> Result<Vec<PreviewItemRecord>, DbError>;

/// 启动恢复：将进程异常退出遗留的所有 `status = 'pending'` 记录批量转为 `cancelled`。
pub fn recover_stale_pending(conn: &Connection, now_ms: i64) -> Result<usize, DbError>;
```

---

## 4. `preview` 工具协议与 `agent_loop` 挂起设计

### 4.1 `src/chat/tools/preview.rs` 核心模型与约束常量

所有校验常量与 `src/chat/tools/schema.rs` 共享同一来源：

```rust
pub const PREVIEW_TOOL: &str = "preview";

pub const MAX_PREVIEW_TITLE_CHARS: usize = 120;
pub const MAX_GRILL_QUESTIONS: usize = 12;
pub const MAX_GRILL_ID_CHARS: usize = 32;
pub const MAX_GRILL_TITLE_CHARS: usize = 160;
pub const MAX_GRILL_BODY_CHARS: usize = 4_000;
pub const MAX_GRILL_REC_CHARS: usize = 1_500;
pub const MAX_GRILL_EXAMPLE_CHARS: usize = 2_000;
pub const MAX_GRILL_OPTIONS: usize = 6;
pub const MAX_GRILL_OPTION_CHARS: usize = 240;
pub const MAX_ANSWER_CHARS: usize = 4_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "format", rename_all = "snake_case")]
pub enum PreviewPayload {
    GrillMe(GrillMeRoundPayload),
    // 后续扩展位：MarkdownDoc / DiffReview / PlanChecklist 等
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrillMeRoundPayload {
    /// 可选轮次标题（默认渲染为 "Round N"）。
    #[serde(default)]
    pub title: String,
    /// 当前 frontier 的全部问题（1..=12 题）。
    pub questions: Vec<GrillMeQuestion>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrillMeQuestion {
    /// 题号标识（如 "Q1", "Q2"；去重校验）。
    pub id: String,
    /// 简短问题标题。
    pub title: String,
    /// 问题正文（支持多段 Markdown / 选项说明）。
    pub body: String,
    /// 推荐答案（按 grill-me 规范：回答 "yes" 即采纳此项）。
    pub recommended: String,
    /// 具体示例（💡 Example）。
    #[serde(default)]
    pub example: Option<String>,
    /// 可选预设选项列表（提供时在 UI 显示快捷点选胶囊）。
    #[serde(default)]
    pub options: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrillMeAnswer {
    pub id: String,
    pub accepted_recommended: bool,
    pub answer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PreviewSubmission {
    pub format: String,
    pub round_index: u32,
    pub answers: Vec<GrillMeAnswer>,
}
```

### 4.2 JSON Schema 与英文提示词（`src/chat/tools/schema.rs`）

- 工具名：`preview`
- 工具描述（英文，严格遵循规范）：
  > `"Display structured interactive content in the right-panel Preview tab bound to the current lx session and wait for the user's response. Currently supports format=\"grill_me\" for multi-question frontier interview rounds (each question with id, title, body, recommended answer, optional example, and optional choices). The tool suspends until the user submits the round; once submitted, the round is permanently locked read-only and all answers are returned as structured JSON."`
- `additionalProperties: false`，必填 `["format", "questions"]`（当 `format == "grill_me"`）。
- `ToolSurface` 暴露范围：仅 `ToolSurface::Main` 与 `ToolSurface::HybridMain`；**不暴露**给 `ExecMain`（无头 CLI）、`Btw` 及任何 Subagent 角色。

### 4.3 `agent_loop` 拦截与挂起（`src/chat/agent_loop/mod.rs`）

在 `AgentHostRequest` 中新增变体（与 `AskUser` 完全对称）：

```rust
PreviewPrompt {
    call_id: String,
    payload: PreviewPayload,
    reply: oneshot::Sender<Result<PreviewSubmission, HostError>>,
},
```

在 `run_agent_turn` 的工具分发链中，紧随 `ASK_TOOL` 分支之后新增：

```rust
if call.name == crate::chat::tools::preview::PREVIEW_TOOL {
    match crate::chat::tools::preview::parse_preview_input(&call.arguments) {
        Ok(payload) => match host.preview_prompt(call.id.clone(), payload).await {
            Ok(submission) => {
                let output = crate::chat::tools::preview::format_submission_result(&submission);
                finish_tool_ok(call, output)
            }
            Err(HostError::Cancelled) => {
                finish_tool_error(call, "User cancelled the preview response.")
            }
            Err(err) => finish_tool_error(call, &err.to_string()),
        },
        Err(msg) => finish_tool_error(call, &msg),
    }
}
```

- **Daemon 模式兼容**：`src/daemon/coordinator/engine.rs` 将 `AgentHostRequest::PreviewPrompt` 桥接至 `AttentionPrompt::Preview { call_id, payload_json }` 与 `AttentionReply::Preview { answers_json }`，确保 Daemon 与独立模式行为完全一致。

---

## 5. 右侧全局 `Btw` 多 Agent 上下文源设计

### 5.1 上下文源抽象（`src/chat/btw/external_reader.rs`）

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextOrigin {
    /// 成功读取到外部 Agent 的原生持久化会话记录。
    Native,
    /// 原生会话不可达或未绑定 session，回退读取终端滚屏文本快照。
    Terminal,
    /// 无有效会话或终端输出，仅以工作区路径提供只读问答。
    Workspace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalMessageEntry {
    pub role: String,       // "user" | "assistant" | "tool"
    pub text: String,
    pub timestamp_ms: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct ExternalAgentContext {
    pub kind: AgentKind,
    pub session_id: Option<String>,
    pub origin: ContextOrigin,
    pub source_label: String, // e.g. "claude JSONL" / "terminal buffer" / "workspace"
    pub messages: Vec<ExternalMessageEntry>,
    pub terminal_tail: Option<String>,
}
```

### 5.2 五种受支持 Agent 的原生只读解析策略

复用 `src/agent_session/discovery.rs` 已验证的路径约定与 `src/db/external_agents.rs` 的 `SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX` 规则（全部在 `tokio::task::spawn_blocking` 中执行，**严禁阻塞事件循环或写入外部文件**）：

1. **`AgentKind::Lx`**（主窗格为 `PaneView::Lx`）：
   - 直接复用 `lx` 现有 `agent_btw_thread` 线程与 `chat::btw::reference::build_reference()`，与窗格内 `TaskTab::Btw` 共享同一套线程数据与 DB 存储。
2. **`AgentKind::Claude`**：
   - 定位 `~/.claude/projects/<encoded-cwd>/<session_id>.jsonl`（若 cwd 编码不匹配则按 `session_id` 在 `~/.claude/projects/*/<session_id>.jsonl` 精确查找）；
   - 流式倒序/尾部读取最近 `MAX_EXTERNAL_FILE_BYTES = 2 MiB`，解析 JSONL 中 `type == "user" | "assistant"` 的 `message.content`（兼容字符串与 content block 数组，提取 `text` 与精简 `tool_use` 名称摘要）。
3. **`AgentKind::Codex`**：
   - 在 `~/.codex/sessions/` 下按 `session_id` 定位对应 `rollout-*.jsonl`（优先复用 `discovery` 扫描上限 `MAX_CODEX_SCAN_FILES`）；
   - 尾部读取解析 `response_item` / `event_msg` 中的 `user_message`、`agent_message`、`function_call` 摘要。
4. **`AgentKind::OpenCode`**：
   - 只读打开 `~/.local/share/opencode/opencode.db`（`busy_timeout(200ms)`）；
   - 在 `src/db/external_agents.rs` 新增 `read_opencode_messages_at(db_path, session_id, limit)`，查询 `message` / `part` 表（按 `PRAGMA table_info` 自适应列名以兼容 OpenCode 版本演进）提取最近 N 条 user/assistant 正文。
5. **`AgentKind::Antigravity`**：
   - 只读打开 `~/.gemini/antigravity-cli/conversation_summaries.db` 读取该会话摘要与标题，并结合 `~/.gemini/antigravity-cli/history.jsonl` 中匹配 `session_id` 的交互记录；若明细不足自动附加终端尾部快照补齐上下文。
6. **兜底降级链（`Native` → `Terminal` → `Workspace`）**：
   - 若外部进程未绑定 `session_id`、文件刚创建尚未落盘、或解析结果为空，自动调用 `Pane.terminal` 读取去 ANSI 后的最近 `200` 行可见/滚屏文本，标记 `ContextOrigin::Terminal`；
   - 若窗格是空白终端或 Placeholder，降级为 `ContextOrigin::Workspace`，仍允许用户针对当前工作区使用 `read` / `search` / `curr_time` 发起只读 BTW 问答。

### 5.3 `<external-agent-context>` 预算裁剪（`src/chat/btw/reference.rs`）

复用现有 `compute_reference_budget_chars(context_limit, fixed_prompt_chars)`，新增 `build_external_reference()`：
- XML 包裹结构：
  ```xml
  <external-agent-context agent="claude" session-id="ses_8f2a" origin="native">
  <agent-messages>
    <msg role="user">...</msg>
    <msg role="assistant">...</msg>
  </agent-messages>
  <btw-history>...</btw-history>
  </external-agent-context>
  ```
- 复用防注入转义 `neutralize_btw_wrapper_tags()` 与两级降级（先压 tool 摘要，再从最旧消息整条裁剪，确保永不切碎 XML 标签）。

---

## 6. 状态层与更新层设计

### 6.1 `RightTab` 与 `FocusedContainer` 扩展（`src/app/state/interaction.rs`）

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RightTab {
    #[default]
    Prompt,
    Docs,
    Todo,
    Preview,
    Btw,
    Web,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusedContainer {
    Sidebar,
    #[default]
    Panes,
    Prompt,
    Docs,
    Todo,
    Preview,
    Btw,
    Web,
}
```

### 6.2 `LxPreviewState` 与不可二次编辑不变量（`src/app/state/lx/preview.rs`）

```rust
#[derive(Debug, Clone)]
pub struct QuestionDraft {
    pub id: String,
    pub accepted_recommended: bool,
    pub input: TextInput,        // 自定义回答输入框
    pub answered: bool,          // 是否已有效作答（accepted_recommended || !input.is_empty()）
}

#[derive(Debug, Clone)]
pub struct PreviewRoundState {
    pub call_id: String,
    pub round_index: u32,
    pub title: String,
    pub payload: PreviewPayload,
    pub status: PreviewStatus,   // Pending | Submitted | Cancelled
    pub collapsed: bool,         // 已锁定历史默认 true，当前 Pending 默认 false
    pub submitted_answers: Vec<GrillMeAnswer>, // 仅 Submitted 时非空
    pub submitted_at_ms: Option<i64>,
    pub drafts: Vec<QuestionDraft>,            // 仅 Pending 时有效；锁定后强制清空
    pub focused_question: usize,               // 当前激活题下标
}

#[derive(Debug, Default)]
pub struct LxPreviewState {
    pub session_id: Option<String>,
    pub rounds: Vec<PreviewRoundState>,
    pub scroll: usize,
    pub loaded: bool,
}
```

**只读锁定硬不变量（受单元测试守卫）**：
1. 任何写入方法（`accept_recommended`、`accept_all`、`edit_char`、`backspace`、`select_option`、`submit`）必须首行检查 `round.status == PreviewStatus::Pending`；若为 `Submitted` 或 `Cancelled`，一律直接返回 `false`（No-op）。
2. `lock_submitted()` 执行时同步置 `status = Submitted`、`drafts.clear()`、`submitted_answers = answers`，从数据结构层面杜绝二次编辑。
3. `has_pending()` 返回 `self.rounds.iter().any(|r| r.status == PreviewStatus::Pending)`，直接驱动顶边框 `Preview ?` 琥珀徽标。

### 6.3 `RightBtwState`（`src/app/state/right_btw.rs`）

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalBtwTarget {
    pub pane_id: Option<PaneId>,
    pub kind: AgentKind,           // Lx / Claude / Codex / OpenCode / Antigravity
    pub session_id: Option<String>,
    pub workspace_key: String,
    pub display_label: String,     // e.g. "claude · ses_8f2a" / "lx · ses_9a4c" / "workspace"
    pub origin: ContextOrigin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RightBtwMode {
    #[default]
    Chat,   // Btw-1 默认直聊态
    List,   // 点击右上角 [List] 切换的历史线程列表
}

#[derive(Debug, Default)]
pub struct RightBtwState {
    pub mode: RightBtwMode,
    pub pinned_target: Option<GlobalBtwTarget>, // [Pin] 锁定目标；None = 自动跟随 active_pane()
    pub active_target: Option<GlobalBtwTarget>,
    pub threads: BTreeMap<String, BtwThreadState>, // 外部/全局线程（Lx 窗格直读 pane.lx.btw）
    pub active_thread_id: Option<String>,
    pub composer: TextInput,
    pub search: TextInput,
    pub scroll: usize,
    pub streaming: bool,
    pub context_summary: Option<String>, // e.g. "Context synced: 24 msgs (claude JSONL)"
}
```

---

## 7. UI 渲染与交互规格（`TopBar-1` + `Preview-A` + `Btw-1`）

### 7.1 `TopBar-1`：顶边框 6-Tab 排布与窄宽降级（`src/ui/right_panel/mod.rs`）

- 固定顺序：`[Prompt, Docs, Todo, Preview, Btw, Web]`
- 窄宽按尾部优先依次丢弃：`Web → Btw → Preview → Todo → Docs → Prompt`（复用现有 `tab_rects` 截断循环）。
- **琥珀 `?` 徽标**：当当前激活 `lx` 窗格满足 `pane.lx.preview.has_pending()` 时，`Preview` 标签文案渲染为 ` Preview ? `（其中 `?` 使用 `Indexed 166` 深琥珀色，与顶部标签栏 `ask` 徽标完全一致），宽度计算同步计入 ` ?` 2 列避免裁剪偏移。

### 7.2 `Preview-A`：折叠历史时间线 + 当前轮次卡片流（`src/ui/right_panel/preview.rs`）

```text
┌ Prompt │ Docs │ Todo │ Preview ? │ Btw │ Web ──┐
│ lx · ses_9a4c        ● Round 2 (1/2)           │  ← 1 行会话身份与当前轮次进度
├────────────────────────────────────────────────┤  ← 1 行水平分割线
│ ▸ Round 1 · 3/3 answered [Locked]              │  ← 历史已锁定轮次：默认折叠，点击展开只读
│ ────────────────────────────────────────────── │
│ ● Round 2 · Waiting for response               │  ← 当前 Pending 轮次
│                                                │
│ ✓ Q1 · Persistence scope                       │  ← 已答状态（柔玉绿 ✓）
│   Store preview rounds in SQLite or memory?    │
│   → SQLite table bound to session_id           │
│   Your answer: Yes (Accepted recommended)      │
│                                                │
│ ○ Q2 · Arrival focus policy                    │  ← 当前聚焦题（柔暖橙 ○）
│   Auto-switch right panel when a round         │
│   arrives, or show badge only?                 │
│   → Rec: Badge only, click card to jump        │
│   💡 Ex: Editing Prompt stays uninterrupted    │
│   > Badge only, also flash tool card_          │  ← modal_input 暗底 + 硬件光标
│   [Y] Accept Rec   Enter: save · Tab: next    ▐│  ← 仅溢出时右缘绘制无轨道 ▐ 滚动条
├────────────────────────────────────────────────┤
│  Accept All   Submit Round (1/2)   Cancel      │  ← Pending 态底栏；无 Pending 时显示只读提示
└lx-tui · b:dev──────────────────────────────[▶]┘
```

- **非 `lx` 窗格空态**：居中渲染英文提示 `No active lx session` + 次级说明 `Switch to an lx pane to view session previews.`。
- **空 `lx` 会话空态**：`No preview rounds yet` + `Structured outputs from the preview tool (e.g. grill-me) appear here.`。
- **已锁定历史展开态**：点击 `▸ Round 1 · 3/3 answered [Locked]` 切换为 `▾ Round 1 · 3/3 answered [Locked]`，逐题只读展示 `title`、`body`（经 `markdown_render` H1 Crisp Slate 渲染）、`→ Rec`、`💡 Ex` 及 `Your answer: ...`，**不渲染任何输入框与提交按钮**，点击题行不弹出编辑态。
- **键盘绑定（`FocusedContainer::Preview`）**：
  - `↑` / `↓` 或 `Tab` / `Shift+Tab`：在当前 Pending 轮次的 `Q1..Qn` 间切换聚焦题；
  - `Ctrl+Y`（或输入框为空时按 `y`）：对当前题一键采纳推荐答案（`Accept Rec`）；
  - `Ctrl+A`（非文本全选态或点按钮）：`Accept All`（将所有未作答题设为采纳推荐）；
  - `Ctrl+Enter`（或点击 `[Submit Round]`）：校验全部题已作答后提交并永久锁定；若有未答题，高亮跳转至首道未答题并弹容器内 Toast `Answer all questions before submitting`；
  - `Esc`：若正在输入则清空当前聚焦输入焦点，点击 `[Cancel]` 取消本轮挂起工具调用。

### 7.3 `Btw-1`：顶部目标胶囊 + Chat-First 直聊（`src/ui/right_panel/btw.rs`）

```text
┌ Prompt │ Docs │ Todo │ Preview │ Btw │ Web ────┐
│ Target:  claude · ses_8f2a  [Native] [Pin][List]│ ← 1 行目标胶囊 + 来源质量 + Pin/List
├────────────────────────────────────────────────┤
│ You · 14:18                                    │
│ Why did Claude modify `router.rs` instead      │
│ of `handler.rs`?                               │
│                                                │
│ ● btw · sonnet-4.6 · 1.8s                      │ ← 复用 lx 统一步骤标记与 markdown 渲染
│   ■ read src/router.rs:40-92                   │
│   Because `handler.rs` delegates auth          │
│   middleware directly to `router.rs:58`...     │
│                                                │
│ Context synced: 24 msgs (claude JSONL)        ▐│ ← 底部轻量上下文同步状态行
├────────────────────────────────────────────────┤
│ > Ask side question about claude session_      │ ← 复用多行输入 + 硬件光标
│ /model · /clear · [pin] · read-only tools      │
└lx-tui · b:dev──────────────────────────────[▶]┘
```

- **来源徽标配色**（均从 `ui/style.rs` 语义色取色）：
  - `[Native]`：柔玉绿（`style::lx::step_done` 语义）
  - `[Term]`：柔暖橙（`style::lx::step_running` 语义）
  - `[Workspace]`：`style::muted()`
- **`[List]` 视图**：点击 `[List]` 切换到当前工作区/跨 Agent 的历史 BTW 线程列表（带顶部搜索框），点击任意历史线程加载并切回 `Chat` 视图；再次点击 `[Back]` 返回 `Chat`。
- **`Lx` 窗格同步**：当目标为 `Lx` 窗格时，直接读取并同步 `pane.lx.btw` 的最新线程（双向共享状态），保证主窗格内 `TaskTab::Btw` 与右栏 `Btw` 零数据分裂。

### 7.4 全英文文案常量（`src/ui/text/`）

所有用户可见文案统一收敛至 `src/ui/text/workspace.rs`、`src/ui/text/preview.rs`、`src/ui/text/btw.rs`（禁止任何中文文案泄漏到 TUI）：
- `RIGHT_TAB_PREVIEW_LABEL = "Preview"`、`RIGHT_TAB_BTW_LABEL = "Btw"`
- `PREVIEW_EMPTY_NO_LX = "No active lx session"`、`PREVIEW_EMPTY_NO_ROUNDS = "No preview rounds yet"`
- `PREVIEW_BTN_ACCEPT_REC = "Accept Rec"`、`PREVIEW_BTN_ACCEPT_ALL = "Accept All"`、`PREVIEW_BTN_SUBMIT = "Submit Round"`、`PREVIEW_BTN_CANCEL = "Cancel"`、`PREVIEW_BADGE_LOCKED = "[Locked]"`、`PREVIEW_BADGE_CANCELLED = "[Cancelled]"`
- `BTW_TARGET_PREFIX = "Target:"`、`BTW_ORIGIN_NATIVE = "[Native]"`、`BTW_ORIGIN_TERM = "[Term]"`、`BTW_ORIGIN_WORKSPACE = "[Workspace]"`、`BTW_BTN_PIN = "[Pin]"`、`BTW_BTN_LIST = "[List]"`、`BTW_BTN_BACK = "[Back]"`

---

## 8. 边界条件、并发竞态与风险清单

1. **窗格关闭 / 会话切换时的挂起 `preview` 清理**：
   - 监听 `pane` 关闭、会话切换、进程取消（`Ctrl+C` / `Stop`），自动从 `streams.previews` 移除并发送 `Err(HostError::Cancelled)`，同时 DB 标记 `cancelled` 且 UI 锁定只读，绝不泄漏悬空 `oneshot`。
2. **重复提交 / 竞态保护**：
   - `Submit` 触发后，前端状态先置 `submitting` 防止双击重入，DB `UPDATE ... WHERE call_id = ? AND status = 'pending'` 保证幂等，最终状态只允许 `Pending -> Submitted | Cancelled` 单向流转。
3. **外部 Agent 日志读取性能与锁争用**：
   - Claude/Codex JSONL 强制只读尾部最多 `2 MiB`（`SeekFrom::End`），OpenCode/Antigravity SQLite 强制 `SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX` + `200ms` 超时，全部放在 `spawn_blocking` 中执行，失败静默降级到 `Terminal` 快照而不报错崩溃。
4. **右栏顶边框宽度溢出**：
   - 6 个 Tab 总宽约 52 列；在 40 列默认窄右栏下，`Web` 会先按尾部丢弃规则隐藏，确保 `Prompt │ Docs │ Todo │ Preview │ Btw` 全部可见；需同步更新 `src/ui/right_panel/tests.rs` 宽度断言。
5. **硬件光标唯一性**：
   - 仅当 `state.focused == FocusedContainer::Preview`（且存在 Pending 聚焦输入框）或 `state.focused == FocusedContainer::Btw` 时返回硬件光标坐标；未聚焦或只读态一律返回 `None`。

---

## 9. 测试策略与验收标准

- **单元测试**（拆分至独立 `tests.rs`，严控单文件 `< 1000` 行）：
  - `src/db/preview/tests.rs`：v50→v51 迁移、`insert_pending`、`lock_submitted` 防二次编辑断言、`recover_stale_pending`。
  - `src/chat/tools/preview/tests.rs`：Schema 校验、缺失/超长/重名题号拒绝、`PreviewSubmission` 序列化。
  - `src/chat/btw/external_reader/tests.rs`：Claude JSONL / Codex JSONL / OpenCode SQLite / Antigravity / Terminal 降级解析与预算裁剪测试。
  - `src/app/update/preview/tests.rs`：作答、Accept Rec、Accept All、Submit 锁定只读后拒绝一切编辑的不变量测试。
  - `src/ui/right_panel/tests.rs` & `preview/tests.rs` & `btw/tests.rs`：6-Tab 排布与窄宽降级、琥珀 `?` 徽标、折叠/展开只读渲染、未聚焦不交出光标、`Btw-1` 来源徽标渲染。
- **验证命令**：
  - 定向单测：`rtk cargo test preview`、`rtk cargo test right_panel`、`rtk cargo test btw`、`rtk cargo test external_reader`
  - 收尾全量检查：`rtk cargo fmt --check`、`rtk cargo clippy --all-targets -- -D warnings`、`rtk cargo test`
