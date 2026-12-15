# 任务清单：Preview 子 Tab、Grill Me 底部补充说明与内置 System Skills

> **关联设计**：[`design.md`](./design.md) | **审查记录**：[`review.md`](./review.md)  
> **当前状态**：已完成全部 T1–T11 及 `review.md` P1–P3 审查修复与验证（工作区分支 `right-panel-preview-tabs-grill-notes-and-builtin-skills`，待用户确认是否合并）

## 项目硬约束（实现时逐项核对）

- [x] 单文件行数严格 `< 1000` 行（原 `src/ui/right_panel/preview.rs` 拆分为 `preview/{mod,grill,selection,tests}.rs`）。
- [x] 生产代码禁止 `unwrap()` / `expect()`、`println!` / `eprintln!`。
- [x] `ui/` 纯只读渲染 `&AppState`，禁止修改状态或执行 IO；按键路由集中在 `src/input/` 与 `src/event/`。
- [x] 所有 TUI 用户可见文案集中到 `src/ui/text/preview.rs` 且一律英文；所有模型可见提示词与内置 `SKILL.md` 一律英文。
- [x] Web 静态资源遵循 `docs/standards/html-assets.md`（HTML/CSS/JS 分文件、默认英文 + `i18n_dict.js` 中文词条）。
- [x] 不做无必要的 DB Schema 版本迁移（`PreviewSubmission.notes` 通过 `#[serde(default)]` 向后兼容 `answers_json`）。

---

## T1：协议层与汇报格式化（`PreviewSubmission.notes`）

**目标**：扩展 `PreviewSubmission` 支持可选轮次级补充说明，打通 `<preview-result>` 唤醒格式与主消息流 `Preview report` 卡片，保持 100% 向后兼容。

- [x] 修改 `src/chat/tools/preview.rs`：
  - `PreviewSubmission` 增加 `#[serde(default, skip_serializing_if = "Option::is_none")] pub notes: Option<String>`。
  - 更新 `format_wakeup_report`：当 `notes` trim 后非空时，在 `</preview-result>` 前追加 `<notes>\n...\n</notes>\n`；为空时输出与旧版一致。
  - 更新 `format_report_for_ui`：当 `notes` trim 后非空时，在题目列表末尾追加 `**Additional notes**\n   ...` 块。
- [x] 更新 `src/chat/tools/preview/tests.rs`：
  - 补充 `notes: None` 旧 JSON 反序列化兼容测试。
  - 补充 `notes: Some(...)` 多行文本在 `format_wakeup_report` 与 `format_report_for_ui` 中的格式断言。
- [x] **验收命令**：`rtk cargo test chat::tools::preview`

---

## T2：App 状态与更新逻辑（`PreviewTab` + `GrillFocusTarget` + `notes_input`）

**目标**：建立可扩展的 per-pane `PreviewTab` 状态与 Grill 轮次底部补充说明草稿状态机，覆盖编辑、提交、锁定与 `/rewind` 回填。

- [x] 修改 `src/app/state/lx/preview.rs`：
  - 新增 `PreviewTab` 枚举（`Grill`，含 `ALL`、`from_payload`、`label`）。
  - 新增 `GrillFocusTarget` 枚举（`Question(usize)`、`Notes`）。
  - `PreviewRoundState` 新增 `submitted_notes: Option<String>`、`notes_input: TextInput`、`focus: GrillFocusTarget`（替换散落 `focused_question` 为单一真源，或同步提供便捷读取方法）。
  - 更新 `PreviewRoundState::new_pending`、`from_record`（支持解析 `PreviewSubmission.notes` 并在 `Pending` 时回填 `notes_input`）、`lock_submitted`（保存 `submitted_notes` 并清空 `notes_input`）、`mark_cancelled`（清空 `notes_input`）。
  - `LxPreviewState` 新增 `active_tab: PreviewTab`，补充 `scroll_for` / `scroll_mut_for` / `has_pending_in` / `select_tab`；`push_pending` 与 `open_round_target` 自动切到目标 `PreviewTab` 并归零该 Tab 滚动。
