# LX 请求超时治理、模板字段高亮、右键 Fold 菜单、Todo `@` 面板与列表排版优化：详细设计方案

> 分支 / 工作区：`feat/lx-timeout-prompt-highlight-paste-menu-todo-panel`（`.worktrees/lx-timeout-prompt-highlight-paste-menu-todo-panel`；已快进合入 `dev` `01e93376`，工作树与分支已移除）
> 状态：**已合入 `dev`（fast-forward `39365485..01e93376`，2026-11-23）；全部实现、Code Review 修复与自动化验证完成**
>
> 关联文档：
> - 任务清单：`docs/feature/lx-timeout-prompt-highlight-paste-menu-todo-panel/task.md`
> - 审查报告：`docs/feature/lx-timeout-prompt-highlight-paste-menu-todo-panel/review.md`
> - 项目规范：`docs/standards/code-writing-standards.md`、`docs/standards/project-directory-structure.md`、`docs/standards/tui-design-requirements.md`
> - 参考实现：`codex-main`、`opencode-dev`、`openclaude-main`；折叠粘贴设计 `docs/feature/folded-long-paste/design.md`；命令面板样式 `docs/feature/lx-command-panel-style/design.md`

---

## 0. 已确认的需求边界（Grill Me 与迭代决议汇总）

