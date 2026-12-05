# 实施任务清单：`lxc` 独立启动命令、Web 设置页模型模糊筛选与 `/model` Recent 最近模型

> 状态：**已完成开发、Code Review（P0–P3 全部修复）并已合入 `dev` 主分支（已清理 worktree 与特性分支）**
> 关联设计：[design.md](design.md) · [review.md](review.md)
> 执行原则：
> 1. 严格遵循生产代码单文件 ≤ 1000 行、零 `unwrap()`/`expect()`、TUI 用户文案全英文且集中在 `ui/text`、Web 默认英文支持中英切换、CSS 严禁硬编码色值等项目规范。
> 2. Phase 1 / Phase 2 / Phase 3 相互独立，用户审核通过后可按最多 3 个并行 subagent 同步推进，再统一汇总验收。
> 3. 每个 Phase 先补齐/更新对应单元测试锁定预期，最后跑全量 `cargo build --bins`、`cargo fmt`、`cargo clippy --all-targets -- -D warnings`、`cargo test`。

---

## Phase 1：独立内嵌 `lx` 命令 `lxc` 与内部面板统一接入

- [x] **T1.1 新增 `lxc` 二进制入口与 `scripts/lxc` 包装脚本**
  - **修改**：`Cargo.toml`
    - 增加 `[[bin]] name = "lxc" path = "src/main.rs"`。
  - **新建**：`scripts/lxc`（并赋予 `chmod +x` 可执行权限）
    - `LX_TUI_PANE=1` 宿主直通逻辑：
      - 若 `LX_TUI_HOST_EXE` 基名为 `lxc` → 直接 `exec "$LX_TUI_HOST_EXE" "$@"`；
      - 否则若同目录存在有效且不旧于宿主 exe 的 `lxc` → `exec "$host_dir/lxc" "$@"`；
      - 否则（宿主为 `lx` / `lx-tui`）对无参或 `-C/-s/--entry/--report-file` 显式前置 `chat` 再 `exec`，避免把 `--session` 当成 `lx-tui` 未知参数拒绝。
    - 非直通分支（外部终端或 `LX_TUI_REBUILD=1`）：剥离 `LX_TUI_HOST_*` 环境变量，在对应仓库根目录 `cargo build --bin lxc --quiet` 后 `exec "$target_dir/debug/lxc" "$@"`。

- [x] **T1.2 `argv[0]` 识别 `lxc` 与专属参数解析/帮助**
  - **修改**：`src/cli/mod.rs`
    - 新增 `pub(crate) fn is_lxc_binary(argv0: &OsStr) -> bool`（忽略路径前缀、大小写、`.exe`/`.cmd`/`.bat` 扩展名）。
    - `parse_cli_with_nested` 顶部拦截 `is_lxc_binary` → 调用 `parse_lxc_cli(&args[1..])`：
      - 无参 → `CliAction::Chat(ChatCli::default())`（**不受 `nested_pane` 影响**）；
      - `-h`/`--help`/`help` → `CliAction::Help(HelpTopic::Lxc)`；
      - `-V`/`--version`/`version` → `CliAction::Version`；
      - `chat`/`agent` → `parse_chat_with_cmd(&tail[1..], "lxc", HelpTopic::Lxc)`（向后兼容）；
      - 其余参数（`-C`/`--cd`/`-s`/`--session`/`--entry`/`--report-file`）→ `parse_chat_with_cmd(tail, "lxc", HelpTopic::Lxc)`。
    - 重构 `parse_chat` 为 `parse_chat_with_cmd(tail, cmd_name, help_topic)`，保持 `lx chat` / `lx agent` 行为与错误文案完全不变。
  - **修改**：`src/cli/help.rs`
    - 新增 `HelpTopic::Lxc` 与英文 `LXC_HELP` 文本；在 `ROOT_HELP` 与 `CHAT_HELP` 的 Notes 补充 `lxc` 说明。
  - **修改**：`src/main.rs`
    - 错误输出前缀按 `is_lxc_binary` 选择 `lxc` 或 `lx-tui`。