- [x] 修改 `src/app/update/preview.rs`：
  - 新增 `select_preview_tab(state, tab)` 与 `focus_notes(state)`。
  - 更新 `active_input_selected_text`、`insert_char`、`paste_text`、`apply_edit_key`、`insert_newline`，按 `round.focus` 分派到 `drafts[idx].input` 或 `round.notes_input`（均遵守 `MAX_ANSWER_CHARS`）。
  - 更新 `submit_current_round`：未答校验失败时将 `round.focus` 定位到 `GrillFocusTarget::Question(missing)`；校验通过时收集 trim 后的 `notes` 构造 `PreviewSubmission`。
- [x] 同步更新 `src/event/chat/preview.rs` 与 `src/event/daemon.rs`：
  - `lock_submitted` 调用点透传 `submission.notes.clone()`。
  - 适配所有测试夹具中的 `PreviewSubmission` 初始化。
- [x] 补充状态与更新单测（覆盖 `PreviewTab` 自动切换、`Notes` 输入/粘贴/选区复制/提交锁定与 `/rewind` 回填）。
- [x] **验收命令**：`rtk cargo test preview`

---

## T3：UI 模块拆分、Preview 子 Tab 栏与底部补充说明卡片

**目标**：将原 `src/ui/right_panel/preview.rs` 拆分为 `preview/{mod,grill,selection,tests}.rs`，在顶栏首行实现可扩展子 Tab 切换，在 Grill 轮次底部渲染可选补充说明卡片并打通鼠标/键盘事件。

- [x] 修改 `src/ui/text/preview.rs`：
  - 新增 `PREVIEW_TAB_GRILL` (`"Grill"`)、`PREVIEW_NOTES_TITLE` (`"Additional notes (optional)"`)、`PREVIEW_NOTES_LABEL` (`"Additional notes:"`)、`PREVIEW_NOTES_PLACEHOLDER` (`"Add extra context or constraints for the main agent..."`)。
- [x] 拆分 `src/ui/right_panel/preview.rs` → `src/ui/right_panel/preview/mod.rs` + `src/ui/right_panel/preview/grill.rs`（删除原单文件 `preview.rs`）：
  - `mod.rs`：
    - 扩展 `PreviewHit`（新增 `SwitchTab(PreviewTab)`、`FocusNotes`）。
    - 实现 `tab_rects` 与顶栏渲染（左：子 Tab 栏，复用 `style::right_tab_active()` 与非活跃待处理琥珀 `?` 徽标；右：当前 Tab 状态摘要，防重叠；下接分割线）。
    - `lx` 窗格无轮次空态下保留顶栏子 Tab 栏与分割线，在 `body_rect` 内居中提示。
    - 按 `preview.active_tab` 分派 `render`、`hit_at`、`max_scroll`、`preview_body_geometry`。
  - `grill.rs`：
    - 承载 Grill Me 轮次列表、题卡、多行输入框与底部操作栏。
    - 在 `Pending` 轮次问题列表末尾渲染独立卡片 `Additional notes (optional)` + 暗底多行 `TextInput`（聚焦时顶部 `▂` 暖琥珀高亮并输出硬件光标）。
    - 在 `Submitted` 轮次末尾按需渲染只读 `Additional notes:` 正文（为空时隐藏）。
- [x] 适配 `src/ui/right_panel/preview/selection.rs` 引用路径。
- [x] 修改 `src/event/mouse/press.rs` 与 `src/event/mouse/drag.rs`：
  - `press.rs`：处理 `PreviewHit::SwitchTab(tab)` 立即切换子 Tab 并清选区。
  - `drag.rs`：松开无拖动时处理 `PreviewHit::FocusNotes` 调用 `update::preview::focus_notes`。