| 编号 | 议题 | 最终确认结论 |
|---|---|---|
| D1 | 需求一「参考主 agent 的请求超时逻辑」的参考对象与参数 | **深度对齐 `codex-main`**：共享连接池 + 断连重试绕过旧连接池（无空闲池新客户端）；`first_byte_timeout = idle_timeout`（解除 60s 硬下限，默认 300s）；错误体读取短超时 `10s`；常规重试上限 `MAX_RETRIES = 5` / 超时 `MAX_TIMEOUT_RETRIES = 3`；Codex 快启动退避 `200ms`（上限 `10s`，±10% SplitMix64 抖动；断连类 `2s→30s`）；精确遵循非零服务端 `Retry-After` / `retry-after-ms` deadline（`0` 或过期回落本地退避，上限 `15min`）；`x-should-retry` 显式优先；扩展不可重试终态语义错误；TUI 与 CLI `/compact` 可取消总超时兜底；`lx` 加载行实时呈现 Codex 同款 `Reconnecting... k/N` / `Server is busy, reconnecting k/N`。 |
| D2 | 需求二 `&&&` / `+++` 内 `- xxx:` 高亮范围与配色 | **仅预设 8 字段 + `- ` 与 `<Field>:` 同色 + 8 色高对比 256 色**：在 `&&&` 和 `+++` 块内（`BlockRole::Middle`，且不在 ```` ``` ```` / `~~~` 围栏代码块内）**任意缩进层级**生效；覆盖前缀 `- `、字段名与半角 `:` / 全角 `：`；采用 8 个非加粗 `Color::Indexed` 色相（避开既有语义色）：`Reference(73)`、`Location(215)`、`Description(111)`、`Reproduction(203)`、`Requirements(114)`、`Expectations(222)`、`Goal(175)`、`Notes(183)`。普通子列表 `- ` 仍保持黄加粗 `ListBullet`。 |
| D3 | 需求三右键 `[Pasted ...]` 芯片的移除语义 | **原地解包还原原文**：剥离 `<pasted-*>` 标签并以反转义后的原始正文原地替换，单步可 `Ctrl+Z` 撤销，无需二次确认；同步维护 `ExpandedPastes` 展开序号。 |
| D4 | 需求三选区/芯片右键菜单文案、共存与嵌套 `lx` 透传 | **语境切换菜单 + `Fold`/`Folded` 文案 + OSC 777 嵌套透传**：命中芯片仅弹 `Folded` → `Remove tag`；存在可折叠选区且右键命中选区仅弹 `Fold` → `Fold as text` / `Fold as code` / `Fold as log`（不使用 `Paste`/`Pasted` 文案）；折叠时仅替换裁剪首尾空白后的子区间、保留外侧空格与换行；工作区终端窗格中嵌套运行的 `lx`（`LX_TUI_PANE` 生效）通过 `OSC 777;lx-rc;x,y,w,h` / `none` 上报活动右键区域，外层将区域内右键透传子 PTY。 |
| D5 | 需求四 Todo `@` 命令面板候选范围 | **聚焦 Todo 类型**：保留行首 `@` 触发与 `<type>: ` 插入语义，不接入文件/Skills/MCP 异步扫描；全面复用 `ui::widgets::command_panel` 样式与键鼠交互。 |
| D6 | 需求四 Todo `@` 命令面板顶栏 Tab 与翻转布局 | 顶栏显示 `@Command  All · Built-in · Custom` 三个分类 Tab，支持 `←`/`→` 与鼠标点击切换，底栏显示 `↔ tab · ↑↓ select · ↵ confirm · esc close`；`anchor` / `viewport` 分离；按双侧最大可用空间判定 `roomy` 框体并优先向上翻转避免退化丢失顶/底栏；高度上限夹取在 `(list.height / 2).max(8).min(list.height.saturating_sub(1).max(3))`。 |
| D7 | 补充需求五：连续列表排版可读性优化 | **保留列表续行悬挂缩进 + ASCII 词边界软折，不插入虚拟项间空行**：Prompt 与 `lx` 输入框（排除 `Lx::plain()` 与 `LxInputMode::Shell`）共用纯函数引擎 `src/app/prompt/wrap.rs`，无序/有序/任务列表续行悬挂缩进（`MIN_CONT_WIDTH = 4` 窄窗降级，纯空白留白），英文 ASCII 词边界软折且零字节丢失；软折行上下导航回退至目标行末字符边界，不跳过中间折行。 |

---

## 模块一：LX Agent LLM 请求超时、重试与 Codex 风格重连 UI（Track A）

### 1.1 核心策略与参数（零新依赖，对齐 `codex-main`）

1. **连接池复用与断连自愈（`src/chat/client/mod.rs`）**：
   - `build_http_client(pooled: bool)` 统一配置 `connect_timeout(15s)`、`tcp_keepalive(30s)`、`pool_idle_timeout(90s)`、`redirect(Policy::none())`。
   - 常规请求使用 `OnceLock` 进程级共享客户端 `shared_http_client()` 复用 TLS 与连接池；当上一次尝试因 `connection failed` 或 `request failed:...` 失败时（`retry::needs_fresh_client(code)`），下一次重试改用 `pool_max_idle_per_host(0)` 的全新客户端避开半开旧连接。
2. **分层超时与可取消总预算**：
   - **连接超时**：`CONNECT_TIMEOUT = 15s`。
   - **首字节 / 流空闲超时**：移除旧 `60s` 硬下限，`first_byte_timeout = idle_timeout`（默认 `300_000ms` = 5 分钟，对齐 Codex；用户在 `ai.json` 调小 `streamIdleTimeoutMs` 时首字节与流空闲同步生效）。
   - **错误体读取短超时**：`ERROR_BODY_TIMEOUT = 10s`，非 2xx 响应体使用 `ERROR_BODY_TIMEOUT.min(idle_timeout)`，避免 5xx 挂起错误体空等 300s。
   - **压缩摘要总超时兜底**：`src/event/chat/compact.rs` 与 `src/cli/session/ops.rs` 均采用 `total_timeout = idle_timeout.max(300s) * 2`，通过 `tokio::pin!(stream_fut)` + `tokio::select!` 在超时时先触发 `cancel_sender.send(true)` 并等待至多 2s 让 `run_stream_with_log` 正常落盘 `PayloadCapture::finish` 与 `usage_recorder`。
3. **重试预算、退避抖动与响应头（`src/chat/client/retry.rs`）**：
   - `MAX_RETRIES = 5`（常规临时故障）、`MAX_TIMEOUT_RETRIES = 3`（超时类故障）。
   - **退避节奏**：常规故障采用 Codex 快启动退避 `RETRY_BASE_DELAY = 200ms`（上限 `RETRY_MAX_DELAY = 10s`）；连接失败类采用 `CONNECTION_RETRY_BASE_DELAY = 2s`（上限 `CONNECTION_RETRY_MAX_DELAY = 30s`）；均叠加 SplitMix64 **±10% 抖动**（`[0.9, 1.1]`）。
   - **服务端 `Retry-After` / `retry-after-ms`**：纯标准库解析 `retry-after-ms`（优先）、非负秒数与 RFC 7231 IMF-fixdate，上限 `RETRY_AFTER_MAX = 15min`。当解析值 `> 0` 时直接遵循服务端等待时长（不向上夹取到局部退避）；若为 `0` 或已过期日期，回落本地抖动指数退避以防 0ms 重试风暴。
   - **`x-should-retry`**：显式 `true` / `false` 优先于本地分类。
   - **临时故障与终态错误**：
     - `is_transient_code` 覆盖 `408 | 409 | 429 | 500 | 502..=599`（排除永久性 `501`，同时从 `transport::tools::is_tools_unsupported_status` 移除 `409`，避免工具请求下 409 被误判为不支持工具），以及 `"timeout"` / `"connection failed"` / `"stream ended without completion"` / `"request failed:..."`。
     - `is_terminal_error(status, detail)` 拦截计费/配额耗尽（`insufficient_quota`、`quota_exceeded`、`billing_hard_limit`、`credit balance is too low`、`usage_limit`、`out of credits` 等）与 Codex `RetryPolicy::Never` 语义终态（`context_length_exceeded`、`maximum context length`、`context window exceeded`、`prompt is too long`、`exceeds the maximum number of tokens`、`content_policy_violation`、`violates/rejected/blocked by content policy`、`invalid_api_key`、`authentication_error`、`model_not_found`、`model does not exist` / `the model ... does not exist`）。
   - **零输出安全闸门**：`has_produced_output` 正向匹配真实产出（非空 `Part`、`ReasoningEnded`、`ToolInput*`、`ResponseFinished`），忽略 `Usage` / `Retrying` / `Finished`；每次尝试使用独立 `attempt_deltas`，防止 Anthropic `message_start` 首帧 `Usage` 提前封死重试或把失败尝试的 `Usage` 泄漏进下一次尝试。

### 1.2 实时 `Reconnecting... k/N` 状态提示链路

1. **事件层（`src/chat/events.rs`）**：新增 `ChatDelta::Retrying { attempt: u32, max_attempts: u32, code: String, delay_ms: u64 }`，仅经 `on_delta` 即时推送而不写入 `StreamOutcome.deltas`。分子始终使用单调递增的全局 `attempt`，分母由 `effective_max_attempts(code, attempt, timeout_retries)` 给出（超时故障为 `(attempt - timeout_retries + MAX_TIMEOUT_RETRIES).min(MAX_RETRIES)`，其他为 `MAX_RETRIES`），保证混合故障序列计数单调且不虚报额度。
2. **状态与更新层（`src/app/state/lx/chat.rs`、`stream.rs`、`src/app/update/chat/{mod,subagent,subagent_page,session}.rs`）**：
   - `LxChat` 新增 `pub retry: Option<RetryStatus>`，主聊天、子 Agent 详情页与 BTW 线程共享同一套状态更新逻辑。
   - 收到 `ChatDelta::Retrying` 写入 `retry`；收到 `Part`、`Usage`、`ReasoningEnded`、`ToolInput*`、`ResponseFinished`、`Finished` 或流关闭/会话切换/新轮次启动时自动清空 `retry`。
   - 同步将 Agents 面板页交互拆分至 `src/app/update/chat/subagent_page.rs`，保持单文件 ≤ 1000 行。
3. **渲染与状态探测层（`src/ui/text/chat.rs`、`src/ui/main_content/lx/chat_bar.rs`、`src/detect/mod.rs`）**：
   - `text::chat::reconnecting_label`：普通故障显示 `Reconnecting... k/N`，429 限流显示 `Server is busy, reconnecting k/N`；退避 `>= 2000ms` 时追加 `({secs}s)`。
   - `chat_bar` 中 `ActivityLabel::Reconnecting` 优先级高于 `Todo` / `Thinking` / `RunningTools` / `Working`（仅低于 `Compacting`）；`draw` 先绘 loading 文本并计算占用右边界，仅当 `loading_end < button.x` 时绘制 `↓ jump to bottom`，杜绝窄/中屏下残影覆写。
   - `detect::lx_working` 识别抗截断前缀 `"reconnecting"` 与 `"server is busy,"`，确保嵌套 `lx` 在窄分屏重连期间仍稳定标记为 `Working`。

---

## 模块二：Prompt 模板块（`&&&` / `+++`）预设 `- <Field>:` 字段高亮（Track B）

1. **词法识别（`src/ui/markdown.rs`）**：
   - 新增 `TemplateFieldKind`（8 个预设字段：`Reference`、`Location`、`Description`、`Reproduction`、`Requirements`、`Expectations`、`Goal`、`Notes`，对齐 `src/app/markdown/slash.rs` 全部内置模板）与 `TokenKind::TemplateField(TemplateFieldKind)`。
   - `ScanState` 复用 `crate::app::markdown::fence_delimiter(line)` 跟踪 `(marker, length)`，完整兼容 ```` ``` ````、`~~~` 与变长嵌套代码围栏。
   - 当行处于 `BlockRole::Middle` 且不在围栏代码块内、以任意缩进的 `- ` 开头并紧跟预设字段名 + 半角 `:` 或全角 `：` 时，将 `0..field_end`（含前导 `- ` 与冒号）整体产出为 `TokenKind::TemplateField(field_kind)`，冒号后正文继续交 `scan_inline` 保留 `@` 提及、行内代码、URL 等高亮。
