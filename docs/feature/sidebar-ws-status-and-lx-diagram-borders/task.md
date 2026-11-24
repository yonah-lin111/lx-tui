# 任务清单：Worktree 连接符固定色、`lx`/`ask` 字符图表边框优化与畸形工具参数自纠

> 关联设计文档：`docs/feature/sidebar-ws-status-and-lx-diagram-borders/design.md`
> 关联审查报告：`docs/feature/sidebar-ws-status-and-lx-diagram-borders/review.md`
> **状态：全部有效任务及 Review（P0–P3）修复均已在 `.worktrees/sidebar-ws-status-and-lx-diagram-borders` 完成并验证，待用户确认是否合并。**

---

## 历史归档阶段（Phase 1–2，已于 Phase 5 完整撤销）

> 注：Phase 1 及 Phase 2 中与“侧栏 WS Agent 状态标识、后台轮询、Tooltip”相关的代码与测试已按用户实机反馈在 **Phase 5**（提交 `b54946d8`）彻底回滚，此处仅保留历史记录；**git worktree `├─`/`└─` 连接符固定暗灰（原 2.2/2.3）及 `app/state.rs` `workspace_for_pane` 去重保留生效**。

- [-] **Phase 1（1.1–1.4）**：WS Agent 状态模型、`agent_done_unread` 流转、`poll_active_agents_at` 后台轮询扩展及对应单测（已于 Phase 5 撤销）。
- [-] **Phase 2（2.1 / 2.2 状态部分 / 2.4 `workspace_status.rs`）**：WS 四态样式、图标、右对齐渲染与 Tooltip 集成（已于 Phase 5 撤销）。

---

## 最终生效实施阶段

### Phase 2（保留项）：Git Worktree `├─`/`└─` 连接符固定暗灰

- [x] **2.2（保留）Active 列表 worktree 连接符固定暗灰**
  - 文件：`src/ui/left_panel/mod.rs`、`src/ui/style.rs`、`src/ui/left_panel/tests/git_worktrees.rs`
  - 内容：`Open { child: true }` 的 `prefix_style` 固定为 `highlight.patch(style::muted_on_border())`，仅标题保持青色；更新 `workspace_worktree()` 文档注释与回归测试。
- [x] **2.3 History 列表 worktree 连接符固定暗灰**
  - 文件：`src/ui/left_panel/history.rs`、`src/ui/left_panel/tests/history.rs`
  - 内容：`row.child` 的 `prefix_style` 统一固定为 `highlight.patch(style::muted_on_border())`，不随 `entry.exists` 变青或变红；更新回归测试。

---

### Phase 3：`lx` 字符图表去围栏、边框自动闭合对齐、弱化灰描边与提示词强化

- [x] **3.1 系统提示词强化与版本递增**
  - 文件：`src/chat/prompt.rs`、`src/chat/prompt/tests.rs`
  - 内容：`PROMPT_VERSION` 递增为 `"lx-20"`；强化 `### Logic chains and flow diagrams` 与 `### Layout sketches` 裸文本与严格闭合规范。
- [x] **3.2 重构 `diagram` 模块：围栏拆壳判定 + 两阶段边框闭合 + 边框弱化灰描边**
  - 文件：`src/ui/markdown_render/diagram/mod.rs`（由 `diagram.rs` 迁为目录模块）
  - 内容：实现 `is_diagram_fence_lang`、`is_diagram_block`、`try_unwrap_fenced_diagram`、两阶段 `unicode_width` 闭合对齐与 `style::md_read_rule()` / `style::text()` 分段着色。
- [x] **3.3 三路扫描器接入（渲染 + 复制序号 + 增量流式等价）**
  - 文件：`src/ui/markdown_render.rs`、`src/ui/markdown_render/code_block.rs`、`src/ui/markdown_render/incremental.rs`
  - 内容：`PrevBlock::Diagram`、`extract_code_block` 共用拆壳跳过不占 `[❐]` 序号、`safe_line_count` 候选围栏与裸框图尾部暂留。
- [x] **3.4 Phase 3 单元测试与回归更新**
  - 文件：`src/ui/markdown_render/diagram/tests.rs`、`src/ui/markdown_render/code_block/tests.rs`、`src/ui/markdown_render/incremental/tests.rs`

---

### Phase 4：初版规范文档同步与校验

- [x] **4.1 同步项目设计规范文档**
  - 文件：`docs/standards/tui-design-requirements.md`
  - 内容：补充 git worktree 连接符固定暗灰与 `lx` 字符图表拆壳/闭合边框规范（后续在 Phase 7.3 与 Phase 8 中持续同步至最终形态）。
- [x] **4.2 代码格式化、Lint 与测试验证**

---

### Phase 5：移除 WS Item 运行状态（保留 Git Worktree 连接符固定暗灰）

- [x] **5.1 回滚 WS 状态模型、流转与后台轮询扩展**
  - 文件：`src/app/state/workspace.rs`、`src/app/state/compact.rs`、`src/app/state/compact/tests.rs`、`src/app/state.rs`（保留 `workspace_for_pane` 去重）、`src/app/update/pane/runtime.rs`、`src/app/update/pane/runtime_tests.rs`、`src/app/update/workspace.rs`、`src/app/update/worktree.rs`、`src/app/update/workspace_history/mod.rs`、`src/event/session.rs`、`src/event/tests/layout_persistence.rs`