- [x] 扩展 `src/ui/right_panel/preview/tests.rs`：
  - 顶栏子 Tab 渲染与 `PreviewHit::SwitchTab(PreviewTab::Grill)` 命中测试。
  - 空轮次状态下顶栏子 Tab 依然可见且可命中测试。
  - `Pending` 轮次底部 `Additional notes (optional)` 卡片渲染、点击命中 `FocusNotes` 与硬件光标测试。
  - `Submitted` 轮次有/无 `submitted_notes` 的只读回显与隐藏测试。
- [x] **验收命令**：`rtk cargo test ui::right_panel::preview`

---

## T4：内置 System Skills 注册表与 `grill-me` 内置化

**目标**：泛化 `src/skills/system.rs` 内嵌注册表，将英文 `grill-me` Skill 与 `lx-guide` 一并编入二进制并同步到 `~/.lx-t[-dev]/skills/.system/`。

- [x] 新增 `src/skills/assets/grill-me/SKILL.md`：
  - 合法 YAML frontmatter（`name: grill-me`、`description`）。
  - 全英文正文：明确要求先查证代码再提问、使用 `preview` 工具（`format: "grill_me"`）发题、发题后立刻结束本轮等待 `<preview-result>`、解析 `<notes>...</notes>` 补充说明并融入后续决策。
- [x] 修改 `src/skills/system.rs`：
  - `LX_GUIDE_FILES` 重构为 `SYSTEM_SKILL_FILES`，纳入 `lx-guide/*` 与 `grill-me/SKILL.md`。
  - `install_system_skills` 遍历 `SYSTEM_SKILL_FILES` 时按各文件 `parent()` 动态 `create_dir_all`，并原子写入 + 更新 `.lx-system-skills.marker`。
- [x] 更新 `src/skills/discover/tests.rs`：
  - 验证 `install_system_skills` 同时安装 `lx-guide` 与 `grill-me`，均被发现为 `SkillSource::System`（只读、默认启用），且幂等无冗余写盘。
  - 验证用户同名 `grill-me` skill 可覆盖内置版本。
- [x] **验收命令**：`rtk cargo test skills::`

---

## T5：Web 设置页 Skills 视图调整

**目标**：在 Web 设置页 `Skills` 中明确突出内置 System Skills（`grill-me`、`lx-guide`），优化只读查看体验并保持中英文 i18n 完整。

- [x] 修改 `assets/web.html`：
  - `#skill-editor` 的 Delete 按钮补充 `id="skill-delete-btn"`。
  - `.editor-head` 下方新增 `<p id="skill-readonly-note" class="hooks-readonly-note hidden" data-i18n>...</p>`。
- [x] 修改 `assets/settings_skills.js`：
  - `entryToSkillRecord` 保留 `source` 字段。
  - `renderSkillList` 将 `entry.source === 'system'` 归入独立的 `Built-in` 分组并置顶渲染。
  - `applySkillRecordToEditor`：只读 skill 显示 `View {name}`、展示 `#skill-readonly-note`（区分 `system` 与 `.agents` 文案）、隐藏 `#skill-delete-btn`；保留 `Enabled` 开关可用。
- [x] 修改 `assets/i18n_dict.js`：
  - 补充 `View {name}` 与两条只读说明横幅的简体中文翻译（复用已有 `Built-in` 词条或按需补充）。
- [x] **验收命令**：`rtk cargo test --test web_assets`

---

## T6：整体验证与门禁检查

- [x] 运行受影响模块全量单测：
  - `rtk cargo test --lib preview`（64 passed）
  - `rtk cargo test --lib skills::`（27 passed）
  - `rtk cargo test --lib settings::service::`（112 passed）
  - `rtk cargo test --test web_assets`（20 passed）
- [x] 运行格式与静态检查：
  - `rtk cargo fmt --check`
  - `rtk cargo clippy --all-targets -- -D warnings`
- [x] 核查变更文件行数均 `< 1000` 行，无 `unwrap()` / `expect()` / 中文 UI 文案泄漏。
- [ ] 提交给用户执行 `cargo run` 进行 TUI 与 Web 设置页交互验收。

