# Code Review：`lx` 已注册 Skill 工具卡片与小宽度单列增强布局

> **审查范围**：分支 `feat/lx-skill-card-and-compact-layout-parity`（`dev..HEAD`，含 `bcfcb720` 精简提交）  
> **审查方式**：3 路并行 `explore` subagent 只读对抗审查（模块一 Skill 数据/派生/渲染、模块二 A 紧凑顶栏与 5-Tab 水平滚动、模块二 B 鼠标/快捷键事件与文档一致性）  
> **合规检查**：生产代码零 `unwrap()`/`expect()`、零中文 UI 文案泄漏、`ui/` 纯只读无 IO、测试全量位于外部文件、零 DB Schema 迁移。

---

## 汇总统计

| 级别 | 数量 | 说明 |
|------|------|------|
| **P0** | 1 | 阻塞性交互缺陷：紧凑态 `[EXIT]`/`[x]` 点击 100% 被吞掉，不可用 |
| **P1** | 4 | 高优先级逻辑/缓存/交互状态缺陷（必须立即修复） |
| **P2** | 6 | 边界健壮性、缓存同步与体验一致性缺陷（应当修复） |
| **P3** | 4 | `bcfcb720` 精简遗留清理、文案风格、测试细节与文档漂移（一并收敛） |

---

## P0（阻塞 / 核心交互不可用）

### P0-1：紧凑模式下顶栏 `[EXIT]` / `[x]` 点击被 `compact_header` 分支完全吞掉，100% 不可点击
- **关键点**：`src/event/mouse/press.rs:172-204`、`src/event/tests/compact.rs:279-288`
- **错误原因**：`view.compact_exit_button` 位于第 0 行 `view.compact_header` 内，且不在 `compact_left_button`、`compact_right_button` 或 `view.tab_bar` 矩形内。`handle_mouse_down_left` 在处理完左右按钮后于第 187 行直接执行 `if !view.tab_bar.contains(...) { return; }`，导致第 200 行的 `ui::exit_button_at(view, ...)` 在紧凑模式下成为不可达死代码；即便用户先按 `Ctrl+Q` 触发退出确认 toast，二次点击 `[EXIT]` 也无法确认退出。既有单测仅验证 `ui::exit_button(&geo.view).is_some()`，未覆盖端到端点击。
- **修复方案**：第 187 行放行退出按钮（`if !view.tab_bar.contains(...) && !ui::exit_button_at(view, mouse.column, mouse.row) { return; }`），让退出点击走第 192–204 行的 toast 清理与 `Action::RequestQuit` 路径；在 `src/event/tests/compact.rs` 补 `[EXIT]`（`width >= 54`）、`[x]`（`28 <= width < 54`）与二次点击确认退出的端到端单测。

---

## P1（高优先级：核心逻辑、缓存与状态一致性缺陷）

### P1-1：`tool_signature` 哈希变体 tag 冲突：`WorkMode` 与 `Skill` 共用 tag `14`
- **关键点**：`src/ui/main_content/lx/history/cache/tool_signature.rs:272, 349`
- **错误原因**：`ToolDetailView::WorkMode`（L272）与 `ToolDetailView::Skill`（L349）都写入 `hash.write_u8(14)`，破坏变体判别唯一性，存在 `HistorySnapshot` 块缓存指纹碰撞隐患。
- **修复方案**：将 `ToolDetailView::Skill` 的 tag 改为 `15`，并补充回归单测。

### P1-2：`derive_tool_detail` 与实时结算绕过 `kind != "file"` 校验，目录/图片型 `SKILL.md` 读取会被误判为 `■ Skill`
- **关键点**：`src/app/update/chat/view.rs:195-201`、`src/event/chat/tool_calls.rs:472-477`、`src/app/update/chat/process.rs:53-60`
- **错误原因**：
  1. DB 重载 / Daemon 投影时，`view.rs:195-201` 在 `SkillDetailView::from_result_json` 对 `kind != "file"` 返回 `None` 后，无条件串联 `.or_else(|| SkillDetailView::from_arguments(arguments_json))`，把目录/图片读取强行覆盖回 `■ Skill`；
  2. 实时结算时，流式期 `accept_arguments` 已试探挂载 `ToolDetailView::Skill`，若结算返回 `ToolExecutionResult::Read { kind: Directory | Image, skill: None }`，`detail_of` 返回 `None`，`settle_tool_detail` 看到 `preserves_on_empty_settle() == true` 拒绝清除，导致卡片维持错误的 `■ Skill`。
- **修复方案**：
  1. `view.rs:195-201` 仅在 `result_json.is_none() || is_error_result` 时回退 `SkillDetailView::from_arguments(arguments_json)`；
  2. `settle_tool_detail` 区分“失败/取消/空结果保留”与“已成功落定的非 Skill `read` 清除”，在 `ToolStatus::Completed` 且结算 `detail` 为 `None` 时清除流式试探挂载的 `ToolDetailView::Skill`。

