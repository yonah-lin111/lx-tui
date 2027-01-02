# `/cd` 目录分组与 `Context update` 卡片 — 代码 Review

- **Review 日期**：2027-01-02
- **范围**：`feat/lx-cd-and-context-update` 相对 `dev` 的全部改动（14 次提交、133 个文件：v61 迁移、`/cd` 分组与异步 worktree 发现、统一 `Context update` 卡片、Agent 目录切换原位替换、Plan A 锚定模型/思考等级更新、协议 XML 剥离与状态后缀小写统一）。
- **方法**：3 路并行只读 `explore` 对抗式全链路审查（DB/迁移/Daemon/Context、App/Event、UI 渲染/缓存/文档对齐）+ 逐文件源码核验与定向回归测试。
- **结论**：未发现崩溃或数据损坏级 **P0** 缺陷；发现 **2 个 P1**、**6 个 P2**、**4 个 P3** 问题，已全部修复并补齐回归测试与文档对齐。
- **合并**：已随 `feat/lx-cd-and-context-update` 于 2027-01-02 合并至 `dev`（merge `c80e7345`），并同步移除 worktree `.worktrees/lx-cd-and-context-update`、分支及隔离开发库。

---

## P0 — 合并前必须修复

无。经全链路审查，序列号分配（`next_session_sequence` 纳入 `agent_model_switch`）、v61 幂等迁移、Daemon 协议 v4 兼容校验、`Context update` 点击热区与空消息 `/cd` 守卫均未发现 P0 级破坏性缺陷。

---

## P1 — 高概率状态与缓存错误

### P1-1 `fork_session` 丢失 `agent_message.is_prompt_turn`

- **位置**：`src/db/chat/fork/rows.rs`（`MessageRow`、`load_messages`）、`src/db/chat/fork.rs`（`fork_session` 与子代理分叉的两处 `INSERT INTO agent_message`）。
- **关键点**：分叉复制 `agent_message` 行时未查询也未写入 v61 新增的 `is_prompt_turn` 列，导致新会话中所有被复制消息的 `is_prompt_turn` 全部退回 `NULL`。
- **错误原因**：分叉后 `model_switch::last_prompt_model_in_session` 查不到 `is_prompt_turn = 1`，会降级走旧库 `is_prompt_turn IS NULL` 兜底查询；而兜底查询只排除 `stop_reason = 'steer'`、`subagent_report_json IS NOT NULL` 与 `kind != 'chat'`。源会话中显式标记 `is_prompt_turn = 0` 的无 `subagent_report_json` 合成 `chat` 轮在分叉后变为 `NULL`，被误当作真人提示词基线，导致下一轮漏发或误发锚定模型更新。
- **修复**：在 `MessageRow` 增加 `is_prompt_turn: Option<i64>`，`load_messages` 查询该列，`fork.rs` 两处 `INSERT INTO agent_message` 原样写入 `message.is_prompt_turn`。
- **回归**：`db::chat::model_switch::tests::fork_preserves_is_prompt_turn_for_synthetic_turns`。

### P1-2 `history_signature` 漏掉锚定模型切换渲染字段

- **位置**：`src/ui/main_content/lx/history/cache/signature.rs`（`history_signature`，`source.switches` 循环）。
- **关键点**：块级 `model_switch_block_signature` 已纳入 `after_user_sequence`、`from_provider`、`from_variant`，但外层 `history_signature` 漏掉了 `sw.after_user_sequence`、`sw.from_provider`、`sw.from_model`、`sw.from_variant`。
- **错误原因**：`history_signature` 决定是否触发整个 `HistorySnapshot` 重建。当某条 `ModelSwitchNoticeView` 在回填或事件更新中仅改变上述字段时，外层快照签名不变，块级缓存不会被重新求值，卡片停留在旧形态或过期摘要。
- **修复**：在 `history_signature` 的 `source.switches` 循环中补齐 `after_user_sequence`（区分 `None` 与 `Some(0)`）、`from_provider`、`from_model`、`from_variant`。
- **回归**：`ui::main_content::lx::history::tests::model_switch::history_signature_invalidates_when_anchored_model_switch_fields_change`。

---

## P2 — 边界行为缺陷与文档漂移

### P2-1 `take_back_unanswered_turn` 误拦截带锚定 `agent_model_switch` 的末轮

