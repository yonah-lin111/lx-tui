# Hook 指定工具配置、写前工作区自动切换与 Panel 右上角路径：详细设计文档

> 状态：**已合并入 `dev`（提交 `c0a7121`），worktree 与特性分支已清理**
> 日期：2026-11-30
> 目标模块：`src/chat/hooks/`、`src/config/hooks/discovery.rs`、`src/settings/service/hooks.rs`、`src/settings/service/page.rs`、`assets/web.html`、`assets/settings_hooks.js`、`assets/settings_hooks_tools.js`、`assets/settings.css`、`assets/theme.css`、`assets/i18n_dict.js`、`src/chat/tools/`、`src/chat/agent_loop/`、`src/chat/prompt.rs`、`src/chat/context/mod.rs`、`src/event/chat/`、`src/chat/agent/exec/`、`src/event/standalone.rs`、`src/event/session.rs`、`src/terminal/mod.rs`、`src/app/`、`src/ui/main_content/panes.rs`、`src/ui/main_content/lx/`、`src/ui/standalone.rs`、`src/ui/text/`
> 相关规范：`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`、`docs/standards/html-assets.md`
> 数据库变更：**无**（`SCHEMA_VERSION` 保持不变，复用于 v43 已建成的 `agent_cwd_switch` 表，零迁移与零重建风险）
> 依赖约束：全部复用既有依赖，**零新增第三方 crate**。

---

## 1. 背景、痛点与已确认决策（Grill Me 收口）

本次任务围绕 `lx-tui` Agent 工作流中的三项高频痛点展开：

1. **Hook 缺少指定工具的可视化配置能力**：底层 `HookMatcher` 已支持 `matcher` 匹配工具名，但 Web 设置页 `Hooks` 只有裸文本输入框，用户难以知晓全部 20 个内置工具及已配置 MCP 工具的规范名称；同时 `HookMatcher::parse` 未将带连字符 `-` 的 MCP 工具名归为精确匹配（误落入未锚定正则，存在误匹配前缀的风险），且 Web 端修改多 handler 共享 `MatcherGroup` 的 `matcher` 时会意外连带改写同组其他 Hook。
2. **写工具未切工作目录即可写入 & 撞墙后被迫重新输出整段内容**：
   - 现有 `sandbox_gate::ensure_writable_resolved` 仅按 `path_starts_with(target, cwd)` 与全局 `writable_roots` 判定，导致当前在主仓库 `lx-tui` 时可直接修改子目录内的独立 git worktree（如 `lx-tui/.worktrees/feat-x/src/...`）、嵌套独立 git 仓库或设置页 `writable_roots` 中的外部目录，而会话 `cwd` 与后续命令上下文仍停留在旧目录；
   - `write`/`edit` 工具描述未强调工作区边界；若仅采用“报错拦截再重试”，模型在生成数百行文件内容后才被拒，不得不切目录后完整重新输出，浪费大量时间与 token。
3. **路径位置分散且各 Agent 窗格表现不统一**：目前 `lx` 路径显示在输入框顶部横线左上角，而外层工作区窗格右上角显示 `agent:lx-native` / `agent:claude` 等冗余标识；将路径统一上移至对应 Panel 容器右上角（替换所有 Agent 窗格的 `agent:xxx`）并采用按目录层级折叠与 `36` 列封顶的 `text::compact_path_middle`（优先保根前缀与末尾工作目录名，超宽再对末段 `ellipsize_middle`），既释放输入框空间，又能一眼识别每个 Agent 当前所在目录并保持顶边框呼吸线。

经过 5 轮 Grill Me 逐项边界确认及后续交互实测迭代，以下核心决策已全部锁定并落地：

| # | 决策维度 | 已确认结论 |
| --- | --- | --- |
| D1 | 写工具工作区单焦点边界 | 严格按**当前生效 `cwd` 所在工作区 / git checkout 单焦点**判定：写入目标落在 `ctx.cwd` 之外，**或**落在 `ctx.cwd` 内部的另一个独立 git 仓库 / git worktree（例如 `.worktrees/<name>`），均判定为“需要切换工作目录”。仅系统临时目录（`/tmp` / `$TMPDIR` / Windows `%TEMP%`）豁免；全局 `writable_roots` 仅作为 `change_directory` 的免审批白名单，不再绕过写前切目录检查。跨工作区符号链接仅对 `logical` 做边界判定、`resolved` 走沙箱策略，避免互弹死锁。 |
| D2 | 写前自动切换（防重输）、内联工具卡与读写体验增强 | 采用**双保险**：① 强化 `write`/`edit` 工具描述与系统提示词；② 运行时在 `write`/`edit` 落盘前自动预检目标路径所属工作区根（独立 git checkout 根优先，非 git 取最近已存在父目录），若需切换且满足安全前提，立即生成合成 `auto-cd:<parent_call_id>` 工具步骤在时间线显示**内联 `■ Change directory` 卡片**，自动走完整 `change_directory` 校验与 D3 审批流程，切换成功后重定位相对路径并**直接复用模型已生成的参数与内容完成写入（零重输）**；`agent_cwd_switch` 落库为 `CwdSwitchSource::Tool` 并写入 `injected_prompt`（由 `replay_pair` 跳过合成 `auto-cd:` 工具记录，避免上下文重复）。同步优化：`write`/`edit` 落盘后即时刷新/移除 `ReadRegistry` 并将 `read_version`/`read_versions` 参数改为可选（提供时仍强校验）；`edit` 定位引擎支持正序优先 + 乱序独立 hunk 回退与四级安全匹配。例外硬拦截：`ReadOnly` 模式、单次 `edit` 跨 2+ 不同工作区、无 `change_directory` 工具面的子 Agent、用户拒绝审批、重定位失败。 |
| D3 | Hook 指定工具入口与存储 | **Web 设置页 `Hooks`** 升级为可视化目标工具选择器（当事件为 `PreToolUse` / `PostToolUse` / `PermissionRequest` 时提供 `All tools (*)` / `Specific tools` / `Custom regex` 三模式，多选全部 20 个内置工具 + 已配置/在线 MCP 工具），规范化回写至现有 `hooks.json` 的 `matcher` 字段（零 schema 破坏性）；修复带 `-` 的 MCP 工具名精确匹配及**精确名与 MCP 通配混选退化为未锚定正则**问题、Web 端同组拆组及 `hooksState.entries` 索引重映射问题、未信任项目 MCP 快照过滤；TUI `/hooks` 保持只读展示与启停，清晰呈现按显示列宽预算的 `tools: ...` 标签。 |
| D4 | Panel 右上角路径适用范围与独立终端回退 | 仅原本显示 `agent:xxx` 的 **Agent 窗格**（`lx`、`claude`、`codex`、`opencode`、`agy`）将右上角替换为路径（普通纯 shell 窗格左上角已是目录名，右上角保持留空不重复）；嵌套在 `lx-tui` 内的 `lx` 新增 `OSC 777;lx-cwd;<path>` 协议（支持含 `;` 路径与绝对路径校验），实时把会话当前路径同步给外层窗格，且右键 `Copy path` / `Sync workspace` 同步读取 `lx_cwd()`；`lx` 输入框左上角在 `lx-tui` 内彻底移除路径，仅在外部独立终端裸跑 `lx`（无外层 panel 边框）时回退保留。 |
| D5 | Panel 右上角路径格式、高亮与目录层级折叠 | **无前缀纯路径**（`$HOME` 缩写为 `~`）；未切离工作区用 `style::border_label_value()`（压暗灰），切离工作区时保留 `style::lx_cwd_switched()`（青色高亮）；宽窗格右侧路径封顶 `MAX_PATH_WIDTH = 36` 并走 `text::compact_path_middle` 按目录层级折叠（保留根前缀与尽可能多末尾完整段、超宽再对末段 `ellipsize_middle`），保留中间呼吸线；左右同时超宽时左侧标题保底 12 列（上限 36）、右侧路径优先争取最多 28 列，极端窄窗格连 `12 + 1 + 6` 都放不下时隐藏路径、优先保留标题。 |