- [x] **T1.3 统一内部面板启动命令为 `lxc`（含三级兜底与进程识别）**
  - **修改**：`src/pty/mod.rs`
    - 新增 `pub fn resolve_host_lxc_exe(current_exe: Option<PathBuf>) -> Option<PathBuf>`（同目录 `lxc`/`lxc.exe` 可执行且 mtime 不旧于 `current_exe`）。
  - **修改**：`src/detect/mod.rs`
    - `launch_names(AgentKind::Lx)` 改为 `&["lxc", "lx", "lx-tui"]`（`identify_agent` 继续识别全部三者）。
    - `installed_agents_with` 对 `AgentKind::Lx` 仅探测 `&["lxc"]`，防止 PATH 只有旧 `lx` 时仍产出 `"lx"`。
    - 新增 `pub fn resolve_builtin_lx_command() -> Option<String>` 与可测纯函数 `resolve_builtin_lx_command_with`：
      1. `find(&["lxc"])` → `"lxc"`；
      2. `resolve_host_lxc_exe(current_exe)` → `shell_quote_path(&lxc_exe)`；
      3. `resolve_host_lx_exe(current_exe)` → `format!("{} chat", shell_quote_path(&host_exe))`。
    - 更新 `installed_agents_with_builtin_lx()` 使用 `resolve_builtin_lx_command()` 补齐内置 `lx` 条目。
  - **修改**：`src/agent_session/mod.rs`
    - 新增 `command_is_lxc_binary(tokens)`，`build_resume_command(AgentKind::Lx, ...)` 对 `lxc` 直接生成 `lxc --session <id>`（不再多余插入 `chat`），对 `lx` / `lx-tui` 仍保持 `lx chat --session <id>`。
  - **修改**：`src/app/update/pane/runtime.rs`
    - `resolve_fallback_agent_command(state, AgentKind::Lx)` 改用 `detect::resolve_builtin_lx_command().unwrap_or_else(|| "lxc".to_string())`。
  - **修改**：`src/event/chat/web/report.rs`
    - Web `/report` handoff 的 `persisted_cmd` 与 `launch_cmd` 改用 `detect::resolve_builtin_lx_command()`。
  - **修改**：`src/db/service/layout.rs`
    - 恢复 `PersistedAgentSlot::Terminal` 时，若 `kind == AgentKind::Lx` 且持久化命令为裸 `"lx"` / `"lx-tui"`，自动升级为 `detect::resolve_builtin_lx_command().unwrap_or_else(|| "lxc".to_string())`。

- [x] **T1.4 补齐 Phase 1 单元测试并回归**
  - **修改/新增测试**：
    - `src/cli/tests/args_and_help_tests.rs`：覆盖 `lxc` 无参（`nested_pane=false` & `true`）、`lxc -C /tmp -s ses_1 --entry hybrid`、`lxc chat -s ses_1`、`lxc --help`、`lx-tui help lxc`、`lxc help/version` 多余参数拒收、`lxc --unknown` 错误提示、`lx` 无参仍按 `nested_pane` 分流。
    - `src/detect/tests.rs`（或对应测试模块）：覆盖 `identify_agent("lxc")`、`identify_agent("lxc.exe")`、`resolve_builtin_lx_command_with` 三级回退、PATH 仅有 `lx` 无 `lxc` 时绝不产出 `"lx"`。
    - `src/agent_session/tests.rs`：覆盖 `build_resume_command(AgentKind::Lx, "lxc", Some("ses_1")) == "lxc --session ses_1"`、路径形式 `'/path/lxc'`、`lx` 旧命令兼容。
    - `src/pty/tests.rs`：覆盖 `resolve_host_lxc_exe`（存在新 `lxc`、陈旧 `lxc`、缺失 `lxc`）。
    - 检查并更新受 `launch_names(AgentKind::Lx)[0]` 变更为 `"lxc"` 影响的既有测试断言（如 `workspace_layout` / `layout` / `runtime_tests` / `new_agent`）。
  - **验证命令**：
    ```bash
    cargo test --lib -- cli:: detect:: agent_session:: pty:: app::update::pane::runtime db::service::layout
    ```

---

## Phase 2：Web 设置页模型下拉输入过滤与模糊匹配

