# 代码评审报告：粘贴行数阈值、自定义粘贴/选区右键菜单与缩进对齐

> 评审范围：工作区分支 `feat/paste-threshold-custom-menu-and-indent`（对比基线 `dev`）
> 结论：**全部 19 项发现均已修复，已合并到 `dev`（快进合并、无冲突）**
> 关联文档：
> - 设计方案：`docs/feature/paste-threshold-custom-menu-and-indent/design.md`
> - 任务清单：`docs/feature/paste-threshold-custom-menu-and-indent/task.md`
>
> 严重度分级：`P0`（阻断/测试失败） → `P1`（高优功能/正确性缺陷） → `P2`（边界/性能/规范超限/文档漂移） → `P3`（次要一致性与测试补齐）

---

## 总览

| 编号 | 级别 | 关键点 | 核心位置 | 状态 |
|---|---|---|---|---|
| P0-1 | P0 | 既有单测 `lx_view_edits_input_and_pastes_text` 未随默认阈值上调至 5 同步更新，导致 `cargo test --lib` 失败 | `src/event/tests/lx_view.rs:39-64` | 已修复 |
| P1-1 | P1 | `paste_continuation_indent` 基于 `mask_pasted_text` 空格串计算缩进，导致折叠芯片之后粘贴出现大量幽灵空格 | `src/app/prompt/wrap.rs:204-218`、`src/event/paste.rs`、`src/app/prompt/folded.rs`、`src/app/state/lx/folded.rs` | 已修复 |
| P1-2 | P1 | `lx` 聊天历史（主会话 / BTW / Agents / External）与 BTW/Agents 追问编辑框未透传 `custom_paste_items`，自定义芯片配色丢失退化为灰底 | `src/ui/main_content/lx/history/paint.rs:635`、`src/ui/main_content/lx.rs:555`、`src/ui/main_content/lx/task/{btw,agents}.rs` | 已修复 |
| P1-3 | P1 | `try_parse_token` 开标签守卫使用无界前缀 `<{tag}`，正文含更长前缀标签（如 `<pasted-code-diff>` 嵌于 `<pasted-code>`）时整块解析失败 | `src/app/paste/folded.rs:813-819` | 已修复 |
| P1-4 | P1 | 同一行存在两个已展开的多行折叠芯片（或正文以 `\n` 开头）时，第二个芯片续行缩进丢失归零 | `src/app/prompt/viewport.rs:62-97`、`src/app/state/lx/folded.rs:335-367` | 已修复 |
| P1-5 | P1 | `Overlay::Menu` 在 30 个自定义项溢出终端高度时无滚动窗口，尾部项不可达且点击底边框误触发隐形菜单项 | `src/ui/widgets/menu.rs:42-105`、`src/app/overlay.rs:335`、`src/event/mouse/wheel.rs:467` | 已修复 |
| P1-6 | P1 | `put_config` 混用 `serde_json` 与旧手写 `JsonParser`，合法 JSON（含负数/浮点未知键）被拒且 `web_search` 存在 `U+FFFD` 代理对风险 | `src/settings/service/handlers.rs:397-413` | 已修复 |
| P1-7 | P1 | `paste_line_threshold` 前端输入 `1e500` 时序列化为 `null`，后端直接 `continue` 返回 200 静默丢弃修改 | `assets/settings.js:406-426`、`src/settings/service/handlers.rs:533-542` | 已修复 |
| P1-8 | P1 | TUI 磁盘热重载未覆盖 `TerminalEvent::Paste` 与右键 `Mouse` 事件，独立/嵌套 `lx` 使用过期 `paste_config` | `src/event/config_reload/mod.rs:563-577`、`src/event/mod.rs:678-689` | 已修复 |
| P2-1 | P2 | `try_parse_token`、`starts_with_close_tag_suffix` 与 `parse_report_header` 无界 `.find()` 在畸形输入下退化为 $O(N^2)$ | `src/app/paste/folded.rs:452-460, 776-778, 844` | 已修复 |
| P2-2 | P2 | Prompt `paste_anchor` 忽略单格词/行选区 `allow_single_cell`，与 `apply_editor` 选区替换范围不一致 | `src/event/paste.rs:177-189` | 已修复 |
| P2-3 | P2 | `handle_lx_paste` 与 `paste_open` 仅守卫 `shell_mode()`，遗漏 `plain` 模式守卫 | `src/event/paste.rs:104`、`src/app/state/lx/panels.rs:574` | 已修复 |
| P2-4 | P2 | `TextPastePanel` 溢出显示滚动条时，Prompt 与 `lx` 鼠标滚轮均被直接吞掉而无法滚动 | `src/app/paste/text.rs`、`src/event/mouse/wheel.rs:473, 663` | 已修复 |
| P2-5 | P2 | `CustomPasteItem` 静默填充缺省 `color` 且忽略未知字段（如拼写 `colour` 返回 200） | `src/config/paste.rs:148-153`、`src/settings/service/handlers.rs:547` | 已修复 |
| P2-6 | P2 | `assets/settings.js` 膨胀至 1055 行，超出 `docs/standards/html-assets.md` 1000 行上限 | `assets/settings.js` | 已修复 |
| P2-7 | P2 | `design.md` 与 `task.md` 多处仍写默认阈值 `4`、遗漏并矛盾描述多行粘贴续行缩进功能及部分符号名漂移 | `docs/feature/paste-threshold-custom-menu-and-indent/{design,task}.md` | 已修复 |
| P3-1 | P3 | `Lx::display_offset_at_cell` 在 `col < visual.hang` 且 `after == true` 时未钳制到 `visual.start` | `src/app/state/lx/folded.rs:446-470` | 已修复 |
| P3-2 | P3 | 选区右键菜单未过滤非法自定义名（与粘贴面板不一致）；`Prompt::visual_rows` 对 `is_block_edge` 守卫不对称 | `src/app/update/menu/paste.rs:41, 82`、`src/app/prompt/viewport.rs:94` | 已修复 |
| P3-3 | P3 | 热重载同步 `state.paste_config`、Web API 边界与 `resetGeneral()` 清空未提交草稿名缺少覆盖 | `src/event/config_reload/tests.rs`、`src/settings/service/tests/api.rs`、`assets/settings*.js` | 已修复 |