- **位置**：`src/db/chat/rewind.rs`（`take_back_unanswered_turn`）。
- **关键点**：`extra_events` 查询使用 `COALESCE(after_user_sequence, sequence) >= ?2`（`?2 = u_seq`），把当前末轮自己的锚定模型更新记录也计为阻塞事件。
- **错误原因**：`begin_turn_with_context` 在开轮事务内原子写入 `after_user_sequence = u_seq` 的锚定模型更新。只要该轮触发了模型或思考等级切换，哪怕尚未产出任何正文或工具调用就中断，`u_seq >= u_seq` 恒成立，导致 `take_back_unanswered_turn` 必然返回 `Err(DbError::RewindTargetChanged)`。
- **修复**：改为仅拦截独立旧事件或更晚锚定事件（`(after_user_sequence IS NULL AND sequence >= ?2) OR (after_user_sequence IS NOT NULL AND after_user_sequence > ?2)`），并在同事务内 `DELETE FROM agent_model_switch WHERE session_id = ?1 AND after_user_sequence = ?2`。
- **回归**：`db::chat::model_switch::tests::take_back_unanswered_turn_deletes_own_anchored_model_switch`。

### P2-2 `strip_protocol_xml_tags` 存在带属性单行标签误删正文与代码块围栏边界缺陷