---

## T7：题卡隔行与 Preview 底部滚动占位

- [x] 修改 `src/ui/right_panel/preview/grill.rs`：
  - 在 `Recommended:`、`Example:`（存在时）、`Answer:` 之前各插 1 行空行。
  - 增加 `bottom_padding(body_h: u16) -> usize = usize::from(body_h / 2)` 底部滚动留白，统一作用于 `max_scroll`、`body_geometry`、`render_body`、`hit_at` 与 scrollbar。
- [x] 更新 `src/ui/right_panel/preview/tests.rs`：补充隔行与底部滚动留白单测。
- [x] **验收命令**：`rtk cargo test --lib ui::right_panel::preview`

---

## T8：跳过 Preview 自动作废、`Preview report` 单独 `/rewind` 与恢复重新作答

- [x] 修改 `src/db/preview.rs` 与 `src/db/preview/tests.rs`：
  - 新增 `cancel_pending_previews_by_message`。
  - 扩展 `reconcile_preview_on_rewind` 支持 `status IN ('submitted', 'cancelled')` 在绕过/提交消息被撤回时解锁回 `pending`。
- [x] 修改 `src/event/chat/stream_start.rs`：普通用户消息发起新轮次时自动作废挂起 Preview 并绑定绕过消息 ID，同步内存态清除 `Preview?` 徽标。
- [x] 修改 `src/app/state/lx/rewind.rs`、`src/app/update/chat/rewind.rs`、`src/ui/text/chat.rs`、`src/ui/text.rs`、`src/ui/main_content/lx/slash.rs`：
  - 新增 `RewindTargetKind::PreviewReport`、`RewindAction::RestorePreviewReport`、`RewindPanel::for_preview_report()`，支持像 `/compact` 一样单独撤回 `Preview report` 且不回填 raw XML 到输入框。
- [x] 修改 `src/event/chat/rewind.rs`：`handle_rewind_finished` 成功后立即重载 `pane.lx.preview` 内存态。
- [x] 补充 DB 与 rewind 单元测试。
- [x] **验收命令**：`rtk cargo test --lib db::preview && rtk cargo test --lib system_rewind`

---

## T9：内置 `grill-me` 改名 `lx-grill` 与 `@[refer-skill]` 去路径修复

- [x] 将 `src/skills/assets/grill-me/SKILL.md` 重命名为 `src/skills/assets/lx-grill/SKILL.md`（frontmatter `name: lx-grill`）。
- [x] 修改 `src/skills/system.rs` 与 `src/skills/mod.rs`：更新 `SYSTEM_SKILL_FILES`，导出 `builtin_skill_body(name: &str) -> Option<&'static str>`。
- [x] 修改 `src/app/state/lx/mention.rs` 与 `src/app/prompt/mention/mod.rs`：`SkillSource::System` 插入 `@[refer-skill](<name>)`，不暴露 `~/.lx-t-dev/...` 路径。
- [x] 修改 `src/event/chat/skills.rs`：`reference_blocks` 优先从 `builtin_skill_body` 加载内置 skill 正文（零读盘）。
- [x] 修改 `assets/settings_skills.js` 与 `assets/i18n_dict.js`：内置 skill 的 `#skill-path` 展示 `Built-in (embedded)`。
- [x] 更新并补充 `skills`、`mention`、`event::chat::tests::skills`、`web_assets` 单测。
- [x] **验收命令**：`rtk cargo test --lib skills:: && rtk cargo test --lib builtin_system_skill_inserts_logical_name_without_local_path && rtk cargo test --test web_assets`

---

## T10：嵌套 `lx-native` 同步、`Preview report` 专属 Rewind 文案、无 Preview Toast 与 Daemon `@` 附件即时显示

