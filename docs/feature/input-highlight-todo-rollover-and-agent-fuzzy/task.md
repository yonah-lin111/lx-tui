# 任务执行清单：输入框 `@` / 粘贴路径高亮修复、Todo 跨日自动更新与 New Agent 弹窗模糊匹配

> 状态：**已完成实现、Review（P0–P3）全量修复与单元测试验证（待用户确认是否合并到 `dev`）**
> 关联设计文档：[design.md](design.md) | [review.md](review.md)
> 纪律：修复 bug 遵循「先补复现测试 → 再实现 → 验证通过」；所有生产单文件严格 ≤ 1000 行；生产代码禁止 `unwrap()` / `expect()`；TUI 用户可见文案保持全英文。

---

## Phase 1：需求一 —— `Prompt` / `Lx`（含 `Docs`）输入框 `@` 内容与粘贴路径高亮修复

### 1.1 区间追踪核心模块（纯数据、无 IO）
- [x] 新建 `src/app/markdown/spans.rs`：
  - 定义 `TrackedSpanKind::{FileMention, PastedPath, Reference(ReferKind)}`、`TrackedSpan`、`TrackedSpans`；
  - 实现 `insert`（自动去重叠、按 `start` 保序）、`apply_edit`（6 种相对位置分支：后置不动、尾端非空白延伸/空白不吞、前置平移、整块覆盖/含换行解除、内部/跨界伸缩 + `validate_span` 校验）、`deletion_range`（尾随空格/Tab 整块退格）、`span_at`（二分查找）、`clear` / `is_empty`；
  - 在 `src/app/markdown.rs` 声明 `pub mod spans;` 并重导出 `TrackedSpan`、`TrackedSpanKind`、`TrackedSpans`。
- [x] 新建 `src/app/markdown/spans/tests.rs` 单元测试，覆盖全部编辑偏移、边界伸缩、撤销不变量与整块删除场景。

### 1.2 跨平台路径形态解析与词法兜底增强
- [x] 修改 `src/platform/paste_path.rs` 与 `src/platform/mod.rs`：
  - 新增 `parse_path_like_text(text: &str) -> Option<Vec<String>>`（识别 `file://`、Windows 盘符 `X:\` / `X:/`、UNC `\\host\share`、`~/`、至少两段 `/` 的 Unix 绝对路径；明确排除 `/model`、`/cd` 等单斜杠命令与 `//` 注释）；
  - 在 `src/platform/paste_path/tests.rs` 补充跨平台路径与防误判单测。
- [x] 修改 `src/app/markdown.rs` 与 `src/ui/markdown.rs`：
  - 在 `src/app/markdown.rs` 新增共享词法扫描函数 `file_mention_len(text: &str, at: usize) -> Option<usize>`（支持 Windows 盘符 `:`、行号 `:42` / `:10-20`、平衡 `()`/`[]`、路径内 `@`），`mention_token_ranges` 与 `ui::markdown::file_mention_end` 统一调用同一实现；
  - 在 `src/ui/markdown.rs` 新增 `pub fn tracked_span_token_kind(kind: markdown::TrackedSpanKind) -> TokenKind`；
  - 修复 `src/app/prompt/mention.rs`、`src/app/state/lx/mention.rs`、`src/app/state/lx/mention/external.rs` 中未走 `encode_path` 的 `@[refer-*]` 回退拼接；
  - 在 `src/app/markdown/tests.rs` 与 `src/ui/markdown/tests.rs` 补充词法回归测试。

### 1.3 `Prompt` 编辑器（含 `Docs`）接入追踪区间与粘贴分派
- [x] 修改 `src/app/prompt.rs`（严控总行数 ≤ 1000）：
  - `Prompt`、`Snapshot`、`PromptHistory` 增加 `spans: TrackedSpans`；
  - `splice_text` 调用 `self.spans.apply_edit(from, to, insert, &self.text)`；
  - `set_text` / `clear` / `restore` / `save_history` / `restore_history` 同步维护 `spans`；
  - `backspace` 在 `token_ending_at` 后优先调用 `self.spans.deletion_range(&self.text, self.cursor)`；
  - 暴露只读方法 `pub fn tracked_spans(&self) -> &TrackedSpans`。
- [x] 修改 `src/app/prompt/paste.rs` 与 `src/app/prompt/panel.rs`：
  - `paste_stage` 为占位路径登记 `TrackedSpanKind::PastedPath`；`paste_confirm(PasteAction::Reference)` 在 `rewrite_at` 后登记 `TrackedSpanKind::Reference(kind)`；`restore_staged` 随快照恢复 `spans`；
  - 新增 `Prompt::paste_path_like(&mut self, anchor, paths)` 与 `Prompt::paste_path_after_at(&mut self, anchor, paths)`；
  - `mention_confirm` 与 `refer_confirm` 确认插入后登记对应 `TrackedSpanKind`。