2. **调色板与映射（`src/ui/style.rs`、`src/ui/right_panel/prompt/mod.rs`）**：
   - `style::template_field(kind)` 返回 8 个互不相同的非加粗 256 色槽位（`Indexed(73/215/111/203/114/222/175/183)`），零 `Color::Rgb`；`src/ui/style/tests.rs` 守卫全部 9 项编辑器保留语义色与两两互异。
   - `token_style` 统一映射 `TokenKind::TemplateField(kind)`，Prompt、`lx` 输入框与 `file_diff` 共用同一渲染入口。

---

## 模块三：Prompt 与 `lx` 输入框 `Fold`/`Folded` 右键菜单与嵌套 `lx` 透传（Track C）

### 3.1 语境切换菜单与文案

- 英文文案统一定义在 `src/ui/text/workspace.rs`：
  - 选区包裹菜单：标题 `MENU_TITLE_PASTE_WRAP = "Fold"`，菜单项 `Fold as text` / `Fold as code` / `Fold as log`；
  - 芯片解包菜单：标题 `MENU_TITLE_PASTE_TAG = "Folded"`，菜单项 `Remove tag`。
- `OverlayTarget` 新增 `PromptSelectionWrap { range }`、`PromptPasteChip { raw_range }`、`LxSelectionWrap { pane, range }`、`LxPasteChip { pane, raw_range }`；`MenuCommand` 新增 `WrapAsText` / `WrapAsCode` / `WrapAsLog` / `UnwrapPasteTag`（全部单步可 `Ctrl+Z` 撤销，无需二次确认）。
- 命中优先级：芯片命中（折叠态或展开预览区）> 有效可包裹选区且右键落在选区内 > 原默认菜单（Prompt 页面菜单 / 非 standalone 窗格菜单）。

