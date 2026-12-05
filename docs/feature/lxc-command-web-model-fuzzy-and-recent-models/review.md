# `lxc` 独立启动命令、Web 设置页模型模糊筛选与 `/model` Recent 最近模型：Code Review 报告

> 分支：`feat/lxc-web-model-fuzzy-recent`（评审基线 `922da160..69e4ef1d`）
> 日期：2026-12-05
> 状态：**已全部按 P1 → P3 完成修复、补齐回归测试并已合入 `dev` 主分支（已清理 worktree 与特性分支）**
> 关联文档：[design.md](design.md) · [task.md](task.md)
> 结论：共核实 **13 项问题**（**P0: 0 项**、**P1: 5 项**、**P2: 6 项**、**P3: 2 项**），覆盖 PTY `PATH` 泄漏、`build_resume_command` 参数位序、Web Glass 主题重复 `.seg-pill`、IME 组合态关闭卡死、`/model` 分组滚轮视口越过分组头，以及 CLI 帮助、布局升级、配置热更新高亮漂移与文档漂移。

---

## 问题总览（按 P0 → P3 排序）

| 优先级 | 编号 | 所属模块 | 关键点 | 主要涉及位置 | 状态 |
|---|---|---|---|---|---|
| **P1** | P1-1 | Phase 1 (`lxc` PTY) | `ensure_pane_lxc_bin_dir` 将整块 `target/debug` 构建目录追加到子 shell `PATH`，暴露 `lx-tui`/`lx`/测试二进制 | `src/pty/mod.rs` | 已修复 |
| **P1** | P1-2 | Phase 1 (`lxc` Resume) | `build_resume_command` 对带前置 flag 的旧 `lx` 命令（如 `lx --entry web`）在尾部追加 `chat`，产出非法 CLI 命令 | `src/agent_session/mod.rs` | 已修复 |
| **P1** | P1-3 | Phase 2 (Web Glass) | `SELECT_MENU_CONFIG` 选择器 `.select-menu` 误匹配 `.select-menu-searchable`，触发全局同步时注入第二个 `.seg-pill` 盖住搜索框 | `assets/web.js` | 已修复 |
| **P1** | P1-4 | Phase 2 (Web IME) | `searchComposing` 未在 `close()` / `blur` 时复位，组合态中点外部/切页关闭下拉后重开导致键盘永久失灵 | `assets/web.js` | 已修复 |
| **P1** | P1-5 | Phase 3 (`/model` UI) | 分组 `/model` 滚轮/显式视口按 `filtered_to_vis[vp]` 映射，滚动经过第二组首项时跳过 `All models` 分组头，且顶部/底部夹紧与可见行数存在偏差 | `src/ui/main_content/lx/slash.rs`、`src/ui/main_content/lx/slash_model.rs` | 已修复 |
| **P2** | P2-1 | Phase 2 (Web IME) | `searchInput` 的 `input` 监听未跳过 IME 预编辑（`searchComposing || evt.isComposing`），输入拼音字母期间误触发模糊过滤并闪烁 `No matching models` | `assets/web.js` | 已修复 |
| **P2** | P2-2 | Phase 3 (`/model` State) | `ModelPicker::sync_models` 热更新 `candidates`/`recent` 后只按旧整数索引夹紧 `window`，导致高亮静默跳到另一个模型 | `src/app/state/lx/slash.rs` | 已修复 |
| **P2** | P2-3 | Phase 1 (`lxc` CLI) | `lx-tui help lxc` 被 `parse_help` 拒为未知主题；`lxc help <extra>` / `lxc version <extra>` 静默忽略多余参数 | `src/cli/help.rs`、`src/cli/mod.rs` | 已修复 |
| **P2** | P2-4 | Phase 1 (`lxc` Layout) | 旧库布局恢复仅升级裸 `"lx"` / `"lx-tui"`，漏掉历史常见的 `"lx chat"` / `"lx-tui chat"` | `src/db/service/layout.rs` | 已修复 |
| **P2** | P2-5 | Phase 1 (`lxc` Shim) | `write_pane_lxc_shim` 在子进程清空 `LX_TUI_HOST_EXE` 后直接 exit 127，缺少宿主路径回退 | `src/pty/mod.rs` | 已修复 |
| **P2** | P2-6 | Phase 3 (`/model` Test Helper) | `slash::items()` 测试辅助函数向 `items_with_extra` 传 `grouped_model = None`，与真实分组渲染结果分叉 | `src/ui/main_content/lx/slash.rs` | 已修复 |
| **P3** | P3-1 | 全模块文档同步 | `design.md` / `task.md` 与实际实现存在细节漂移（函数名 `rankSelectOptions` vs `filterSelectOptions`、测试路径 `src/cli/tests.rs` vs `args_and_help_tests.rs`、可见性 `pub fn is_lxc_binary`、遗漏补丁记录：IME 拦截与 PTY `PATH` shim 注入） | `docs/feature/lxc-command-web-model-fuzzy-and-recent-models/{design.md,task.md}` | 已修复 |
| **P3** | P3-2 | 行数红线与测试覆盖 | `src/app/update/pane.rs` 达 997 行、`src/ui/main_content/lx/tests/slash_panels.rs` 达 1496 行、`src/agent_session/tests.rs` 达 1485 行接近红线；Web 侧缺少针对 IME 与去重 `.seg-pill` 的回归断言 | `src/settings/service/tests/page.rs` 及各受影响测试文件 | 已修复 |

