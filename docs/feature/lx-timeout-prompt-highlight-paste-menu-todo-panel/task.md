# LX 请求超时治理、模板字段高亮、选区包裹右键菜单与 Todo `@` 命令面板对齐：执行任务清单

> 状态：**已完成全部实现与验证（位于 `.worktrees/lx-timeout-prompt-highlight-paste-menu-todo-panel`，待用户确认是否合并至 `dev`）**
>
> 关联设计：`docs/feature/lx-timeout-prompt-highlight-paste-menu-todo-panel/design.md`
>
> 并行委派策略：4 个模块彼此高度解耦，按依赖分两批并行委派（每批最多 3 个 subagent，严格遵守 ≤3 并行上限）：
> - **批次 1（3 路并行）**：Track A（模块一：LLM 超时与重试）+ Track B（模块二：模板字段高亮）+ Track D（模块四：Todo `@` 命令面板）
> - **批次 2（1 路专注实现，避免与批次 1 争用 `overlay.rs`/`menu.rs`/`text/workspace.rs`）**：Track C（模块三：Prompt & `lx` 选区包裹右键菜单与芯片解包）
> - **批次 3（主控统一验收）**：全量 `cargo fmt`、`cargo clippy --all-targets -- -D warnings`、受影响模块测试与回归测试。

---

## Track A：LLM 请求超时与重试治理（`medium-task`）

### A1. 拆分重试与响应头解析模块 `src/chat/client/retry.rs`
- [x] 新建 `src/chat/client/retry.rs`，定义常量：`MAX_RETRIES = 10`、`MAX_TIMEOUT_RETRIES = 3`、`RETRY_BASE_DELAY = 2s`、`RETRY_MAX_DELAY = 10s`、`RETRY_AFTER_MAX = 15min`。
- [x] 实现 `AttemptMeta { should_retry_header, retry_after, quota_exhausted }`。
- [x] 实现 `parse_retry_after(headers, now)`：支持 `retry-after-ms`（优先）、`retry-after` 秒数与 RFC 7231 IMF-fixdate（纯标准库实现，零新增依赖），上限夹至 15 分钟。
- [x] 实现 `parse_should_retry(headers)`（`x-should-retry: true/false`）。
- [x] 实现 `is_quota_exhausted(status, detail)`：识别配额/计费不可重试错误关键词。
- [x] 实现 `should_retry_attempt` 与 `is_transient_code`：扩展 `408`/`409`/`529`、零输出 `"stream ended without completion"` 与 `"request failed:..."`，执行 `MAX_TIMEOUT_RETRIES = 3` 上限。
- [x] 实现 `compute_retry_delay(attempt, retry_after, seed)`：±20% 抖动退避并与 `retry_after` 取最大值。

### A2. 客户端池化复用与超时分层 `src/chat/client/mod.rs`
- [x] 新增 `shared_http_client()`（`OnceLock<Result<reqwest::Client, String>>`），配置 `connect_timeout(15s)`、`tcp_keepalive(30s)`、`pool_idle_timeout(90s)`、`redirect(none)`，替换 `stream_once_inner` 内每次 attempt 重建 client 的逻辑。
- [x] 新增 `ERROR_BODY_TIMEOUT = Duration::from_secs(10)`，非 2xx 响应体读取改用 `ERROR_BODY_TIMEOUT.min(idle_timeout)`，避免 5xx 错误体阻塞 300s。
- [x] 在 `stream_once_inner` 读取响应头 `x-should-retry` / `Retry-After` 并返回 `AttemptMeta`；在 `run_stream_with_log` 跟踪 `timeout_retries` 计数，使用 `tokio::time::sleep_until(deadline)` 执行可取消退避等待。
- [x] 为 `src/event/chat/compact.rs` 增加单次 compact 请求总超时兜底（如 `idle_timeout.max(300s) * 2`），防止 compact 在故障端点无限挂起。

