# `update_todo` 工具更名与历史 Todo 卡片折叠设计

> 状态：已实施（目录名保留初期命名 `lx-todo-tool-and-persistent-checklist`）。
>
> 分支：`feat/lx-ask-notes-plan-compact-and-no-live-timer`

## 1. 背景

会话 `sess-18f640a68ac83fe0-64` 中用户要求“测试一下的 plan 工具”，模型因 `enter_plan`（Plan 模式）与 `update_plan`（Build 进度清单）共用 `plan` 命名而误入 Plan 模式，直到用户纠正“不是 plan 模式，是 plan 工具”。同时旧版 `update_plan` 紧凑卡片隐藏已完成项、重排顺序且点击交互不直观。

方案初期曾参考 Claude Code 评估常驻状态区与 5 条居中窗口，最终收敛为：**不新增输入框上方常驻区，直接在消息流历史 Todo 卡片内只折叠顶部连续已完成段，其余条目按原始顺序全量展示**。

## 2. 决策

- **工具更名**：模型可见工具名 `update_plan` → `update_todo`，卡片动词 `Plan` → `Todo`，空态 `Todo cleared`，结果文本 `Todo updated`，运行时上下文摘要 `[local runtime] current todo:`，模型结果与 UI 进行中标记统一为 `[~]`；`PROMPT_VERSION = "lx-37"`。
- **向后兼容**：`PlanSnapshot::from_json`、`ToolDetailView::from_result_json`、历史卡片渲染、`restore_plan`、Hooks matcher（双向接受 `update_todo` / `update_plan` / `TodoWrite`）、运行时 micro-compact / spill 豁免与准入路径均通过 `is_todo_tool_name` 同时接受旧 `update_plan` 与新 `update_todo`；设置 API 字段 `updatePlanEnabled` 与旧落库记录保持不变。
- **历史卡片折叠规则**：
  - 仅折叠列表开头连续已完成项（第一个非 `completed` 条目之前的 `[x]`，含全部完成场景）：达到 **3 条及以上**时默认在首行折叠为 `… N completed`；不足 3 条（0–2 条）时不折叠、不显示摘要行、不登记点击面；
  - 顶部折叠段之后的**所有条目**（含进行中 `[~]`、待办 `[ ]` 以及穿插其中的已完成 `[x]`）全部按模型原始顺序直接展示；
  - 点击首行 `… N completed` 原位展开顶部已完成项并把首行切换为 `collapse`；**仅点击 `collapse` 行**收起，所有 Todo 条目本身不响应点击；
  - 单条步骤最多折行 2 行，超出在第二行末尾以 `…` 截断；长步骤按中英文词边界软折行并 4 列悬挂缩进（极窄屏 `body_width <= 4` 直接截断为单行，确保不突破 2 行上限）；
  - 三态标记 `[x]` / `[~]` / `[ ]`：已完成标记 dim、正文 dim+删除线（`todo_text_done()`），进行中黄色（`todo_status_active()`），待办默认正文色；
  - 接收参数/等待/运行中且未结算时，标题显示 `receiving input` / `pending` / `running`，绝不暴露裸 JSON；空清单显示 `Todo cleared` 且不显示完成计数；
  - 连续调用按快照组合并，只显示最新快照，组头写 `■ Todo · N updates · X/Y completed`（仅在存在已结算非空快照时附加完成计数，运行态不重复拼接状态词），组内同样支持首行 `… N completed` ↔ `collapse` 原位切换。
- **不显示常驻区**：输入框上方不展示 Todo 内容；`Layout` 不新增 Todo 槽位，不新增全局快捷键或常驻开关（仅历史卡片内首行摘要响应点击）。

## 3. 验证

- 受影响精确回归：Todo 卡片折叠/2 行截断/极窄宽渲染与点击测试、快照合并组测试、`command`/`background` 卡片测试、`chat::plan` 与 `tool_view` 旧名兼容测试、Hooks matcher 双向兼容测试、runtime 上下文摘要与输出格式化测试、集成验证测试。
- 人工 TUI 交互（2 条已完成不折叠、≥3 条折叠、全完成折叠、穿插已完成保留原位、`… N completed` ↔ `collapse` 原位切换、条目不可误点、2 行截断、窄宽）需 `cargo run` 确认。
