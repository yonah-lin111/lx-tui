# `update_todo` 工具更名与常驻 Todo 清单设计

> 状态：已实施。
>
> 分支：`feat/lx-ask-notes-plan-compact-and-no-live-timer`

## 1. 背景

会话 `sess-18f640a68ac83fe0-64` 中用户要求“测试一下的 plan 工具”，模型因 `enter_plan`（Plan 模式）与 `update_plan`（Build 进度清单）共用 `plan` 命名而误入 Plan 模式，直到用户纠正“不是 plan 模式，是 plan 工具”。同时旧版 `update_plan` 紧凑卡片隐藏已完成项、重排顺序且点击交互弱。

参考最新 Claude Code（`TaskCreate/TaskGet/TaskUpdate/TaskList`、常驻状态区任务清单）：清单应独立于消息流展示、保持原顺序、显式折叠/展开、条目最多同时展示 5 条。

## 2. 决策

- **工具更名**：模型可见工具名 `update_plan` → `update_todo`，卡片动词 `Plan` → `Todo`，空态 `Todo cleared`，结果文本 `Todo updated`；`PROMPT_VERSION = "lx-37"`。
- **兼容**：`PlanSnapshot::from_json`、`ToolDetailView::from_result_json`、历史卡片渲染、`restore_plan`、Hooks 映射同时接受旧 `update_plan` 与新 `update_todo`；旧落库记录不改写。
- **历史卡片**：默认折叠仅一行标题；点击标题/正文展开完整快照（原顺序、全部步骤、完整折行）。空清单始终显示 `Todo cleared` 且不可点击。连续调用仍合并为快照组，组内折叠态保留 `Show steps` 点击入口。
- **常驻 Todo 清单**（`src/ui/main_content/lx/todo.rs`）：位于历史区下方、`chat_bar` 上方；无清单/清空时不占位。
  - 收起态 1 行：`■ Todo · X/Y completed · Next: <当前/下一项>` + 右侧 `show`；全部完成时省略 `Next`。
  - 展开态：标题 + 最多 5 条连续窗口（以 `in_progress` 或首个 `pending` 为中心），保持原顺序并保留已完成项；窗口外显示 `… N completed above` / `… N more below`；每条最多折行 2 行，超出以 `…` 截断。
  - 仅鼠标点击整块切换展开/收起，不绑定快捷键；展开态按会话（session external id）记忆在 `Lx`，清单清空时重置。
- **布局**：`Layout.todo` 占用输入框宽度，历史区底边与堆叠区让位；后台任务面板 / `ask` 激活时隐藏。

## 3. 验证

- 受影响精确回归：todo 渲染/击中测试、plan 卡片与分组测试、command/background 卡片测试、tool summary、chat bar、prompt/schema/work_mode/tool_view/process 卡片、克隆会话兼容测试、鼠标点击测试。
- 人工 TUI 交互（点击展开/收起、2 行截断、`Next:`、窄宽）需 `cargo run` 确认。