---

## 详细评审发现

### P0

#### P0-1：既有单测 `lx_view_edits_input_and_pastes_text` 失败，破坏全量 `cargo test --lib`
- **位置**：`src/event/tests/lx_view.rs:39-64`
- **错误原因**：
  `DEFAULT_PASTE_LINE_THRESHOLD` 上调至 `5` 后，单行粘贴 `"bc"` 不再弹出 `text_paste_panel`，而是直接插入输入框。此前更新测试时覆盖了 `focus_and_paste.rs` 与 `lx_ask_task.rs`，遗漏了 `lx_view.rs:51`，导致全量 `cargo test --lib` 稳定失败。
- **修复方案**：
  更新 `lx_view_edits_input_and_pastes_text`：先断言单行粘贴 `"bc"` 直接插入输入框且不弹面板，再粘贴 5 行文本验证 `text_paste_panel` 弹出与 `Enter` 确认 `Paste raw` 落字。

---

### P1

#### P1-1：`paste_continuation_indent` 基于 `mask_pasted_text` 计算缩进，导致折叠芯片后粘贴产生大量幽灵空格
- **位置**：`src/app/prompt/wrap.rs:204-218`、`src/event/paste.rs:58-61, 139-145`、`src/app/prompt/folded.rs:118-123`、`src/app/state/lx/folded.rs:110-112`
- **错误原因**：
  `mask_pasted_text` 会把 `<pasted-...>body</pasted-...>` 内的非 `\n` 字符全部替换为 ASCII 空格 `' '`，并保留 `body` 内部的 `\n`。当光标位于已折叠芯片之后粘贴多行文本时：
  1. 单行芯片后粘贴：整段标签被替换成几十个空格，`leading_space_width(prefix)` 返回几十列，后续行被注入几十个幽灵空格；
  2. 多行芯片后粘贴：`rfind('\n')` 命中芯片内部末行换行，取末行长度 + 闭合标签长度作为缩进；
  3. 列表项内含芯片后粘贴：`- ` 后的遮罩空格被 `parse_list_item` 一并吞入 `marker_end`，导致缩进被放大为整段标签宽。