### A3. 单元测试 `src/chat/client/tests/`
- [x] 在 `src/chat/client/tests/retry.rs` 补充测试：
  - `retry-after-ms` / 秒数 / HTTP-date 解析与 15min 夹取、过期日期归零；
  - `x-should-retry: false` 覆盖 503、`x-should-retry: true` 允许重试；
  - 429 配额耗尽错误立即终态不重试；
  - 超时重试达 `MAX_TIMEOUT_RETRIES = 3` 即停止；
  - 零输出断流可重试、已产出内容后永不重试；
  - 抖动区间落在 `[0.8×base, 1.2×base]` 且不小于 `retry_after`；
  - 非 2xx 响应体读取走短超时。
- [x] 运行 `cargo test chat::client` 验证全部通过。

---

## Track B：Prompt 模板块（`&&&` / `+++`）预设 `- xxx:` 字段高亮（`simple-task`）

### B1. 词法识别 `src/ui/markdown.rs`
- [x] `TokenKind` 新增变体 `TemplateField`。
- [x] 定义 `PRESET_TEMPLATE_FIELDS: [&str; 8]`（`Reference`、`Location`、`Description`、`Reproduction`、`Requirements`、`Expectations`、`Notes`、`Goal`）。
- [x] 实现 `preset_template_field_end(line, prefix_end)`：匹配精确预设字段名 + 半角 `:` 或全角 `：`。
- [x] 在 `scan_line` 的 `list_prefix` 分支接入：当 `block.role == BlockRole::Middle` 且为 `- ` 列表项（任意前导空格缩进）且命中预设字段时，产出 `ListBullet` + `TemplateField` 并对其余部分调用 `scan_inline`。

### B2. 样式与映射 `src/ui/style.rs` & `src/ui/right_panel/prompt/mod.rs`
- [x] `src/ui/style.rs` 新增 `pub fn template_field() -> Style { Style::default().fg(Color::Yellow) }`（与 `# Execute Task` 同色系但不加粗）。
- [x] `src/ui/right_panel/prompt/mod.rs` 的 `token_style` 新增 `TokenKind::TemplateField => style::template_field()`。

### B3. 单元测试
- [x] `src/ui/markdown/tests.rs`：覆盖 `&&&` / `+++` 内顶层与缩进 `- Requirements:`、全角冒号 `- Reference：`、冒号后行内 `@`/`` `code` `` 保留、非预设 `- Custom:` 不误染、块外不误染、围栏代码块内不误染。
- [x] `src/ui/style/tests.rs`：在 `editor_palette_stays_ansi_and_independent_from_reading` 中校验 `template_field()` 为 `Color::Yellow`、无 `BOLD` 且非 `Color::Rgb`。
- [x] `src/ui/right_panel/prompt/tests.rs`：补充渲染 buffer 断言确认 `- Requirements:` 的 `Requirements:` 单元格前景色为 `Color::Yellow` 且不含 `Modifier::BOLD`。
- [x] 运行 `cargo test ui::markdown ui::style ui::right_panel::prompt` 验证。

---

## Track C：Prompt 与 `lx` 输入框选区包裹右键菜单 & `[Pasted ...]` 解包移除（`medium-task`）

### C1. 浮层模型与文案
- [x] `src/app/overlay.rs`：
  - `OverlayTarget` 新增 `PromptSelectionWrap { range }`、`PromptPasteChip { raw_range }`、`LxSelectionWrap { pane, range }`、`LxPasteChip { pane, raw_range }`；
  - `MenuCommand` 新增 `WrapAsText`、`WrapAsCode`、`WrapAsLog`、`UnwrapPasteTag`（均不进入 `requires_confirm()`）。
- [x] `src/ui/text/workspace.rs`（及 `src/ui/text/tests.rs`）：新增 `MENU_TITLE_PASTE_WRAP`、`MENU_TITLE_PASTE_TAG`、`MENU_UNWRAP_PASTE_TAG`（`"Remove tag"`），包裹项标签复用 `TEXT_PASTE_ACTION_TEXT` / `TEXT_PASTE_ACTION_CODE` / `TEXT_PASTE_ACTION_LOG`。
- [x] `src/ui/overlay/menu.rs`：补全 `menu_title` 与 `menu_labels` 的穷尽 `match` 分支。

