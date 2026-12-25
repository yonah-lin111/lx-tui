# Task Plan: lx 后台任务状态栏直达、`/review` 命令、Plan/Todo 样式统一（去删除线）、`/model` 修复与收藏、Plan 多轮追问与改文档

严格按以下 7 个阶段顺序实施（先修持久化根因与基础设施，再做样式统一、UI/交互、`/review` 与 Plan 多轮审批，最后统一校验）。每阶段完成后即运行对应模块的精确 `cargo test`。

---

## Stage 1：修复 `/model` 最近使用模型重启消失（模块 4）

> 优先修复 `ai.json` 持久化根因，为 Stage 2 的 `favoriteModels` 打牢同一套读写路径。

- [ ] **1.1 修复 env 预设无 `connect.json` 时 `save_ai` 校验失败**
  - 文件：`src/config/ai/mod.rs`
  - 改动：在 `validate_selection_with_connect` (`:752-768`) 与 `sanitize_selection_slot_with_connect` (`:666-671`) 中，若 `presets::find_preset(&selection.provider).is_some()`，即使 `connect` 为 `None` 也使用 `&connect::ConnectSettings::default()` 调用 `connect::validate_connected_preset_selection`（从而允许环境变量配置的预设通过校验并正常落盘 `defaultModel` / `recentModels`）。
- [ ] **1.2 修复 `catalog_refresh` 写回覆盖并发修改的 `ai.json`**
  - 文件：`src/config/ai/catalog_refresh.rs`
  - 改动：在异步探测完成后、`custom_changed` 写回 `ai.json` 前（`:627-629`），重新加载磁盘最新 `ai.json`，仅合并本次探测更新的 `provider.models`，完整保留最新的 `default_model`、`recent_models`（及后续 `favorite_models`）。
- [ ] **1.3 加固 `Effect::SaveModelChoice` 读-改-写容错性**
  - 文件：`src/db/service.rs` (`:665-697`)、`src/config/ai/connect.rs`
  - 改动：写入前采用与启动路径一致的容错加载逻辑，避免因无关悬空槽位（如旧 `titleSummary` / 下线模型）导致整次 `SaveModelChoice` 放弃写盘。
- [ ] **1.4 补充外部回归测试**
  - 文件：`src/config/ai/tests/`（外部测试文件）
  - 用例：
    1. 无 `connect.json` 时设置 env 预设 `default_model` + `recent_models` 后 `save_ai` -> `load_runtime_ai` 完整保留 `recent_models`。
    2. `catalog_refresh` 合并写回不覆盖探测期间已落盘的新 `recent_models`。
    3. `ai.json` 含失效旧槽位时 `SaveModelChoice` 仍成功更新 `recent_models`。

---

## Stage 2：`/model` 添加收藏功能，对齐 `/resume`（模块 5）

- [ ] **2.1 扩展配置与持久化字段**
  - 文件：`src/config/ai/mod.rs`、`src/app/effects.rs`、`src/db/service.rs`、`src/settings/service/models/mod.rs`
  - 改动：
    - `AiSettings` 新增 `favorite_models: Vec<ModelSelection>`（serde `rename = "favoriteModels"`，`default`，`skip_serializing_if = "Vec::is_empty"`）。
    - `Effect::SaveModelChoice` 扩展 `favorites: Option<Vec<ModelSelection>>`，`src/db/service.rs` 合并写回。
    - 确认设置页 PUT 保存 `ai.json` 时保留 `favorite_models`（同 `recent_models`）。
- [ ] **2.2 扩展 `ModelsSnapshot` 与 `ModelPicker` 状态及更新**
  - 文件：`src/app/state/lx/chat/models.rs`、`src/app/state/lx/slash.rs`、`src/app/update/chat/slash_model.rs`
  - 改动：
    - `ModelsSnapshot::toggle_favorite(&mut self, selection: &ModelSelection) -> bool`。
    - `ModelPicker` 新增 `favorites: Vec<usize>`、`favorite_flags: Vec<bool>`；空过滤排序与去重：`Favorites` -> `Recent`（不含已收藏）-> `All models`（不含已收藏与最近）。
    - 新增 `toggle_favorite_in_model_picker(state, pane)`：原地切换收藏、触发 `Effect::SaveModelChoice`、重算分组且保持光标锚定当前模型、不关闭面板。
    - 在 `Action::ToggleFavorite` (`Ctrl+F`) 分派处支持 `SlashPanel::Model`。