- **位置**：`src/ui/main_content/lx/history/system_event.rs`（`is_protocol_xml_tag_line`、`strip_protocol_xml_tags`）。
- **关键点**：
  1. 带属性或内联正文的单行开闭标签（如 `<system-update id="1"> text </system-update>`）因首尾分别匹配 `<` / `>` 且首词命中白名单，整行正文会被静默吞掉；
  2. 自闭合标签（如 `<previews/>`）因标签名含末尾 `/` 未命中白名单；
  3. 未跟踪 Markdown 代码围栏（```` ``` ```` / `~~~`），代码块内示例标签会被误删或误反转义。
- **错误原因**：纯基于首尾字符 `<`/`>` 和首词白名单做启发式过滤，未检查标签内部是否含其他 `>` 或 `<`，也未维护围栏状态。
- **修复**：
  - 仅在 `inner` 不包含 `<` 与 `>` 时认定为独立单标签行，并对标签名去掉末尾 `/` 以支持自闭合标签；
  - 维护 Markdown 代码围栏状态，围栏内部原样保留不做剥离或反转义。
- **回归**：`ui::main_content::lx::history::tests::model_switch::strip_protocol_xml_tags_preserves_inline_text_and_fenced_code_blocks`。

### P2-3 同仓 linked worktree 内的嵌套独立 Git 仓库漏检，误归入 `Worktrees`

- **位置**：`src/event/chat/cwd_switch.rs`（`discover_cd_worktrees_blocking`）。
- **关键点**：`independent_git_roots` 探测只扫描位于 `anchor_root` 内且不在 `other_worktrees` 下的历史路径，跳过了同仓其他 worktree 目录树。
- **错误原因**：无论 linked worktree 位于主 checkout 外部（如 `/repos/wt-feat/vendor/subrepo`）还是内部（如 `/repo/.worktrees/wt-feat/vendor/subrepo`），其嵌套的独立 Git 仓库都因被 `continue` 跳过而未进入 `independent_git_roots`，随后 `classify_path` 命中 `other_worktrees` 并错误归入 `CdGroup::Worktrees` 而非 `CdGroup::External`。
- **修复**：探测条件改为位于 `anchor_root` 或任一 `other_worktrees` 之下的历史路径，移除跳过 `other_worktrees` 子树的 `continue`。

### P2-4 `lx exec` 续轮传入空 `model_display_names`，导致 `from_label` 退化为裸 ID

- **位置**：`src/chat/agent/exec/mod.rs`（`assemble_exec_turn_with_snapshot`）、`src/chat/agent/exec/cli.rs`（`ExecModelTarget`、`resolve_model_target`）。
- **关键点**：`assemble_exec_turn_with_snapshot` 固定传入 `HashMap::new()` 作为 `BeginTurnContext::model_display_names`。
- **错误原因**：TUI 路径会从 `models.settings.providers` 构建 `(provider, model) -> display_name` 查找表，而 `exec` 传空表，导致 `begin_turn_with_context` 生成锚定切换的 `from_label` 退回裸 `before.model` ID，与 `to_label` 及 TUI 格式不一致。
- **修复**：在 `ExecModelTarget` 上携带由 `AiSettings.providers` 构建的 `model_display_names`，在 `assemble_exec_turn_with_snapshot` 中透传给 `BeginTurnContext`。

### P2-5 `model_switch_block_signature` 漏掉 `from_model` 且 `timeline.rs` 重复锚点静默覆盖

- **位置**：`src/ui/main_content/lx/history/cache/block_signature.rs`（`model_switch_block_signature`）、`src/ui/main_content/lx/history/timeline.rs`（`anchored_model_switches`）。
- **关键点**：
  1. `model_switch.rs` 在 `from_label` 为空时回退展示 `from_model`，但 `model_switch_block_signature` 未哈希 `notice.from_model`；
  2. `timeline.rs` 用 `HashMap::insert(anchor, idx)` 建立锚点映射，若内存中出现重复锚点会静默覆盖且无日志。
- **错误原因**：块级缓存指纹与实际渲染依赖不完全一致；异常投影状态缺少可观测性。
- **修复**：`model_switch_block_signature` 补哈希 `notice.from_model`；`timeline.rs` 在 `insert` 返回 `Some(prev)` 时记录 `tracing::warn!`。

### P2-6 `design.md` 与 `task.md` 滞后于最新 UI 补充提交与验收状态

- **位置**：`docs/feature/lx-cd-and-context-update/design.md`、`docs/feature/lx-cd-and-context-update/task.md`。
- **关键点**：
  1. `design.md` 顶部仍标注“等待用户审核，尚未实施”，且 `/cd` 面板（已改为 `GroupedPanelModel` 独立分组头）、`Context update` 卡片（已改为 2 行折叠态 `◆ Context update · <Directory|Model|Reasoning>` + 整卡可点 + `prompt inject:` + 协议 XML 剥离）及小写状态后缀未同步；
  2. `task.md` 顶部写已完成但下方 T1–T9 复选框全部未勾选，且部分条款仍引用旧 3 行卡片与固定组名列描述。
- **错误原因**：4 笔 UI 补充提交与实施完成状态未回写到 feature 文档。
- **修复**：同步更新 `design.md` 与 `task.md` 为现行实现与已验证状态。

---

## P3 — 契约一致性与防御性清理

### P3-1 `tool_signature` 漏掉 `CwdToolDetailView::context_update_text`

- **位置**：`src/ui/main_content/lx/history/cache/tool_signature.rs`（`Some(ToolDetailView::Cwd(view))`）。
- **关键点**：未哈希 `view.context_update_text`，存在共享工具指纹口径缺口。
- **修复**：补哈希 `view.context_update_text.as_deref().unwrap_or("")`。

### P3-2 `context_injection::build` 剥离 XML 后正文为空缺少过滤

- **位置**：`src/ui/main_content/lx/history/context_injection.rs`（`build`）。
- **关键点**：`context_update_card` 对 `strip_protocol_xml_tags` 结果做了 `!text.trim().is_empty()` 过滤，但 `context_injection::build` 未做同等保护。
- **修复**：仅在剥离后非空时渲染压暗正文行，避免仅含外层标签的 section 产生空块。

### P3-3 `/cd` 面板关闭代次与 `slash_model` 死参数清理

- **位置**：`src/app/update/chat/slash_cd.rs`（`apply_cd_panel_enter`）、`src/app/update/chat/slash.rs`（`refresh_slash_panel`）、`src/app/update/chat/slash_model.rs`（`commit_model_switch_now`、`commit_pending_model_switch`）。
- **关键点**：
  1. 3 处关闭 `SlashPanel::Cd(_)` 的分支未同步调用 `bump_cd_panel_generation()`；
  2. `commit_model_switch_now` 仍保留延迟提交后的废弃参数 `models`、`from_override` 及 `pane_cwd`（被 `let _ = ...` 吞掉）。
- **修复**：在 3 处关闭 `/cd` 面板路径补齐 `bump_cd_panel_generation()`；精简 `commit_model_switch_now` 签名与 `commit_pending_model_switch` 中无副作用的 `from_selection` 计算。

### P3-4 `persist_result_with_notes` 用字节长度相等判断是否未截断

- **位置**：`src/chat/agent_loop/tool_batch.rs`（`finalize_with_note_budget`、`persist_result_with_notes`）。
- **关键点**：`model_output.len() == effective.len()` 在附加 `auto_switch_note` 时恒为 `false`，将“基础输出被截断”与“追加了目录尾注”混为一谈。
- **修复**：由 `finalize_with_note_budget` 显式返回 `base_truncated: bool`，`persist_result_with_notes` 改用 `!was_spilled && !base_truncated`。

---

## 附：回归验证中同步修复的 4 处过时测试断言

- `src/app/update/chat/tests/thinking.rs::active_session_cycle_records_mergeable_model_switch_notice`：对齐 D6/D7（Ctrl+T 选择阶段仅更新选择并派发 `SetChatSessionModel { commit: None }`，不立即写入模型更新卡）。
- `src/db/service/tests/resume.rs::resume_restores_persisted_model_switches`：验证未发送前 `/resume` 只恢复选择无假卡，提交新真人轮后再 `/resume` 完整恢复锚定切换记录。
- `src/ui/main_content/lx/history/tool/tests/cwd_cards.rs`（2 处）：箭头 `→` 样式断言同步为 `style::muted()`。
