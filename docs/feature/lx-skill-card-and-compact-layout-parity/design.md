# `lx` 已注册 Skill 工具卡片（方案 B）与小宽度单列增强布局（样式 2）：详细设计文档

> 状态：**已实施完成（分支 `feat/lx-skill-card-and-compact-layout-parity`）**
> 日期：2026-12-23
> 目标模块：`src/skills/`、`src/chat/tools/`、`src/app/state/`、`src/app/update/`、`src/event/`、`src/input/`、`src/ui/`
> 相关规范：`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`
> 参考实现：OpenAI Codex CLI（PR #16813 / Issue #34054）、Anthropic Claude Code（`SkillTool/UI.tsx` / Issue #94564 / #73280）、OpenCode（`packages/opencode/src/tool/skill.ts` / `packages/tui/src/routes/session/index.tsx` v2.5.1）
> 数据库变更：**无**（不修改 SQLite schema，不递增 `SCHEMA_VERSION`；Skill 元数据以向后兼容的可选字段写入 `read` 结算的 `result_json`）

---

## 1. 背景与改动范围

本次任务涵盖两项彼此解耦、共享质量门禁的 TUI 体验升级：

1. **模块一：`src/ui/main_content/lx/` 已注册 Skill 加载卡片重构（方案 B：标准两行工具树身份卡）**
   - **现状痛点**：当前模型通过普通 `read` 工具读取已注册 `SKILL.md`（见 `src/skills/render.rs:12-28`），消息列表中直接渲染为普通 `■ Read` 卡片或混入 `■ Read · N calls` 组，暴露冗长绝对路径（如 `/Users/.../.lx-t-dev/skills/.system/lx-grill/SKILL.md:1-31 (31 lines)`），大折叠 `ToolSummary` 中也混计为 `N reads`，用户难以直观感知 Agent 加载了哪个 Skill。
   - **目标方案**：保持 `read` 工具执行与模型输出协议不变，对命中已注册 `SKILL.md` 的读取调用识别并派生为独立 `ToolDetailView::Skill(SkillDetailView)`，以 lx 原生标准两行工具树身份卡（`■ Skill` + `└─ <name> (<source> · N lines)`）渲染，支持同组连续合并（`■ Skill · N calls`）、独立计入大折叠（`» 1 skill, 2 reads`）与点击展开查看简介、完整路径及压暗 Markdown 正文预览。

2. **模块二：小宽度应用布局同步宽布局近期演进（样式 2：单列增强版，`width <= 160`）**
   - **现状痛点**：`compact-layout` 最初仅按 `Prompt`/`Todo` 两页设计，而近期宽布局陆续合入了 `Docs`、`Web`、`Files` 等 5 Tab 右栏体系与多项交互增强，导致小宽度模式出现多处明显脱节与 Bug：
     1. `compact_header.rs:35-38` 高亮判断漏掉 `state.files_focused()`，`Files` 聚焦时顶栏右按钮不高亮；
     2. `event/mouse/wheel.rs:610-635` 紧凑兜底分支漏掉 `RightTab::Files`；
     3. 右栏 5 个 Tab（`Prompt | Docs | Todo | Web | Files`，完整显示需 ~41 列）在窄宽下尾部直接静默丢弃（首当其冲 `Files` 无法点击）；
     4. 顶栏固定文案 `[ws]` / `[panel]` 既不体现当前右栏页名、也不提示后台活跃 Agent，且隐藏了 `[EXIT]`；
     5. Prompt/Todo 底边 `[pin]`/`[unpin]` 与全局悬停 Tooltip 在紧凑态被硬屏蔽；
     6. `Action::ToggleSidebar` / `Action::TogglePrompt` 在紧凑态被直接忽略，缺少快捷切回左/右栏能力。
   - **目标方案**：维持 `<= 160` 列单列全屏架构不变，全面现代化顶栏与右栏交互，补齐上述 6 项宽布局对齐与 Bug 修复（右栏 5-Tab 水平滚动同时惠及宽屏窄右栏）。

---

## 2. 已确认的产品与工程边界（`lx-grill` 收口结论）