- [ ] **2.3 改造 `/model` UI 分组、星标列与点击命中**
  - 文件：`src/ui/main_content/lx/slash_model.rs`、`src/ui/main_content/lx/slash.rs`、`src/ui/widgets/command_panel/`、`src/ui/text/chat.rs`、`src/event/mouse/press/lx.rs`
  - 改动：
    - 英文分组头常量：`Favorites` / `Recent` / `All models`，底部 hint 补充 `ctrl+f favorite`。
    - 模型候选行复用/扩展带 2 列宽 `★` 星标槽位的行渲染（`text::chat::SESSION_FAVORITE_STAR` + `style::session_favorite()`），筛选态同样保留星标槽位。
    - 导出 `ModelHit::{ToggleFavorite(usize), SelectModel(usize)}` 并在 `src/event/mouse/press/lx.rs` 接入鼠标点击星标列原地切换。
- [ ] **2.4 补充外部单元测试**
  - 文件：`src/app/update/chat/tests/`、`src/ui/main_content/lx/tests/model_recent.rs`、`src/settings/service/models/tests.rs`
  - 用例：`favoriteModels` 往返与设置页保留；`Ctrl+F` 与点击星标原地切换不关面板；`Favorites` / `Recent` / `All models` 分组去重；筛选态保留星标。

---

## Stage 3：调整 `update_plan` 卡片样式对齐 Todo，并全局去除 Todo/Plan 删除线 + Prompt Todo 正文恒定色（模块 3）

- [ ] **3.1 从唯一样式源移除 Todo 删除线**
  - 文件：`src/ui/style/todo.rs`
  - 改动：
    - `todo_status_done()` (`:22`) 移除 `Modifier::CROSSED_OUT`，改为纯 `muted()`。
    - `todo_type_prefix_style` (`:105`) 已完成分支移除 `Modifier::CROSSED_OUT`，保留 `Modifier::DIM`。
    - 保留 `src/ui/style/markdown.rs` 的 Markdown `~~strikethrough~~` 不变。
- [ ] **3.2 Prompt 面板 Todo 条目正文颜色恒定，仅 `[ ]` 变色**
  - 文件：`src/ui/right_panel/prompt/todo_bar.rs` (`:596-610`)、`src/ui/right_panel/prompt/panels/slash.rs` (`:228-255`)
  - 改动：保留 `[ ]`/`[~]`/`[x]` 状态标记使用 `todo_status_open/active/done()`，将正文样式（`text_style`）统一改为恒定返回 `style::text()`，不随状态变色。
- [ ] **3.3 统一 `update_plan` 卡片状态标记与三态样式**
  - 文件：`src/ui/text/agent.rs`、`src/ui/main_content/lx/history/tool/plan.rs`
  - 改动：
    - `plan_marker` 复用 `text::todo::{TODO_MARKER_OPEN, TODO_MARKER_ACTIVE, TODO_MARKER_DONE}`（`[ ]` / `[~]` / `[x]`）。
    - `plan.rs` 三态样式改用 `style::todo_status_open()` + `style::text()`、`style::todo_status_active()`、`style::todo_status_done()`（纯 `muted()`，无删除线）。
- [ ] **3.4 更新并补充外部单元测试**
  - 文件：`src/ui/right_panel/todo/tests.rs`、`src/ui/right_panel/todo/tests/type_prefix.rs`、`src/ui/right_panel/prompt/todo_bar/tests/mod.rs`、`src/ui/right_panel/prompt/todo_bar/tests/type_prefix.rs`、`src/ui/right_panel/prompt/panels/tests.rs`、`src/ui/main_content/lx/history/tool/tests/`
  - 用例：验证三处已完成项均无 `CROSSED_OUT`；Prompt Todo 正文恒定 `style::text()` 仅 `[ ]`/`[~]`/`[x]` 变色；`update_plan` 标记为 `[ ]`/`[~]`/`[x]` 且对齐 `todo_status_*`。

---

## Stage 4：底部状态栏后台任务指标点击直达（模块 1）

- [ ] **4.1 抽象分段布局并导出点击命中**
  - 文件：`src/ui/main_content/lx/status.rs`、`src/ui/main_content/lx/mod.rs`
  - 改动：
    - 将 `activity_text_with_blocked` 升级为 `activity_segments(...) -> Vec<ActivitySegment>`，渲染与命中共享同一几何坐标。
    - 导出 `status_activity_hit(area, lx, col, row) -> Option<TaskTab>`，映射：`process -> Processes`、`subagent -> Agents`、`external -> External`、`blocked -> Agents`。