---

## 2. 模块一：Hook 支持对指定工具添加 Hook

### 2.1 现状问题与改进目标

1. **后端匹配器精确性缺陷与混合通配退化（`src/chat/hooks/matcher.rs`）**：
   - 原 `HookMatcher::parse` 仅将 `[A-Za-z0-9_|]` 识别为 `HookMatcher::Exact`，带 `-` 的 MCP 工具名（如 `mcp__codebase-memory-mcp__search_graph`）和精确工具与 MCP 通配混选（如 `write|mcp__srv__.*`）都会跌落到未锚定 `HookMatcher::Regex`，导致前缀/子串误命中（如 `write` 误匹配 `write_stdin`、`search` 误匹配 `web_search`）。
   - **修复**：新增 `pub fn is_exact_tool_pattern`（`[A-Za-z0-9_-|]`）供 `matcher.rs`、`discovery.rs`、`slash_hooks.rs` 共用；新增 `HookMatcher::Mixed { exact, regex }`，通过 `split_top_level_alternations` 仅在括号/字符类/转义之外拆分 `|`，使精确工具分支走严格 `==` 匹配、`mcp__<server>__.*` 走 `^(?:...)$` 锚定匹配，复杂正则仍保持完整表达能力。
2. **后端工具目录接口（`src/settings/service/hooks.rs`）**：
   - **扩展**：在 `GET /api/hooks` 响应中新增 `availableTools`（`builtin` + `mcpServers` + `mcpTools`），且仅当 `proj.trusted == true` 时读取项目级 `cached_snapshot`，杜绝未信任仓库泄漏缓存 MCP 名称。
3. **Web 设置页可视化指定工具选择器（`assets/web.html`、`assets/settings_hooks.js`、`assets/settings.css`、`assets/i18n_dict.js`）**：
   - 仅在工具类事件（`TOOL_MATCHER_EVENTS = new Set(['PreToolUse', 'PostToolUse', 'PermissionRequest'])`）下启用三态模式切换：
     - **`All tools (*)`**：清空或存为 `*`（全量匹配）；
     - **`Specific tools`**：分类展示 20 个内置工具多选芯片（chip）+ MCP 工具多选芯片（若当前有 MCP server/tool 则展示 MCP 分组，并支持关键词快速过滤）；选中后自动排序去重并序列化为 `toolA|toolB` 写入 `group.matcher`；
     - **`Custom regex`**：展示原有正则文本输入框，支持任意正则（如 `^mcp__github__.*`、`Bash|exec_command`）。
   - **反向解析回显规则（编辑已有 Hook 时）**：
     - `matcher` 为空或 `*` → 自动选中 `All tools (*)`；
     - `matcher` 仅由 `[A-Za-z0-9_-|]` 构成且拆出的每个 token 均命中 `availableTools`（或其已知别名，自动映射回规范名展示并提示）→ 自动选中 `Specific tools` 并点亮对应芯片；
     - 其余任意表达式（含正则元字符或未知自定义工具名）→ 自动选中 `Custom regex` 并原样填充输入框，**绝不破坏用户手写的复杂正则**。
   - **非工具类 matcher 事件（`SessionStart`/`SessionEnd`/`PreCompact`/`PostCompact`/`SubagentStart`/`SubagentStop`）**：隐藏工具选择器，保留原有 `Matcher` 文本输入框，并按事件动态更新 placeholder 提示（如 `SessionStart`: `startup|resume|clear|compact|fork`；`PreCompact`/`PostCompact`: `manual|auto`；`SubagentStart`/`SubagentStop`: `explorer|executor|monitor`）。
   - **同组共享 `MatcherGroup` 拆组与状态同步修复（`assets/settings_hooks.js`）**：
     - 比较 `matcher` 变化前先将 `""` / `"*"` 归一化，避免多 handler 组点击 `All tools (*)` 触发无谓拆组；
     - 当 `file.hooks[eventName][groupIndex].hooks.length > 1` 且用户修改了该条 Hook 的 `matcher` 时，**将该 handler 从原组移除并新建独立 `MatcherGroup`**（同时更新 `hooksSelectedRef` 指向新组索引），并同步重映射内存中 `hooksState.entries` 的 `:event:groupIndex:handlerIndex` 下标，避免同组其他 Hook 的目标工具与启停状态错位；
   - **Glass 主题与规范清单同步（`assets/theme.css`、`assets/settings_hooks_tools.js`、`docs/standards/html-assets.md`）**：补充 `.hooks-tools-panel`/`.hooks-tool-chip`/`.hooks-matcher-mode` Glass 样式，在 `repo` 只读态下同步禁用过滤输入框，并在 `html-assets.md` 登记 `settings_hooks_tools.js`。
4. **TUI `/hooks` 面板展示优化（`src/ui/main_content/lx/slash_hooks.rs`）**：
   - 复用 `crate::chat::hooks::matcher::is_exact_tool_pattern`，在 `HooksPanelStage::Handlers` 行预览中按 `UnicodeWidthStr::width`（计入 `tools: ` 前缀与 `, +N` 预算、上限 36 列）展示 `tools: write, edit` 或 `tools: *`，非工具类保持 `matcher: ...`。

### 2.2 关键代码设计（模块一）

#### 2.2.1 `src/chat/hooks/matcher.rs`（精确匹配、顶层 `|` 混合匹配与分类目录辅助）

```rust
pub enum HookMatcher {
    All,
    Exact(Vec<String>),
    Regex(Regex),
    Mixed { exact: Vec<String>, regex: Vec<Regex> },
}

pub fn is_exact_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
}

pub fn is_exact_tool_pattern(pattern: &str) -> bool {
    pattern
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '|'))
}
```

- `HookMatcher::parse` 按 `None`/`""`/`"*"` → `All`、`is_exact_tool_pattern` → `Exact`；否则经 `split_top_level_alternations` 仅在括号/字符类/转义之外按 `|` 拆分：
  - 若多分支同时包含精确工具名与正则分支 → 编译为 `HookMatcher::Mixed { exact, regex }`（精确名走严格等值、`mcp__<server>__.*` 自动包装为 `^(?:...)$`）；
  - 单分支纯 `mcp__<server>__.*` 同样锚定为 `^(?:...)$`，其余复杂正则维持 `Regex::new(trimmed)`。

#### 2.2.2 `src/settings/service/hooks.rs`（`GET /api/hooks` 返回 `availableTools`）

```rust
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct HookToolOptionView {
    name: String,
    category: &'static str,
    aliases: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct HookMcpToolOptionView {
    name: String,
    server: String,
    tool: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AvailableHookToolsView {
    builtin: Vec<HookToolOptionView>,
    mcp_servers: Vec<String>,
    mcp_tools: Vec<HookMcpToolOptionView>,
}

fn builtin_hook_tool_options() -> Vec<HookToolOptionView> {
    crate::chat::tools::available_tools()
        .iter()
        .map(|spec| {
            let mut candidates = crate::chat::hooks::matcher::tool_matcher_candidates(spec.name);
            let aliases = if candidates.len() > 1 {
                candidates.split_off(1)
            } else {
                Vec::new()
            };
            HookToolOptionView {
                name: spec.name.to_string(),
                category: tool_category(spec.name),
                aliases,
            }
        })
        .collect()
}

fn tool_category(name: &str) -> &'static str {
    match name {
        "read" | "search" | "edit" | "write" => "files",
        "exec_command" | "write_stdin" => "shell",
        "change_directory" | "update_plan" | "ask" | "curr_time" => "workspace",
        "web_search" => "web",
        "hybrid_agent" => "hybrid",
        _ if crate::chat::tools::SUBAGENT_TOOL_NAMES.contains(&name) => "subagent",
        _ => "other",
    }
}
```