### 1.4 `Lx` 输入框接入追踪区间与粘贴分派
- [x] 修改 `src/app/state/lx.rs`（严控总行数 ≤ 1000）：
  - `Lx` 与 `LxSnapshot` 增加 `spans: TrackedSpans`；
  - 暴露 `pub fn tracked_spans(&self) -> &TrackedSpans`，清空/重设输入同步清空 `spans`。
- [x] 修改 `src/app/state/lx/edit.rs`、`src/app/state/lx/panels.rs`、`src/app/state/lx/refer.rs`：
  - 提取统一文本改写原语 `splice_input` 维护 `self.spans.apply_edit`；
  - `backspace` 在 `token_ending_at` 后优先调用 `self.spans.deletion_range(&self.input, self.cursor)`；`undo`/`redo` 同步恢复 `spans`；
  - `mention_confirm`、`refer_confirm`、`paste_open`、`paste_confirm` 登记精确 `TrackedSpan`；
  - 新增 `Lx::paste_path_like(&mut self, paths)` 与 `Lx::paste_path_after_at(&mut self, paths)`。

### 1.5 事件层三类粘贴路径分派与 UI 渲染集成
- [x] 修改 `src/event/paste.rs`：
  - 在 `handle_terminal_paste`、`handle_docs_paste`、`handle_lx_paste_for` 中抽取共享辅助判定「光标紧跟 `@` 后粘贴路径」与「跨系统/远程路径形态粘贴」，按优先级：`@` 后路径合并 > 本机存在路径（`PastePanel`） > 跨系统/远程纯路径高亮 > 长文本折叠/普通文本；
  - 确保 `shell_mode`、`plain`、`/cd` 面板、树/页搜索框不被误触发。
- [x] 修改 `src/ui/right_panel/prompt/mod.rs` 与 `src/ui/main_content/lx/input.rs`：
  - `paint_row` / `paint_line` 接收 `&TrackedSpans`（`lx.shell_mode()` 时传空），在非折叠芯片且非 `CodeFence`/`CodeBlock`/`InlineCode` 保护区内优先命中 `tracked_spans.span_at(raw_pos)`，未命中再回退词法 `tokens`。
- [x] 在 `src/ui/right_panel/prompt/tests/`、`src/ui/main_content/lx/tests/` 与 `src/event/tests/` 补充端到端复现与回归测试：
  - 含空格路径 `@CLenovo\Desktop\eol config` / `@docs/my file.md` 全段高亮（含软折行跨行）；
  - `@` 后粘贴 `"C:\Users\Lenovo\Desktop\eol config"` 合并去引号且整段高亮；
  - `PasteAction::Path` 与跨 OS/远程路径直接粘贴整段高亮；
  - 尾随空格 `Backspace` 一次删净、区间尾端追加字符自动延伸、Undo/Redo 还原高亮、Shell 模式不高亮。

---

## Phase 2：需求二 —— `Todo` 面板跨日时间自动更新判断

### 2.1 平台层本地零点倒计时
- [x] 修改 `src/platform/environment.rs` 与 `src/platform/mod.rs`：
  - 新增 `pub fn seconds_until_next_local_midnight() -> u64`（Unix 走 `localtime_r`，非 Unix/失败退回 UTC）；
  - 新增可测纯函数 `seconds_until_midnight_from_hms(hour, min, sec) -> u64` 并补单元测试。

### 2.2 状态更新与多路径触发接入
- [x] 修改 `src/app/update/todo.rs`：
  - 新增 `pub fn sync_todo_today_date(state: &mut AppState) -> bool` 与 `pub(crate) fn sync_todo_today_date_to(state: &mut AppState, today: &str) -> bool`；
  - 保护边界：`state.todo.is_editing() || state.todo_drag.is_some()` 时返回 `false` 暂缓切换；
  - 若 `was_viewing_today` 为真并跟随切换了 `selected_date`，同步清理 `todo_row_click` / `todo_hover` / `todo_scroll_drag` / `todo_input_drag`；
  - 在 `apply_todo_list` 中调用 `sync_todo_today_date(state)`。
- [x] 修改 `src/app/update/interaction.rs`、`src/app/update/todo.rs` 与 `src/event/mod.rs`：
  - `tick` 中调用 `super::todo::sync_todo_today_date(state)` 并并入返回脏标记；
  - 独立导出 `todo_day_rollover_deadline(now)`（零点 `00:00:01` + 60s 封顶）并由主事件循环 `src/event/mod.rs` 并入 `wait`（不改动 `next_deadline` 空闲态契约）。
- [x] 修改 `src/app/update/chat/recap.rs`：
  - `on_terminal_focus_gained` 追加 `sync_todo_today_date(state)`（`select_right_tab` 保持纯确定性不隐式读墙钟，避免干扰 `[↗]` 跳转历史绑定 Todo）。