---

## 详细审查发现与根因分析

### P1（核心体验与功能缺陷）

#### [P1-1] `ensure_pane_lxc_bin_dir` 直接把 `target/debug` 整目录追加进子 shell `PATH`
- **位置**：`src/pty/mod.rs:70-82`、`src/pty/mod.rs:272-278`
- **关键点**：`ensure_pane_lxc_bin_dir` 发现宿主同目录存在新鲜 `lxc` 时直接返回 `lxc.parent()`（开发态即 `target/debug`）。
- **错误原因**：
  - `target/debug` 目录中不仅有 `lxc`，还混放了 `lx-tui`、`lx` 以及大量构建/测试产物。
  - 将整个目录塞入每个内部终端的 `PATH`，会导致子 shell 中显式执行 `LX_TUI_PANE=0 lx-tui` 或其他同名工具时意外解析到构建目录，产生难以排查的目录污染。
- **修复方案**：
  - 始终通过独立的 `<user_data_root>/bin/` 目录承载唯一入口 `lxc` shim（绝不把 `target/debug` 或 `current_exe.parent()` 整目录加入 `PATH`）。shim 内部继续优先调用同目录新鲜 `lxc` 二进制，既保持零污染又保持进程 `comm = lxc`。

#### [P1-2] `build_resume_command` 对带前置 flag 的旧 `lx` 命令拼接位置错误
- **位置**：`src/agent_session/mod.rs:341-348`、`src/cli/mod.rs:123-158`
- **关键点**：`build_resume_command` 当 `tokens` 不含 `chat`/`agent` 且非 `lxc` 时，直接在字符串末尾追加 `chat --session <id>`。
- **错误原因**：
  - 若持久化或派生的基础命令是 `lx --entry web`（或 `'/path/to/lx-tui' --entry hybrid`），尾部拼接会产出 `lx --entry web chat --session s1`。
  - `parse_cli_with_nested` 要求 `args[1]` 必须是子命令名 `"chat"`，收到 `--entry` 会立刻报 `unexpected argument '--entry'`，恢复会话必败。
- **修复方案**：
  - 在 `AgentKind::Lx` 分支中，若非 `lxc` 且缺少 `chat`/`agent` 子命令，将 `"chat"` 插入到 `tokens[0]` 之后（`tokens.insert(1, "chat".to_string())`）再重新 `join_command_tokens` 并追加 `--session {quoted}`，产出合法的 `lx chat --entry web --session s1`。

#### [P1-3] Glass 主题下 `SELECT_MENU_CONFIG` 误匹配可搜索下拉，注入第二个 `.seg-pill` 覆盖搜索框
- **位置**：`assets/web.js:584-595`、`assets/web.js:710-724`、`assets/theme.css:400-410`
- **关键点**：全局 `SEGMENT_GROUPS` 同时包含 `SELECT_MENU_CONFIG`（`selector: '.select-menu'`）和 `SELECT_OPTIONS_CONFIG`（`selector: '.select-options'`）。
- **错误原因**：
  - `.select-menu.select-menu-searchable` 同时满足 `.select-menu`，每次触发 `initSegmentPills()` / `syncSegmentPills()`（主题加载、窗口 `resize`、视图切换、语言切换）都会在 `.select-menu-searchable` 直属子节点下再注入一个 `.seg-pill`。
  - `segmentTarget` 使用后代选择器 `group.querySelectorAll('.select-option.active')` 命中 `.select-options` 里的选项，但读取的是 `target.offsetTop`（相对 `.select-options` 的偏移），却应用到外层 `.select-menu` 的 `.seg-pill` 上，导致该胶囊飘在顶部 `.select-search-wrap` 上方且 `close()` 不会清理它。
- **修复方案**：
  - 将 `SELECT_MENU_CONFIG.selector` 精确限定为 `'.select-menu:not(.select-menu-searchable)'`。