MCP 工具发现（零阻塞，只读当前快照 + 配置）：
- 从选中项目的有效 MCP 配置（`crate::config::mcp::effective_servers`）收集启用的 server 名称放入 `mcp_servers`；
- 从 `crate::mcp::global_manager().cached_tool_names(...)`（或现有只读快照方法，不发起网络连接）收集已发现的 `mcp__<server>__<tool>` 放入 `mcp_tools`。

#### 2.2.3 Web 设置页交互与防串组拆组（`assets/web.html` + `assets/settings_hooks.js`）

在 `assets/web.html` 的 `#view-hooks` 编辑器中，将原 `#hook-matcher` 区块扩展为：

```html
<div class="field-wide" id="hook-matcher-field">
  <label for="hook-matcher" id="hook-matcher-label" data-i18n>Target tools / Matcher</label>
  <div id="hook-tool-picker" class="hooks-tool-picker hidden">
    <div class="provider-tabs hooks-matcher-mode" role="tablist" aria-label="Tool matching mode" data-i18n-aria>
      <button type="button" class="provider-tab active" data-matcher-mode="all" id="hook-matcher-mode-all" data-i18n>All tools (*)</button>
      <button type="button" class="provider-tab" data-matcher-mode="tools" id="hook-matcher-mode-tools" data-i18n>Specific tools</button>
      <button type="button" class="provider-tab" data-matcher-mode="regex" id="hook-matcher-mode-regex" data-i18n>Custom regex</button>
    </div>
    <div id="hook-tools-panel" class="hooks-tools-panel hidden">
      <div class="hooks-tools-toolbar">
        <input id="hook-tools-filter" type="text" autocomplete="off" placeholder="Filter tools..." data-i18n-placeholder>
        <span id="hook-tools-count" class="status"></span>
        <button type="button" id="hook-tools-clear" class="ghost" data-i18n>Clear</button>
      </div>
      <div id="hook-tools-chips" class="hooks-tools-chips"></div>
      <p id="hook-tools-empty-hint" class="status hidden" data-i18n>Select at least one tool; empty selection matches all tools.</p>
    </div>
  </div>
  <input id="hook-matcher" type="text" autocomplete="off" placeholder="e.g. write|edit or *" data-i18n-placeholder>
</div>
```

`assets/settings_hooks.js` 中的同组拆组逻辑（`syncHookEditorToDraft`）：

```javascript
const group = file.hooks[prevEvent][prevGroupIdx];
const prevMatcher = (group.matcher || '').trim() || undefined;
if (nextMatcher !== prevMatcher && Array.isArray(group.hooks) && group.hooks.length > 1) {
  // 多 handler 共享同一个 MatcherGroup 时，修改当前条目 matcher 必须拆出新组，
  // 避免连带修改同组其他 Hook 的目标工具。
  group.hooks.splice(prevHandlerIdx, 1);
  const newGroup = nextMatcher ? { matcher: nextMatcher, hooks: [nextHandler] } : { hooks: [nextHandler] };
  file.hooks[prevEvent].splice(prevGroupIdx + 1, 0, newGroup);
  hooksSelectedRef = {
    scope: hooksActiveScope,
    eventName: prevEvent,
    groupIndex: prevGroupIdx + 1,
    handlerIndex: 0
  };
} else {
  if (nextMatcher) { group.matcher = nextMatcher; } else { delete group.matcher; }
  group.hooks[prevHandlerIdx] = nextHandler;
}
```

> 行数控制：`assets/settings_hooks.js` 当前 799 行，遵循单文件 ≤ 1000 行规范，将工具选择器渲染与模式转换抽取为独立文件 `assets/settings_hooks_tools.js`（约 220 行），在 `src/settings/service/page.rs` 新增 `/settings_hooks_tools.js` 路由并在 `assets/web.html` 的 `settings_hooks.js` 之前引入（遵循 `docs/standards/html-assets.md`）。

---

## 3. 模块二：写工具调用前工作区感知与自动切换（防重输）

### 3.1 现状漏口全量排查

经 `codegraph` 与源码逐行核查，当前允许“未切换工作目录就写内容”的根因有 4 处：

1. **嵌套独立 git worktree / 子仓库被 `path_starts_with` 放行**：
   - `src/chat/tools/sandbox_gate.rs:42-94` 只检查 `target` 是否在 `ctx.cwd` 前缀之下。当主仓库为 `/repo/lx-tui` 而写目标为 `/repo/lx-tui/.worktrees/feat-a/src/lib.rs` 时，前缀匹配为 `true`，直接落盘，工作目录未切换。
2. **全局 `writable_roots` 绕过切目录检查**：
   - `FileSystemPolicy::baseline(WorkspaceWrite, cwd, &settings.writable_roots)` 把 `settings.writable_roots` 全部标成 `Write`，`ensure_path` 见 `Write` 即放行，导致写到设置页额外根目录时跳过了工作目录切换。
   - 在 `DangerFullAccess` 下，`ensure_danger_path` 的第 81 行同样对 `FileSystemAccessMode::Write` 直接返回 `Ok(())`。
3. **`write` / `edit` 工具描述未提前告知边界**：
   - `src/chat/tools/schema.rs:66-91` 的 `edit` 与 `write` 描述只提到了 `read_version`，未提醒“跨工作区或嵌套 worktree 必须先 `change_directory`”。
4. **缺少写前自动衔接机制**：
   - 即便收紧 `sandbox_gate`，若只做报错拒绝，模型在流式生成完整 `write.content` / `edit.patch` 后才收到 `SandboxDenied`，被迫切目录后重新输出一遍完整内容。

### 3.2 核心设计：工作区边界判定算法（纯文件系统、零子进程）

在 `src/chat/tools/cwd.rs` 新增 O(depth) 纯文件系统检测，绝不在每次文件写校验中 `spawn("git")`：