### 3.2 包裹/解包不变量与防错设计

- **外侧空白保留**：`src/app/prompt/wrap.rs::trimmed_subrange` 收窄选区首尾空白，`Prompt::wrap_range_as_pasted` 与 `Lx::wrap_range_as_pasted` 仅替换 `wrap_range`，避免吞掉选区外侧空格与尾随换行。
- **全区间围栏守卫**：`wrap::range_touches_fence(&mask_pasted_text(text), range)` 拒绝触碰任何开/闭围栏行或围栏内正文行的选区，杜绝包裹半个围栏破坏全文奇偶性；同时校验 256 KiB 上限、不与既有芯片重叠、Prompt 不触碰 `{title:}`/`{wt:}` 受保护行、`lx` 不处于 `plain` 或 `Shell` 模式。
- **`ExpandedPastes` 序号同步**：`src/app/paste/folded.rs` 提供 `remove_and_shift`（解包时）与 `insert_and_shift`（包裹及长文本粘贴确认时），保证在已有展开芯片前插入或移除同内容芯片时展开状态不错位。
- **选区命中一致性**：`Lx::selection_contains_cell` 区分硬换行与软折行边界（软折行尾空白返回 `false`）；`Prompt::display_content_offset_at` 与 `selection_text_with` 对左侧 `indent` 边距内拖选直接返回 `row.start`，不误吞第 0 个正文字符。