- [x] 嵌套 `lx-native` (`lxc`) 同步：
  - `src/app/update/chat/daemon.rs`：`TurnSubmitted` 与 `SessionExecutionStarted` 遍历 `panes_bound_to_lx_preview` 同步作废挂起 Preview（含终端托管的 `lx-native` 窗格）。
  - `src/event/chat/rewind.rs` & `src/app/update/pane/runtime.rs`：嵌套 `lx-native` `/rewind` 后发 `OSC 777;lx-open-preview`（有解锁 `Pending` 轮次带出 `(round_index, call_id)` 自动展开，否则发 `__sync__` 静默重载），外层 TUI 失效 `preview.loaded` 并入队 `Effect::LoadPreview`。
- [x] `Preview report` 撤回对齐 `/compact` 与专属提示文案：
  - `src/app/state/lx/rewind.rs`：`RewindAction::RestorePreviewReport` 取消文件快照依赖（`reverts_files = false`、`fills_draft = false`），`notice_kind()` 映射为 `"delete_only"` 满足 SQLite `CHECK` 约束。
  - `src/db/chat/rewind.rs` & `src/ui/text.rs`：`load_notices` 左连接 `agent_rewind_operation` 识别 `action = 'restore_preview_report'`，展示专属文案 `"Preview submission undone; reopened to re-answer."`。
- [x] 移除 `preview` 工具生成内容后的 toast 提示：`src/app/update/chat/daemon.rs` 对 `AttentionPrompt::Preview` 跳过 toast 弹窗。
- [x] 修复 `src/chat/prepare.rs` 对内置 skill (`@[refer-skill](lx-grill)` / `lx-guide`) 优先走 `builtin_skill_body`，消除 `failed to read skill "skill"` 误报。
- [x] Daemon 协议全链路透传 `user_attachments`（`StartTurnResponse`、`TurnSubmitted`、`SessionExecutionStarted`、`TurnSegmentStarted`、`LiveTurnSnapshot`）并补齐开轮状态复位，发送 `@` 引用后首帧立即可见。

---

## T11：3 路并行对抗审查（`review.md`）与 P1–P3 全部修复

- [x] 编写 [`review.md`](./review.md)（P0: 0, P1: 3, P2: 7, P3: 7）。
- [x] 修复 **P1-1**：`src/daemon/coordinator/engine.rs` 在 `pump_chat_streams` 之前挂载 `subagent_report_json` 并落库绑定 `submit_message_id`。
- [x] 修复 **P1-2**：`src/app/update/chat/daemon.rs` 严格校验 `TurnSubmitted` 请求态，防止 SSE `SessionExecutionSettled` 先行回 `Idle` 或 `/new` 后窗格被反向写回 `Streaming`。
- [x] 修复 **P1-3**：`src/event/chat/steer.rs` 与 `src/app/update/chat/daemon.rs` 在流中 `Steer` / `TurnSegmentStarted` 绕过挂起 Preview 时同步作废 DB 与内存态。
- [x] 修复 **P2-1 ~ P2-7**：Web 切语言保留只读 Skill `View {name}` / `#skill-readonly-note` / `Built-in (embedded)`；`install_system_skills` 自动清理退役 `.system/grill-me`；`Submitted` 多行答案折行渲染；`attach_live_turn_snapshot` 补齐开轮状态复位；`mark_preview_cancelled` 使用 `__manual_cancel__` 哨兵防 `/rewind` 误解锁；本地 `stream_start` 绕过取消同步同会话全窗格；Preview 多行输入框 `Cut` 写入剪贴板并支持 `↑`/`↓` 跨行光标移动。
- [x] 修复 **P3-1 ~ P3-7**：同步 `PREVIEW_EMPTY_NO_ROUNDS_HINT` 与 `lx-guide` 文档中的 `lx-grill`；空自定义框无变化按键不误激活光标；`accept_all_recommended` 清理空白草稿；窄宽折行宽度对齐 `content_w`；拦截滚动条列误点击；`/rewind` 删空会话清理 `lx.preview`。