- **修复方案**：
  `paste_continuation_indent(raw_buffer: &str, insert_at: usize)` 改为接收**原始缓冲区**：先用 `in_fence(&mask_pasted_text(raw_buffer), offset)` 做代码围栏判定，再构造折叠投影 `Projection::new(raw_buffer, &ExpandedPastes::default())`，将 `offset` 映射到 `proj.raw_to_display(offset)`，在折叠后的显示行前缀上计算 `parse_list_item` / `leading_space_width`（芯片在投影中为单行非空白原子 `[Pasted ...]`，绝不产生幽灵空格）。

#### P1-2：`lx` 聊天历史与 BTW/Agents 追问编辑框未透传 `custom_paste_items`，自定义芯片配色丢失
- **位置**：
  - `src/ui/main_content/lx/history/paint.rs:635-639`、`src/ui/main_content/lx/history/source.rs`、`src/ui/main_content/lx.rs:555`
  - `src/ui/main_content/lx/task.rs`、`src/ui/main_content/lx/task/btw.rs:163`、`src/ui/main_content/lx/task/agents.rs:246`、`src/ui/main_content/lx/task/detail.rs`、`src/ui/main_content/lx/task/external.rs`
- **错误原因**：
  `HistorySource` 与 `task::draw_list` / `btw::draw_edit` / `agents::draw_edit` 均未携带 `custom_paste_items`，渲染时回落到无自定义项的 `style::pasted_chip` / `pasted_bg` / `input::draw(&[])`。结果用户在 `lx` 输入框发送含自定义芯片的消息后，消息一旦落入聊天历史（或在 BTW/Agents 编辑框内），自定义芯片立即褪色为已删除回退灰。
- **修复方案**：
  在 `HistorySource<'a>` 增加 `pub custom_paste_items: &'a [CustomPasteItem]`（默认 `&[]`，提供 `with_paste_items`）；在 `lx.rs` 与 `task/` 各入口全链路透传 `custom_paste_items`；将 `history/paint.rs` 切换为 `style::pasted_chip_with` / `pasted_bg_with`，将 `btw::draw_edit` 与 `agents::draw_edit` 切换为 `input::draw_with_paste_items`。

#### P1-3：`try_parse_token` 开标签守卫 `<{tag}` 前缀碰撞，导致嵌套更长前缀标签时外层解析失败
- **位置**：`src/app/paste/folded.rs:813-819`
- **错误原因**：
  `let open_tag = format!("<{tag}");` 缺少尾部属性分隔符，当自定义项名为 `code-diff` 且正文含 `<pasted-code-diff lines="1">x</pasted-code-diff>` 并被包裹为 `code` 时，`<{tag}`（`<pasted-code`）前缀误命中 `<pasted-code-diff`，而 `escape_body` 仅转义 `</pasted-code-diff>`，导致未闭合计数失衡、外层合法 token 被整块丢弃并暴露裸 XML。
- **修复方案**：
  按类型收紧开标签守卫为真实开标签前缀：`if kind.is_report() { format!("<{tag} source=\"") } else { format!("<{tag} lines=\"") }`，彻底消除不同标签名之间的前缀碰撞。

#### P1-4：同行多展开芯片或前导换行芯片导致后续芯片续行缩进归零
- **位置**：`src/app/prompt/viewport.rs:62-97`、`src/app/state/lx/folded.rs:335-367`
- **错误原因**：
  当逻辑行包含两个已展开多行芯片（如 `  - <chip1> <chip2>`）时，第 1 行走 `is_expanded_continuation` 分支，在 `line_end >= chip1.display.end` 时直接将 `active_chip_indent` 置 `None`，未检查该行末尾是否已落入 `chip2`；同理若芯片正文以 `\n` 开头，第 0 行末尾字节落在芯片前一个 `Plain` 字符，`segment_at(line_end - 1)` 未命中芯片，均导致后续行缩进丢失。