```rust
/// 向上查找路径所属的最近独立 git checkout 根（主仓库 `.git/` 目录或 linked worktree / submodule `.git` 文件）。
///
/// 对尚不存在的新建文件路径，从其最近已存在的祖先目录开始向上查找。
pub fn find_git_checkout_root(path: &Path) -> Option<PathBuf> {
    let mut cursor = nearest_existing_dir(path)?;
    loop {
        if std::fs::symlink_metadata(cursor.join(".git")).is_ok() {
            return Some(canonical_or_self(&cursor));
        }
        if !cursor.pop() {
            return None;
        }
    }
}

/// 路径是否位于系统临时目录（`/tmp`、`$TMPDIR`、Windows `%TEMP%`/`%TMP%`）之内。
pub fn is_system_temp_path(path: &Path) -> bool {
    let normalized = canonical_or_self(path);
    system_temp_roots()
        .iter()
        .any(|tmp| path_starts_with(&normalized, tmp))
}

/// 单路径相对当前 `cwd` 的工作区写归属判定结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceWriteCheck {
    /// 属于当前生效工作区/checkout，可直接写入。
    InsideActiveWorkspace,
    /// 位于系统临时目录（`/tmp` 等），免切换工作目录。
    ExemptTempDir,
    /// 不属于当前工作区（位于 `cwd` 之外，或属于 `cwd` 内嵌套的另一个独立 git checkout/worktree）。
    NeedsSwitch {
        /// 建议切换到的目标工作区根（优先目标所属 git checkout 根；非 git 取最近已存在目录祖先）。
        suggested_root: PathBuf,
        /// 是否属于嵌套在当前 `cwd` 内的独立 git checkout/worktree。
        nested_git_checkout: bool,
    },
}

/// 判断写入目标 `target`（已解析为绝对路径）相对当前 `cwd` 是否需要先切换工作目录。
pub fn check_write_workspace_boundary(cwd: &Path, target: &Path) -> WorkspaceWriteCheck {
    let target_anchor = roots::canonical_parent_or_ancestor(target)
        .unwrap_or_else(|| canonical_or_self(target));
    if is_system_temp_path(&target_anchor) {
        return WorkspaceWriteCheck::ExemptTempDir;
    }
    let cwd_norm = canonical_or_self(cwd);
    let cwd_git = find_git_checkout_root(&cwd_norm);
    let target_git = find_git_checkout_root(&target_anchor);

    // 情况 1：目标在当前 cwd 之下，但属于另一个独立的 git 仓库 / worktree（如 `.worktrees/<feat>`）。
    if path_starts_with(&target_anchor, &cwd_norm) {
        if let Some(ref t_git) = target_git {
            let same_checkout = cwd_git
                .as_ref()
                .is_some_and(|c_git| paths_equal(c_git, t_git));
            if !same_checkout {
                return WorkspaceWriteCheck::NeedsSwitch {
                    suggested_root: t_git.clone(),
                    nested_git_checkout: true,
                };
            }
        }
        return WorkspaceWriteCheck::InsideActiveWorkspace;
    }

    // 情况 2：目标在当前 cwd 之外（即使在全局 writable_roots 中，写文件前也必须先切换 cwd）。
    let suggested_root = target_git
        .or_else(|| nearest_existing_dir(&target_anchor))
        .unwrap_or(target_anchor);
    WorkspaceWriteCheck::NeedsSwitch {
        suggested_root,
        nested_git_checkout: false,
    }
}
```

**边界场景校验表**：

| 当前 `cwd` | 写入目标 `target` | `cwd_git` | `target_git` | 判定结果 | `suggested_root` |
| --- | --- | --- | --- | --- | --- |
| `/repo/lx-tui` | `/repo/lx-tui/src/a.rs` | `/repo/lx-tui` | `/repo/lx-tui` | `InsideActiveWorkspace` | — |
| `/repo/lx-tui/src` | `/repo/lx-tui/src/a.rs` | `/repo/lx-tui` | `/repo/lx-tui` | `InsideActiveWorkspace` | — |
| `/repo/lx-tui` | `/repo/lx-tui/.worktrees/fix/src/a.rs` | `/repo/lx-tui` | `/repo/lx-tui/.worktrees/fix` | `NeedsSwitch (nested)` | `/repo/lx-tui/.worktrees/fix` |
| `/repo/lx-tui/.worktrees/fix` | `/repo/lx-tui/src/a.rs` | `/repo/lx-tui/.worktrees/fix` | `/repo/lx-tui` | `NeedsSwitch` | `/repo/lx-tui` |
| `/repo/lx-tui` | `/other/project/foo.rs`（配置在 `writable_roots`） | `/repo/lx-tui` | `/other/project` | `NeedsSwitch` | `/other/project` |
| `/repo/lx-tui` | `/tmp/scratch.txt` | `/repo/lx-tui` | `None` | `ExemptTempDir` | — |
| `/non-git/dir-a` | `/non-git/dir-a/nested-repo/a.rs` | `None` | `/non-git/dir-a/nested-repo` | `NeedsSwitch (nested)` | `/non-git/dir-a/nested-repo` |
| `/non-git/dir-a` | `/non-git/dir-b/new-sub/a.rs` | `None` | `None` | `NeedsSwitch` | `/non-git/dir-b` |

> **关键细节（新建子目录场景）**：若目标为 `/repo/lx-tui/.worktrees/fix/new-dir/sub/a.rs` 且 `new-dir/sub` 尚不存在，`nearest_existing_dir` 向上找到 `/repo/lx-tui/.worktrees/fix`，检测到其 `.git` 文件，`suggested_root` 精确落到 `/repo/lx-tui/.worktrees/fix`！

### 3.3 收紧 `sandbox_gate.rs`（兜底防线，覆盖主会话、子 Agent 与全部模式）

在 `src/chat/tools/sandbox_gate.rs::ensure_writable_resolved` 中，在 `ReadOnly` 检查之后、模式分支之前统一增加工作区边界守卫：

```rust
pub(crate) fn ensure_writable_resolved(
    ctx: &ToolContext,
    logical: &Path,
    resolved: &Path,
) -> Result<(), ToolFailure> {
    if ctx.sandbox.mode == SandboxMode::ReadOnly {
        return Err(read_only());
    }
    if roots::has_reserved_component(logical) || roots::has_reserved_component(resolved) {
        return Err(outside(logical));
    }
    // D1：仅对 logical 路径执行单焦点工作区边界判定，防止工作区内指向外部授权目录的符号链接
    // 与 resolved 互指死锁；resolved 继续由下方 ensure_path / ensure_danger_path 执行策略拦截。
    if !ctx.cwd.as_os_str().is_empty() && ctx.cwd.is_absolute() {
        if let WorkspaceWriteCheck::NeedsSwitch {
            suggested_root,
            nested_git_checkout,
        } = super::cwd::check_write_workspace_boundary(&ctx.cwd, logical)
        {
            return Err(needs_cwd_switch(
                ctx.sandbox.mode,
                logical,
                &ctx.cwd,
                &suggested_root,
                nested_git_checkout,
            ));
        }
    }
    // 随后继续 DangerFullAccess / WorkspaceWrite 沙箱策略校验（同时核对 logical_entry 与 resolved_target）...
}
```

> **重要兼容性检查**：检查 `src/chat/tools/sandbox_gate/tests.rs` 与 `src/chat/agent_loop/tests/` 是否有旧单测依赖“不切目录直接写 `extra_writable_roots`”。若存在针对旧行为的单测，按 D1 新语义同步更新断言（明确 `extra_writable_roots` 用于 `change_directory` 免批与沙箱命令，而非绕过写工具的工作区边界）。

### 3.4 写前自动切换全链路（防重输核心：`agent_loop/cwd_switch.rs`）

#### 全链路时序图