### P1-3：右栏 5-Tab `right_tab_scroll` 未在缩放/程序化切换时钳制与揭示，`[<]` 缩放后可能连续失效多次
- **关键点**：`src/event/mouse/press.rs:312-336`、`src/app/update/right_panel.rs:133-152`、`src/event/session.rs:129-136`
- **错误原因**：
  1. `press.rs:321-325` 点击 `[<]` 对原始 `state.right_tab_scroll` 减 1，而非基于 `tab_bar_layout(...).effective_scroll`。若窄宽滚到 `scroll = 4` 后展宽再缩窄到 `max_scroll = 2`，连续两次点击 `[<]`（`4 -> 3 -> 2`）画面均无任何变化；
  2. `reveal_scroll_for` 仅在点击已可见 Tab（`press.rs:312`）时调用；程序化切 Tab（Todo 跳 Prompt、Prompt `[↗]` 跳 Todo、`focus_prompt`、`focus_docs`、`sync_compact_layout`）或窗口缩窄时均未钳制或揭示 `right_tab_scroll`，当前激活 Tab（如 `Files`）可能留在窗口外不可见。
- **修复方案**：
  1. `press.rs` 中 `ScrollLeft` / `ScrollRight` 统一先算 `layout = tab_bar_layout(...)`，基于 `layout.effective_scroll` 与 `layout.max_scroll` 更新 `state.right_tab_scroll`；
  2. 在 `src/event/session.rs` 几何同步路径中参照 `tab_scroll` 统一执行 `right_tab_scroll` 的钳制与激活页揭示（`view_changed` 或 `right_tab` 变更时自动 `reveal_scroll_for`，其余情况钳制到 `max_scroll`）。

### P1-4：桌面模式 `prompt_left == true` 下 `Alt+2`（`Action::TogglePrompt`）会写入无效的 `prompt_collapsed` 导致交互失灵
- **关键点**：`src/app/update.rs:89-114`
- **错误原因**：左右交换布局后，左列 prompt 不可折叠（`ui/layout.rs:154` 忽略 `prompt_collapsed` 仍照常绘制），但桌面态 `Action::TogglePrompt` 未拦截 `state.prompt_left`。按 `Alt+2` 会把 `state.prompt_collapsed` 置为 `true`，导致 `press.rs`、`hover.rs` 等处的 `!state.prompt_collapsed` 误判面板已折叠，出现界面可见但点击/悬停/滚轮全部失灵。
- **修复方案**：桌面态 `Action::TogglePrompt` 在 `state.prompt_left` 为真时直接早退，与 `controls/panels.rs` 对齐。

---

## P2（中优先级：健壮性、缓存同步与体验一致性）

### P2-1：`spawn_refresh` 与无头 `lx exec` 未同步 `skills::set_cached_entries`
- **关键点**：`src/event/chat/skills.rs:214-226`、`src/chat/agent/exec/mod.rs:761-788`
- **错误原因**：后台 `spawn_refresh` 仅写入私有 `cache()` map，无头 `exec::discover_workspace_skills` 仅调用 `discover()`，两者均未同步 `crate::skills::set_cached_entries`，导致后台刷新新增的 skill 或 `lx exec` 产出的 `read` 记录无法落库 `result_json["skill"]`。
- **修复方案**：在 `spawn_refresh` 与 `exec::discover_workspace_skills` 扫描完成后同步更新 `crate::skills::set_cached_entries`。

### P2-2：`is_under_known_skill_root` 过宽，任意 `skills/` 目录下的未注册 `SKILL.md` 均可能误判
- **关键点**：`src/skills/mod.rs:258-265`
- **错误原因**：`is_under_known_skill_root` 仅检查任意祖先目录名是否等于 `skills`，会放行普通仓库内的 `/repo/docs/skills/lx-guide/SKILL.md` 等未注册文件，导致流式早期与旧历史回退误识别为已注册 Skill。
- **修复方案**：收紧判定，要求 `skills` 目录的直接父目录符合真实 skill 根特征（`.lx` / `.lx-t` / `.lx-t-dev` / `.agents`）或祖先包含 `.system`。

### P2-3：`detail_of` 在 `result_json` 为 `None` 时丢弃 `ToolExecutionResult::Read { skill: Some(meta) }`
- **关键点**：`src/event/chat/tool_calls.rs:472-477`
- **错误原因**：分支匹配 `skill: Some(_)` 却忽略内部 `meta`，仅依赖 `ToolDetailView::from_tool(result_json, ...)`；若 `result_json` 为 `None` 则返回 `None`，丢失已匹配到的 Skill 身份。
- **修复方案**：`from_tool` 返回 `None` 时直接用 `meta` 构造 `ToolDetailView::Skill(SkillDetailView::from_meta(meta))`。