- [x] **5.2 回滚侧栏 WS 状态图标渲染、样式/文案与 Tooltip 集成**
  - 文件：`src/app/tooltip.rs`、`src/ui/tooltip.rs`、`src/ui/style.rs`、`src/ui/text/workspace.rs`、`src/ui/text/tooltip.rs`、`src/ui/left_panel/mod.rs`、`src/ui/left_panel/tests/mod.rs`、删除 `src/ui/left_panel/tests/workspace_status.rs`

---

### Phase 6：`ask` 工具字符布局图表对齐 `lx` 消息列表规则

- [x] **6.1 复用 `diagram` 模块提供 `ask` 预览渲染入口**
  - 文件：`src/ui/markdown_render.rs`、`src/ui/markdown_render/diagram/mod.rs`、`src/ui/markdown_render/diagram/tests.rs`
- [x] **6.2 接入 `ask` 面板预览排版与同步 `ask` Schema 英文说明**
  - 文件：`src/ui/main_content/lx/ask.rs`、`src/ui/main_content/lx/ask/tests.rs`、`src/chat/tools/schema.rs`、`src/chat/tools/schema/tests.rs`

---

### Phase 7：修复 `malformed tool arguments` 整轮崩溃（`sess-18eadd7380ad75a8-0`）

- [x] **7.1 传输层无损归一与协议闭合延迟至工具结算层**
  - 文件：`src/chat/transport/tools/{mod.rs,tests.rs}`、`src/chat/transport/{openai,anthropic,responses,google}/{mod.rs,tests.rs}`
- [x] **7.2 Agent Loop 工具级自纠、安全占位 `{}` 与 3 步熔断**
  - 文件：`src/chat/agent_loop/mod.rs`、`src/chat/agent_loop/ready_calls.rs`、`src/chat/agent_loop/tests.rs`、`src/chat/agent_loop/tests/malformed_args.rs`、`src/app/state/lx/chat/stream.rs`、`src/app/state/lx/chat/stream/tests.rs`
- [x] **7.3 同步规范文档与校验**
  - 文件：`docs/standards/tui-design-requirements.md`、`task.md`

---

### Phase 8：全量代码与文档 Review（P0–P3 修复，见 `review.md`）

- [x] **8.1 编写按 P0–P3 排序的 `review.md`**
  - 文件：`docs/feature/sidebar-ws-status-and-lx-diagram-borders/review.md`
- [x] **8.2 修复 Transport / AgentLoop / ChatState 缺陷（P0-1、P0-2、P2-1、P3-1、P3-2）**
  - 文件：`src/chat/events.rs`、`src/chat/transport/{tools,openai,anthropic,responses}/{mod.rs,tests.rs}`、`src/chat/agent_loop/{mod.rs,ready_calls.rs,tests/malformed_args.rs,tests/steer.rs}`、`src/app/state/lx/chat/{steps.rs,steps/tests.rs,stream.rs,stream/tests.rs}`、`src/app/update/chat/{view.rs,view/tests.rs}`、`src/event/chat/subagent/{tools.rs,tools/tests.rs}`
  - 内容：修复 `push_delta` 嵌套 JSON 误覆盖（改闭合期快照回退）；新增 `ModelStepStop::TruncatedToolCalls` 与 `end_all_open_truncated` 统一三协议输出上限截断零执行恢复；修复 `accept_arguments` 对象校验、取消覆写、`/resume` 错误体视图一致、流式 O(1) 去重与空围栏归一、`call_allowed` 优先级、`steer` 计数重置及 `finish_child_tool` 影子状态回填。
- [x] **8.3 修复 Diagram / Incremental / Ask / Prompt 缺陷（P1-1、P1-2、P2-2、P2-3、P2-4、P3-3）**
  - 文件：`src/ui/markdown_render.rs`、`src/ui/markdown_render/{code_block.rs,incremental.rs,incremental/tests.rs,diagram/mod.rs,diagram/tests.rs}`、`src/ui/main_content/lx/{ask.rs,ask/render.rs,ask/tests.rs}`、`src/chat/{prompt.rs,prompt/tests.rs}`
  - 内容：修复裸框图空 `│`/`║` 跨行前瞻导致的流式分歧；`AskLayout` 缓存 `preview_lines` 并拆出 `ask/render.rs`；修复 `tree`/代码字面量误拆与并行流图/加长箭头漏判；统一经 `sanitize_code_line` 做 4 列制表位与控制字符净化；Pass 1 支持左侧/并排内嵌子框、`can_start_indented_code` 迁回 `code_block.rs`；清理死字段 `UnwrappedFence::closed`、修正探测窗口注释、将 `prompt.rs` 示例中的 `≡`/`◀` 替换为纯 ASCII `[=]`/`[<]`。
- [x] **8.4 全面更新功能文档与规范文档并完成最终校验（P1-3）**
  - 文件：`docs/feature/sidebar-ws-status-and-lx-diagram-borders/{design.md,task.md,review.md}`、`docs/standards/tui-design-requirements.md`
  - 验证：所有变更生产文件 ≤ 1000 行、测试文件 ≤ 1500 行、`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 与测试套件全部通过。