### C2. 编辑器核心操作（Prompt & `lx`）
- [x] `src/app/prompt/folded.rs`：实现 `can_wrap_range`、`wrap_range_as_pasted`、`unwrap_paste_at`（校验受保护行、代码围栏、已有芯片不嵌套、256 KiB 上限；单步可撤销；解包用反转义 `tok.body`）。
- [x] `src/app/state/lx/folded.rs`：实现 `can_wrap_range`、`wrap_range_as_pasted`、`unwrap_paste_at`（校验非 `plain`、非 `Shell` 模式、代码围栏、不嵌套、256 KiB 上限；单步可撤销；清理选区与预览选区）。

### C3. 右键命中分派与菜单执行
- [x] `src/app/update/menu.rs`：
  - 新增打开辅助函数：`open_prompt_paste_chip_menu`、`open_prompt_selection_wrap_menu`、`open_lx_paste_chip_menu`、`open_lx_selection_wrap_menu`；
  - 在 `activate_menu` 中处理上述 4 个 `OverlayTarget` 与 4 个 `MenuCommand`（执行成功后清理选区并维持焦点）。
- [x] `src/event/overlay.rs`（`open_right_click_menu`）：
  - **Prompt 编辑区**：优先级 1 命中 `paste_hit_at(vp_row, vp_col)` → `Remove tag`；优先级 2 有选区且鼠标落在选区内且 `can_wrap_range` → 3 项包裹菜单；否则回落 `open_prompt_editor_menu`；
  - **`lx` 输入框**（位于 `!state.standalone_lx` 之前，确保工作区窗格与 `standalone_lx` 以及 BTW / Agents 追问输入框均支持）：若未落在 `lx` 命令面板 / Ask 面板内且落在 `input_geom(inner, &pane.lx)` 内，优先级 1 命中 `active_editor().paste_hit_at(visual_row, col)` → `Remove tag`；优先级 2 存在 `text_selection_range()` 且右键落在选区内且 `can_wrap_range` → 3 项包裹菜单；否则非 standalone 回落 `open_pane_menu`。

### C4. 单元测试与集成测试
- [x] `src/app/prompt/tests/` 与 `src/app/state/lx/tests/paste_folded.rs`：测试 `wrap_range_as_pasted`、`unwrap_paste_at`（含闭合标签反转义、单步撤销、围栏/受保护行/Shell 模式/超 256 KiB/嵌套芯片拒绝）。
- [x] `src/event/tests/overlay.rs` 与 `src/event/mouse/tests/`：测试 Prompt 选区内外右键分流、Prompt 芯片（折叠态+展开态）右键解包、`lx` 主输入框与 `standalone_lx` 右键包裹与解包、右键打开菜单期间选区保留反显。
- [x] 运行 `cargo test app::prompt app::state::lx app::update::menu event::overlay event::mouse` 验证。

---

## Track D：Todo `@` 命令面板样式与交互对齐 Prompt `@` 面板（`medium-task`）

### D1. `command_panel` 最小扩展
- [x] `src/ui/widgets/command_panel.rs`：给 `CommandItem::Stacked` 增加 `tag: &'a str`（同步补齐既有调用点 `tag: ""`）；更新 `panel_width()` 计入 `Stacked.tag`。
- [x] `src/ui/widgets/command_panel/items.rs`：`Stacked` 分支支持在首行右端绘制 muted `[tag]`，窄宽下保留至少 4 列名称后再隐藏 tag。