| # | 决策域 | 已确认方案与不变量 |
| --- | --- | --- |
| D1 | Skill 卡片形态 | **方案 B（标准两行工具树身份卡）**：标题行 `■ Skill`（运行中 `□ Skill` 暖橙呼吸，完成 `■ Skill` 玉绿，遵循 `STEP_MARK_*` 硬规则），折叠态单行节点 `  └─ <name> (<source> · <lines>)`；不新增独立工具名，不改变模型侧 `read` 工具 schema 与 `format_for_model` 输出。 |
| D2 | Skill 识别范围与持久化 | **仅匹配已注册 `SKILL.md` + `result_json` 落库轻量元数据 + 旧历史注册表回退**：与 Codex / Claude Code / OpenCode 一致，仅 `SKILL.md` 入口转 `■ Skill`，目录内附属文件（`scripts/`、`references/` 等）维持普通 `■ Read`。路径匹配采用 `canonicalize` + 原始路径双匹配（规避 Codex #34054 symlink 失配）。结算时写入可选 `skill` 字段到 `result_json`（零 DB schema 变更）；加载旧历史无该字段时按内存 `cached_entries()` 回退匹配；**渲染层严格零文件 IO**。 |
| D3 | Skill 合并与大折叠 | **相邻可合并 + 纳入 `ToolSummary` 单独计数**：`group_key == "skill"`（不混入普通 `"read"` 组），连续加载多个已注册 skill 合并为 `■ Skill · N calls`；纳入 `ToolSummary` 大折叠并独立计数为 `1 skill` / `N skills`（如 `» 1 skill, 2 reads`），运行中无落定项时显示 `Loading skill…`。 |
| D4 | Skill 展开态内容 | **点击独立展开（同 `■ MCP`）**：点击卡片切换 `folds.body`，展开后以标准 5 列树（组内 8 列二级子树）依次呈现：`├─` 名称与元信息、`├─` `description`（若有）、`├─` 路径与行范围（相对/缩短路径 + `:start-end`）、`└─` `SKILL.md` 压暗 Markdown 正文预览（`muted_markdown_lines`，`DETAIL_MAX_ROWS = 24` 上限 + `… N more lines`）。 |
| D5 | 小宽度布局样式 | **样式 2（单列增强版）**：保留 `width <= config.narrow_width (160)` 单列全屏布局，不新增中宽双栏或底部 Dock 栏，顶栏保持固定 1 行不压缩主区纵向高度。 |
| D6 | 紧凑顶栏构成与窄宽退化 | 布局为 `[ws]`（有运行中/阻塞 Agent 时为 `[ws*]`）`│` 中间工作区 Tab 条 + `[+]` `│` 动态右栏页名按钮（`[Prompt]`/`[Docs]`/`[Todo]`/`[Web]`/`[Files]`）`[EXIT]`。宽度分级退化：`width >= 54` 显示 `[EXIT]`；`28 <= width < 54` 退化为 `[x]`；`width < 28` 隐藏退出按钮，优先保 `[ws]` 与右栏按钮永不重叠。 |
| D7 | 右栏 5-Tab 窄宽水平滚动 | 当右栏顶边框不足以放下全部 5 个 Tab 时，启用 `[<]` / `[>]` 水平滚动窗口（`AppState.right_tab_scroll: usize`），切 Tab 或缩放时自动 `reveal` 激活 Tab 保证可见；宽屏窄右栏与紧凑全屏右栏共用同一几何与命中逻辑。 |
| D8 | 紧凑态全量宽布局对齐 | 1) 修复 `compact_header` 漏判 `files_focused()`；2) 修复 `wheel.rs` 紧凑兜底分支漏掉 `RightTab::Files`；3) 恢复 Prompt/Todo 底边 `[pin]`/`[unpin]`（紧凑态无右侧折叠按钮，`[pin]` 直接贴底边右端）；4) 恢复悬停 Tooltip（屏蔽 `swap_button`，新增顶栏与 Tab 滚动按钮提示）；5) `Action::ToggleSidebar` / `Action::TogglePrompt` 在紧凑态切全屏左/右栏并返回 Chat（不修改 `sidebar_collapsed`/`prompt_collapsed`），并在非 PTY 焦点下绑定 `Alt+1` / `Alt+2`。 |
| D9 | 小宽度 `lx` 输入框与路径位置不变量 | 小宽度下 `lx` 输入框既有元素位置与宽屏严格一致：输入框顶 `─` 分割线右上角保留工作模式 + 沙箱权限、左端保持纯净横线；底 `─` 分割线下方状态行左下角保留模型名 · 思考等级 · 上下文占用、右下角保留会话费用；工作目录路径位于主容器顶边框右上角（`┌lx · main───~/projects/...┐`），不移入输入框左上角。 |

---

## 3. 外部标杆调研对比

| 维度 | OpenAI Codex CLI | Anthropic Claude Code | OpenCode | 本次 `lx-tui` 采纳设计 |
| --- | --- | --- | --- | --- |
| 消息列表展示 | `codex-rs/tui/src/exec_cell/render.rs` + PR #16813：归在 `• Explored -> └ Read SKILL.md (<name> skill)`，不单独展开正文 | `src/tools/SkillTool/UI.tsx`：独立 `Skill(<name>)` + `⎿ Successfully loaded skill`，带元信息 | `packages/tui/src/routes/session/index.tsx` (v2.5.1)：专有 `Skill "{name}"` 行内分支 | 结合 lx 既有 `■ MCP` 身份卡规范，采用方案 B 两行工具树 `■ Skill` + `└─ <name> (<source> · N lines)`，支持展开看压暗正文 |
| 识别范围 | 仅精确匹配 `SKILL.md`，目录内附属脚本/文档走普通 `Read` | `Skill` 工具只加载 `SKILL.md`，附属文件由模型另行 `Read`/`Bash` | `skill` 工具只加载 `SKILL.md` 并采样返回子文件路径，附属文件另行 `read` | 与三家一致：**仅匹配已注册 `SKILL.md`**，附属文件维持普通 `■ Read` |
| 路径匹配与历史持久化 | `skills.rs` 仅渲染期对 `skills_all` 做字符串全等匹配，已暴露 symlink/加载时序失配 bug（Issue #34054） | 工具调用记录持久化 `input.skill` 与 `commandName`（Issue #94564） | `packages/opencode/src/tool/skill.ts` 在结果 `metadata` 持久化 `name`/`dir` | `read` 结算时用 `canonicalize` + 原始路径匹配并写入 `result_json.skill` 持久化；旧记录加载时回退查 `cached_entries()`，渲染期零 IO |

---

## 4. 模块一详细设计：`lx` 已注册 Skill 工具卡片（方案 B）

### 4.1 视觉规范与状态矩阵

所有文案严格使用英文，字形仅从 `ui::text::agent::STEP_MARK_*` 获取，颜色严格复用 H1-Soft 语义 token（`src/ui/style/lx.rs`）：

```text
1. 折叠态（默认，完成态，2 行）：
■ Skill
  └─ lx-grill (system · 31 lines)

2. 运行态 / 参数流式态（呼吸空心/实心 □/■，暖橙色 #de8f54）：
□ Skill
  └─ lx-grill (loading…)

3. 切片续读态（带 offset/limit，显示行范围与截断提示）：
■ Skill
  └─ codebase-memory (user · 1-63, 63 lines)

4. 失败 / 中断态（红/橙状态词由 header_with_verb 自动附带）：
■ Skill · failed
  └─ lx-grill — permission denied

5. 取消态：
■ Skill · cancelled
  └─ lx-grill (cancelled)

6. 展开态（点击卡片切换 folds.body，正文区灰底 #303030，树连接符不铺底色）：
■ Skill
  ├─ lx-grill (system · 31 lines)
  ├─ Interview the user relentlessly about a plan, architecture, or feature design...
  ├─ ~/.lx-t-dev/skills/.system/lx-grill/SKILL.md:1-31
  └─ # lx Grill
     Act as a rigorous, constructive technical design interviewer...
     … 24 more lines

7. 同工具合并组（相邻 >=2 次已注册 Skill 读取，组头 ■ Skill · 2 calls）：
■ Skill · 2 calls
  ├─ lx-grill (system · 31 lines)
  └─ codebase-memory (user · 63 lines)

   展开其中第 1 项（独立切换，不展开第 2 项，组内用 8 列二级子树）：
■ Skill · 2 calls
  ├─ lx-grill (system · 31 lines)
  │  ├─ Interview the user relentlessly about a plan...
  │  ├─ ~/.lx-t-dev/skills/.system/lx-grill/SKILL.md:1-31
  │  └─ # lx Grill
  │     Act as a rigorous, constructive technical design...
  │
  └─ codebase-memory (user · 63 lines)

8. 大折叠 ToolSummary（折叠/展开前缀 » / «）：
» 1 skill, 2 reads
» 2 skills, 3 reads, 1 search
运行态尚无落定项：» Loading skill…
```