```text
Model 返回 tool_call("write" | "edit", arguments_json)  ← 模型已生成完整文件内容，不再丢弃！
  │
  ▼ agent_loop/mod.rs（串行工具，write/edit 不在 PARALLEL_SAFE_TOOL_NAMES）
  ├─ 1. begin_tool(call) → DB pending/running + UI loading
  ├─ 2. 工具面校验 + 畸形参数校验
  ├─ 3. PreToolUse Hook（可阻断或改写 arguments_json）
  │      └─ 若 Blocked → 直接返回失败，绝不切换目录
  ├─ 4. ★ 新增：cwd_switch::maybe_auto_switch_for_write(&mut host, &mut context, &executor, &mut call, &parent_call_id)
  │      ├─ Guard 1: sandbox.mode == ReadOnly → Proceed（不切目录，让写工具报 read-only）
  │      ├─ Guard 2: !call_allowed(&context, "change_directory")（如子 Agent）→ Proceed（让 sandbox_gate 硬拦截）
  │      ├─ Guard 3: 解析目标路径集合（write: path；edit: 全部 Add/Update/Delete/Move 路径）
  │      ├─ Guard 4: 逐路径调用 check_write_workspace_boundary(context.cwd(), &resolved)
  │      │           ├─ 全部 InsideActiveWorkspace / ExemptTempDir → Proceed（零额外开销！）
  │      │           ├─ 跨越 >= 2 个不同工作区（或混合）→ Reject(SandboxDenied，附带冲突路径摘要)
  │      │           └─ 全部落在唯一目标工作区 root（+ 可选 temp dir）:
  │      │                ├─ 先调用 host.begin_tool(auto-cd:<parent_call_id>) → 立即在时间线生成内联 ■ Change directory 卡片
  │      │                ├─ 调用 host.change_directory(..., AutoBeforeWrite { tool_name })
  │      │                │    ├─ 同仓库 worktree / 启动子树 / writable_roots / 已批 / FullAccess → AutoAllowed
  │      │                │    └─ 外部目录 → 弹出 Directory switch approval 面板（显示 From / To / Reason）
  │      │                ├─ 落库 agent_cwd_switch（source = Tool，写入 render_auto_cwd_switch_update）→ 不重复画 ◆ Working directory 卡
  │      │                ├─ 更新 pane.lx.cwd_switch + @ 根 + project_root + OSC 777;lx-cwd → Panel 右上角路径实时更新
  │      │                ├─ 重建新 SandboxPlan 返回 Moved { from, to, sandbox_plan }，结算 finish_tool(cd_ticket)
  │      │                ├─ ★ 相对路径重定位：调用 relocate_write_or_edit_arguments；若失败则直接 Reject，绝不带旧相对路径写入
  │      │                └─ agent_loop 热更新 context.set_cwd(to) + executor.update_sandbox_plan(sandbox_plan)
  ├─ 5. 立即执行 executor.execute_tracked_sandboxed(context.cwd(), &call, &ticket, ...)
  │      └─ 直接把模型刚生成的全部内容写入目标文件，零重输！落盘后同步刷新/移除 ReadRegistry。
  ├─ 6. 若发生了自动切换，在发给模型的 model_output 尾部附一行简洁英文说明：
  │      `[Working directory automatically switched from "<from>" to "<to>" before <tool>.]`
  └─ 7. PostToolUse Hook → commit_result → 本轮后续工具自动工作在新目录（context/mod.rs replay_pair 跳过 auto-cd: 记录）。
```

#### 关键细节 1：相对路径重定位（防路径双拼 Bug）

假设当前 `old_cwd = /repo/lx-tui`，模型调用：
- `write({ "path": ".worktrees/fix/src/app.rs", "content": "..." })`，或
- `edit({ "patch": "*** Begin Patch\n*** Update File: .worktrees/fix/src/app.rs\n...", "read_versions": { ".worktrees/fix/src/app.rs": "v1" } })`

当 `context.cwd()` 热切换为 `new_cwd = /repo/lx-tui/.worktrees/fix` 后：
- 若不改写参数里的相对路径，`write` 会把 `".worktrees/fix/src/app.rs"` 拼接到 `new_cwd` 下，变成错误的 `/repo/lx-tui/.worktrees/fix/.worktrees/fix/src/app.rs`！
- **重定位规则（纯函数，置于 `src/chat/tools/cwd.rs` 并配完整单测）**：
  - 对每个原始路径 `raw`：若为相对路径，先以 `old_cwd.join(raw)` 归一化为绝对路径 `abs`；若 `abs` 在 `new_cwd` 之下则优先转为相对 `new_cwd` 的洁净路径（如 `src/app.rs`），否则使用绝对路径 `abs`；
  - 对 `write`：更新 JSON 对象中的 `"path"` 字段；
  - 对 `edit`：同步改写 `patch` 中所有 `*** Add File: ` / `*** Update File: ` / `*** Delete File: ` / `*** Move to: ` 头部路径行，以及 `read_versions` map 中对应的 key（保证 `declared_versions` 查找 100% 命中 `ReadRegistry`！）。

#### 关键细节 2：内联 `■ Change directory` 工具卡与零 DB 迁移方案

- `AgentHostRequest::ChangeDirectory`（`src/chat/agent_loop/mod.rs`）携带 `ChangeDirectoryTrigger`：
  ```rust
  /// 目录切换触发方式：显式 `change_directory` 工具调用 vs 写工具前自动衔接切换。
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub enum ChangeDirectoryTrigger {
      /// 模型显式调用 `change_directory`。
      ExplicitTool,
      /// 运行时在 `write`/`edit` 落盘前自动触发（生成合成 `auto-cd:<parent_call_id>` 工具卡并注入上下文更新）。
      AutoBeforeWrite { tool_name: String },
  }
  ```
- **内联工具卡与持久化（`src/event/chat/cwd_switch.rs`、`src/app/state/lx/chat/steps.rs`、`src/chat/context/mod.rs`）**：
  - `AutoBeforeWrite` 在调用 `host.change_directory` 前先通过 `host.begin_tool` 创建 `call_id = auto-cd:<parent_call_id>` 的合成 `change_directory` 工具记录（由 `display_step_indices` 稳定排在父 `write`/`edit` 工具之前，并在等待外部目录审批时立即可见）；
  - `commit_tool_move` 对 `AutoBeforeWrite` 仍写入 `source: CwdSwitchSource::Tool`（避免在 `timeline.rs` 额外画重复的 `◆ Working directory` 卡）同时填充英文 `injected_prompt`（`render_auto_cwd_switch_update`），完整兼容 `/resume`、`/fork`、`/rewind`；
  - `src/chat/context/mod.rs::replay_pair` 过滤掉 `auto-cd:` 前缀的合成工具记录，防止重复构造模型 `ToolCall`/`ToolResult` 对（模型上下文由 `agent_cwd_switch` + `model_output` 尾注提供）。
  - 在无头模式 `src/chat/agent/exec/cwd_switch.rs` 中：同样按 `classify_cwd_target` 处理（免批目录直接自动切并继续写，需交互审批的外部目录返回 `Rejected` 阻断写入）。

#### 关键细节 3：`ReadRegistry` 写后刷新、可选 `read_version` 与 `edit` 定位引擎增强

1. **`ReadRegistry` 刷新与可选 `read_version`（`src/chat/tools/read_version.rs`、`write.rs`、`edit.rs`）**：
   - `write` 与 `edit`（`Add`/`Update`/`Update+Move`/`Delete`）落盘提交后在路径锁内立即调用 `read_version::refresh_from_disk` / `remove`，使本轮后续连续编辑无需强制重读；
   - `write.read_version` 与 `edit.read_versions` 变为**可选参数**（保留在 schema 中，显式传入时仍执行严格声明校验；省略时只要 `ReadRegistry` 已登记且磁盘未发生外部漂移即放行，未读过的已有文件仍拒绝并返回 `StaleRead`）。
2. **`edit` 乱序独立 hunk 回退与四级安全匹配（`src/chat/tools/edit/locate.rs`）**：
   - `apply_blocks` 优先按补丁顺序单调向前定位；仅当多块补丁在正序路径命中 `PatchContextMismatch` 时，回退到基于原文件的全局唯一不重叠定位（区间严格不相交，多尾插按声明顺序逆序应用，重叠或歧义即拒绝并保持文件字节不变）；
   - 四级递进匹配（`Exact` → `Rstrip` → `TrimBoth` → `NormalizedUnicode`），每级都要求在搜索范围内恰好唯一命中；失配时返回失败块序号、特征预览行与前置命中行号提示。