- **修复方案**：
  在 `is_expanded_continuation` 与非续行两条路径末尾统一调用辅助函数检测当前行末尾（`line_end - 1` 或从 `line_end` 起始且正文以 `\n` 开头的展开芯片）是否存在尚未结束的展开芯片，并把当前基准缩进传递到下一行。

#### P1-5：`Overlay::Menu` 在 30 个自定义项溢出终端高度时无滚动且底边框误触发隐形项
- **位置**：`src/ui/widgets/menu.rs:42-105`、`src/app/overlay.rs:335-342`、`src/app/update/menu.rs`、`src/event/mouse/wheel.rs:467`
- **错误原因**：
  自定义项上限为 30，选区右键菜单最多 33 项（需 35 行）。`widgets::menu::layout` 虽将弹窗高度钳制到 `screen.height`，却仍为全部条目生成 `item_rects`，导致 `item_rects[visible]` 落到下边框行 `area.bottom() - 1`，`render_with_confirm` 跳过渲染但 `item_at` 仍会命中该隐形项；同时 `Menu` 无滚动偏移，键盘移动超出可见区后高亮消失、鼠标滚轮被直接吞掉。
- **修复方案**：
  为 `Menu` 增加 `scroll: usize`；在 `widgets::menu` 中按可见行数 `visible = height.saturating_sub(2)` 计算滚动窗口（确保 `selected` 始终可见），`MenuLayout` 记录 `scroll` 且仅对可见项生成内框 `item_rects`，`item_at` 返回真实全局索引 `scroll + local_index`（绝不命中边框行）；并在 `wheel.rs` 接入 `Overlay::Menu` 滚轮滚动。

#### P1-6：`put_config` 混用 `serde_json` 与旧手写 `JsonParser`，合法 JSON 被拒且 `web_search` 存在 `U+FFFD` 风险
- **位置**：`src/settings/service/handlers.rs:397-413`
- **错误原因**：
  `put_config` 用 `serde_json::from_str` 解析 `config` 后，仍对原始请求体调用旧手写 `json_object_field(&request.body, "web_search")`（底层 `JsonParser` 拒绝一切负号/浮点且不处理 UTF-16 代理对，将 emoji 代理对解码为 `U+FFFD`）。
- **修复方案**：
  直接从已解析的 `parsed_body.get("web_search")` 读取并校验为 `None` 或 `Some(Value::Object(map))`（其他类型返回 `422 "invalid JSON: expected object for field web_search"`），统一经 `serde_json` 合并 `web_search`。

#### P1-7：`paste_line_threshold` 前端输入 `1e500` 时静默保存 200 并丢弃用户输入
- **位置**：`assets/settings.js:406-426`、`src/settings/service/handlers.rs:533-542`
- **错误原因**：
  `<input type="number">` 接受科学记数法 `1e500`，`Number("1e500")` 为 `Infinity`，`JSON.stringify` 将其序列化为 `null`；后端 `config_from_serde_map` 遇到 `value.is_null()` 直接 `continue` 沿用旧值并返回 `200 OK`，前端弹出绿色 `Settings saved` 后静默回滚。
- **修复方案**：
  前端 `saveGeneral()` 在提交前校验 `CONFIG_KEYS` 数值输入非空且为有限整数，非法时直接 toast 报错并中止提交；后端 `config_from_serde_map` 对 `paste_line_threshold: null` 返回 `422 "paste_line_threshold must be an integer 1..=99"`（与布局整数字段一致，仅磁盘 `Config::from_json` 保留旧文件 `null` 容错）。