- [ ] **4.2 接入 lx 窗格鼠标左键分派**
  - 文件：`src/event/mouse/press/lx.rs`
  - 改动：在 `handle_lx_pane_mouse_down_left` 中检测 `status_activity_hit`，命中后调用 `app::update::open_task_page_at(state, pane, tab)` 并标记 `*dirty = true`。
- [ ] **4.3 补充外部单元测试**
  - 文件：`src/ui/main_content/lx/tests/`
  - 用例：多段同时显示时精确点击各分段返回对应 `TaskTab`；点击分隔符 ` · ` 不误触；窄屏裁剪后被隐藏的分段不可命中；仅 `blocked > 0` 时命中 `Agents`。

---

## Stage 5：新增 `/review` 代码评审命令（模块 2）

- [ ] **5.1 只读 Git 探测辅助**
  - 文件：`src/git/review.rs`（新建）、`src/git/mod.rs`
  - 改动：实现 `detect_default_base_branch`、`list_local_branches`、`list_recent_commits`（纯只读 `git` 子命令）。
- [ ] **5.2 Slash 命令注册、内联参数解析与交互面板状态**
  - 文件：`src/app/state/lx/slash.rs`、`src/app/state/lx/slash/parse.rs`、`src/app/state/lx/slash_review.rs`（新建）、`src/app/effects.rs`
  - 改动：
    - 新增 `SlashCommand::Review`（`name = "review"`，`aliases = &["code-review"]`，`argument_hint = Some("[instructions]")`）。
    - 新增 `ReviewTarget`、`ReviewPreset`、`ReviewPanelStage`、`ReviewPanel` 与 `SlashPanel::Review(Box<ReviewPanel>)`。
    - 新增 `Effect::LaunchReview { pane, target }`。
- [ ] **5.3 面板渲染、键盘/鼠标交互与英文文案**
  - 文件：`src/ui/main_content/lx/slash.rs`、`src/ui/text/chat.rs`、`src/app/update/chat/slash.rs`、`src/app/update/chat/review.rs`（新建）
  - 改动：
    - 渲染 4 项预设（Uncommitted / Base branch / Commit / Custom）及二级分支/提交选择列表（全部英文文案）。
    - 支持无参 `/review` 打开面板、带参 `/review <args>` 直接发起 `ReviewTarget::Custom(args)`、选择 `Custom` 回填 `/review ` 前缀。
- [ ] **5.4 独立只读后台子代理评审执行**
  - 文件：`src/chat/agent/review_prompt.rs`（新建）、`src/chat/agent/mod.rs`、`src/event/chat/review.rs`（新建）、`src/event/chat/mod.rs`
  - 改动：
    - 编写英文 `REVIEW_PROMPT` 与目标指令组装函数（要求用 `inspect_command(git, ...)` 和 `read`/`search` 验证，输出 `## Verdict` + `[P0]`–`[P3]` `## Findings`）。
    - 处理 `Effect::LaunchReview`：以 `BaseRole::Explorer`（`ToolSurface::Explorer` 只读工具面、`fork_context = false`、`notify_parent = true`）调用现有 `subagent::launch::launch_child_turn` 启动后台评审子代理，在 `Agents` 页可见并在完成后自动回传报告到主对话。
- [ ] **5.5 补充外部单元测试**
  - 文件：`src/app/state/lx/slash/tests/`、`src/git/tests.rs`、`src/chat/agent/tests/`
  - 用例：`/review` 无参/有参解析与补全；4 项预设及二级选择流转；`REVIEW_PROMPT` 组装与只读工具面校验；Git 默认分支/提交列表解析。

---

## Stage 6：Plan 模式输出 `.md` 后支持多轮继续追问与修改 `.md`（模块 6）