### D2. Todo `@` 面板状态与交互对齐
- [x] `src/ui/text/todo.rs`（及 `src/ui/text/tests.rs`）：新增 `TODO_TYPE_PANEL_TAB_ALL`（`"All"`）、`TODO_TYPE_PANEL_TAB_BUILTIN`（`"Built-in"`）、`TODO_TYPE_PANEL_TAB_CUSTOM`（`"Custom"`）、`TODO_TYPE_PANEL_FOOTER`（`"↔ tab · ↑↓ select · ↵ confirm · esc close"`）。
- [x] `src/app/state/todo/type_panel.rs`：新增 `TodoTypeTab::{All, BuiltIn, Custom}`；将 `TodoTypePanelState` 升级为 `tab / active / anchor / viewport / dismissed / query`（与 `MentionPanel` 一致：悬停只动 `active` 不动 `anchor`/`viewport`，键盘 `↑↓` 清 `viewport` 同步 `anchor`，滚轮只动 `viewport` 不动 `active`）。
- [x] `src/app/state/todo.rs`：
  - `type_panel_candidates` 按当前 `tab` 过滤 `All` / `BuiltIn` / `Custom`；
  - 新增 `type_panel_tab`、`type_panel_anchor`、`type_panel_viewport`、`switch_type_panel_tab`、`set_type_panel_tab`；
  - 更新 `move_type_panel`、`set_type_panel_active`、`scroll_type_panel(delta, current_start, visible)`。
- [x] `src/app/update/todo/key.rs` & `src/app/update/todo.rs`：
  - `apply_type_panel_key` 增加 `TodoKey::Left => switch_type_panel_tab(-1)`、`TodoKey::Right => switch_type_panel_tab(1)`；
  - 新增 `select_todo_type_tab(state, index)`；更新 `scroll_todo_types` 传参。

### D3. Todo `@` 面板渲染与鼠标接线
- [x] `src/ui/right_panel/todo/type_panel.rs`：
  - 彻底改用 `command_panel::layout` / `command_panel::render` / `command_panel::tab_at` / `command_panel::item_at`；
  - 顶栏传 `title: Some(text::MENTION_PANEL_TITLE)`（`"@Command"`）与 `tabs: Some(&[All, Built-in, Custom])`，底栏传 `footer: Some(text::TODO_TYPE_PANEL_FOOTER)`；
  - 候选行映射为 `CommandItem::Stacked { icon: Some("●"), icon_style: swatch, label: "<name>:", label_style: swatch, detail: "", tag: "built-in"|"custom" }`；空候选映射为单条 `CommandItem::Inline { label: TODO_TYPE_PANEL_EMPTY, .. }` + `hide_active_marker: true`；
  - 多行编辑条目上下翻转通过子画布 + `PanelPlacement` 精准贴紧编辑行上下缘，绝不覆盖编辑行本身；
  - 新增并导出 `type_panel_layout`、`type_panel_tab_at`（在 `src/ui/right_panel/todo.rs` 导出 `todo_type_panel_tab_at`）。
- [x] `src/event/mouse/press.rs` & `wheel.rs` & `hover.rs`：
  - `press.rs` 优先判 `todo_type_panel_tab_at` 切 Tab，再判 `todo_type_panel_row_at` 采纳，其余面板内点击消费不穿透；
  - `wheel.rs` 改用 `type_panel_layout` 获取 `start`/`visible` 执行视口滚动（不动高亮）；
  - `hover.rs` 保持悬停更新 `active` 且清空底层行悬停、不滚动窗口。

### D4. 测试同步与补强
- [x] 更新 `src/ui/right_panel/todo/tests/type_panel.rs`：验证青色边框、框内 `@Command` + 3 个 Tab 渲染与点击命中、呼吸行、彩色条目 + 右对齐 tag、窄宽隐藏 tag、空态居中、上下翻转不覆盖多行编辑条目。
- [x] 更新 `src/app/update/todo/tests/type_panel.rs`：补充 `←`/`→` 切换 `All / Built-in / Custom` Tab、切 Tab 过滤与状态重置、窗口锚点与显式视口分离测试。
- [x] 更新 `src/event/mouse/tests/type_panel.rs`：补充点击 Tab 切换、悬停不动视口、滚轮不动高亮测试。
- [x] 运行 `cargo test ui::widgets::command_panel ui::right_panel::todo app::update::todo event::mouse::tests::type_panel` 验证。