#### 关键细节 3：模型侧提示词与 Schema 前置强化

1. **`src/chat/tools/schema.rs`**：
   - `edit` 描述末尾追加：`"Target files must belong to the active session working directory/checkout (separate git worktrees such as .worktrees/<name> are distinct workspaces); call change_directory first when modifying files in another workspace."`
   - `write` 描述末尾追加同款英文约束。
2. **`src/chat/prompt.rs`**：
   - `PROMPT_VERSION` 从 `"lx-22"` 递增为 `"lx-23"`；
   - `# Tools` 段目录规则补充：`"Nested git worktrees or repositories (e.g. .worktrees/<name>) count as separate workspaces — switch into them with change_directory before writing or editing."`
   - 保持 `LX_SYSTEM_PROMPT.len() < 13_312` 与 `system_prompt().len() < 16_384` 单测约束。

---

## 4. 模块三：路径移至 Panel 容器右上角（全 Agent 统一 + 中间省略）

### 4.1 端到端数据流（嵌套 `lx`、其他 CLI Agent 与外部独立终端）

```text
场景 1：lx-tui 工作区内的嵌套 lx 窗格（LX_TUI_PANE 已设置）
──────────────────────────────────────────────────────────────────────
子进程 lx（standalone.rs）
  ├─ 1. 启动时检测 is_nested_lx_pane() → 写入 state.nested_in_tui = true
  ├─ 2. ui/main_content/lx.rs 只读 state 标志：nested_in_tui == true 时，
  │     input::draw_top_rule_labels 传入 cwd = None → 输入框左上角不再绘制路径！
  └─ 3. event/standalone.rs 每轮事件循环调 sync_cwd_osc(&mut last_cwd, &state)：
        ├─ 取当前生效路径：pane.lx.cwd_switch.active_cwd.or(workspace_cwd)（仅 uses_local_chat()）
        ├─ 变化时向 stdout 发射：OSC 777;lx-cwd;<utf8_abs_path>\x07
        └─ 切入 AiWeb/Automation 或退出时发射：OSC 777;lx-cwd;none\x07
             │
             ▼ PTY 字节流
外层 lx-tui（src/terminal/mod.rs → src/ui/main_content/panes.rs）
  ├─ 4. ClearWatcher::osc_dispatch 拦截 [b"777", b"lx-cwd", payload]
  │     → 校验非空、无控制字符、≤ 4096 字节，存入 Terminal.lx_cwd: Option<PathBuf>
  │     （退出备用屏/进程退出时清空，避免陈旧路径残留）
  └─ 5. ui/main_content/panes.rs 渲染该窗格顶边框：
        ├─ 仅当 pane.kind == PaneKind::Terminal && pane.agent.is_some()
        ├─ 路径优先级：
        │    ├─ AgentKind::Lx → pane.terminal.lx_cwd().or(pane.cwd.as_deref()).or(ws_cwd)
        │    └─ 其他 Agent（claude/codex/opencode/agy）→ pane.cwd.as_deref().or(ws_cwd)
        ├─ 切离判定（纯内存零 IO）：!paths_equal(display_cwd, ws_cwd)
        ├─ 格式化：abbreviate_home(display_cwd) → text::compact_path_middle(&abbreviated, path_budget)
        └─ 样式：已切离用 style::lx_cwd_switched()，未切离用 style::border_label_value()

场景 2：lx-tui 工作区内的其他 CLI Agent 窗格（claude / codex / opencode / agy）
──────────────────────────────────────────────────────────────────────
  ├─ event/session.rs::poll_process_cwds 轮询窗格进程 cwd（优先前台 agent PID，回退 shell PID）
  │  → update::update_pane_cwd 更新 pane.cwd
  └─ ui/main_content/panes.rs 原 agent:claude 位置统一替换为上述路径渲染逻辑

场景 3：lx-tui 工作区内的普通纯 shell 窗格（pane.agent.is_none()）
──────────────────────────────────────────────────────────────────────
  └─ 左上角标题本身已回退为目录名，右上角保持留空（与旧版一致）

场景 4：外部终端（Ghostty / iTerm2 等）直接裸跑 lx（LX_TUI_PANE 未设置）
──────────────────────────────────────────────────────────────────────
  ├─ state.nested_in_tui = false（没有外层 panel 容器）
  └─ lx 输入框左上角自动回退保留路径展示，不丢失当前目录感知
```

### 4.2 关键细节与代码设计（模块三）

#### 4.2.1 `OSC 777;lx-cwd` 协议收发（`src/event/standalone.rs` & `src/terminal/mod.rs`）

**发送端（`src/event/standalone.rs`）**：

```rust
/// 计算需要发送的 `OSC 777;lx-cwd` 序列（纯函数便于单测）。
fn next_cwd_osc_sequence(
    last: &mut Option<Option<String>>,
    current: Option<&Path>,
) -> Option<String> {
    let normalized = current
        .map(|p| p.to_string_lossy().trim().to_string())
        .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control));
    if let Some(prev) = last.as_ref()
        && *prev == normalized
    {
        return None;
    }
    let seq = match normalized.as_deref() {
        Some(path) => Some(format!("\x1b]777;lx-cwd;{path}\x07")),
        None if last.as_ref().is_some_and(Option::is_some) => {
            Some("\x1b]777;lx-cwd;none\x07".to_string())
        }
        None => None,
    };
    *last = Some(normalized);
    seq
}
```

- 在 `standalone.rs` 主循环中紧邻 `sync_session_osc` 调用 `sync_cwd_osc(&mut last_cwd_osc, &state)`；
- 退出嵌套 `lx` 时紧邻 `reset_right_click_zone()` 调用 `reset_cwd_osc(state.nested_in_tui)` 发送 `\x1b]777;lx-cwd;none\x07`，防止切回纯 shell 后残留旧 `lx_cwd`。

**接收端（`src/terminal/mod.rs`）**：

```rust
// ClearWatcher::osc_dispatch 新增分支（兼容路径中包含 `;` 的 VTE 多段切分）：
params if params.len() >= 3 && params[0] == b"777" && params[1] == b"lx-cwd" => {
    if params.len() == 3 && params[2] == b"none" {
        self.lx_cwd_update = Some(None);
    } else {
        let joined = params[2..].join(&b';');
        if let Some(path) = parse_lx_cwd(&joined) {
            self.lx_cwd_update = Some(Some(path));
        }
    }
}

/// 解析 `OSC 777;lx-cwd;<path>` 载荷：仅接受非空、无控制字符、≤ 4096 字节的 UTF-8 绝对路径。
fn parse_lx_cwd(payload: &[u8]) -> Option<PathBuf> {
    if payload.is_empty() || payload.len() > 4096 {
        return None;
    }
    let text = std::str::from_utf8(payload).ok()?.trim();
    if text.is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    let path = PathBuf::from(text);
    path.is_absolute().then_some(path)
}
```

- `Terminal` 新增字段 `lx_cwd: Option<PathBuf>` 及只读方法 `pub fn lx_cwd(&self) -> Option<&Path>`、`pub fn clear_lx_cwd(&mut self)`；
- 当退出备用屏（`!self.term.mode().contains(TermMode::ALT_SCREEN)`）或 `mark_pane_exited` / 窗格切换为非 `Lx` Agent 时自动清理 `lx_cwd`。

#### 4.2.2 窗格前景 Agent 进程 cwd 优先轮询（`src/event/session.rs`）

在 `poll_process_cwds` 中，对于正在运行外部 CLI Agent 的窗格，优先读取 `pane.terminal_agent_pid` 的 cwd（若不可读则平滑回退到 `PtySession::process_id()`）：