#### [P1-4] `searchComposing` 未在 `close()` / `blur` 重置，IME 组合态中关闭下拉后键盘永久失效
- **位置**：`assets/web.js:163-176`、`assets/web.js:233-267`
- **关键点**：`searchComposing` 与 `searchCompositionEndedAt` 定义在 `if (searchable && searchInput)` 块内部，未在 `close()`、`open()` 或 `blur` 复位。
- **错误原因**：
  - 用户用拼音输入法打字处于组合态（`searchComposing === true`）时，若点击下拉外部、按 `Tab`、切换页面或宿主被禁用，`.select-menu` 立即变为 `display: none`；浏览器隐藏聚焦输入框时常不会派发 `compositionend`。
  - 下次重新打开同一个模型下拉框，`searchComposing` 仍卡死在 `true`，导致 `keydown` 首行直接 `return`，`↑↓`、`Enter`、`Esc`、`Tab` 全部失效。
- **修复方案**：
  - 将 `searchComposing` 与 `searchCompositionEndedAt` 提升到 `createSelect` 顶层闭包作用域，在 `close()`、`open()` 与 `searchInput` `blur` 事件中全部重置为 `false` / `0`。

#### [P1-5] `/model` 分组面板鼠标滚轮/显式视口越过 `All models` 分组头
- **位置**：`src/ui/main_content/lx/slash.rs:706-710, 773-775`、`src/ui/main_content/lx/slash_model.rs:37-57`
- **关键点**：`view()` 仅对 `Some(0)` 特殊映射为 `vis = 0`（保住 `Recent` 头），而当 `vp == recent.len()`（第二组首项）时直接取 `filtered_to_vis[vp]`，跳过紧贴其上的 `All models` 分组头。
- **错误原因**：
  - 假设 `Recent` 5 项（vis `1..=5`），`All models` 标题在 vis `6`，其首项在 vis `7`（`filtered` 下标 `5`）。
  - 滚轮滚动令 `window.viewport = Some(5)` 时，`view()` 把 `window_start` 映射成 `7`，直接把第 6 行的 `All models` 黄色分组头裁到视口上方；同理当 `command_panel::layout` 在底部将 `start` 夹紧在 `6` 时，`first_filtered_from(6)` 折算回 `5`，下一帧又跳成 `7`，滚轮上下经过分组边界会出现跳行。
- **修复方案**：
  - 在 `GroupedPanelModel` 上新增 `viewport_to_vis(&self, vp: usize) -> usize`：若 `filtered_to_vis[vp]` 的前一行（`vis - 1`）是分组头（`vis_to_filtered[vis - 1].is_none()`），则将视口起点对齐到该分组头行（`vis - 1`），让 `Recent` 与 `All models` 两个分组头在滚轮定位到其首项时对称保留、绝不跳行；键盘向上/向下移动经过分组首项时也在 `window_anchor` 做一致的分组头可见性保障。

---

### P2（边界体验缺陷与接口一致性）

#### [P2-1] `searchInput` 的 `input` 事件在 IME 预编辑阶段误触发过滤
- **位置**：`assets/web.js:250-255`
- **关键点**：拼音输入法敲字母时会持续触发 `input`（`evt.isComposing === true`），当前未跳过。
- **错误原因**：输入中文拼音或带分词撇号（如 `z'h`）期间，每次按键都会重算模糊过滤并频繁闪烁 `No matching models` 与抖动 `.seg-pill`，直到 `compositionend` 才恢复。
- **修复方案**：在 `input` 回调首行增加 `if (searchComposing || evt.isComposing) { return; }`；组合结束由已有的 `compositionend` 回调统一触发一次过滤重绘。

#### [P2-2] `ModelPicker::sync_models` 热更新后高亮静默漂移到其他模型
- **位置**：`src/app/state/lx/slash.rs:589-617`
- **关键点**：配置热更新导致 `candidates` 或 `recent` 重排时，`sync_models` 只调用 `refilter` + `clamp_window`，维持原整数下标 `window.active`。
- **错误原因**：当另一窗格或后台保存导致 `recentModels` 顺序变化或某供应商启用/禁用时，用户打开中的 `/model` 面板光标仍停在原数字下标，实际已指向不同模型，按回车易误选。
- **修复方案**：更新 `candidates` / `recent` 前先记录 `let prev_active = self.active_candidate().map(|c| (c.selection.provider.clone(), c.selection.model.clone()));`，重算 `filtered` 后按 `(provider, model)` 精准找回该模型的新视图下标并定位窗口，找不到再夹紧。