### 3.3 嵌套 `lx` 的 `OSC 777;lx-rc` 右键透传

- `src/event/standalone.rs` 在 `is_nested_lx_pane()`（`LX_TUI_PANE` 非空且不为 `"0"`）生效时，于 `resolve_task_*_visible` / `resolve_ask_list_window` 完成最新布局尺寸调整后调用 `sync_right_click_zone`，计算子 `lx` 可响应右键的区域（弹出菜单时全屏，含选区或芯片时为当前激活输入框矩形，否则 `none`），以 `OSC 777;lx-rc;x,y,w,h` / `OSC 777;lx-rc;none` 通知外层。
- `src/terminal/mod.rs` 在状态化 `vte::Parser` 回调中解析该 OSC 序列（自动兼容分片流与 BEL/ST，退出备用屏自动清零），并提供 `clear_lx_right_click_zone()` 由 `mark_pane_exited` 在子进程退出时主动清理。
- `src/event/mouse/press/lx.rs` 的 `forward_nested_lx_right_click` 在 `!target.exited` 且右键落在 `lx_right_click_zone` 内时直接转发 SGR 右键事件到子 PTY，使嵌套 `lx` 顺利弹出自身 `Fold`/`Folded` 菜单而不被外层终端菜单劫持。

---

## 模块四：Todo 页面 `@` 命令面板对齐 Prompt `@` 面板（Track D）

1. **`command_panel` 最小扩展（`src/ui/widgets/command_panel.rs` & `items.rs`）**：
   - `CommandItem::Stacked` 新增 `tag: &'a str`，首行右端绘制 muted `[tag]`（窄屏下保留 `STACKED_MIN_NAME_WIDTH = 4` 列名称后隐藏 tag），并计入 `panel_width()`。
   - `CommandItem::Stacked` 在 `placeholder == true`（空态/禁用行）时同步将图标与名称置灰为 `style::muted()`，与 `Inline` 分支一致。
2. **状态与交互（`src/app/state/todo/type_panel.rs`、`todo.rs`、`src/app/update/todo/{mod,key}.rs`）**：
   - `TodoTypeTab::{All, BuiltIn, Custom}` 三个分类 Tab，支持 `←`/`→` 键循环切换与鼠标点击切换，切换时保留 `query` 并重置 `active`/`anchor`/`viewport`。
   - `anchor` 与显式滚轮 `viewport` 分离：悬停仅改 `active` 不动视口，滚轮仅滚 `viewport` 不动高亮，键盘 `↑`/`↓` 清 `viewport` 同步 `anchor`。
   - 在 `apply_type_panel_key` 命中非 `Esc` 且未退出编辑的面板操作时顺带调用 `state.todo.scroll_to_edit()`，避免编辑行滚出视口后盲操作。