样式 token 映射：
- 标题动词 `Skill`：完成 `style::chat_tool_verb()`（`#56b88e`），运行 `style::chat_tool_verb_running()`（`#de8f54` + BOLD），失败/中断/取消沿用 `header_with_verb`；
- Skill 名称 `<name>`：`style::chat_tool_param()`（柔沙金 `#dfc17a`，折叠/展开/hover 恒不变色）；
- 元信息 `(<source> · <lines>)`：`style::agent_step_detail()`（dim）；
- 展开后 `description` 与路径行：`style::muted()`；
- 展开后 `SKILL.md` 正文：`muted_markdown_lines`（`markdown_render::render_wrapped_literal_rules` + `.patch(style::muted())`）并铺展开态灰底 `style::chat_expanded_bg()`（Indexed 236），上限 `DETAIL_MAX_ROWS = 24` 行。

### 4.2 数据流与三路派生总览

```text
read 工具执行（src/chat/tools/read.rs）
  │
  ├─> path::resolve -> target: PathBuf
  ├─> skills::match_registered_skill(&target)  [canonicalize + 原始路径比对 cached_entries()]
  │     ├─> [命中已注册 SKILL.md] 组装 SkillReadMeta { name, description, scope, source }
  │     └─> [未命中 / 非 SKILL.md / 目录 / 图片] None
  │
  ▼
ToolExecutionResult::Read { ..., skill: Option<SkillReadMeta> }
  │
  ├─> format_for_model(...)  [完全不变，不污染模型上下文]
  └─> to_result_json(...)    [可选写入 "skill": { "name", "description", "scope", "source" }]
  │
  ▼
ToolDetailView::Skill(SkillDetailView) 派生（三路统一入口）
  ├─> 路径 A（流式早期）：ToolCallView::accept_arguments -> SkillDetailView::from_arguments(args)
  │     └─> 仅查内存 cached_entries()（纯内存路径归一化，零磁盘 IO）
  ├─> 路径 B（实时结算）：event/chat/tool_calls.rs::detail_of -> ToolDetailView::from_tool
  └─> 路径 C（DB 重载 & Daemon 投影）：update/chat/view.rs & daemon/projection.rs -> derive_tool_detail
        └─> 优先读 result_json["skill"]；旧库缺失时按 path 回退查 cached_entries()
  │
  ▼
渲染与缓存（src/ui/main_content/lx/history/，严格只读零 IO）
  ├─> tool/group.rs: group_key -> "skill"，display_verb -> "Skill"
  ├─> tool_summary.rs: SummaryStats.skill_done -> "1 skill" / "N skills"
  ├─> tool/skill.rs: rows_with_group / draw / draw_body / card_regions / has_expandable
  └─> cache/tool_signature.rs: ToolDetailView::Skill 完整哈希
```

### 4.3 关键数据结构与核心代码设计

#### 4.3.1 Skill 轻量元数据与路径匹配（`src/skills/mod.rs`）

新增轻量可序列化结构 `SkillReadMeta`（不依赖 `ui` / `app`，可供 `chat::tools` 与 `app::state` 共用）和两套匹配函数（区分**执行期可 canonicalize** 与**流式/重载期纯内存零 IO**）：

```rust
// src/skills/mod.rs
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SkillReadMeta {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// "project" | "user"
    pub scope: String,
    /// "lx" | "agents" | "system"
    pub source: String,
}

impl SkillReadMeta {
    pub fn from_entry(entry: &SkillEntry) -> Self {
        Self {
            name: entry.name.clone(),
            description: entry.description.clone(),
            scope: match entry.scope {
                SkillScope::Project => "project".to_string(),
                SkillScope::User => "user".to_string(),
            },
            source: match entry.source {
                SkillSource::Lx => "lx".to_string(),
                SkillSource::Agents => "agents".to_string(),
                SkillSource::System => "system".to_string(),
            },
        }
    }
}

/// 执行期匹配（允许 fs::canonicalize，解决 symlink 与别名路径，规避 Codex #34054）。
/// 仅匹配文件名忽略大小写为 `SKILL.md` 且处于 `cached_entries()` 中的已注册条目
/// （不限制 `enabled`，确保用户手动 `@` 或历史启用的已注册 skill 也能准确识别）。
pub fn match_registered_skill_path(target: &Path) -> Option<SkillReadMeta> {
    let file_name = target.file_name()?;
    if !is_skill_file_name(file_name) {
        return None;
    }
    let canonical = std::fs::canonicalize(target).ok();
    let entries = cached_entries();
    entries
        .iter()
        .find(|entry| {
            entry.path == target
                || canonical.as_deref().is_some_and(|cand| entry.path == cand)
        })
        .map(SkillReadMeta::from_entry)
}

/// 纯内存匹配（零文件 IO；用于流式参数早期预览与旧历史重载回退）。
/// 同时兼容 `~/` 展开路径与尾部斜杠/相对路径归一化。
pub fn match_registered_skill_path_cached(raw_path: &str) -> Option<SkillReadMeta> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = expand_tilde_memory(trimmed);
    let file_name = candidate.file_name()?;
    if !is_skill_file_name(file_name) {
        return None;
    }
    let entries = cached_entries();
    // 1. 精确路径命中
    if let Some(entry) = entries.iter().find(|e| e.path == candidate) {
        return Some(SkillReadMeta::from_entry(entry));
    }
    // 2. 兼容目录级 symlink 别名：要求父目录名相同且后缀 `<parent>/SKILL.md` 唯一命中
    let parent_name = candidate.parent().and_then(Path::file_name)?;
    let mut matched = entries.iter().filter(|e| {
        e.path.parent().and_then(Path::file_name) == Some(parent_name)
            && is_under_known_skill_root(&candidate)
    });
    let first = matched.next()?;
    if matched.next().is_some() {
        return None; // 重名歧义时不猜
    }
    Some(SkillReadMeta::from_entry(first))
}
```