#### [P2-3] `lx-tui help lxc` 报错 & `lxc help <extra>` / `lxc version <extra>` 吞掉多余参数
- **位置**：`src/cli/help.rs:48-65`、`src/cli/mod.rs:163-174`
- **关键点**：`HelpTopic::Lxc` 已定义但漏注册到 `parse_help`；`parse_lxc_cli` 仅检查 `tail[0]` 未校验多余尾部参数。
- **错误原因**：运行 `lx-tui help lxc` 返回 `unknown help topic 'lxc'`；运行 `lxc help bogus` 或 `lxc version foo` 不报错而是静默输出帮助/版本。
- **修复方案**：
  - `src/cli/help.rs::parse_help` 增加 `(Some("lxc"), None) => HelpTopic::Lxc`。
  - `parse_lxc_cli` 对 `"help"` / `"version"` / `"-V"` / `"--version"` 仅在 `tail.len() == 1` 时放行，携带多余参数时返回明确错误提示（`-h`/`--help` 与现有 `parse_chat_with_cmd` 一致允许任意位置出现）。

#### [P2-4] 布局恢复未升级旧库中的 `"lx chat"` / `"lx-tui chat"`
- **位置**：`src/db/service/layout.rs:144-149`
- **关键点**：`restore_workspace_layout` 的迁移判断只写了 `matches!(base_command.as_str(), "lx" | "lx-tui")`。
- **错误原因**：历史数据库里通过旧版内置兜底或手动启动留下的 `"lx chat"` / `"lx-tui chat"` 不会被升级到 `lxc`，在只安装了 `lxc` 的环境中恢复旧工作区会报找不到 `lx`。
- **修复方案**：扩展判断覆盖 `"lx" | "lx-tui" | "lx chat" | "lx-tui chat" | "lx agent" | "lx-tui agent"`（仍严格保留带自定义路径或其他 flag 的命令不覆写）。

#### [P2-5] `write_pane_lxc_shim` 在子环境清空 `LX_TUI_HOST_EXE` 后无兜底路径
- **位置**：`src/pty/mod.rs:86-152`
- **关键点**：当前 shim 仅读取运行期环境变量 `LX_TUI_HOST_EXE`，未在脚本内保留写入时的宿主可执行路径兜底。
- **错误原因**：若子进程或嵌套脚本清空了 `LX_TUI_HOST_EXE`，调用 `<user_data_root>/bin/lxc` 会直接退出 `127`。
- **修复方案**：`write_pane_lxc_shim(bin_dir, fallback_host_exe)` 将当前宿主可执行路径作为环境变量为空时的默认回退（优先使用 `LX_TUI_HOST_EXE`，未设置时回退到 `fallback_host_exe`），同时确保对路径安全转义。

#### [P2-6] 测试辅助 `slash::items()` 与分组渲染分叉
- **位置**：`src/ui/main_content/lx/slash.rs:24-31`
- **关键点**：`items()` 固定传 `grouped_model = None`，在单测里调用 `slash::items(&SlashPanel::Model(..))` 拿到的仍是扁平列表，与真实绘制不一致。
- **修复方案**：让 `slash::items()` 同步按 `panel` 构建分组模型（`SlashPanel::Model` 与 `SlashPanel::OpenClawAgent` 的分组输出与 `render` 保持同源），消除测试辅助与生产渲染的语义偏差。

---

### P3（文档漂移与代码规范加固）

#### [P3-1] 同步更新 `design.md` 与 `task.md` 消除实现漂移
- **位置**：`docs/feature/lxc-command-web-model-fuzzy-and-recent-models/{design.md,task.md}`
- **关键点**：
  1. `design.md` §3 表中写 `rankSelectOptions`，实际实现函数名为 `filterSelectOptions`；
  2. `design.md` §4.3.1 写 `pub(crate) fn is_lxc_binary`，实际导出为 `pub fn is_lxc_binary`；
  3. `task.md` T1.4 写 `src/cli/tests.rs`，实际测试文件位于 `src/cli/tests/args_and_help_tests.rs`；
  4. 补充记录后续实测修复的两项关键设计（Web 搜索框 IME 组合态与防抖处理、PTY `PATH` 末尾注入 `<user_data_root>/bin/lxc` shim）。

#### [P3-2] 补齐回归测试并保持文件行数健康
- **位置**：`src/pty/tests.rs`、`src/agent_session/tests.rs`、`src/cli/tests/args_and_help_tests.rs`、`src/db/service/layout/tests.rs`、`src/settings/service/tests/page.rs`、`src/app/state/lx/slash/tests.rs`、`src/ui/main_content/lx/tests/model_recent.rs`
- **关键点**：
  - 为上述 P1-1 ~ P2-6 全部补齐定向回归测试（含 Node.js 运行时断言验证 `SELECT_MENU_CONFIG` 不匹配 `.select-menu-searchable` 及 IME 组合态生命周期）；
  - 严控 `src/agent_session/tests.rs`（当前 1485 行）与 `src/ui/main_content/lx/tests/slash_panels.rs`（当前 1496 行）不突破 1500 行测试文件上限，新增 `/model` 测试全部落在独立的 `src/ui/main_content/lx/tests/model_recent.rs`，必要时拆分 `src/agent_session/tests.rs`。