### P2-4：紧凑模式仍有两处残留 Tooltip 抑制
- **关键点**：`src/event/mouse/hover.rs:196-202`、`src/event/mouse/wheel.rs:672-676`
- **错误原因**：恢复紧凑态 Tooltip 时遗漏了 `Overlay::ReferencedFolderSearch` 边框按钮与 `Agents` 列表滚轮后的两处 `view.compact` 拦截。
- **修复方案**：移除两处残留拦截并更新对应注释。

### P2-5：Skill 卡片极窄宽度下的错误文案截断存在“突变悬崖”
- **关键点**：`src/ui/main_content/lx/history/tool/skill.rs:53-66`
- **错误原因**：当 `body_width > id_cols + 4` 时将 `err` 截断为单行，但当 `body_width <= id_cols + 4` 时 `else` 分支直接传回完整未截断的 `err`（最长 512 字符），导致窄宽下卡片突然折成数十行。
- **修复方案**：`else` 分支同样对 `err` 按 `body_width.saturating_sub(3).max(1)` 做单行省略截断。

### P2-6：`has_active_workspace_agent` 每帧重复分配 `Vec`
- **关键点**：`src/app/state/compact.rs:157-168`
- **错误原因**：每帧布局计算与顶栏渲染各调用一次，而内部复用 `agent_entries_for_workspace` 会为每个工作区分配 `Vec<SidebarAgentEntry>` 与 `pane_ids()` `Vec`。
- **修复方案**：改为零分配短路遍历，直接扫描非 remote 工作区下各窗格的 `retained_terminal_agent()`。

---

## P3（低优先级：精简遗留清理、文案与测试/文档对齐）

### P3-1：`bcfcb720` 精简 Skill 卡片后的死字段与冗余包装清理
- **关键点**：`src/skills/mod.rs:145-146`（`SkillReadMeta.description`）、`src/app/state/lx/chat/tool_view/skill.rs:20`（`SkillDetailView.path`）、`src/ui/main_content/lx/history/tool/skill.rs:24-26, 126-133`（`SkillLayout`、`has_more_with_group`）、`src/app/state/lx/chat/tool_view.rs:572, 627`（过时注释）。
- **错误原因**：精简为不可展开两行身份卡后，上述字段与包装不再被 UI 消费，仍参与序列化、克隆与缓存哈希。
- **修复方案**：移除 `SkillReadMeta.description`（serde 默认忽略旧库未知字段，保持向后兼容）、`SkillDetailView.path`、`SkillLayout` 冗余包装，并同步 `tool_signature.rs` 与 `tool_view.rs` 注释。

### P3-2：新增 Tooltip 文案风格与终端焦点预期统一
- **关键点**：`src/ui/text/tooltip.rs:39-42`
- **错误原因**：4 条新文案使用首字母大写，与同文件其余全小写风格不一致；且主区默认是终端 PTY，`Alt+1`/`Alt+2` 在 PTY 焦点下会被透传给 shell，直接写 `(Alt+1)`/`(Alt+2)` 易误导用户。
- **修复方案**：统一为小写简短文案（`"toggle workspaces panel"`、`"toggle right panel"`、`"scroll right tabs left"`、`"scroll right tabs right"`）。

### P3-3：测试辅助与断言细节对齐
- **关键点**：`src/event/tests/compact.rs:15, 405`、`src/ui/right_panel/tests.rs:825`、`src/ui/controls/tests.rs:240-265`、`src/ui/main_content/lx/history/tool/skill/tests.rs`。
- **错误原因**：`compact_geometry` 仍调 `compute_with_panel`；`compact_hover_never_arms_tooltip_or_divider_hover` 命名与断言相反；`right_panel/tests.rs:825` 注释阈值 `>=42` 与实际 `>=39` 不符；缺少 `Todo`/`[unpin]` 与窄宽错误/CJK 行高回归测试。
- **修复方案**：逐项修正并补全回归测试。

### P3-4：特性文档与项目规范文档漂移同步
- **关键点**：`docs/feature/lx-skill-card-and-compact-layout-parity/design.md`、`docs/feature/lx-skill-card-and-compact-layout-parity/task.md`、`docs/standards/tui-design-requirements.md:26, 53, 207-211`。
- **错误原因**：`bcfcb720` 精简 Skill 卡片后未同步 `design.md` 正文与 `task.md`；多处函数名/文件路径/几何阈值已演进；`tui-design-requirements.md` 旧章节仍写 4-Tab 尾部丢弃策略。
- **修复方案**：全面对齐三份文档与最终代码实现。