3. **布局与翻转（`src/ui/right_panel/todo/type_panel.rs`）**：
   - 复用 `command_panel::layout` / `render` / `tab_at` / `item_at`，顶栏 `@Command  All · Built-in · Custom`，底栏 `↔ tab · ↑↓ select · ↵ confirm · esc close`。
   - 高度上限：`max_height = (list.height / 2).max(8).min(list.height.saturating_sub(1).max(3))`（大高度严格半高，中等高度保 `roomy` 框体，矮列表绝不越过 `list.height - 1`）。
   - 翻转判定：按双侧最大可用空间 `full_available = below.max(above).min(max_height)` 计算 `chrome`（`>= 7` 时为 `6`，否则 `2`）与 `desired_below`，避免下方仅 3..=6 行时退化丢顶/底栏而不向上翻转。

---

## 模块五：Prompt 与 `lx` 输入框列表排版可读性优化（Track E）

1. **共享纯函数引擎 `src/app/prompt/wrap.rs`（测试独立于 `wrap/tests.rs`）**：
   - **列表续行悬挂缩进**：识别无序（`- ` / `* ` / `+ `）、有序（`1. ` / `1) `）、任务列表（`- [ ] ` / `- [x] `）及其前导缩进，续行偏移对齐 `display_width(&segment[..marker_end])`，留白处纯空白不画竖线；窄宽满足 `raw_hang + MIN_CONT_WIDTH (4) > row_width` 时安全降级 `hang = 0`。
   - **ASCII 词边界软折**：仅当硬折点劈开连续 ASCII 非空白词且回退起点在 `pos.max(marker_end)` 之后时前移断点；中文满宽逐字折行，超长 URL/单词自动硬切；保证 `prev.end == next.start` 零字节丢失。
   - **不插入虚拟项间空行**：根据用户实测反馈移除列表项间虚拟空行，保持列表紧凑且用户手写空行原样保留。
   - **围栏与豁免范围**：`fence_lines` 复用 `markdown::fence_delimiter`（兼容 ```` ``` ```` 与 `~~~`）；围栏代码块、展开芯片预览区、模板块起止行、`Lx::plain()`（AskEditor）与 `LxInputMode::Shell` 保持原纯折行。
2. **全链路坐标与导航一致性**：
   - `VisualRow.hang`（Prompt）与 `LxRow.hang`（`lx`）贯穿渲染、光标位置、鼠标定位、芯片命中与选区反显。
   - `Prompt::move_up`/`move_down` 与 `Lx::move_up`/`move_down`/`select_up`/`select_down` 按 `hang` 对齐视觉列（Prompt 跨 `&&&`/`+++` 块边界保持既有正文列契约），并在落入软折续接行末尾（`disp >= target.end` 且 `next.start == target.end`）时回退至 `prev_boundary(proj.text(), target.end).max(target.start)`，彻底避免跳过中间词折短行或滞留原行。

---

## 模块六：非目标与架构约束核查

- **非目标**：不新增数据库表/列迁移、不新增 `Cargo.toml` 外部依赖、不修改设置页前端结构、不为 Todo `@` 面板引入异步文件/Skill 扫描、不在展开芯片内部嵌套包裹新芯片。
- **架构与质量约束**：生产代码零 `unwrap()`/`expect()`/`println!`；全文件满足生产 `<= 1000` 行、测试 `<= 1500` 行；`app/`（纯状态与更新）与 `ui/`（纯渲染）边界清晰；用户可见文案全英文。