- [ ] **6.1 扩展审批选项、裁决类型与多轮意图状态**
  - 文件：`src/app/state/lx/work_mode.rs`、`src/app/state/lx.rs`、`src/chat/work_mode.rs`、`src/ui/text/work_mode.rs`
  - 改动：
    - `BuildReviewOptionKind` 新增 `AskFollowUpInPlan` 与 `RevisePlanDocs`（升级原 `RequestChanges` / `SendAsPlanFeedback`），无草稿与带草稿面板均展示 5 项清晰选项（全英文文案）。
    - `BuildReviewDecision` 新增 `AskFollowUp { question: String }` 与 `RevisePlanDocs { feedback: String }`。
    - `Lx` 新增 `plan_review_draft_intent: Option<PlanReviewDraftIntent>` 与 `reopen_build_review_after_turn: bool`。
- [ ] **6.2 实现 `AskFollowUpInPlan`（保留提案多轮追问 + 回复后自动重弹面板）**
  - 文件：`src/app/update/chat/work_mode.rs`、`src/event/chat/work_mode.rs`、`src/event/chat/mod.rs`
  - 改动：
    - 无草稿态：关闭面板、保留 `pending_build_review` 与 `plan_bound_docs`、设置 `plan_review_draft_intent = Some(AskFollowUp)` 并聚焦输入框。
    - 带草稿态：不调用 `reject_build_review`、设置 `reopen_build_review_after_turn = true`、注入 `<plan_follow_up>` 只读问答提示发出追问；回复正常结束后若仍在 Plan 模式且 `pending_build_review.is_some()`，自动重弹 `Build Approval` 面板以支持继续多次选择。
- [ ] **6.3 实现 `RevisePlanDocs`（保留绑定 `.md` 修订后重审闭环）**
  - 文件：`src/app/update/chat/work_mode.rs`、`src/event/chat/work_mode.rs`
  - 改动：
    - 无草稿态：关闭面板、保持 Plan 模式与 `plan_bound_docs`、设置 `plan_review_draft_intent = Some(ReviseDocs)` 并聚焦输入框。
    - 带草稿态：调用 `reject_build_review` 作废旧提案但**保留 `plan_bound_docs`**，发出带修订引导的消息要求更新绑定 `.md` 后再次调用 `request_build`，新 `content_version` 自动弹出新一轮 `Build Approval` 面板。
- [ ] **6.4 补充外部单元测试**
  - 文件：`src/app/update/chat/tests/work_mode.rs`
  - 用例：验证无草稿/带草稿 5 项渲染与默认高亮；`AskFollowUpInPlan` 多轮追问保留 `pending_build_review` 且结束后自动重弹面板；`RevisePlanDocs` 保留 `plan_bound_docs` 并支持再次 `request_build` 形成多轮闭环。

---

## Stage 7：补充迭代需求（内置 `reviewer`、写工具折叠、Agents 对齐、`ask` 去虚线、三态配色统一）

- [x] **7.1 Plan 模式与 `update_plan` 隔离、3 项 Build Approval 与 `<plan_review_superseded>`**
- [x] **7.2 内置 `reviewer` 角色与 `◆ Code review` 常显可点击卡片**
- [x] **7.3 写操作工具独立折叠组（`SummaryGroupKind::Write`、`± `/`« `、`+N -M`）**
- [x] **7.4 `TaskTab::Agents` 顶层 `[role]` 列垂直对齐与嵌套紧凑树**
- [x] **7.5 `ask` 面板移除 `Other...` 上方 `┄┄┄` 虚线分隔**
- [x] **7.6 Plan 与 Todo（右侧 Todo / Prompt Todo 栏 / `/addTodo`）三态配色统一为进行中黄色 / 已完成灰色 / 未完成默认**

---

## Stage 8：Code Review 修复与收尾验证（见 `review.md`）

- [x] **8.1 修复 P1-1~P1-8**（Settings API `reviewer` 路由与写回、`reviewer` 校验与保留名、CLI `exec` 规则对齐、`◆ Code review` 折行命中、发送校验后作废 `pending_build_review`、并发 `Ok(false)` 撤回 `BeginChatTurn`、Daemon 透传 `superseded_build_review_title`、`toggle_summary_group` 适配 `Write`）
- [x] **8.2 修复 P2-1~P2-8**（`review_title`/token 解析防御、`<reviews>` 独立落卡不混入普通注入、`superseded_build_review_title` 全生命周期清零、XML 转义、`PROMPT_VERSION` 递增、写工具缓存指纹与 `counts_known`/`saturating_add`、`find_summary_anchor_step` 显式索引、落卡失败日志）
- [x] **8.3 清理 P3 项与同步测试**
- [x] **8.4 执行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 及受影响模块全量单测**