**关键保护点**：
- `cached_entries()` 若在 App 冷启动尚未发起过对话时为空，在 `src/chat/tools/read.rs` 结算路径或 `catalog_prompt` 已填充缓存；对冷启动立即打开历史会话的场景，需在历史加载前确保 `skills::ensure_cache_warmed`（或复用现有 `catalog` 初始化）——若缓存尚未预热，`result_json.skill` 对新记录仍 100% 生效，旧记录也在首次打开工作区刷新 skill 索引后命中。
- **不把任意仓库里碰巧叫 `SKILL.md` 的未注册文件当 Skill**：`match_registered_skill_path` 严格查 `cached_entries()`，未注册的普通 `SKILL.md` 仍渲染为普通 `■ Read`。

#### 4.3.2 `read` 工具结算写入可选 `skill` 元数据（`src/chat/tools/read.rs` & `output.rs`）

1. `src/chat/tools/mod.rs`（`ToolExecutionResult::Read` 变体）新增字段：
   ```rust
   /// 命中已注册 `SKILL.md` 时附带的轻量元数据（不改变模型输出文本，仅用于 UI 卡片与历史回放）。
   skill: Option<crate::skills::SkillReadMeta>,
   ```
2. `src/chat/tools/read.rs`（`read_file`）：
   - 仅 `kind == ReadKind::File` 时调用 `crate::skills::match_registered_skill_path(target)`（目录列表与图片恒为 `None`）；
   - `offset_past_eof` 切片同样可携带 `skill`，保持同文件一致性。
3. `src/chat/tools/output.rs`（`to_result_json`, L801-836）：
   - 在 `serde_json::json!({...})` 中仅当 `skill.is_some()` 时写入 `"skill": skill`（普通文件 `read` 的 `result_json` 字节级零变化！）；
   - `format_for_model` **零改动**，确保模型看到的 `read` 工具输出完全不变。

#### 4.3.3 `SkillDetailView` 与 `ToolDetailView::Skill`（`src/app/state/lx/chat/tool_view/skill.rs`）

结构完全对齐 `McpDetailView`（`src/app/state/lx/chat/tool_view/mcp.rs`）：

```rust
// src/app/state/lx/chat/tool_view/skill.rs
/// 已注册 Skill 加载卡片的类型化展示数据（由 `read` 工具读取已注册 `SKILL.md` 派生）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDetailView {
    /// Skill 注册名（优先 frontmatter `name`）。
    pub name: String,
    /// 一行简介（来自 frontmatter `description`，可为空）。
    pub description: String,
    /// 作用域：`project` / `user`。
    pub scope: String,
    /// 来源：`lx` / `agents` / `system`。
    pub source: String,
    /// 展示路径（原始或经 project_root / home 缩短后的路径）。
    pub path: String,
    /// 读取行范围（完整读取且从第 1 行起时可为 None 或 `1-N`）。
    pub range: Option<String>,
    /// 本次读取行数（结算后有值）。
    pub read_lines: Option<usize>,
    /// 文件总行数（结算后有值）。
    pub total_lines: Option<usize>,
    /// 是否发生截断（需续读）。
    pub truncated: bool,
    /// 剥离 YAML frontmatter 后的正文预览行（上限保留前 64 行供渲染层按 24 行截断，避免内存膨胀）。
    pub preview_lines: Vec<String>,
    /// 超出 `preview_lines` 保留上限的剩余行数。
    pub preview_more: usize,
}
```

**关键派生方法**：
- `SkillDetailView::from_arguments(arguments_json: &str) -> Option<Self>`：
  - 解析 `arguments_json` 的 `path`、`offset`、`limit`；
  - 调 `crate::skills::match_registered_skill_path_cached(&path)`；
  - 命中即构造初始 `SkillDetailView`（`read_lines: None`，`preview_lines: Vec::new()`），让**流式执行期间**立即显示 `□ Skill` + `└─ lx-grill (loading…)`，避免先闪现 `□ Read` 再跳变！
- `SkillDetailView::from_result_json(result_json: &str, arguments_json: &str) -> Option<Self>`：
  - 解析 `result_json`，校验 `tool == "read"` 且 `kind == "file"`；
  - 优先反序列化 `result_json["skill"]` 为 `SkillReadMeta`；
  - 若旧历史没有 `skill` 字段，则取 `result_json["path"]`（或回退 `arguments_json["path"]`）调用 `match_registered_skill_path_cached`；
  - 从 `content` 剥离 YAML frontmatter（若首行为 `---` 且后续存在闭合 `---`）并去掉 `read` 的 `{line}: ` 行号前缀，按行切片保留最多 `PREVIEW_LINE_CAP = 64` 行，统计 `preview_more`。
- `ToolDetailView::preserves_on_empty_settle(&self)`（`src/app/state/lx/chat/tool_view.rs:571`）：
  - 纳入 `ToolDetailView::Skill(_)`！这样若读取已注册 `SKILL.md` 时发生 `Failed` / `Interrupted` / `Cancelled`（`result_json` 为空），已由 `from_arguments` 派生的 `SkillDetailView` 得以保留，卡片优雅渲染为 `■ Skill · failed` + `└─ lx-grill — <error>`，不会退回裸 `■ Read`。