#### P1-8：TUI 磁盘热重载未覆盖 `Paste` 与右键 `Mouse` 事件
- **位置**：`src/event/config_reload/mod.rs:563-577`、`src/event/mod.rs:678-689`
- **错误原因**：
  `should_sync_before_terminal_event` 仅在 `FocusGained` 与裸 `Enter`/`Tab`/`@`/`/` 前检查磁盘变更，遗漏了 `TerminalEvent::Paste(_)` 与鼠标右键按下事件；工作区主循环 `src/event/mod.rs:678` 也仅在 `FocusGained` 时触发同步。独立/嵌套 `lx` 或无 `FocusGained` 终端在 Web 设置保存后直接粘贴或右键选区会命中过期 `paste_config`。
- **修复方案**：
  在 `should_sync_before_terminal_event` 中补充匹配 `TerminalEvent::Paste(_)` 与右键 `MouseEventKind::Down(MouseButton::Right)`，并在 `src/event/mod.rs` 同样在粘贴与右键前同步检查磁盘配置。

---

### P2

#### P2-1：`try_parse_token`、`starts_with_close_tag_suffix` 与 `parse_report_header` 无界 `.find()` 的 $O(N^2)$ 退化
- **位置**：`src/app/paste/folded.rs:452-460, 776-778, 844`
- **错误原因**：
  `is_valid_paste_item_name` 已将标签名限制为最多 `MAX_CUSTOM_PASTE_ITEM_NAME_LEN = 24` 字节，但解析器与转义器仍在整个剩余字符串上调用 `.find(LINES_ATTR_PREFIX)` / `.find('>')` / `.find('"')`，在含大量未闭合 `<pasted-` 的文本中退化为 $O(N^2)$。
- **修复方案**：
  将 `try_parse_token` 与 `starts_with_close_tag_suffix` 的名称扫描窗口严格限定在 `MAX_CUSTOM_PASTE_ITEM_NAME_LEN` 字节内，并限制 `parse_report_header` 的 `source` 不跨换行扫描。

#### P2-2：Prompt `paste_anchor` 忽略单格词/行选区（`allow_single_cell`）
- **位置**：`src/event/paste.rs:177-189`
- **错误原因**：
  `paste_anchor` 硬编码 `selection_bounds(start, end)`（`allow_single_cell = false`），导致双击单字符词后粘贴时，阈值以上走追加而非替换，阈值以下计算的 `insert_at` 缩进锚点与 `apply_editor` 实际替换起点错位。
- **修复方案**：
  参照 `prompt_selection_bounds`，按 `selection.unit() != SelectionUnit::Character` 传入 `allow_single_cell` 并调用 `selection_bounds_with`。

#### P2-3：`handle_lx_paste` 与 `paste_open` 遗漏 `plain` 模式守卫
- **位置**：`src/event/paste.rs:104`、`src/app/state/lx/panels.rs:574`
- **错误原因**：
  `Lx` 其余富文本能力均统一以 `self.plain || self.input_mode == LxInputMode::Shell` 关闭 Markdown/折叠，但 `handle_lx_paste` 与 `paste_open` 仅检查了 `Shell`，导致 `plain` 编辑器可能错误应用列表缩进或弹出路径参照面板。
- **修复方案**：
  为 `Lx` 新增 `pub fn is_plain(&self) -> bool`，在 `handle_lx_paste` 与 `paste_open` 补齐 `plain` 守卫。

#### P2-4：`TextPastePanel` 溢出显示滚动条时鼠标滚轮无法滚动
- **位置**：`src/app/paste/text.rs`、`src/ui/right_panel/prompt/panels.rs`、`src/ui/main_content/lx/panels.rs`、`src/event/mouse/wheel.rs:473-479, 663-671`
- **错误原因**：
  `TextPastePanel` 缺少 `viewport` 滚动状态，且 `wheel.rs` 对粘贴面板内的滚轮事件直接 `return` 吞掉，导致自定义项较多时虽绘制了滚动条却无法滚轮浏览。
- **修复方案**：
  为 `TextPastePanel` 增加 `viewport: Option<usize>` 与 `scroll(delta, base, visible)`（`move_active` 重置 `viewport = None`），透传 `window_start` 到 `CommandPanelView`，并在 `wheel.rs` 接入 Prompt 与 `lx` 粘贴面板滚轮滚动。