```rust
let pid = state
    .pane_anywhere(id)
    .and_then(|pane| pane.terminal_agent_pid)
    .or_else(|| sessions.get(&id).and_then(PtySession::process_id));
let Some(cwd) = pid
    .and_then(crate::platform::process_cwd)
    .or_else(|| {
        sessions
            .get(&id)
            .and_then(PtySession::process_id)
            .and_then(crate::platform::process_cwd)
    })
else {
    continue;
};
```

> 这样即使外部 Agent（如 `claude`/`codex`/`opencode`）自身进程或子 shell 切到了别的工作目录，右上角路径也能准确跟随！

#### 4.2.3 Panel 顶边框右上角路径布局与层级折叠算法（`src/ui/main_content/panes.rs` & `src/ui/text/workspace.rs`）

严格遵循 D5 与 `docs/standards/tui-design-requirements.md`（紧凑格式 `EDGE_DASHES = 0`、`TEXT_PAD = 0`，`┌Title───~/…/lx-tui┐`，渲染层纯只读零 IO）：

```rust
/// 窗格左上角边框标题的最大显示列数。
const MAX_PANE_TITLE_WIDTH: usize = 36;
/// 窗格右上角路径的最大显示列数（防止超长路径吞掉顶边框留白横线）。
const MAX_PATH_WIDTH: usize = 36;
/// 右侧路径显示前为左侧标题预留的最小显示列数。
const MIN_TITLE_WIDTH_WITH_PATH: usize = 12;
/// 右侧路径在窄窗格下的最小可读列数（如 `~/…/a` 为 5 列，`MIN_PATH_WIDTH = 6` 可再保末尾字符）；低于此值隐藏路径优先保标题。
const MIN_PATH_WIDTH: usize = 6;
/// 左右同时超宽时，右侧路径优先争取的目标宽度（超出时经 `compact_path_middle` 折叠省略）。
const PREFERRED_PATH_WIDTH: usize = 28;

/// 计算窗格顶边框的 `(title_budget, right_path_budget)`：
/// - 空间充足：左右均在各自上限内显示（标题上限 36，路径上限 36，保留中间呼吸线 `─`）；
/// - 左右同时超宽：标题保底 12 列，路径优先争取最多 28 列，余量归标题，路径超预算走 `compact_path_middle`；
/// - 极端窄宽（`available < 12 + 1 + 6`）：隐藏右侧路径，全部预算归标题。
fn top_border_budgets(available: usize, raw_title_w: usize, raw_path_w: usize) -> (usize, usize) {
    let title_cap = raw_title_w.min(MAX_PANE_TITLE_WIDTH);
    let path_cap = raw_path_w.min(MAX_PATH_WIDTH);
    if path_cap == 0 {
        return (title_cap.min(available), 0);
    }
    if title_cap + 1 + path_cap <= available {
        return (title_cap, path_cap);
    }
    let min_title = title_cap.min(MIN_TITLE_WIDTH_WITH_PATH);
    if available < min_title + 1 + MIN_PATH_WIDTH {
        return (title_cap.min(available), 0);
    }
    let desired_path = path_cap.min(PREFERRED_PATH_WIDTH);
    let max_title_with_desired = available.saturating_sub(1 + desired_path);
    let title_budget = title_cap.min(max_title_with_desired.max(min_title));
    let path_budget = available.saturating_sub(title_budget + 1).min(path_cap);
    if path_budget < MIN_PATH_WIDTH {
        (title_cap.min(available), 0)
    } else {
        (title_budget, path_budget)
    }
}
```

渲染右侧路径与菜单同步：

```rust
fn pane_agent_path<'a>(pane: &'a Pane, workspace_cwd: Option<&'a Path>) -> Option<&'a Path> {
    let agent = pane.agent.as_ref()?;
    if agent.kind == crate::detect::AgentKind::Lx {
        pane.terminal
            .lx_cwd()
            .or(pane.cwd.as_deref())
            .or(workspace_cwd)
    } else {
        pane.cwd.as_deref().or(workspace_cwd)
    }
}

fn is_path_switched(display_cwd: &Path, workspace_cwd: Option<&Path>) -> bool {
    let Some(ws) = workspace_cwd else {
        return false;
    };
    !crate::platform::sandbox::roots::paths_equal(display_cwd, ws)
}
```

- 文本格式化：`let abbreviated = crate::chat::tools::cwd::abbreviate_home(display_cwd);`
- 截断：`let clipped_path = text::compact_path_middle(&abbreviated, path_budget);`（先保留根前缀 `~/`/`/`/盘符 与尽量多末尾完整段并将中间父目录折叠为 `…/`，仅当末段目录名仍超预算时才走 `ellipsize_middle`）；
- 样式：`let path_style = if is_switched { style::lx_cwd_switched() } else { style::border_label_value() };`
- 绘制：`render_border_right_label(frame, *rect, displayed_title_total, &[(clipped_path.as_str(), path_style)]);`
- 菜单同步：`src/app/update/menu/mod.rs::pane_effective_cwd` 与 `src/app/update/workspace.rs` 对 `AgentKind::Lx` 窗格同样优先读取 `pane.terminal.lx_cwd()`，保证 `Copy path` 与 `Sync workspace` 与顶边框显示一致。

#### 4.2.4 `lx` 输入框左上角路径条件移除（`src/ui/main_content/lx.rs` & `src/ui/standalone.rs`）

- 在 `AppState`（`src/app/state.rs`）新增只读启动标志 `pub nested_in_tui: bool`（默认 `false`，在 `src/event/standalone.rs` 启动时由 `is_nested_lx_pane()` 一次性写入，避免在 `ui/` 中调用 `std::env::var_os`）；
- `ui/main_content/lx.rs` 的渲染上下文（或 `render_with_paste_items` / `build_with_paste_items` / `build_chat`）增加 `show_input_cwd: bool`（由 `ui/standalone.rs` 传入 `!state.nested_in_tui`）：
  - 当 `show_input_cwd == false`（即运行在 `lx-tui` 工作区窗格内）：传给 `input::draw_top_rule_labels` 的 `cwd = None`，输入框左上角彻底移除路径；
  - 当 `show_input_cwd == true`（纯外部独立终端）：照常在输入框左上角绘制 `abbreviate_home` + `ellipsize_middle` 路径作为回退。

---

## 5. 模块归属、文件行数预算与规范核查

严格遵守 `docs/standards/code-writing-standards.md`（生产文件 ≤ 1000 行，测试文件随子模块拆分 ≤ 1500 行，生产代码零 `unwrap()`/`expect()`，用户可见文案全英文）：