**三路接线点（确保实时、DB 重载、Daemon 同步 100% 一致）**：
1. `src/app/state/lx/chat/steps.rs:170`（`ToolCallView::accept_arguments`）：当 `self.name == "read"` 时尝试 `SkillDetailView::from_arguments(&self.arguments_json)`，命中则置 `self.detail = Some(Box::new(ToolDetailView::Skill(view)))`；
2. `src/event/chat/tool_calls.rs:410`（`detail_of`）：`ToolExecutionResult::Read { skill: Some(_), .. }` 分支走 `ToolDetailView::from_tool(result_json, arguments_json)` 构造 `ToolDetailView::Skill`；
3. `src/app/state/lx/chat/tool_view.rs:621`（`from_tool` / `from_result_json`）：当 `tool == "read"` 时**优先**尝试 `SkillDetailView::from_result_json`，未命中再走既有 `file_detail` / `None`；同时覆盖 `src/app/update/chat/view.rs:162`（DB 重载）与 `src/app/update/chat/daemon/projection.rs:398`（Daemon 投影）。

#### 4.3.4 渲染、合并组、大折叠与缓存指纹

1. **`src/ui/text/agent.rs`**：
   - 新增 `pub const VERB_SKILL: &str = "Skill";`
   - 新增 `pub const SUMMARY_SKILL_SINGULAR: &str = "skill";`、`pub const SUMMARY_SKILL_PLURAL: &str = "skills";`、`pub const SUMMARY_LOADING_SKILL: &str = "Loading skill…";`
2. **`src/ui/main_content/lx/history/tool/skill.rs`**（镜像 `mcp.rs` 结构）：
   - `identity_node(call, view, width) -> Node`：
     - 正常完成：`<name>`（`chat_tool_param()`）+ ` (<source_tag> · <lines_part>)`（`agent_step_detail()`），其中：
       - `source_tag`：优先 `view.source`（`system` / `agents` / `lx`；当 `source == "lx"` 且 `scope == "project"` 显示 `project`，`scope == "user"` 显示 `user`，更符合用户心智）；
       - `lines_part`：完整读显示 `31 lines`（单行 `1 line`），切片续读显示 `1-63, 63 lines`，截断追加 `, truncated`；
     - 运行中 / 流式：`<name>` + ` (loading…)`；
     - 失败 / 中断：`<name>` + ` — <single-line error>`；
     - 取消：`<name>` + ` (cancelled)`。
   - `expanded_child_sections(view, width, in_group) -> Vec<Section>`：
     - Section 1（若 `!view.description.is_empty()`）：单行折叠裁剪或自动换行 `description`（`style::muted()`）；
     - Section 2：缩短路径（home 替 `~`）+ 可选 `:range`（`style::muted()`）；
     - Section 3（若 `!view.preview_lines.is_empty()`）：`muted_markdown_lines(&raw, body_width)` 构成 `Node::block(lines)` + `.with_omitted(view.preview_more)`，绘制时仅内容列铺 `style::chat_expanded_bg()`，树连接符列不铺底色；严格遵守 `DETAIL_MAX_ROWS = 24`。
   - `rows_with_group`、`draw`、`draw_body`、`body_rows`、`card_regions_with_group`、`has_expandable`：
     - 严格保证 `rows_with_group == draw` 推进物理行数完全相等；
     - 折叠态与展开态的点击命中区精确覆盖文本列（沿用 `CardCols::Text` 约定，行尾空白不误触）。
3. **`src/ui/main_content/lx/history/tool/group.rs`**：
   - 新增 `const SKILL_GROUP_KEY: &str = "skill";`
   - `group_key(call)`：若 `matches!(call.detail.as_deref(), Some(ToolDetailView::Skill(_)))` 返回 `SKILL_GROUP_KEY.to_string()`；
   - `display_verb(call)`：`Some(ToolDetailView::Skill(_)) => text::agent::VERB_SKILL.to_string()`；
   - `is_groupable(call)`：返回 `true`（允许相邻多次 Skill 读取合并为 `■ Skill · N calls`，且因 `group_key` 为 `"skill"` 绝不混入 `"read"` 组）；
   - `body_rows` / `draw_body_animated` / `body_card_regions` 补充 `ToolDetailView::Skill(view)` 分支。
4. **`src/ui/main_content/lx/history/tool.rs`**：
   - `rows_with_group`、`draw_animated`、`has_expandable_content_with_group`、`card_regions_with_group` 全部补齐 `Some(ToolDetailView::Skill(view))` 分支。
5. **`src/ui/main_content/lx/history/tool_summary.rs`**：
   - `SummaryStats` 新增 `skill_done: usize`；
   - `collect_stats` 中若 `matches!(call.detail.as_deref(), Some(ToolDetailView::Skill(_)))`：
     - 运行中设 `first_busy = Some(("skill", None))`（文案 `Loading skill…`）；
     - 已落定累加 `stats.skill_done += 1`（**不再计入 `read_done`**）；
   - `compose_summary_body` 在 `read_done` 之前输出 `1 skill` / `N skills`（如 `» 1 skill, 2 reads`）。
6. **`src/ui/main_content/lx/history/cache/tool_signature.rs`**：
   - 为 `ToolDetailView::Skill(view)` 分配独立 tag（如 `14u8`），将 `name`、`description`、`scope`、`source`、`path`、`range`、`read_lines`、`total_lines`、`truncated`、`preview_lines`、`preview_more` 全部写入 hasher，防止展开/结算后命中陈旧快照缓存。

---

## 5. 模块二详细设计：小宽度应用布局同步（样式 2：单列增强版）

### 5.1 视觉规范与宽度退化矩阵（`width <= 160`）