#### P2-5：`CustomPasteItem` 静默填充缺省 `color` 且忽略未知字段
- **位置**：`src/config/paste.rs:148-153`、`src/settings/service/handlers.rs:547-552`
- **错误原因**：
  `CustomPasteItem` 缺少 `#[serde(deny_unknown_fields)]` 且带有 `#[serde(default)]`，API 收到拼写错误字段（如 `"colour": "red"`）或缺失 `color` 时返回 200 并静默改写为 `purple`。
- **修复方案**：
  为 `CustomPasteItem` 添加 `#[serde(deny_unknown_fields)]`；在 `PUT /api/config` 中显式校验每项提供合法 `color`（同时保留磁盘 `Config::from_json` 对手写省略 `color` 的兼容）。

#### P2-6：`assets/settings.js` 达到 1055 行，超出 1000 行规范上限
- **位置**：`assets/settings.js`、`assets/web.html`、`src/settings/service/page.rs`、`tests/web_assets.rs`
- **错误原因**：
  新增约 130 行 Paste 菜单管理脚本直接堆进 `assets/settings.js`，违反 `docs/standards/html-assets.md` 1000 行上限。
- **修复方案**：
  将 Paste & Selection Menu 前端逻辑抽离至独立文件 `assets/settings_paste.js`，在 `page.rs`、`web.html`、`tests/web_assets.rs` 完成路由与引用登记，使 `assets/settings.js` 回落至 1000 行以内。

#### P2-7：`design.md` 与 `task.md` 存在默认阈值 `4` 残留、遗漏多行粘贴续行缩进及符号名漂移
- **位置**：`docs/feature/paste-threshold-custom-menu-and-indent/design.md`、`task.md`
- **错误原因**：
  补充需求将默认阈值调整为 `5` 并新增了多行原文/`Paste raw` 粘贴续行缩进对齐，但文档仅更新了摘要表第 1 行，其余章节及任务清单仍保留旧值 `4` 与旧行为描述。
- **修复方案**：
  全面同步更新 `design.md` 与 `task.md` 的默认阈值、多行粘贴续行缩进设计、实际符号与测试路径，并追加本次 Review 修复记录。

---

### P3

#### P3-1：`Lx::display_offset_at_cell` 在 `col < visual.hang` 且 `after == true` 时未钳制到 `visual.start`
- **位置**：`src/app/state/lx/folded.rs:446-470`
- **错误原因**：
  向下拖拽展开芯片预览选区落到下方缩进行左侧留白列时，`col.saturating_sub(visual.hang)` 为 `0` 且 `after == true`，错误多选该行首字符（与 `Prompt::display_content_offset_at` 行为不一致）。
- **修复方案**：
  在 `Lx::display_offset_at_cell` 开头补齐 `if col < visual.hang { return visual.start; }`。

#### P3-2：选区右键菜单未过滤非法自定义名；`Prompt::visual_rows` 对 `is_block_edge` 守卫不对称
- **位置**：`src/app/update/menu/paste.rs:41, 82`、`src/app/prompt/viewport.rs:94`
- **错误原因**：
  `open_*_selection_wrap_menu` 未像 `TextPastePanel::new` 一样用 `FoldedKind::from_name` 过滤自定义名；`viewport.rs:94` 设置 `active_chip_indent` 时未检查 `!is_block_edge`。
- **修复方案**：
  在 `open_*_selection_wrap_menu` 统一过滤 `FoldedKind::from_name(name).is_some()`；在 `viewport.rs:94` 补齐 `!is_block_edge`。

#### P3-3：热重载、Web API 边界测试与 `resetGeneral()` 清空未添加草稿名补齐
- **位置**：`src/event/config_reload/tests.rs`、`src/settings/service/tests/api.rs`、`assets/settings_paste.js`、`assets/settings.js`
- **修复方案**：
  补充 `config_reload` 同步 `state.paste_config` 的单测、`PUT /api/config` 非法 `null`/未知键单测，并在 `resetGeneral()` 清空 `#paste-item-name`。