- [x] **T2.1 在 `assets/web.js` 实现 `lx /model` 同款模糊匹配与可搜索 `createSelect`**
  - **修改**：`assets/web.js`
    - 实现纯函数 `lxFuzzyScore(rawTarget, rawQuery)`（exact 1000 / prefix 800 / substring 600 / ordered Unicode subsequence 400 / else `null`）与 `filterSelectOptions(options, rawQuery)`（对 `opt.searchTerms` 或 `[opt.label]` 取最高分，按 `(score desc, index asc)` 稳定排序）。
    - 定义 `SELECT_OPTIONS_CONFIG = {selector: '.select-options', item: '.select-option', active: '.select-option.active', vertical: true, fallback: false}` 并加入 `SEGMENT_GROUPS`。
    - 扩展 `createSelect(host, config)` 支持 `searchable: true`、`searchPlaceholder`、`emptyText`：
      - 保持非 `searchable` 实例 DOM/CSS/事件 100% 不变；
      - `searchable` 实例在 `.select-menu.select-menu-searchable` 内构建 `.select-search-wrap > input.select-search` + `.select-options`，将 `bindSegmentGroup` 与 `.seg-pill` 绑定到 `.select-options`；
      - 维护全量 `options`、当前 `query` 与 `visibleOptions`：`setOptions` / `renderLabel` 始终基于全量 `options` 校验 `current`，避免搜索过滤影响表单值；
      - 打开 `open()` 自动清空 `query`、重算 `visibleOptions`、`reposition()`（`maxHeight` 最高 300px）、`renderMenu(true)` 并 `searchInput.focus({preventScroll: true})`；
      - `searchInput` 监听 `input`（重置 `active = 0` 并立即重绘）、`keydown`（`ArrowDown`/`ArrowUp` 循环移动并滚动可视区、`Enter` 选中高亮项并回焦按钮、`Escape` 关闭并回焦按钮且阻止冒泡、`Tab` 关闭）；
      - 无匹配时在 `.select-options` 内渲染不可点的 `.select-empty` 并隐藏 `.seg-pill`；
      - 关闭 `close()` 时清空 `query`、`searchInput.value` 与胶囊落位标记；
      - 实例暴露 `setSearchPlaceholder(text)` 与 `setEmptyText(text)` 供中英文切换实时刷新。

- [x] **T2.2 接入 Settings 全部 4 个模型下拉框与 i18n 文案**
  - **修改**：`assets/settings_connect.js`
    - `defaultModelOptions()` 为每个模型选项补充 `searchTerms: [model.name, model.id, provider.name, provider.id, label]`（Quick Connect 同样包含 `preset.name` / `preset.id`）。
  - **修改**：`assets/settings_models.js`
    - `defaultModel`、`titleModel`、`recapModel` 三个 `createSelect` 开启 `{ searchable: true, searchPlaceholder: t('Filter models…'), emptyText: t('No matching models') }`。
    - `refreshModelI18n()` 中同步调用三者的 `setSearchPlaceholder` 与 `setEmptyText`。
  - **修改**：`assets/settings_subagents.js`
    - `subagentModelSelect` 开启 `{ searchable: true, searchPlaceholder: t('Filter models…'), emptyText: t('No matching models') }`。
    - `rebuildModelOptions()` 为每个模型选项补充 `searchTerms: [m.label, m.model, m.provider, m.provider + ' / ' + m.model]`。
    - `onWebLangChange` 中同步刷新 `subagentModelSelect` 的 `setSearchPlaceholder` 与 `setEmptyText`。
  - **修改**：`assets/i18n_dict.js`
    - 增加 `'Filter models…': '筛选模型…'`、`'No matching models': '无匹配模型'`、`'Filter…': '筛选…'` 与 `'No matches': '无匹配项'`。

- [x] **T2.3 补齐 Default 与 Glass 双主题样式**
  - **修改**：`assets/settings.css`
    - 新增 `.select-menu-searchable`、`.select-search-wrap`、`.select-search`、`.select-options`、`.select-empty` 规则（全部使用现有 CSS 变量，零硬编码色值）。
  - **修改**：`assets/theme.css`
    - 在 `html[data-theme="glass"]` 作用域内补充 `.select-menu-searchable`、`.select-search-wrap`、`.select-search`、`.select-options` 与 `.select-options .seg-pill` 规则，保持玻璃模糊与胶囊顺滑过渡。

- [x] **T2.4 补齐 Phase 2 测试与脚本校验**
  - **修改**：`src/settings/service/tests/page.rs`
    - 断言 `/web.js` 包含 `lxFuzzyScore` / `filterSelectOptions` / `select-search`；
    - 断言 `/settings_models.js` 与 `/settings_subagents.js` 对 4 个模型选择器开启 `searchable: true`；
    - 断言 `/settings.css` 与 `/theme.css` 包含 `.select-menu-searchable` / `.select-search` / `.select-options`；
    - 断言 `/i18n_dict.js` 包含新词条映射。
  - **验证命令**：
    ```bash
    cargo test --lib -- settings::service::tests::page
    node --check assets/web.js assets/settings_models.js assets/settings_connect.js assets/settings_subagents.js assets/i18n_dict.js
    ```
    （并运行一段临时 `node -e` 验证 `lxFuzzyScore` 与 `filterSelectOptions` 4 档打分与排序边界用例）