```text
A. 常规紧凑宽度（54 <= width <= 160，完整顶栏 + 全屏内容）：
┌────────────────────────────────────────────────────────────┐
│ [ws*] │ tab 1 │ tab 2 │ [+]            │ [Files] │ [EXIT]  │
├────────────────────────────────────────────────────────────┤
│ Prompt │ Docs │ Todo │ Web │ Files                         │  <- 右栏顶边框
│                                                            │
│  Full-screen active view (Chat / Left Sidebar / Right)     │
│                                                            │
│ lx-tui · main                                      [unpin] │  <- 底边保留 [pin]
└────────────────────────────────────────────────────────────┘

B. 超窄宽度（40 <= width < 54，[EXIT] 缩为 [x]，右栏 5-Tab 触发 [<]/[>] 滚动）：
┌──────────────────────────────────────────┐
│ [ws*] │ tab 1 │ [+]    │ [Files] │ [x]   │
├──────────────────────────────────────────┤
│ [<] Todo │ Web │ Files [>]               │  <- 自动窗口滑动，Files 永不丢弃
│                                          │
│  Full-screen active view                 │
│                                          │
│ Local                                    │
└──────────────────────────────────────────┘

C. 极端测试宽度（width < 28，如单元测试极窄防御）：
- 隐去 [x] / [EXIT]，仅保留 [ws] + 中间 tab_bar（若 >= 1 列）+ 右栏按钮，
  严格满足 left_button.right() <= tab_bar.x <= tab_bar.right() <= right_button.x，
  绝不重叠、绝不 panic。
```

### 5.2 紧凑顶栏升级（`[ws*]`、动态右栏页名、渐进 `[EXIT]`）

#### 5.2.1 活跃 Agent 指示检测（`src/app/state/compact.rs`）

新增纯查询方法 `AppState::has_active_workspace_agent(&self) -> bool`：
- 遍历 `0..self.workspaces.len()` 调用 `self.agent_entries_for_workspace(idx)`，若任意条目 `matches!(entry.state, AgentState::Working | AgentState::Blocked)` 返回 `true`；
- 在渲染期与布局期共用同一纯函数（零 IO、只读 `&AppState`），无活跃任务显示 `[ws]`（宽 4），有活跃任务显示 `[ws*]`（宽 5，其中 `*` 可用 `style::chat_step_mark_alive()` 暖橙色或整钮强调色，选中态统一 `style::selected_item()`）。

#### 5.2.2 动态右栏按钮文案与渐进 `[EXIT]`（`src/ui/text/compact.rs` & `src/ui/layout.rs`）

```rust
// src/ui/text/compact.rs
pub const COMPACT_LEFT_LABEL: &str = "[ws]";
pub const COMPACT_LEFT_ACTIVE_LABEL: &str = "[ws*]";
pub const COMPACT_EXIT_SHORT_LABEL: &str = "[x]";

/// 紧凑顶栏右侧按钮文案：直接显示当前激活的右栏页名（[Prompt]/[Docs]/[Todo]/[Web]/[Files]）。
pub fn compact_right_label(tab: crate::app::state::RightTab) -> &'static str {
    match tab {
        RightTab::Prompt => "[Prompt]",
        RightTab::Docs => "[Docs]",
        RightTab::Todo => "[Todo]",
        RightTab::Web => "[Web]",
        RightTab::Files => "[Files]",
    }
}

/// 紧凑顶栏退出按钮文案按总宽渐进退化：
/// - width >= 54: Some("[EXIT]")
/// - 28 <= width < 54: Some("[x]")
/// - width < 28: None
pub fn compact_exit_label(area_width: u16) -> Option<&'static str> {
    if area_width >= 54 {
        Some(super::EXIT_LABEL)
    } else if area_width >= 28 {
        Some(COMPACT_EXIT_SHORT_LABEL)
    } else {
        None
    }
}
```

#### 5.2.3 `ViewLayout` 几何扩展（`src/ui/layout.rs`）

在 `ViewLayout` 新增 `pub compact_exit_button: Rect`（桌面模式为 `Rect::ZERO`，避免破坏现有调用点；同步扩展 `compute_with_panel` 或新增 `CompactHeaderSpec { left_width, right_width, exit_width }` 参数，保留旧 `compute` 兼容测试夹具）：

```rust
// src/ui/layout.rs
/// 紧凑顶栏动态尺寸规格（由 `&AppState` 纯推导，供 `compute_with_compact` 计算精确不重叠矩形）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactHeaderSpec {
    pub panel: Option<CompactPanel>,
    pub left_width: u16,
    pub right_width: u16,
    pub exit_width: u16,
}

impl CompactHeaderSpec {
    pub fn from_state(state: &AppState, area_width: u16) -> Self {
        let left_label = if state.has_active_workspace_agent() {
            text::COMPACT_LEFT_ACTIVE_LABEL
        } else {
            text::COMPACT_LEFT_LABEL
        };
        let right_label = text::compact_right_label(state.right_tab);
        let exit_width = text::compact_exit_label(area_width)
            .map(|s| u16::try_from(s.width()).unwrap_or(u16::MAX))
            .unwrap_or(0);
        Self {
            panel: state.compact_panel(),
            left_width: u16::try_from(left_label.width()).unwrap_or(u16::MAX),
            right_width: u16::try_from(right_label.width()).unwrap_or(u16::MAX),
            exit_width,
        }
    }
}
```

紧凑顶栏水平排布（`nav_height = 1.min(area.height)`）：
1. `left_width = spec.left_width.min(area.width)` -> `left_button = Rect(area.x, area.y, left_width, nav_height)`；
2. 右端先放 `exit_button`（仅当 `spec.exit_width > 0` 且剩余宽度足够容纳 `right_width + exit_width + 1`）：
   - `exit_button = Rect(area.right() - exit_width, area.y, exit_width, nav_height)`；
   - `right_end = exit_button.x.saturating_sub(COMPACT_HEADER_GAP)`（`exit_width == 0` 时 `right_end = area.right()`）；
3. `right_avail = right_end.saturating_sub(left_button.right())` -> `right_width = spec.right_width.min(right_avail)` -> `right_button = Rect(right_end - right_width, area.y, right_width, nav_height)`；
4. 中间 `tab_bar`：`tab_x = (left_button.right() + COMPACT_HEADER_GAP).min(right_button.x)`，`tab_right = right_button.x.saturating_sub(COMPACT_HEADER_GAP).max(tab_x)`，`tab_bar = Rect(tab_x, area.y, tab_right - tab_x, nav_height)`。