---

## Track E：Prompt 与 `lx` 输入框列表排版可读性优化（`medium-task`）

### E1. 共享折行引擎 `src/app/prompt/wrap.rs`
- [x] 新建 `src/app/prompt/wrap.rs`，实现 `WrappedSlice`、`ListWrapMeta`、`list_wrap_meta` 与 `wrap_segment`（支持无序/有序/任务列表悬挂缩进、窄窗 `MIN_CONT_WIDTH = 4` 安全降级、ASCII 词边界软折且零字节丢失、中文满宽折行、超长词/URL 兜底硬切）。
- [x] 在 `src/app/prompt/wrap.rs` 编写完备单元测试。

### E2. Prompt 编辑器接入悬挂缩进 + 虚拟项间空行 + 词边界软折
- [x] `src/app/prompt.rs`：`VisualRow` 新增 `pub hang: u16`、`pub spacer: bool` 与 `is_virtual()`。
- [x] `src/app/prompt/viewport.rs`：`visual_rows()` 接入 `wrap` 引擎、围栏追踪与 `prev_wrapped_list` 虚拟空行；同步更新 `cursor_cell`、`cursor_visual_in`、`cell_range_for_display_span`、`unit_cell_range`、`selection_text_with`、`display_content_offset_at`。
- [x] `src/app/prompt/navigation.rs` & `folded.rs`：`move_up`/`move_down` 跳过虚拟行并按屏幕视觉列对齐；`paste_hit_at_content` 跳过虚拟行并扣除 `hang`。
- [x] `src/ui/right_panel/prompt/mod.rs`：绘制 `spacer` 行时保持 `&&&`/`+++` 左侧色条连续，正文行 `text_start` 叠加 `row.hang`，更新 `first_text_row()`。

### E3. `lx` 输入框接入悬挂缩进 + 虚拟项间空行 + 词边界软折
- [x] `src/app/state/lx.rs`：`LxRow` 新增 `pub hang: u16`、`pub spacer: bool` 与 `is_virtual()`；`visual_rows()` 在非 `plain` 且非 `Shell` 模式下接入 `wrap` 引擎与 `prev_wrapped_list` 虚拟空行；更新 `cursor_visual_in()`。
- [x] `src/app/state/lx/edit.rs`、`selection.rs`、`folded.rs`：`move_up`/`move_down`/`select_up`/`select_down` 跳过虚拟行并按屏幕列对齐；更新 `display_offset_at_cell`、`paste_hit_at`、`selection_contains_cell`。
- [x] `src/ui/main_content/lx/input.rs`：`draw_input` 跳过 `spacer` 行并为正文与光标叠加 `row.hang`；`paint_line` 起始列叠加 `row.hang`。

### E4. 测试与验证
- [x] 补全 `src/app/prompt/tests/list_wrap.rs`、`src/ui/right_panel/prompt/tests.rs`、`src/app/state/lx/tests.rs`、`src/ui/main_content/lx/input/tests.rs` 的折行、导航、框选复制、模板色条连续性与渲染断言测试。
- [x] 核查单文件行数 ≤ 1000、无 `unwrap()`/`expect()`，执行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 与受影响模块 `cargo test`。

---

## 最终统一验收（主控执行）

- [x] 核查所有修改文件的行数（生产代码单文件 ≤1000 行，测试文件遵循模块镜像拆分原则 ≤1500 行）。
- [x] 核查生产代码无 `unwrap()` / `expect()` / `println!` / 中文 UI 文案泄漏。
- [x] 执行 `cargo fmt --check`。
- [x] 执行 `cargo clippy --all-targets -- -D warnings`。
- [x] 执行受影响范围及全量 `cargo test`，确认全绿。
- [x] 汇报变更摘要、验证结果、风险与待用户 `cargo run` 交互确认项。