- [x] 补充单元测试（遵循单测试文件 ≤ 1000 行拆分规则）：
  - 挂机停在旧今日 → 跨日自动跟随新今日 + 清理瞬态指针 + 弹出顺延横幅；
  - 停在历史某日 → 仅推进 `today_date`，不切走 `selected_date`；
  - 编辑中 / 拖拽中跨日暂缓，结束编辑/拖拽后补同步成功；
  - 同日重复调用返回 `false` 无多余重绘；`next_deadline` 有界且 ≤ 60s。

---

## Phase 3：需求三 —— 左侧 `Agents` 新建弹窗模糊匹配

### 3.1 模块拆出与模糊打分实现
- [x] 新建 `src/app/overlay/new_agent.rs`：
  - 从 `src/app/overlay/mod.rs` 迁出 `NewAgentDialog` 结构与全部方法；
  - 实现 `command_match_target`（剥离外层引号、子命令参数与父目录路径，仅保留可执行文件名）；
  - 实现 `fuzzy_field_score` / `subsequence_metrics` / `agent_match_score`（精确 5000 > 前缀 4000 > 连续子串 3000 > 有序子序列 2000 + 词边界加权 - 跨度惩罚，主名称/命令名 +1 tie-breaker）；
  - `filtered_indices()` 按得分降序、同分按原安装下标升序返回。
- [x] 修改 `src/app/overlay/mod.rs`：声明 `mod new_agent;` 并 `pub use new_agent::NewAgentDialog;`，移除原内联代码块。
- [x] 新建 `src/app/overlay/new_agent/tests.rs` 单元测试：
  - 空查询保原序；
  - `oc` → `opencode`、`cld` → `claude`、`cx` → `codex`、`ag`/`ant` → `agy`、`lt` → `lx`；
  - 相关性排序（如 `c` 时 `codex`/`claude` 前缀排在 `opencode` 子串之前）；
  - 开发态绝对路径 `'/Users/yonah/projects/agent/lx-tui/target/debug/lx-tui' chat` 输入 `oc` / `ag` / `cd` 不误匹配 `lx`；
  - 无匹配返回空且 `selected_agent()` 返回 `None`。

---

## Phase 4：全量校验与文档收尾

- [x] 逐文件核查所有改动生产文件行数均严格 ≤ 1000 行，无 `unwrap()` / `expect()`，无中文界面文案泄漏。
- [x] 执行精确校验与全量验证：
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`（优先跑受影响模块单测，最后跑全量回归）
- [x] 如结构/行为有文档级变化，按需同步更新 `docs/standards/project-directory-structure.md` 或状态标记，并提示用户运行 `cargo run` 验收 TUI 交互与视觉效果。

---

## Phase 5：代码 Review（P0–P3）逐项修复与回归验证

- [x] **P0-1**：`src/chat/prepare.rs`、`src/chat/prepare/web.rs` 与 `src/app/update/chat/{mod,steer,web}.rs` 接入 `file_mention_body_len` 与 `TrackedSpans`（`tracked_mention_ranges_for_trimmed` / `*_with_spans`），彻底解决含空格与特殊符号 `@` 提及发送期丢附件/图片问题，并补 5 项单测。
- [x] **P1-1 / P1-2 / P1-3**：`paste_verbatim_path` 排除尾随空白并采用 `splice_*_no_extend` 避免吞并前邻区间；`Lx::paste_open` 接入选区替换与芯片边界对齐并移除死代码 `paste_insertion`；`TrackedSpans` 禁止 `Reference` 右边界自动延伸。
- [x] **P1-4 / P2-1 / P3-1**：跨日后即时刷新已打开的 `/addTodo` 选择器（`refresh_open_todo_chooser`）；`Overlay::MoveTodo` 与 Todo 右键菜单打开期间暂缓跨日；`ScopeList` 保留 `todo_input_drag`；修正 `apply_todo_list` 清理与日期对齐顺序。
- [x] **P1-5 / P1-6 / P3-2**：`NewAgentDialog::select` 保留 `viewport` 防双击跳行；`command_match_target` 跨平台剥离 `/` 与 `\`、支持 shell 转义引号及 `.exe`/`.cmd`/`.bat`/`.ps1` 后缀；接入 `markdown::fuzzy::fuzzy_score` 与多词空白查询；修复尾斜杠/非溢出滚动与主别名 tie-breaker。
- [x] **P1-7 / P1-8**：将 `src/event/paste.rs` 内联测试拆分至 `src/event/paste/tests.rs`；同步更新 `design.md`、`task.md`、`review.md` 与 `docs/standards/project-directory-structure.md`。
- [x] **P2-2 / P2-3 / P2-4 / P2-5 / P2-6 / P3-3**：`at_mention_paste_boundary` 先经 `mask_pasted_text` 遮蔽折叠芯片；`is_path_like` 排除 `/* ... */` 块注释；`event/input.rs` 将 `agents_editing()` 路由至 `handle_lx_paste_for`；收紧 `has_matching_delimiter` 与 `"@ "` 校验；保护反引号/围栏 `TokenKind::Marker`；`Prompt` 粘贴对齐 `snap_pasted_range`、`Lx` 补空路径防御。