**出口按钮统一归口（`src/ui/controls/exit.rs`）**：
- `exit_button(view)`：当 `view.compact` 时，若 `view.compact_exit_button.width > 0 && view.compact_exit_button.height > 0` 返回 `Some(view.compact_exit_button)`，否则 `None`；
- `render_exit_button(frame, view)`：根据 `area.width` 自动选择 `text::EXIT_LABEL` 或 `text::COMPACT_EXIT_SHORT_LABEL`；
- `src/ui/mod.rs:111` 移除 `if !view.compact` 拦截，统一调用 `controls::render_exit_button(frame, &view)`；
- `src/event/mouse/press.rs:200` 的 `exit_button_at(view, col, row)` 无需改分支即自动生效！

**修复 Bug 1（`src/ui/widgets/compact_header.rs:33-62`）**：
- `right_active` 改为 `state.compact_panel() == Some(CompactPanel::Right)`（单一真源！永久杜绝漏判新增右栏 Tab 如 `Files` 的同类回归）；
- 右侧渲染文案取 `text::compact_right_label(state.right_tab)`；左侧取 `[ws*]` / `[ws]`（非激活时 `*` 单独以 `style::chat_step_mark_alive()` 着暖橙色，激活时整钮 `style::selected_item()`）；
- 若 `view.compact_exit_button.width > 0` 且 `view.compact_right_button.right() < view.compact_exit_button.x`，在两者间隙绘制 `text::TAB_SEPARATOR`（`│`，`style::muted()`）。

### 5.3 右栏 5-Tab 窄宽水平滚动（`[<]` / `[>]`）

此能力按纯几何宽度触发，**宽屏窄右栏与紧凑全屏右栏共用一套实现**。

#### 5.3.1 状态字段（`src/app/state.rs`）

在 `AppState`（紧邻 `right_tab`、`right_tab_hover`，L218-220）新增纯视图状态（不落库、默认 `0`）：
```rust
/// 右侧容器顶边框 Tab 水平滚动起始下标（窄宽放不下全部 5 个 Tab 时生效）。
pub right_tab_scroll: usize,
```
新增纯更新函数（`src/app/update/right_panel.rs`）：
- `scroll_right_tabs_left(state)`：`state.right_tab_scroll = state.right_tab_scroll.saturating_sub(1);`
- `scroll_right_tabs_right(state, panel_width)`：递增至最大可滚偏移；
- `reveal_active_right_tab(state, panel_rect)`：当激活 `state.right_tab` 落在当前可见窗口之外时，自动调整 `right_tab_scroll` 使激活 Tab 处于窗口内（在 `select_right_tab` 与主循环 resize/sync 时触发）。

#### 5.3.2 布局计算与渲染（`src/ui/right_panel/mod.rs`）

```rust
// src/ui/right_panel/mod.rs
pub const ALL_RIGHT_TABS: [RightTab; 5] = [
    RightTab::Prompt,
    RightTab::Docs,
    RightTab::Todo,
    RightTab::Web,
    RightTab::Files,
];

/// 右栏顶边框 Tab 布局结果（渲染与鼠标命中/悬停/Tooltip 共用单一真源）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RightTabBarLayout {
    pub tabs: Vec<(RightTab, Rect)>,
    pub scroll_left: Option<Rect>,
    pub scroll_right: Option<Rect>,
    pub effective_scroll: usize,
    pub max_scroll: usize,
}
```

几何算法 `tab_bar_layout(panel: Rect, active: RightTab, scroll: usize) -> RightTabBarLayout`：
1. 若 `border_rect(panel)` 为 `None` 或 `panel.height <= 2`，返回默认空布局；
2. 可用内宽 `avail = row.width.saturating_sub(2)`（左角 `┌` 占 1 列，右角前至少留 1 列 `─` + 右角 `┐` 占 1 列，故实际可排范围为 `[row.x + 1 .. row.right() - 1)`，总预算 `inner_budget = row.width.saturating_sub(3)`）；
3. 计算全部 5 个 Tab 的总宽 `total_width = sum(tab_width) + 4`（4 条 `│` 分隔）；
4. **分支 A（不溢出：`total_width <= inner_budget`）**：按原逻辑完整排列 5 个 Tab，`scroll_left = None`，`scroll_right = None`，`effective_scroll = 0`，`max_scroll = 0`（对宽屏大右栏 100% 行为零变化！）；
5. **分支 B（溢出：`total_width > inner_budget`）**：
   - 左右各预留 3 列滚动按钮（`[<]` 贴 `row.x + 1`，`[>]` 贴 `row.right() - 4`，按钮与 Tab 区间各留 1 列空白/边框间隙）；若极窄连按钮 + 1 个 Tab 都放不下，则优先降级仅保留当前 `active` Tab 不溢出；
   - 计算窗口内可容纳的连续切片 `ALL_RIGHT_TABS[start..end]`：
     - 先将 `start` 夹在合法范围内，并保证当 `active` 不在 `[start..end)` 时若由渲染兜底优先包含 `active` 或由 `reveal_active_right_tab` 同步；
     - `scroll_left = Some(left_rect)`（`start == 0` 时绘制为 `style::muted()` 不可点态，点击仍被顶边框吞掉）；
     - `scroll_right = Some(right_rect)`（`end >= ALL_RIGHT_TABS.len()` 时绘制为 `style::muted()`）；
6. 保留兼容包装函数 `tab_rects_for(panel, active, scroll)` / `tab_hit(panel, active, scroll, col, row) -> Option<RightTabHit>`（枚举 `Tab(RightTab) | ScrollLeft | ScrollRight`），同步更新 `src/event/mouse/press.rs:298-318` 与 `src/event/mouse/hover.rs:396-403`。

### 5.4 全量宽布局对齐修复清单