---

## Phase 3：`lx` `/model` Recent 最近模型分组（含彩色高亮分组头）

- [x] **T3.1 扩展 `ModelPicker` 状态模型与 `Recent` 顺序/去重逻辑**
  - **修改**：`src/app/state/lx/slash.rs`
    - 新增常量 `pub const MODEL_PICKER_RECENT_LIMIT: usize = 5;`。
    - `ModelPicker` 新增字段 `pub recent: Vec<usize>`。
    - 新增 `ModelPicker::resolve_recent_indices(candidates, settings) -> Vec<usize>`、`ModelPicker::for_local(settings, current) -> Option<Self>`、`has_recent_sections(&self) -> bool`、`unfiltered_order(&self) -> Vec<usize>`。
    - `ModelPicker::for_provider` 初始化 `recent: Vec::new()`。
    - `ModelPicker::refilter` 在空查询时回填 `self.unfiltered_order()`，有查询时对全量 `self.candidates` 打分排序（自动取消分组）。
    - `ModelPicker::sync_models` 同步更新 `recent` 并在变化时按当前 `filter` 重算 `filtered`。
  - **修改**：`src/app/state/lx/web.rs` 与 `src/app/update/chat/openclaw/session.rs`
    - 补齐 `ModelPicker { ..., recent: Vec::new(), ... }`（AI Web 与 OpenClaw 面板不启用 `Recent` 分组）。

- [x] **T3.2 接入 `/model` 打开、确认与 `Variants` 返回逻辑**
  - **修改**：`src/app/update/chat/slash.rs`
    - `open_model_picker` 改为调用 `ModelPicker::for_local(&state.models.settings, effective.as_ref())`，初始高亮精准落在当前模型在 `filtered` 中的位置（若当前模型在 `Recent` 中则落在 `Recent` 组首位）。
    - 修复 `apply_slash_confirm` 中 `current_variant` 判定：`picker.current.is_some() && picker.current == picker.active_stage_index()`，避免重排或过滤后错位。
  - **修改**：`src/app/update/pane.rs`
    - `Variants` 按 `Esc` 退回 `Models` 阶段时，先记录 `selected_model` 再切回 `Models` 并 `refilter(&query)`，按 `selected_model` 在 `picker.filtered` 中的位置恢复 `window` 高亮。

- [x] **T3.3 扩展 `CommandPanelView` 分组头样式并新建 `slash_model.rs` 渲染适配器**
  - **修改**：`src/ui/style.rs`
    - 新增 `pub fn panel_section_header() -> Style`（`Color::Yellow` + `Modifier::BOLD`）。
  - **修改**：`src/ui/text/chat.rs`
    - 新增 `pub const LX_MODEL_SECTION_RECENT: &str = "Recent";` 与 `pub const LX_MODEL_SECTION_ALL: &str = "All models";`（不触碰 995 行的 `src/ui/text.rs`）。
  - **修改**：`src/ui/widgets/command_panel.rs` & `src/ui/widgets/command_panel/items.rs`
    - `CommandPanelView` 新增 `pub disabled_label_style: Option<Style>`（`Default` 为 `None`）。
    - `render_items` / `render_item` 在 `is_disabled && !view.hide_active_marker` 且 `disabled_label_style` 为 `Some(style)` 时以该样式渲染 `Inline.label`（仍无 `❯`、不接收选中/当前态）。
  - **新建**：`src/ui/main_content/lx/slash_model.rs`
    - 实现 `ModelPanelModel`、`build_model_panel_model(picker) -> Option<ModelPanelModel>`、`items(picker, model)` 与 `window_anchor_for(picker, model)`（`active == 0` 且无显式视口时锚定第 0 行，确保顶部 `Recent` 标题始终可见）。
  - **修改**：`src/ui/main_content/lx/slash.rs` & `src/ui/main_content/lx.rs`
    - 注册 `mod slash_model;`。
    - 统一 `SlashPanel::Model` 与 `SlashPanel::OpenClawAgent` 的可见行索引映射（`layout` / `item_at` / `render_with_openclaw` / `disabled_mask`），并为 `SlashPanel::Model` 在分组态传入 `disabled_label_style: Some(style::panel_section_header())`。
    - 保证 `src/ui/main_content/lx/slash.rs` 行数保持在 1000 行以内。