| 区域 | 文件 | 变更类型 | 当前行数 | 预计行数 | 说明 |
| --- | --- | --- | --- | --- | --- |
| Hook 后端 | `src/chat/hooks/matcher.rs` | 修改 | 精确识别 `-`、`Mixed` 混合匹配、共用 `is_exact_tool_pattern` |
| Hook 校验 | `src/config/hooks/discovery.rs` | 修改 | `is_simple_matcher_pattern` 复用 `is_exact_tool_pattern` |
| Hook API | `src/settings/service/hooks.rs` | 修改 | `GET /api/hooks` 增加 `availableTools`（内置 20 工具 + 已信任项目/用户 MCP） |
| Hook 路由 | `src/settings/service/page.rs` | 修改 | 注册 `/settings_hooks_tools.js` 静态资源路由 |
| Hook 前端 | `assets/web.html` | 修改 | Hooks 编辑器增加可视化工具选择器 DOM + `<script>` |
| Hook 前端 | `assets/settings_hooks_tools.js` | **新增** | 工具多选芯片、过滤（含只读禁用）、三态模式与 `matcher` 双向同步 |
| Hook 前端 | `assets/settings_hooks.js` | 修改 | 接入 `settings_hooks_tools.js`、`*` 归一化、拆组及 `entries` 下标重映射 |
| Hook 前端 | `assets/settings.css` / `theme.css` | 修改 | 工具选择器样式与 Glass 主题圆角/毛玻璃覆盖 |
| Hook 前端 | `assets/i18n_dict.js` | 修改 | 补充新增英文文案的中文翻译 |
| Hook TUI | `src/ui/main_content/lx/slash_hooks.rs` | 修改 | 复用 `is_exact_tool_pattern`、按显示列宽展示 `tools: ...` 标签 |
| 写前切换 | `src/chat/tools/cwd.rs` | 修改 | `find_git_checkout_root`、`check_write_workspace_boundary`、写/改参数相对路径重定位与 `AUTO_CD_CALL_ID_PREFIX` |
| 写前切换 | `src/chat/tools/sandbox_gate.rs` | 修改 | 对 `logical` 执行 `check_write_workspace_boundary`、策略同时护航 `logical`/`resolved` |
| 写前/读写 | `src/chat/tools/read_version.rs` / `write.rs` / `edit.rs` | 修改 | `write`/`edit` 落盘刷新/移除 `ReadRegistry`、`read_version(s)` 可选化 |
| 补丁引擎 | `src/chat/tools/edit/locate.rs` | **新增** | `edit` 正序优先 + 乱序独立 hunk 回退 + 四级安全匹配 + 精准失配提示 |
| 写前切换 | `src/chat/tools/schema.rs` / `src/chat/prompt.rs` | 修改 | `PROMPT_VERSION: lx-22 -> lx-23`，补充 worktree 边界、`read_version` 可选与顶到底 hunk 提示 |
| 写前切换 | `src/chat/agent_loop/cwd_switch.rs` / `mod.rs` / `tool_batch.rs` | 修改 | 接入 `ChangeDirectoryTrigger`、`auto-cd:` 内联卡、`maybe_auto_switch_for_write` 与重定位失败拦截 |
| 写前切换 | `src/chat/context/mod.rs` | 修改 | `replay_pair` 跳过合成 `auto-cd:` 工具记录 |
| 写前切换 | `src/chat/agent/cwd_switch.rs` / `exec/cwd_switch.rs` | 修改 | `render_auto_cwd_switch_update` 与无头模式适配 `ChangeDirectoryTrigger` |
| 写前切换 | `src/event/chat/cwd_switch.rs` / `host.rs` / `tool_calls.rs` | 修改 | `AutoBeforeWrite` 落库 `Tool` + 注入提示词、同步推送内联 `■ Change directory` 步骤 |
| 写前切换 | `src/app/state/lx/chat/steps.rs` / `stream.rs` / `update/chat/mod.rs` | 修改 | 内联 `auto-cd:` 实时入列与 `display_step_indices` 稳定置于父写工具之前 |
| Panel 路径 | `src/terminal/mod.rs` | 修改 | 解析/拼接含 `;`/校验绝对路径/存储/清理 `OSC 777;lx-cwd` |
| Panel 路径 | `src/event/standalone.rs` / `session.rs` | 修改 | 初始化 `nested_in_tui`、`sync_cwd_osc`、`reset_cwd_osc(bool)`、`poll_process_cwds` |
| Panel 路径 | `src/app/state.rs` / `update/pane/runtime.rs` / `menu/mod.rs` / `workspace.rs` | 修改 | 新增 `nested_in_tui`、退场清 `lx_cwd`、`CopyPath`/`SyncWorkspace` 对齐 `lx_cwd()` |
| Panel 路径 | `src/ui/main_content/panes.rs` / `text/workspace.rs` | 修改 | 右上角路径、`MAX_PATH_WIDTH = 36` + `compact_path_middle` 折叠与切离高亮 |
| Panel 路径 | `src/ui/main_content/lx.rs` / `standalone.rs` / `right_panel/web.rs` | 修改 | `show_input_cwd` 条件控制、抽共用 `draw_local_input_top_labels` |
| 文档规范 | `docs/standards/tui-design-requirements.md` / `html-assets.md` | 修改 | 同步窗格右上角路径折叠规范与 Web 资源清单/加载顺序 |
| 测试拆分 | `tests/web_assets/*` | 拆分 | 按场景拆分为 `main.rs`/`hooks.rs`/`i18n.rs`/`openclaw.rs`/`glass.rs`，严守 ≤ 1500 行 |

> 注意：`src/chat/agent_loop/mod.rs` 当前 996 行（≤ 1000），`src/ui/main_content/lx.rs` 925 行（≤ 1000），`src/chat/tools/edit.rs` 拆分 `locate.rs` 后 697 行（≤ 1000），所有新增/拆分子模块均控制在上限以内。

---

## 6. 风险点与边界防护清单

1. **符号链接与 macOS `/var` → `/private/var` 别名**：
   - `find_git_checkout_root`、`is_system_temp_path`、`check_write_workspace_boundary` 全部统一使用 `canonical_parent_or_ancestor` / `canonical_or_self` + `roots::paths_equal` 比较；`sandbox_gate` 仅对 `logical` 执行工作区边界判定（防止指向外部授权目录的文件符号链接互弹死锁），同时对 `logical_entry` 与 `resolved_target` 均做沙箱策略校验。
2. **单次 `edit` 含多文件补丁**：
   - 若所有文件都在同一目标工作区（或混合系统临时目录）→ 允许自动切换一次并整批写入；
   - 若跨越两个不同工作区（或一个在当前工作区、一个在另一工作区）→ 直接拒绝并返回附带冲突路径的明确英文错误，绝不出现“切了一半目录写了一半文件”。
3. **`read_versions` 读后版本保护与相对路径重定位**：
   - `write`/`edit` 提交后立即刷新/移除 `ReadRegistry`；显式携带 `read_version`/`read_versions` 时仍严格校验；发生 `AutoBeforeWrite` 后若相对路径重定位失败则直接拒绝，绝不沿用旧相对路径在新目录下误写。
4. **`PreToolUse` Hook 与自动切换的执行顺序**：
   - `PreToolUse` 先于自动切换执行：若 Hook 拦截了该次写入，**绝不切换工作目录**；若 Hook 通过 `updatedInput` 改写了目标路径，自动切换按**改写后的路径**判定工作区；精确工具与 MCP 通配混选走 `HookMatcher::Mixed` 避免误命中其他工具。
5. **UI 渲染层纯只读约束**：
   - `panes.rs` 判断 `is_path_switched` 时只调用纯路径规范化比较（`roots::paths_equal`），绝不调用 `std::fs::canonicalize`；
   - `lx.rs` 判断是否隐藏输入框左上角路径只读 `show_input_cwd: bool`（源自启动期写入的 `AppState.nested_in_tui`），绝不在渲染层读取环境变量。
6. **既有测试回归点**：
   - `src/ui/main_content/panes.rs` 与 `src/ui/tests.rs` 覆盖路径展示、`compact_path_middle` 36 列封顶、切离高亮与 `OSC 777;lx-cwd`（含 `;` 与相对路径拒收）；
   - `src/ui/main_content/lx/tests/input_cwd.rs` 覆盖 `show_input_cwd = false`（嵌套隐藏）与 `show_input_cwd = true`（独立终端回退 + 切离青色 + 窄宽隐藏）。