| # | 修复项 | 精确代码位置 | 修改设计 |
| --- | --- | --- | --- |
| P1 | `Files` 顶栏高亮 Bug | `src/ui/widgets/compact_header.rs:35-38` | `let right_active = state.compact_panel() == Some(CompactPanel::Right);` |
| P2 | `Files` 滚轮兜底遗漏 | `src/event/mouse/wheel.rs:610-635` | `else if view.compact` 补齐 `RightTab::Files => files::scroll_panel(state, view.right_panel, ...)`（与 L507-510 主路径调用同一滚动辅助函数） |
| P3 | 恢复底边 `[pin]`/`[unpin]` | `src/ui/controls/panels.rs:112-142, 177-196`、`src/ui/right_panel/mod.rs:186-214` | 新增 `prompt_pin_button_in(panel: Rect, pinned: bool, compact: bool)`：桌面态贴折叠钮左侧（`collapse_x - width - 1`），紧凑态无折叠钮直接贴底边右端（`panel.right() - PANEL_BUTTON_MARGIN - width`）；移除 `prompt_pin_at` 与 `render_panel_buttons` 中对 `[pin]` 的 `!view.compact` 拦截；`right_panel::render_bottom` 在紧凑态且 `Prompt | Todo` 时同步为 `[pin]` 预留右侧宽度，避免工作区作用域文案与 `[pin]` 重叠 |
| P4 | 恢复悬停 Tooltip | `src/ui/mod.rs:137-144`、`src/ui/tooltip.rs:27,43,100,148`、`src/event/mouse/hover.rs:501`、`src/app/tooltip.rs` | 移除紧凑态总开关拦截；`targets()` 中仅在 `!view.compact` 时注册 `swap_button`；`prompt_pin_button_in(..., view.compact)` 与 `right_panel::tab_bar_layout` 同步接入；新增 4 个 `TooltipTarget` 变体（`CompactLeft` / `CompactRight` / `RightTabScrollLeft` / `RightTabScrollRight`），全英文简短提示文案放 `src/ui/text.rs` |
| P5 | 复用 `ToggleSidebar` / `TogglePrompt` 切左右栏 + 键位 | `src/app/update.rs:82-113`、`src/input/mod.rs:172-193` | `update::apply` 中当 `state.compact_restore.is_some()` 时：`Action::ToggleSidebar` 调 `compact_layout::toggle_compact_left(state)`、`Action::TogglePrompt` 调 `compact_layout::toggle_compact_right(state)`（绝不修改 `sidebar_collapsed` / `prompt_collapsed` 快照）；`input::route_for_pane` 在 `overlay.is_none() && (focus != FocusedContainer::Panes || pane_lx)` 条件下将 `Alt+1` 映射 `Action::ToggleSidebar`、`Alt+2` 映射 `Action::TogglePrompt`（绝不吞掉原 PTY 终端的键序列，也不与 CSI `Alt+[`、编辑词移动 `Alt+B/F/D` 或 `Alt+↑` 冲突） |

---

## 6. 架构约束、模块边界与影响面核查

1. **纯层边界**：
   - `src/app/` 仅操作状态，不引入 `ui/`，不做磁盘 IO（`SkillDetailView::from_arguments` / 回退查询仅读 `skills::cached_entries()` 内存快照）；
   - `src/ui/` 严格只读 `&AppState`，不改状态、不做 IO；
   - 所有新增用户可见英文文案与字形常量统一收口在 `src/ui/text/agent.rs`、`src/ui/text/compact.rs`、`src/ui/text.rs`。
2. **禁止 `unwrap()`/`expect()`**：生产路径全部使用 `Option`/`Result` 与饱和算术（`saturating_add`/`saturating_sub`）。
3. **测试文件组织**：全部新增单元测试写入外部 `tests.rs` 或 `tests/<topic>.rs`，禁止在实现文件内联 `#[test]`。
4. **既有单测对齐清单**（因行为有意升级而必须同步更新断言）：
   - `src/app/update/compact_layout/tests.rs:205-207`：原断言 `ToggleSidebar`/`TogglePrompt` 在紧凑态被忽略 -> 更新为断言切换全屏左/右栏且退出紧凑态后原桌面折叠快照保持不变；
   - `src/ui/widgets/compact_header/tests.rs`：更新右按钮动态文案、`[ws*]`、`[EXIT]`/`[x]` 及 `Files` 高亮断言；
   - `src/ui/layout/tests.rs`：更新 `compact_exit_button` 与 `tab_bar` 矩形宽度计算断言；
   - `src/ui/controls/tests.rs:200`：更新紧凑态 `exit_button` 与 `prompt_pin_button` 断言；
   - `src/ui/tooltip/tests.rs:643`：更新紧凑态不再返回空而是仅返回当前可见容器与顶栏按钮的断言；
   - `src/ui/right_panel/files/tests.rs:19-42`：更新窄宽 5-Tab 不再静默丢弃 `Files` 而是可通过 `[<]`/`[>]` 滚动访问的断言。

---

## 7. 验证计划

实现阶段按窄到宽依次验证（所有终端命令优先使用 `rtk` 封装，失效时退回原命令）：

1. **Skill 卡片精确单测**：
   - `cargo test skills::`
   - `cargo test chat::tools::read`
   - `cargo test app::state::lx::chat::tool_view`
   - `cargo test ui::main_content::lx::history::tool`
   - `cargo test ui::main_content::lx::history::tool_summary`
2. **紧凑布局精确单测**：
   - `cargo test ui::layout`
   - `cargo test ui::widgets::compact_header`
   - `cargo test ui::right_panel`
   - `cargo test ui::controls`
   - `cargo test ui::tooltip`
   - `cargo test app::update::compact_layout`
   - `cargo test event::tests::compact`
   - `cargo test input::tests`
3. **全局静态检查与构建**：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
4. **交互外观手工确认项（由用户 `cargo run` 实测）**：
   - 在 `lx` 中触发模型读取已注册 skill（如 `lx-grill`）与普通文件，确认 `■ Skill` 折叠/展开、相邻合并、`» N skill(s)` 大折叠与历史重载后展示一致；
   - 将终端窗口缩窄至 `<= 160`、`~52`、`~40` 列，实测 `[ws*]`、动态 `[Files]` 高亮、`[EXIT]`/`[x]`、5-Tab `[<]`/`[>]` 滚动、`Files` 滚轮、`[pin]`、悬停 Tooltip 与 `Alt+1`/`Alt+2` 切换。