- [x] **T3.4 补齐 Phase 3 单元测试并回归**
  - **新增/更新测试**：
    - `src/app/state/lx/slash/tests.rs`：
      - `Recent` 最多 5 条、自动跳过已禁用/已删除供应商并从 `recentModels` 后续候补补位；
      - 无过滤时 `Recent` 置顶且 `All models` 彻底去重；
      - 全部模型都在 `Recent` 时只显示 `Recent`；
      - 输入搜索词后退出分组态并全量模糊匹配；清空搜索词后恢复分组态；
      - `sync_models` 热更新配置后同步刷新 `recent` 与 `filtered`。
    - `src/app/update/chat/tests/slash_panels.rs`：
      - `/model` 打开时当前生效模型在 `Recent` 内正确标蓝并聚焦；
      - 选中 `Recent` 组内带 `variants` 的当前模型进入第二级，`current_variant` 正确标记；按 `Esc` 退回第一级仍定位回原模型。
    - `src/ui/main_content/lx/tests/`（新增独立场景测试或扩充现有 `/model` UI 测试）：
      - 渲染断言 `Recent` 与 `All models` 分组头存在、前景色为 `Color::Yellow` 且带 `Modifier::BOLD`、无 `❯`；
      - 渲染断言全部模型都在 `Recent` 时不渲染 `All models` 头；
      - 渲染断言输入过滤词后不渲染任何分组头；
      - 命中测试 `slash::item_at` 点击 `Recent` / `All models` 行返回 `None`，点击分组下模型行准确返回对应 `filtered` 下标；
      - 导航测试 `↑`/`↓` 自动跨越分组头无卡顿。
    - `src/ui/widgets/command_panel/tests.rs`：
      - 断言 `disabled_label_style: Some(style)` 时禁用行使用自定义高亮样式，未设置时维持 `style::muted()`。
  - **验证命令**：
    ```bash
    cargo test --lib -- app::state::lx::slash app::update::chat::tests ui::main_content::lx ui::widgets::command_panel
    ```

---

## Phase 4：全量验收与规范复核

- [x] **T4.1 行数红线与规范检查**
  - 检查全部新增/修改的生产 `.rs` 与 `.js` 文件行数均 ≤ 1000 行（`assets/i18n_dict.js` 纯字典文件除外）。
  - 确认零 `unwrap()` / `expect()` 写入生产代码，无硬编码中文 TUI 文案，无 CSS 硬编码颜色。

- [x] **T4.2 全量构建与测试验证**
  - 执行：
    ```bash
    cargo build --bins
    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test
    ```
  - 确认全部通过后更新 `design.md` 与 `task.md` 状态为已完成并汇总变更报告。

---

## Phase 5：实测 Bug 修复与 Code Review（P1–P3）收口

- [x] **T5.1 修复实测反馈 Bug（Web IME 回车误选 & 新建工作区终端 `lxc` 兜底）**
  - `assets/web.js`：补充 `compositionstart`/`compositionend`/`blur`/80ms 上屏回车防抖与 `isComposing`/`keyCode === 229` 拦截；
  - `src/pty/mod.rs`：新增 `ensure_pane_lxc_bin_dir`、`write_pane_lxc_shim`、`append_dir_to_path_env`，子 shell `PATH` 末尾追加 `<user_data_root>/bin`。

- [x] **T5.2 产出 `review.md` 并完成 P1–P3 全部 13 项修复与回归测试**
  - Phase 1（P1-1, P1-2, P2-3, P2-4, P2-5）：`ensure_pane_lxc_bin_dir` 恒用 `<user_data_root>/bin` + shim 固化宿主回退；`build_resume_command` 将 `chat` 插在 `tokens[0]` 后；`parse_help` 支持 `lxc` 与 `lxc help/version` 多余参数拒收；布局恢复同步升级 `"lx chat"`/`"lx-tui agent"`。
  - Phase 2（P1-3, P1-4, P2-1, P3-2）：`SELECT_MENU_CONFIG` 排除 `.select-menu-searchable` 消除 Glass 双胶囊；`searchComposing` 作用域提升并在 `close()`/`open()`/`blur` 复位；`input` 跳过 IME 预编辑态；补齐 `page.rs` 与 Node.js 行为回归验证。
  - Phase 3（P1-5, P2-2, P2-6, P3-2）：`GroupedPanelModel::viewport_to_vis` 对称保留 `Recent` 与 `All models` 分组头无跳行；`ModelPicker::sync_models` 按 `(provider, model)` 保持高亮不漂移；补齐 `slash::rendered_labels` 同源测试辅助与回归测试。
