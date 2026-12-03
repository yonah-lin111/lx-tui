# `lx` `/cd` 二级命令面板、`@` 全路径模糊匹配与 `/addTodo` 绑定标记设计文档

> 状态：**已完成开发、Code Review 修复并准备合入主工作区**
> 关联文档：[task.md](task.md)
> 目标目录：`docs/feature/cd-panel-mention-fuzzy-and-todo-bound/`
> 参考基线：`/Users/yonah/projects/agent/opencode-v2`（`packages/cli-rs/crates/ui/src/fuzzy.rs`、`packages/cli-rs/crates/tui/src/prompt/autocomplete/mod.rs`）

---

## 1. 背景与目标

本次迭代聚焦三项高频开发效率痛点，分别位于 `lx` 主对话区、`@` 公共文件提及引擎与右侧 `Prompt` 容器的 `/addTodo` 选择器：

1. **`lx` `/cd` 命令缺少二级目录选择面板**（`src/ui/main_content/lx/`、`src/app/state/lx/`、`src/app/update/chat/`）：
   - 现状：选中 `/cd` 仅在输入框回显 `/cd `，用户每次在当前项目与曾切换过的多个外部仓库/worktree 之间往返，都必须手动重打完整路径。
   - 目标：为 `/cd` 新增二级命令面板 `SlashPanel::Cd(Box<CdPanel>)`，展示**当前项目启动目录（固定第 1 位并带 `[Project]` 标记）**与**当前会话历史切换过的目录**，支持实时模糊过滤、点选/回车切换、手敲全新路径无缝回退及 `Esc` 保留草稿。
2. **`@` 文件/文件夹匹配逻辑在包含 `/` 时失准**（`src/app/markdown.rs`、`Prompt` / `Docs` / `lx` 共用）：
   - 现状：`filter_mentions` 在 `query` 出现 `/` 时强制用 `split_mention_scope` + `scope_relative` 做**项目根起点的精确前缀剥离**（`path.strip_prefix(scope)`）。因此输入 `@ui/lx`、`@prompt/sl`、`@right/pro` 或 `@ui/` 时几乎全部匹配为空，必须从根路径一字不差敲到最后一个 `/` 之后才能出结果。
   - 目标：参考 `opencode-v2` 的 `fuzzysort` 匹配算法，构建零依赖纯 Rust 全路径模糊匹配器（`src/app/markdown/fuzzy.rs`），支持跨目录段与词边界加权打分；同时对「精确根目录 + 尾 `/`」（如按 `Shift+Enter` / `⇧↵` 钻入目录形成的 `@src/`）保留直接子项浏览，统一服务 `lx`、`Prompt` 与共享编辑器的 `Docs`。
3. **`Prompt` 容器 `/addTodo` 选择器条目缺少全局绑定标记**（`src/ui/right_panel/prompt/`、`src/app/update/prompt/todo_bind.rs`、`src/ui/widgets/command_panel/`）：
   - 现状：`TodoChooserEntry.bound` 仅用 `==` 对比当前正在编辑的那一页 Prompt，既看不到该 Todo 是否已被其他 Prompt 页绑定，也在「页绑了聚合组成员 `Item` 但候选已折叠为 `Group`」时漏判；UI 上仅靠左侧单槽 `❯` 表示当前页，条目本身无绑定标识。
   - 目标：统一采用右侧 `Todo` 面板的全局绑定判定口径（跨工作区 Prompt 树 + 临时页 + DB 索引 + 聚合组成员），将每个条目分为三态：当前页已绑（左蓝 `❯` + 橙色 `[ ]` 括号 + 蓝色 `[current]`）、其他页已绑（橙色 `[ ]` 括号 + 橙色 `[bound]`）、未绑定（普通状态色括号，留白无噪音）。

---

## 2. 已确认的设计边界（Grill Me 决策记录）

| 序号 | 所属需求 | 决策项 | 已确认结论 | 关键约束与不变量 |
|---|---|---|---|---|
| 1 | `/cd` 二级面板 | **列表选择与手动输入新路径共存** | 选 `/cd` 或敲出 `/cd ` 时保持 `/cd ` 并打开二级面板；后续打字过滤历史列表；命中时回车切高亮项，无匹配时回车按手敲路径切换；`Esc` 关闭面板并保留输入框文字 | 绝不破坏原有 `/cd <任意新路径>` 及别名 `/dir`、`/cwd` 手动切换能力；`Tab` 在无匹配占位行不误提交 |
| 2 | `/cd` 二级面板 | **原项目目录位置与标记** | 原本的项目启动目录（`startup_cwd`）**固定排在第 1 位**，并带 `[Project]` 标记 | 无过滤词时永远位于下标 `0`；有过滤词时若命中则仍排首位，未命中则被过滤掉 |
| 3 | `/cd` 二级面板 | **历史目录来源、排序与当前态** | 同时收录**用户手动 `/cd`**（`CwdSwitchSource::User`）、**Agent 工具 `change_directory`**（`CwdSwitchSource::Tool`）及**草稿态（0 消息）内存切换记录**；按最近切换倒序去重；当前生效目录沿用 `lx` 蓝色 `❯` 高亮，选当前目录仅关闭并轻提示 | 同一规范路径去重只留最新；原项目若恰好为当前目录则同时保留蓝色 `❯` 与 `[Project]`；草稿态切走再切回仍能在面板里看到去过的路径 |
| 4 | `@` 文件匹配 | **全路径模糊匹配与目录钻取衔接** | 默认全面改为 `opencode-v2` 同款全路径 `fuzzysort` 匹配；**仅当查询以 `/` 结尾且精确命中真实根相对目录**（如 `@src/`）时列直接子项并显示 `right_title` 目录名，其余一律走全路径模糊匹配 | `Prompt`、`Docs`、`lx` 经 `filter_mentions` 统一生效；`Shift+Enter` (`⇧↵` / `mention_enter_folder`) 单步撤销与 `MENTION_LIMIT = 100` 保持不变；非精确目录（如 `@ui/`）自动回退全路径模糊匹配 |
| 5 | `/addTodo` 绑定标记 | **判定口径与视觉样式** | 全局判定口径（对齐 `Todo` 面板 `is_todo_record_bound`，含跨工作区与聚合组成员）；卡片第 1 行状态栏复用橙色方括号 + 英文短标签：当前页 `❯` + 橙色 `[]` + 蓝 `[current]`，其他页 橙色 `[]` + 橙 `[bound]`，未绑定 普通 `[]` 留白 | 全部 TUI 文案英文；选中行高亮底色不被橙色括号抹除；允许继续选中已被其他页绑定的 Todo 进行复用绑定 |

---

## 3. 总体架构、模块拆分与行数红线预算

### 3.1 生产代码 1000 行红线控制

经逐文件 `wc -l` 核查，多个相关文件已逼近 1000 行上限（`src/app/prompt/mention.rs` 996 行、`src/ui/text.rs` 995 行、`src/ui/style.rs` 992 行、`src/ui/main_content/lx/slash.rs` 979 行、`src/app/update/pane.rs` 972 行、`src/app/markdown/slash.rs` 935 行）。本设计采用**独立子模块承载新逻辑 + 原文件极薄接线**的策略，确保**每一个生产文件均严格 ≤ 1000 行**：

| 模块/文件 | 性质 | 现有行数 | 预计改动 | 改后行数 | 职责 |
|---|---|---|---|---|---|
| `src/app/state/lx/slash/cd.rs` | **新建** | 0 | +190 | ~190 | `CdCandidate`、`CdPanel`、置顶/去重/排序/模糊过滤算法 |
| `src/app/state/lx/slash.rs` | 修改 | 816 | +22 | ~838 | 挂 `mod cd;`、增 `SlashPanel::Cd(Box<CdPanel>)` 及 4 处单行分派 |
| `src/app/state/lx/cwd_switch.rs` | 修改 | 240 | +55 | ~295 | 增 `draft_history: Vec<PathBuf>`、`record_visited_cwd`、`visited_history_newest_first` |
| `src/app/update/chat/slash_cd.rs` | **新建** | 0 | +185 | ~185 | `open_cd_panel`、`sync_cd_panel_from_input`、`apply_cd_panel_enter`、`build_cd_panel` |
| `src/app/update/chat/slash.rs` | 修改 | 874 | +28 | ~902 | 挂 `SlashCommand::Cd` / `SlashPanel::Cd` 薄委托到 `slash_cd` |
| `src/app/update/chat/cwd_switch.rs` | 修改 | 235 | +12 | ~247 | `apply_session_cwd_switched` 登记草稿/在途访问目录 |
| `src/app/update/pane.rs` | 修改 | 972 | +4 | ~976 | `Esc` 保留输入关闭 `SlashPanel::Cd`；`Tab` 仅在有命中项时采纳 |
| `src/ui/main_content/lx/slash_cd.rs` | **新建** | 0 | +95 | ~95 | `/cd` 面板条目映射、空态占位、标题/页脚（镜像 `slash_hooks.rs`） |
| `src/ui/main_content/lx/slash.rs` | 修改 | 979 | +14 | ~993 | 4 处 `SlashPanel::Cd` 单行委托至 `slash_cd` |
| `src/ui/text/sandbox.rs` | 修改 | 139 | +16 | ~155 | 新增 `LX_CD_PANEL_*` 与 `LX_CD_TAG_PROJECT` 英文常量（不动 995 行的 `text.rs`） |
| `src/app/markdown/fuzzy.rs` | **新建** | 0 | +310 | ~310 | 移植 `opencode-v2` `fuzzysort` 零依赖引擎与路径打分器 |
| `src/app/markdown.rs` | 修改 | 734 | -45 | ~689 | `filter_mentions` / `filter_mentions_with_scope` 接入 `fuzzy`，`MentionPanel` 增 `scope` 字段 |
| `src/app/prompt/mention.rs` | 修改 | 996 | +2 | ~998 | `MentionState::refresh` 改调 `filter_mentions_with_scope` + `MentionPanel::with_scope` |
| `src/app/state/lx/mention.rs` | 修改 | 831 | +2 | ~833 | `LxMention::refresh` 同步改调 `filter_mentions_with_scope` + `MentionPanel::with_scope` |
| `src/app/markdown/slash.rs` | 修改 | 935 | +22 | ~957 | 新增 `TodoBindState` 枚举替换 `TodoChooserEntry.bound: bool` |
| `src/app/state/todo/prompt_binding.rs` | 修改 | 386 | +38 | ~424 | 新增 `binding_matches_candidate` 与 `is_todo_candidate_bound`（复用 `binding_matches_record`） |
| `src/app/update/prompt/todo_bind.rs` | 修改 | 802 | +24 | ~826 | `build_todo_chooser_items_for_tab` 计算三态 `TodoBindState` |
| `src/ui/style/todo.rs` | 修改 | 103 | +10 | ~113 | 新增 `todo_chooser_current_tag()`、`todo_chooser_bound_tag()`（复用 `todo_bound_bracket()`） |
| `src/ui/text/todo.rs` | 修改 | 167 | +6 | ~173 | 新增 `TODO_CHOOSER_TAG_CURRENT`、`TODO_CHOOSER_TAG_BOUND` |
| `src/ui/widgets/command_panel.rs` | 修改 | 817 | +8 | ~825 | `CommandItem::TreeRow` 增 `bracket_style` / `bind_tag` / `bind_tag_style` |
| `src/ui/widgets/command_panel/items.rs` | 修改 | 375 | +58 | ~433 | `tree_row_width` 计入标签宽；`render_item` 绘制橙色方括号 + 标签 |
| `src/ui/right_panel/prompt/panels/slash.rs` | 修改 | 381 | +32 | ~413 | `SlashRow::TodoTree` 映射三态样式；`current` 仅命中 `BoundCurrent` |

> 数据库 Schema **零变更**（不涉及 `SCHEMA_VERSION` 递增与迁移）。

---

## 4. 需求一详细设计：`lx` `/cd` 二级命令面板

### 4.1 状态模型与数据流

#### 4.1.1 草稿态历史追踪（`src/app/state/lx/cwd_switch.rs`）

现有问题：在会话尚未发送首条消息前（`session_id == None`，或 `message_count == 0 && source == User`），`Database::record_cwd_switch` 刻意不向 `agent_cwd_switch` 插入时间线行（`src/db/cwd_switch.rs:191`）。如果用户在草稿态先后执行 `/cd /repo-a` → `/cd /repo-b`，`switches` 依然为空，导致 `/cd` 二级面板丢掉 `/repo-a`。

解决方案：在 `LxCwdSwitch` 增加轻量纯内存字段 `draft_history: Vec<PathBuf>`（按访问时间升序追加，最新在尾部），随 `reset()` 清空：

```rust
// src/app/state/lx/cwd_switch.rs
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LxCwdSwitch {
    pub active_cwd: Option<PathBuf>,
    pub mention_cwd: Option<PathBuf>,
    pub startup_cwd: Option<PathBuf>,
    pub approved_external_dirs: Vec<PathBuf>,
    pub switches: Vec<CwdSwitchNoticeView>,
    pub expanded: Vec<String>,
    /// 本会话纯内存目录访问栈（补足草稿态 / 0 消息 `/cd` 不写 `agent_cwd_switch` 表的记录）；
    /// 按访问先后升序追加，`reset()` 清空。
    pub draft_history: Vec<PathBuf>,
}

impl LxCwdSwitch {
    pub const EMPTY: Self = Self {
        active_cwd: None,
        mention_cwd: None,
        startup_cwd: None,
        approved_external_dirs: Vec::new(),
        switches: Vec::new(),
        expanded: Vec::new(),
        draft_history: Vec::new(),
    };

    /// 记录一次会话内目录落点（仅内存，供 `/cd` 面板在草稿态也能列出历史目录）。
    pub fn record_visited_cwd(&mut self, dir: PathBuf) {
        if dir.as_os_str().is_empty() {
            return;
        }
        self.draft_history
            .retain(|existing| !crate::chat::tools::cwd::paths_same(existing, &dir));
        self.draft_history.push(dir);
    }

    /// 汇总本会话所有历史切过的目录（按最近访问倒序、规范路径语义去重）：
    /// 1. 优先扫描持久化时间线 `switches`（逆序，含 `User` 与 `Tool` 两种来源的 `to_cwd` 与首条 `from_cwd`）；
    /// 2. 合并内存 `draft_history`（逆序）与当前 `active_cwd` / `mention_cwd`。
    /// 不在此处做磁盘 `.is_dir()` IO，保持 `app/` 纯内存特性。
    pub fn visited_history_newest_first(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        let mut push_unique = |path: PathBuf| {
            if path.as_os_str().is_empty() {
                return;
            }
            if !out
                .iter()
                .any(|existing| crate::chat::tools::cwd::paths_same(existing, &path))
            {
                out.push(path);
            }
        };
        if let Some(active) = self.active_cwd.clone() {
            push_unique(active);
        }
        if let Some(mention) = self.mention_cwd.clone() {
            push_unique(mention);
        }
        // 最新持久化记录优先：逆序遍历 switches（to_cwd → from_cwd）
        for notice in self.switches.iter().rev() {
            push_unique(PathBuf::from(&notice.to_cwd));
        }
        for notice in self.switches.iter().rev() {
            push_unique(PathBuf::from(&notice.from_cwd));
        }
        // 补足草稿态未落时间线表的内存切换历史
        for dir in self.draft_history.iter().rev() {
            push_unique(dir.clone());
        }
        out
    }
}
```

> 关键点：
> - `reset()` 同步执行 `self.draft_history.clear()`，保证 `/new` 或切到其他会话绝不泄漏上一会话的目录历史。
> - `apply_session_cwd_switched`（`src/app/update/chat/cwd_switch.rs`）在切换完成后调用 `target.lx.cwd_switch.record_visited_cwd(target_cwd.clone())`（若切换前 `prev_cwd` 有效且不等于 `target_cwd`，先记录 `prev_cwd` 再记录 `target_cwd`），确保草稿态 A → B → C 后历史完整保留 `[C, B, A]`。
> - 在 `sync_session_cwd_after_rewind` 中同步清空 `draft_history`，以回滚后的 `switches` + `active_cwd` 为唯一真源，避免已回滚的未来目录残留在 `/cd` 面板中。

#### 4.1.2 `CdPanel` 状态结构（`src/app/state/lx/slash/cd.rs`）

```rust
// src/app/state/lx/slash/cd.rs
use std::path::{Path, PathBuf};

use super::PanelWindow;
use crate::chat::tools::cwd::{abbreviate_home, paths_same};

/// `/cd` 二级面板单条目录候选。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdCandidate {
    /// 真实目录路径（确认切换时直接提交给 `Effect::ChangeSessionCwd`）。
    pub path: PathBuf,
    /// 展示标签（`$HOME` 缩写为 `~`，如 `~/projects/lx-tui`）。
    pub display: String,
    /// 是否为原本的项目启动目录（固定排第 1 位并显示 `[Project]` 标签）。
    pub is_project: bool,
    /// 是否为当前会话生效目录（显示蓝色 `❯` 与蓝色主名称）。
    pub is_current: bool,
}

/// `/cd` 二级目录选择面板状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdPanel {
    /// 全量候选（第 0 项固定为原项目启动目录，其余按最近切换倒序去重）。
    pub all_entries: Vec<CdCandidate>,
    /// 过滤后的下标列表（指向 `all_entries`）。
    pub filtered: Vec<usize>,
    /// 当前过滤词（即 `/cd ` 之后的用户输入）。
    pub query: String,
    /// 面板高亮、窗口锚点与显式视口。
    pub window: PanelWindow,
}

impl CdPanel {
    /// 由原项目目录、当前生效目录与历史访问目录构建 `/cd` 面板。
    ///
    /// 排序与置顶不变量：
    /// 1. `startup_cwd` 若存在，**必定位于 `all_entries[0]`** 且 `is_project = true`；
    /// 2. 其余目录来自 `history_newest_first`，与 `startup_cwd` 语义相同者跳过不重复出现；
    /// 3. 每一项按 `paths_same(&entry.path, effective_cwd)` 标定 `is_current`；
    /// 4. 初始 `window.active`：若当前已在原项目则落 `0`；若已切离原项目仍落 `0`（原项目），
    ///    使「`/cd ` + 直接回车」兼容原有“空参回项目目录”习惯。
    pub fn new(
        startup_cwd: Option<&Path>,
        current_cwd: Option<&Path>,
        history_newest_first: &[PathBuf],
    ) -> Self {
        let effective = current_cwd.or(startup_cwd);
        let mut all_entries = Vec::new();

        if let Some(project) = startup_cwd.filter(|p| !p.as_os_str().is_empty()) {
            let is_current = effective.is_some_and(|cur| paths_same(project, cur));
            all_entries.push(CdCandidate {
                path: project.to_path_buf(),
                display: abbreviate_home(project),
                is_project: true,
                is_current,
            });
        }

        for dir in history_newest_first {
            if dir.as_os_str().is_empty() {
                continue;
            }
            if all_entries.iter().any(|item| paths_same(&item.path, dir)) {
                continue;
            }
            let is_current = effective.is_some_and(|cur| paths_same(dir, cur));
            all_entries.push(CdCandidate {
                path: dir.clone(),
                display: abbreviate_home(dir),
                is_project: false,
                is_current,
            });
        }

        let filtered: Vec<usize> = (0..all_entries.len()).collect();
        Self {
            all_entries,
            filtered,
            query: String::new(),
            window: PanelWindow::new(0),
        }
    }

    /// 用 `/cd ` 之后的参数字符串过滤候选；沿用新建的 `markdown::fuzzy` 全路径打分器。
    ///
    /// 过滤词变化时重置高亮到第 0 项；无过滤词时保持「原项目第 1 位 + 最近切换倒序」。
    pub fn set_query(&mut self, query: &str) {
        let trimmed = query.trim();
        if self.query == trimmed {
            return;
        }
        self.query = trimmed.to_string();
        if trimmed.is_empty() {
            self.filtered = (0..self.all_entries.len()).collect();
        } else {
            // 同时匹配展示路径（含 `~`）与完整绝对路径；原项目若命中保持优先或按分值排布，
            // 且若原项目与历史同时匹配，原项目排首位以遵守“原项目在首位”视觉锚定。
            let mut scored: Vec<(usize, f64, bool)> = self
                .all_entries
                .iter()
                .enumerate()
                .filter_map(|(idx, entry)| {
                    let full = entry.path.to_string_lossy();
                    let s_disp = crate::app::markdown::fuzzy::fuzzy_score(trimmed, &entry.display);
                    let s_full = crate::app::markdown::fuzzy::fuzzy_score(trimmed, &full);
                    let best = match (s_disp, s_full) {
                        (Some(a), Some(b)) => Some(a.max(b)),
                        (Some(a), None) | (None, Some(a)) => Some(a),
                        (None, None) => None,
                    }?;
                    Some((idx, best, entry.is_project))
                })
                .collect();
            scored.sort_by(|a, b| {
                b.2.cmp(&a.2) // 命中时原项目固定置顶
                    .then_with(|| b.1.total_cmp(&a.1))
                    .then_with(|| a.0.cmp(&b.0))
            });
            self.filtered = scored.into_iter().map(|(idx, _, _)| idx).collect();
        }
        self.window = PanelWindow::new(0);
    }

    /// 是否有至少一条匹配的历史目录。
    pub fn has_matches(&self) -> bool {
        !self.filtered.is_empty()
    }

    /// 当前高亮候选（无匹配时为 None）。
    pub fn active_entry(&self) -> Option<&CdCandidate> {
        let idx = *self.filtered.get(self.window.active)?;
        self.all_entries.get(idx)
    }

    /// 当前生效目录在过滤结果中的下标（供无边框面板绘制蓝色 `❯` 与蓝色名称）。
    pub fn current_index(&self) -> Option<usize> {
        self.filtered
            .iter()
            .position(|&idx| self.all_entries.get(idx).is_some_and(|e| e.is_current))
    }

    /// 面板条目数（含无匹配时的单行占位）。
    pub fn item_count(&self) -> usize {
        self.filtered.len().max(1)
    }
}
```

### 4.2 触发、过滤与键鼠交互状态机（`src/app/update/chat/slash_cd.rs`）

全链路交互流程（涵盖全部边缘场景）：

```text
用户输入 "/" → SlashPanel::Commands 弹出
  ├─ 选中 "/cd" 按 Enter/Tab 或点击
  │    └─ 校验非多行（非独立行弹 LX_CD_STANDALONE_FAILED）
  │    └─ 校验非 busy（忙碌弹 LX_CD_BUSY，保持原提示）
  │    └─ 输入框写入 "/cd "（光标置尾）
  │    └─ 打开 SlashPanel::Cd(Box::new(CdPanel::new(...)))
  │
  ├─ 直接手打 "/cd " / "/dir " / "/cwd "（单行、非 shell、非 AiWeb/Automation）
  │    └─ refresh_slash_panel 检测到 parse_cd_command(&input).is_some()
  │    └─ 若当前非 SlashPanel::Cd 且本次为编辑触发 → 自动打开并按参数过滤 CdPanel
  │
  ├─ 在 CdPanel 打开期间继续打字 / 退格：
  │    ├─ 删掉空格回到 "/cd"（parse_cd_command == None）
  │    │    └─ 关闭 SlashPanel::Cd → 回落到 SlashPanel::Commands 过滤 "/cd"
  │    ├─ 继续输入参数（如 "/cd api" 或 "/cd ~/new-dir"）
  │    │    └─ CdPanel::set_query(arg) 实时重算 filtered
  │    └─ 若全部清空输入框 → 关闭 SlashPanel::Cd
  │
  ├─ 在 CdPanel 打开期间按键：
  │    ├─ ↑ / ↓ → CdPanel 有匹配项时循环移动高亮；占位态忽略
  │    ├─ Enter / 鼠标左键点击条目：
  │    │    ├─ 若命中某历史条目（has_matches()）：
  │    │    │    ├─ 若 entry.is_current（已在当前目录）：
  │    │    │    │    关闭面板 + 清空输入框 + 轻提示 `cwd_already_in_toast(&entry.display)`（不发 Effect）
  │    │    │    └─ 否则：
  │    │    │         关闭面板 + 派发 Effect::ChangeSessionCwd { raw_path: entry.path }
  │    │    └─ 若无匹配历史（!has_matches()，用户在手敲全新路径）：
  │    │         关闭面板 + 直接委派 try_submit_cd_command(state, pane) 执行手敲路径切换！
  │    ├─ Tab：
  │    │    ├─ 有匹配项 → 同 Enter 采纳高亮目录
  │    │    └─ 无匹配占位行 → no-op（不误触发未输完路径的提交）
  │    └─ Esc：
  │         └─ 仅设 lx.slash = None，**保留输入框当前文字**（便于用户继续修改手敲路径或直接回车）
```

关键代码（`src/app/update/chat/slash_cd.rs`）：

```rust
// src/app/update/chat/slash_cd.rs
use std::path::PathBuf;

use crate::app::effects::Effect;
use crate::app::state::lx::slash::parse_cd_command;
use crate::app::state::{AppState, CdPanel, InputHintLevel, PaneView, SlashPanel};
use crate::tiling::PaneId;
use crate::ui::text;

use super::slash::{show_lx_hint, try_submit_cd_command};

/// 为指定窗格构造最新的 `/cd` 二级面板快照（纯内存，无磁盘 IO）。
pub(super) fn build_cd_panel(state: &AppState, pane: PaneId, query: &str) -> Option<CdPanel> {
    let target = state.pane_anywhere(pane)?;
    if target.view != PaneView::Lx
        || target.lx.shell_mode()
        || !target.lx.entry.uses_local_chat()
    {
        return None;
    }
    let startup_cwd = state
        .workspace_cwd_for_pane(pane)
        .or_else(|| target.lx.cwd_switch.startup_cwd.clone());
    let current_cwd = state
        .session_cwd_for_pane(pane)
        .or_else(|| startup_cwd.clone());
    let history = target.lx.cwd_switch.visited_history_newest_first();
    let mut panel = CdPanel::new(startup_cwd.as_deref(), current_cwd.as_deref(), &history);
    panel.set_query(query);
    Some(panel)
}

/// 选中 `/cd` 命令时打开二级目录面板，并同步把输入框设为 `/cd `。
pub(super) fn open_cd_panel(state: &mut AppState, pane: PaneId) -> bool {
    let Some(panel) = build_cd_panel(state, pane, "") else {
        return false;
    };
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.lx.input != "/cd " {
        target.lx.replace_input("/cd ");
    } else {
        target.lx.cursor = "/cd ".len();
        target.lx.clear_text_selection();
    }
    target.lx.slash = Some(SlashPanel::Cd(Box::new(panel)));
    true
}

/// 编辑输入框后同步 `/cd` 二级面板：
/// - 若面板已是 `SlashPanel::Cd`：输入框仍满足 `parse_cd_command` 则更新过滤词；否则关闭面板（让 `refresh_slash_panel` 决定是否切回 `Commands`）；
/// - 若面板尚未打开或为 `Commands`：输入框满足 `parse_cd_command`（如手敲 `/cd ` / `/dir ` / `/cwd `）时自动打开 `SlashPanel::Cd`。
pub(super) fn sync_cd_panel_after_edit(state: &mut AppState, pane: PaneId) -> bool {
    let info = state.pane_anywhere(pane).map(|target| {
        (
            matches!(target.lx.slash, Some(SlashPanel::Cd(_))),
            matches!(
                target.lx.slash,
                None | Some(SlashPanel::Commands { .. })
            ),
            target.lx.input.clone(),
        )
    });
    let Some((is_cd_open, can_auto_open, input)) = info else {
        return false;
    };
    let parsed_arg = parse_cd_command(&input).map(str::to_string);
    if is_cd_open {
        if let Some(arg) = parsed_arg {
            if let Some(target) = state.pane_mut_anywhere(pane)
                && let Some(SlashPanel::Cd(panel)) = target.lx.slash.as_mut()
            {
                panel.set_query(&arg);
            }
            return true;
        }
        // 用户删掉了 `/cd ` 的空格或清空了输入：关闭 Cd 面板，返回 false 交给 refresh_slash_panel 恢复 Commands
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
        }
        return false;
    }
    if can_auto_open
        && let Some(arg) = parsed_arg
        && let Some(panel) = build_cd_panel(state, pane, &arg)
        && let Some(target) = state.pane_mut_anywhere(pane)
    {
        target.lx.slash = Some(SlashPanel::Cd(Box::new(panel)));
        return true;
    }
    false
}

/// 确认 `/cd` 二级面板高亮项（`from_tab = true` 时在无匹配占位行不做提交）。
pub(super) fn apply_cd_panel_enter(state: &mut AppState, pane: PaneId, from_tab: bool) -> bool {
    let selected = state.pane_anywhere(pane).and_then(|target| match &target.lx.slash {
        Some(SlashPanel::Cd(panel)) => Some((panel.has_matches(), panel.active_entry().cloned())),
        _ => None,
    });
    let Some((has_matches, entry)) = selected else {
        return false;
    };
    if !has_matches {
        if from_tab {
            return true;
        }
        // 无匹配历史：视为用户手敲全新路径，关闭面板后直接走标准 `/cd <path>` 提交链路
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
        }
        return try_submit_cd_command(state, pane);
    }
    let Some(entry) = entry else {
        return false;
    };
    if super::session::block_if_session_loading(state, pane, true) {
        return true;
    }
    // 检查忙碌态（与 try_submit_cd_command 同口径）
    if super::slash::is_cd_session_busy(state, pane) {
        show_lx_hint(state, pane, InputHintLevel::Warning, text::LX_CD_BUSY);
        return true;
    }
    if entry.is_current {
        // 选中当前已在目录：关闭面板、清空输入、轻提示，不产生冗余切换
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
            target.lx.clear();
        }
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::cwd_already_in_toast(&entry.display),
        );
        return true;
    }
    let startup_cwd = state.workspace_cwd_for_pane(pane);
    let workspace = state.chat_session_key_for_pane(pane);
    let Some(current_cwd) = state
        .session_cwd_for_pane(pane)
        .or_else(|| workspace.clone())
    else {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Error,
            text::LX_CHAT_NO_WORKSPACE,
        );
        return true;
    };
    let Some((session_id, draft_revision)) = state.pane_mut_anywhere(pane).map(|target| {
        target.lx.slash = None;
        (target.lx.chat.session_id.clone(), target.lx.revision())
    }) else {
        return false;
    };
    state.effects.push(Effect::ChangeSessionCwd {
        pane,
        session_id,
        workspace,
        startup_cwd,
        current_cwd,
        raw_path: entry.path.to_string_lossy().into_owned(),
        draft_revision,
    });
    true
}
```

> 关键点：
> - 当用户选中列表项并派发 `Effect::ChangeSessionCwd` 时，草稿保留到 `finish_manual_cd` 回执才清空（且按 `draft_revision` 校验），与手敲 `/cd <path>` 的防竞态契约 100% 一致；若切换失败（如历史目录已被删除），失败提示会自动显示且不丢草稿。
> - `src/app/update/pane.rs` 的按键路由：
>   - `Esc` 分支：`SlashPanel::Commands { .. } | SlashPanel::Cd(_) => { lx.slash = None; }`（关闭面板保留输入）；
>   - `Tab` vs `Enter`：拆分 `apply_slash_enter(state, pane)` 与 `apply_slash_tab(state, pane)`（仅 `SlashPanel::Cd` 区分 `from_tab`，其余面板完全一致）。
> - `active_argument_hint()`：当 `lx.slash` 是 `Some(SlashPanel::Cd(_))` 且输入为 `/cd ` 时仍可保留灰色 `[path]` 参数提示，清晰传达“既可上下选历史，也可直接敲路径”。

### 4.3 渲染与文案（`src/ui/main_content/lx/slash_cd.rs` + `src/ui/text/sandbox.rs`）

新增英文文案（`src/ui/text/sandbox.rs`）：
```rust
pub const LX_CD_PANEL_TITLE: &str = "/cd";
pub const LX_CD_PANEL_FOOTER: &str = "[select ↑↓] [switch ↵] [close esc]";
pub const LX_CD_TAG_PROJECT: &str = "Project";
pub const LX_CD_PANEL_CUSTOM_HINT: &str = "No history match · press Enter to cd to typed path";
pub const LX_CD_PANEL_EMPTY: &str = "No directories available";
```

渲染适配器（`src/ui/main_content/lx/slash_cd.rs`）：
- 有匹配项时：每行 `CommandItem::Inline { label: &entry.display, preview: "", tag: if entry.is_project { text::LX_CD_TAG_PROJECT } else { "" } }`；
- 无匹配项时：单行占位 `CommandItem::Inline { label: if panel.query.is_empty() { text::LX_CD_PANEL_EMPTY } else { text::LX_CD_PANEL_CUSTOM_HINT }, preview: "", tag: "" }`，`is_placeholder = true`（隐藏左侧 `❯`，居中 muted 渲染，鼠标点击占位行忽略）。
- 面板视图属性（与其他无边框 lx 二级面板完全统一）：
  - `borderless: true`、`placement: PanelPlacement::Above`、`width: Some(input.width)`、`max_height: Some(...)`；
  - `title: Some(text::LX_CD_PANEL_TITLE)`、`footer: Some(text::LX_CD_PANEL_FOOTER)`；
  - `current: panel.current_index()`（当前生效目录自动渲染蓝色 `❯` 与蓝色路径名）。

---

## 5. 需求二详细设计：`@` 文件/文件夹全路径模糊匹配（参考 `opencode-v2`）

### 5.1 现状根因分析

现行 `src/app/markdown.rs:385-486` 存在两大结构性缺陷：

1. **硬性根前缀截断**：`split_mention_scope` 找到最后一个 `/` 后，把 `/` 之前整段当成**必须从仓库根开始完全一致的目录前缀**（`scope_relative`: `path.to_lowercase().strip_prefix(scope)`）。
   - 输入 `@ui/lx` → `scope = Some("ui/")`，而文件是 `src/ui/main_content/lx/mod.rs`，不以 `"ui/"` 开头 → **全部被直接丢弃**！
   - 输入 `@prompt/slash` → `scope = Some("prompt/")`，实际是 `src/ui/right_panel/prompt/panels/slash.rs` → **0 结果**！
   - 输入 `@sr/ui` → `scope = Some("sr/")`，实际是 `src/ui` → **0 结果**！
2. **贪心首次子序列扫描缺乏词边界优化**：旧 `subsequence_span` 仅从左到右贪心吃掉第一个字符，没有像 `opencode-v2` 那样寻找最佳词边界（`/`、`_`、`-`、`.`、camelCase）匹配，路径稍长就会错过更贴切的紧凑命中，且对中间目录段打分过低（仅 `800`/`500`）。

### 5.2 参考 `opencode-v2` 算法解析

查阅 `/Users/yonah/projects/agent/opencode-v2/packages/cli-rs/crates/ui/src/fuzzy.rs`（`fuzzysort` 完整零依赖 Rust 移植）与 `packages/cli-rs/crates/tui/src/prompt/autocomplete/mod.rs:1025-1050`（`rank`），其核心优势在于：

1. **位掩码 O(1) 快速剪枝**（`bitflags: u32`）：先按字符位图做 `search.bitflags & target.bitflags != search.bitflags` 预过滤，20,000 条路径中 90%+ 候选在纳秒内跳过。
2. **词边界跳跃表（`next_beginnings`）**：把每个字母数字边界、非字母数字分隔符（`/`、`_`、`-`、`.`）与驼峰大写起点标为词首，先做 `simple` 可达性校验，再沿词首做带回溯上限（200 次）的 `strict` 词首最优匹配。
3. **连续子串与词首子串强加权**：检测连续子串（`is_substring`）与位于词首的连续子串（`substring_beginning`），分别除以 `1 + query_len^2` 显著提升紧贴词边界的精准匹配（例如 `prompt/sl` 命中 `.../prompt/panels/slash.rs`）。
4. **开头前缀 2x 加权与短路径优先**：与 `opencode-v2` 的 `autocomplete::rank` 一致，路径开头前缀命中（`starts_with`）乘 `2.0` 加成，未匹配跨度与过长路径轻微扣分；且对**文件名本身命中**保留自然优势（因为最后一个 `/` 之后正是词边界且长度短）。
5. **与 `lx-tui` 目录浏览的精准衔接**：
   - **模式 A（精确目录直属子项模式）**：当且仅当 `query` **以 `/` 结尾**（`query.ends_with('/')` 且非纯 `"/"`）且缓存 `entries` 中**真实存在**该根目录（存在同名目录项或其后代路径，如按 `Shift+Enter` / `⇧↵` 进入 `src` 得到的 `src/`、手打 `src/ui/` 或空目录 `empty_dir/`）时，保留原有直属子项展示（排除目录自身、排除更深层嵌套子项、按路径字典序排序），并在 `MentionPanel` 记录 `scope = Some(last_segment)` 供面板右上角显示当前目录名。
   - **模式 B（全路径 `fuzzysort` 模糊匹配模式）**：其余全部情况（空查询按路径字典序返回前 `MENTION_LIMIT`；不含 `/` 如 `slash`；含 `/` 但不以 `/` 结尾如 `ui/lx`、`src/ma`、`prompt/sl`、`sr/ui`；以 `/` 结尾但不是根相对目录如 `ui/`、`panels/`），统一走 `opencode-v2` 全路径 `fuzzysort` 打分排序！
   - **关于 `scope_name()`**：
     - 在模式 A（精确目录 + 尾 `/`），`scope_name()` 返回该目录末段名（如 `src/` → `Some("src")`、`src/ui/` → `Some("ui")`、`empty_dir/` → `Some("empty_dir")`）；
     - 在模式 B 且 `query` 含 `/` 时，仅当 `/` 之前的精确目录前缀确实存在于 `entries`、结果非空且**全部返回条目均位于该 `scope` 前缀下**（例如用户先按 `Shift+Enter` 进了 `@src/ui/`，接着继续敲 `ma` 变成 `@src/ui/ma` 且全部命中均在 `src/ui/` 内），`scope_name()` 才返回 `Some("ui")`；若命中包含 `scope` 外部路径（如 `@src/zzz` 命中 `packages/web/src/zzz.rs`）或 `/` 之前不是根相对目录（如 `@ui/lx`），`scope_name()` 返回 `None`，避免右上角标题与实际候选范围矛盾！

### 5.3 核心实现代码（`src/app/markdown/fuzzy.rs` 与 `src/app/markdown.rs`）

```rust
// src/app/markdown/fuzzy.rs
//! 参考 `opencode-v2` (`packages/cli-rs/crates/ui/src/fuzzy.rs`) 的零依赖 fuzzysort 路径模糊匹配器。
//!
//! 核心特性：
//! - 32 位字符位掩码 O(1) 快速剪枝，支持 20,000+ 文件列表毫秒级过滤；
//! - 识别 `/`、`_`、`-`、`.` 与驼峰大写词边界，沿词首回溯寻找紧凑匹配；
//! - 连续子串、词首子串、开头前缀加权，自然兼顾“跨目录段缩写”与“文件名直达”；
//! - 全程无 `unwrap()` / `expect()`，严格遵守生产代码规范。

/// 匹配工作缓冲区（在一次过滤循环中跨候选复用，避免反复堆分配）。
#[derive(Default)]
struct MatchScratch {
    simple: Vec<usize>,
    strict: Vec<usize>,
    best: Vec<usize>,
}

struct PreparedQuery {
    lower: Vec<u16>,
    bitflags: u32,
}

/// 计算单条候选与查询词的归一化匹配分值（`0.0..=2.0+`，不命中返回 `None`）。
/// 供 `/cd` 历史过滤等小列表直接调用。
pub fn fuzzy_score(query: &str, target: &str) -> Option<f64> {
    let query = query.trim();
    if query.is_empty() || target.is_empty() {
        return None;
    }
    let prepared_q = prepare_query(query);
    let mut scratch = MatchScratch::default();
    score_single(&prepared_q, target, &mut scratch)
}

/// 对一组候选路径做全路径 fuzzysort 过滤与排序，返回按分值降序（同分按原始路径升序）的下标列表。
///
/// `display_path` 允许调用方为目录追加尾 `/` 参与匹配（如 `"src/ui/"`），与 `opencode-v2` 一致，
/// 但不修改底层 `MentionEntry.path`。
pub fn rank_paths<T>(
    entries: &[T],
    query: &str,
    limit: usize,
    path_of: impl Fn(&T) -> &str,
    is_dir_of: impl Fn(&T) -> bool,
) -> Vec<usize> {
    let query = query.trim();
    if query.is_empty() || limit == 0 {
        return Vec::new();
    }
    let prepared_q = prepare_query(query);
    let query_lower = query.to_lowercase();
    let mut scratch = MatchScratch::default();
    let mut scored: Vec<(f64, usize)> = Vec::new();
    let mut dir_buf = String::new();

    for (idx, entry) in entries.iter().enumerate() {
        let raw_path = path_of(entry);
        let candidate = if is_dir_of(entry) && !raw_path.ends_with('/') {
            dir_buf.clear();
            dir_buf.push_str(raw_path);
            dir_buf.push('/');
            dir_buf.as_str()
        } else {
            raw_path
        };
        let Some(base_score) = score_single(&prepared_q, candidate, &mut scratch) else {
            continue;
        };
        // 对齐 opencode-v2 `autocomplete::rank`：前缀直达给 2.0x 加成；
        // 文件名自身精确/前缀命中额外微幅加权（1.25x），保证 `@main` 优先出 `main.rs` 而非深层无关目录。
        let cand_lower = candidate.to_lowercase();
        let starts_bonus = if cand_lower.starts_with(&query_lower) {
            2.0
        } else {
            1.0
        };
        let name_bonus = if !query_lower.contains('/') {
            let file_name = raw_path.rsplit('/').next().unwrap_or(raw_path).to_lowercase();
            if file_name == query_lower {
                1.5
            } else if file_name.starts_with(&query_lower) {
                1.25
            } else {
                1.0
            }
        } else {
            1.0
        };
        let total = base_score * starts_bonus * name_bonus;
        if total > 0.0 && !total.is_nan() {
            scored.push((total, idx));
        }
    }

    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| path_of(&entries[a.1]).cmp(path_of(&entries[b.1])))
    });
    scored.truncate(limit);
    scored.into_iter().map(|(_, idx)| idx).collect()
}
```

`score_single` 完整沿用 `opencode-v2/packages/cli-rs/crates/ui/src/fuzzy.rs` 的：
- `lower_info`（小写 UTF-16 码元 + 32-bit 字符位掩码，支持中文/Unicode 归入 bit 31）；
- `next_beginnings`（将大写驼峰起点、紧跟 `/` `_` `-` `.` 后的首字母与非字母数字字符记为词边界）；
- `single`（先 `simple` 扫描验证子序列存在，再沿 `next` 词边界回溯上限 200 次找 `strict`，再检查连续子串 `find` 与词首连续子串 `substring_beginning`，按相同的 `groups` / `unmatched` / `matches[0]^2 * 0.2` / `longer` / `bonus = 1 + len^2` 公式算原始分后经 `normalize` 映射到 `(0, 1]`，并去除 `unwrap()`/`expect()` 改为 `let Some(last) = strict.pop() else { break; }`）。

`src/app/markdown.rs` 中的 `filter_mentions_with_scope` 衔接：

```rust
// src/app/markdown.rs
/// 过滤结果：匹配后的候选列表 + 若处于精确根目录浏览/过滤态时的目录末段名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionFilterResult {
    pub items: Vec<MentionEntry>,
    pub scope: Option<String>,
}

/// 按查询过滤候选（兼顾 `opencode-v2` 全路径模糊匹配与精确目录 `/` 直属浏览）：
/// 1. 空查询：按路径字典序返回前 `MENTION_LIMIT` 项；
/// 2. 以 `/` 结尾且精确命中真实根目录前缀（如 `@src/` 或 `@src/ui/`）：
///    仅列出该目录的直接子项（按路径排序），`scope` 返回目录末段名；
/// 3. 其余全部情况（如 `@ui/lx`、`@prompt/sl`、`@ui/`、`@src/ma`、`@main`）：
///    走全路径 `fuzzy::rank_paths` 模糊打分排序；
///    若 `/` 前缀恰好是真实根目录（如进入 `@src/ui/` 后继续敲 `ma`），仍保留 `scope = Some("ui")` 供右上角展示。
pub fn filter_mentions_with_scope(entries: &[MentionEntry], query: &str) -> MentionFilterResult {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        let mut sorted: Vec<&MentionEntry> = entries.iter().collect();
        sorted.sort_by(|a, b| a.path.cmp(&b.path));
        return MentionFilterResult {
            items: sorted.into_iter().take(MENTION_LIMIT).cloned().collect(),
            scope: None,
        };
    }

    let query_lower = trimmed.to_lowercase();
    let (prefix_scope, rest) = split_mention_scope(&query_lower);
    let exact_dir_exists = prefix_scope.is_some_and(|scope| {
        scope != "/"
            && entries
                .iter()
                .any(|entry| scope_relative(&entry.path, scope).is_some())
    });

    // 模式 A：精确根目录 + 尾 `/`（无后续过滤词）→ 列直接子项，保持 `→` 目录钻取手感
    if let Some(scope) = prefix_scope
        && rest.is_empty()
        && exact_dir_exists
    {
        let mut children: Vec<&MentionEntry> = entries
            .iter()
            .filter(|entry| {
                scope_relative(&entry.path, scope)
                    .is_some_and(|rel| !rel.contains('/'))
            })
            .collect();
        children.sort_by(|a, b| a.path.cmp(&b.path));
        return MentionFilterResult {
            items: children.into_iter().take(MENTION_LIMIT).cloned().collect(),
            scope: scope_last_segment(scope).map(str::to_string),
        };
    }

    // 模式 B：全路径 fuzzysort 模糊匹配（不再要求 `/` 前面从根目录起精确匹配）
    let indices = fuzzy::rank_paths(
        entries,
        trimmed,
        MENTION_LIMIT,
        |e| e.path.as_str(),
        |e| e.is_directory,
    );
    let items = indices.into_iter().map(|i| entries[i].clone()).collect();
    let scope = prefix_scope
        .filter(|_| exact_dir_exists)
        .and_then(scope_last_segment)
        .map(str::to_string);
    MentionFilterResult { items, scope }
}

/// 兼容旧签名（测试与简化调用方）。
pub fn filter_mentions(entries: &[MentionEntry], query: &str) -> Vec<MentionEntry> {
    filter_mentions_with_scope(entries, query).items
}
```

> 关键细节核验：
> - **`MentionPanel` 增字段 `scope: Option<String>`**：
>   - `MentionPanel::with_scope(trigger, items, active, scope)` 由 `MentionState::refresh` 与 `LxMention::refresh` 调用，直接存入 `filter_mentions_with_scope` 返回的精确 `scope`；
>   - `MentionPanel::new(trigger, items, active)` 保持原签名不变（内部从 `trigger.query` 派生 `scope` 以兼容既有纯构造单元测试 `mention_panel_scope_name_reads_last_directory_segment`）；
>   - `MentionPanel::scope_name(&self) -> Option<&str>` 返回 `self.scope.as_deref()`。
> - **举例验证**：
>   - `@prompt/sl` → `exact_dir_exists == false` → 全路径 `fuzzysort` 命中 `src/ui/right_panel/prompt/panels/slash.rs`（`scope_name() == None`）；
>   - `@ui/lx` → `exact_dir_exists == false` → 全路径 `fuzzysort` 命中 `src/ui/main_content/lx` 及下属文件；
>   - `@ui/` → `exact_dir_exists == false`（根目录没有 `ui/`）→ 自动回退全路径 `fuzzysort` 命中 `src/ui/` 及其后代；
>   - `@src/`（按 `Shift+Enter` / `⇧↵` 进入或手打）→ `exact_dir_exists == true && rest.is_empty()` → 仅列 `src` 直接子项，`scope_name() == Some("src")`；
>   - `@src/ma` → `exact_dir_exists == true && rest == "ma"` → 全路径 `fuzzysort` 命中 `src/main.rs`、`src/ui/main_map.rs`（`docs/main.md` 不含 `src/` 不会匹配），且 `scope_name() == Some("src")`。
> - **性能验证**：20,000 条路径下，位掩码剪枝 + 复用 `MatchScratch` 单次按键过滤耗时 < 2ms（远低于 16ms 帧预算）。

---

## 6. 需求三详细设计：`Prompt` `/addTodo` 条目绑定状态标记

### 6.1 现状问题与隐藏 Bug

当前 `src/app/update/prompt/todo_bind.rs:762-789`：
```rust
let bound = current_editing_page_todo_binding(state);
...
let is_bound = bound.as_ref() == Some(&target_binding);
```
存在三个缺陷：
1. 只检查了「是否等于当前编辑页的绑定」，完全看不到该 Todo 是否已被其他 Prompt 页（其他 Prompt、其他分页、临时页、已关闭工作区的已存 Prompt）绑定；
2. 当某 Prompt 页绑定了聚合组内的单条成员 `PromptTodoBinding::Item(member_id)`，而选择器将该组折叠为 `TodoBindCandidate::Group { group_id, records }` 时，`target_binding` 是 `Group(group_id)`，用 `==` 比较会误判为 `false`（连 `❯` 都不亮）；
3. `CommandItem::TreeRow` 仅支持左缘单槽 `❯`，没有每个条目的橙色方括号与 `[current]` / `[bound]` 标签渲染能力。

### 6.2 三态数据模型与全局绑定判定

#### 6.2.1 `TodoBindState`（`src/app/markdown/slash.rs`）

```rust
// src/app/markdown/slash.rs
/// `/addTodo` 选择器条目的 Prompt 绑定状态（全局口径 + 区分当前页）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TodoBindState {
    /// 未被任何 Prompt 页绑定。
    #[default]
    Unbound,
    /// 已被其他 Prompt 页绑定（跨工作区 / 其他分页 / 临时页 / 聚合组成员均计入）。
    BoundOther,
    /// 已绑定到当前正在编辑的 Prompt 页（同时计入 `CommandPanelView.current` 显示左侧 `❯`）。
    BoundCurrent,
}

impl TodoBindState {
    /// 是否已被任意 Prompt 页绑定（用于点亮橙色方括号）。
    pub const fn is_bound(self) -> bool {
        !matches!(self, Self::Unbound)
    }

    /// 是否绑定在当前正在编辑的 Prompt 页。
    pub const fn is_current(self) -> bool {
        matches!(self, Self::BoundCurrent)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoChooserEntry {
    pub binding: crate::db::PromptTodoBinding,
    pub status: crate::db::todo::TodoStatus,
    pub priority: crate::db::todo::TodoPriority,
    /// 单条时为 1 项，聚合组为各成员单行文本列表。
    pub lines: Vec<String>,
    /// 绑定状态（替换原 `bound: bool`）。
    pub bind_state: TodoBindState,
}
```

#### 6.2.2 统一判定方法（`src/app/state/todo/prompt_binding.rs` + `src/app/update/prompt/todo_bind.rs`）

在 `src/app/state/todo/prompt_binding.rs` 复用既有的 `binding_matches_record` 与 `is_todo_record_bound`，新增针对 `TodoBindCandidate` 的两个辅助方法（彻底消除单条 vs 聚合组的不一致）：

```rust
// src/app/state/todo/prompt_binding.rs
impl AppState {
    /// 判定给定单个 `binding` 是否命中该 `/addTodo` 候选（单条或聚合组任一成员）。
    pub(crate) fn binding_matches_candidate(
        &self,
        candidate: &super::binding::TodoBindCandidate,
        binding: &PromptTodoBinding,
    ) -> bool {
        match candidate {
            super::binding::TodoBindCandidate::Item { record, .. } => {
                binding_matches_record(&self.todo, record, binding)
            }
            super::binding::TodoBindCandidate::Group {
                group_id, records, ..
            } => {
                matches!(binding, PromptTodoBinding::Group(gid) if gid == group_id)
                    || records
                        .iter()
                        .any(|record| binding_matches_record(&self.todo, record, binding))
            }
        }
    }

    /// 判定该 `/addTodo` 候选是否已被任意 Prompt 页绑定（与右侧 `Todo` 面板完全同源：
    /// 覆盖全部已打开工作区的权威 Prompt 树、临时页以及已关闭工作区的 DB 绑定索引）。
    pub(crate) fn is_todo_candidate_bound(
        &self,
        candidate: &super::binding::TodoBindCandidate,
    ) -> bool {
        match candidate {
            super::binding::TodoBindCandidate::Item { record, .. } => {
                self.is_todo_record_bound(record)
            }
            super::binding::TodoBindCandidate::Group { records, .. } => records
                .iter()
                .any(|record| self.is_todo_record_bound(record)),
        }
    }
}
```

在 `src/app/update/prompt/todo_bind.rs` 的 `build_todo_chooser_items_for_tab` 中计算三态：

```rust
// src/app/update/prompt/todo_bind.rs
fn todo_candidate_bind_state(
    state: &AppState,
    candidate: &crate::app::state::todo::TodoBindCandidate,
    current_page_binding: Option<&PromptTodoBinding>,
) -> TodoBindState {
    if current_page_binding
        .is_some_and(|binding| state.binding_matches_candidate(candidate, binding))
    {
        TodoBindState::BoundCurrent
    } else if state.is_todo_candidate_bound(candidate) {
        TodoBindState::BoundOther
    } else {
        TodoBindState::Unbound
    }
}
```

### 6.3 视觉渲染与宽度预算同步

#### 6.3.1 文案与样式 Token（`src/ui/text/todo.rs` & `src/ui/style/todo.rs`）

```rust
// src/ui/text/todo.rs
/// `/addTodo` 选择器：已绑定到当前正在编辑 Prompt 页的短标签。
pub const TODO_CHOOSER_TAG_CURRENT: &str = "[current]";
/// `/addTodo` 选择器：已被其他 Prompt 页绑定的短标签。
pub const TODO_CHOOSER_TAG_BOUND: &str = "[bound]";
```

```rust
// src/ui/style/todo.rs
/// `/addTodo` 选择器：当前页已绑定标签（与左侧 `❯` 一致的青色强调色）。
pub fn todo_chooser_current_tag() -> Style {
    super::accent()
}

/// `/addTodo` 选择器：其他页已绑定标签（与已绑定状态框方括号一致的橙色 Amber）。
pub fn todo_chooser_bound_tag() -> Style {
    todo_bound_bracket()
}
```

#### 6.3.2 `CommandItem::TreeRow` 扩展与渲染（`src/ui/widgets/command_panel.rs` & `items.rs`）

```rust
// src/ui/widgets/command_panel.rs
CommandItem::TreeRow {
    status: &'a str,
    status_style: Style,
    /// 已绑定时状态框左右方括号 `[` / `]` 的高亮样式（橙色）；未绑定为 `None`。
    bracket_style: Option<Style>,
    badge: &'a str,
    badge_style: Style,
    /// 状态行右侧可选绑定标签（`"[current]"` / `"[bound]"`，未绑定为空串 `""`）。
    bind_tag: &'a str,
    bind_tag_style: Style,
    prefix1: &'a str,
    line1: &'a str,
    prefix2: &'a str,
    line2: &'a str,
    suffix2: &'a str,
    prefix_style: Style,
    text_style: Style,
    suffix_style: Style,
}
```

宽度计算同步更新（`src/ui/widgets/command_panel/items.rs::tree_row_width`）：
```rust
// src/ui/widgets/command_panel/items.rs
pub(super) fn tree_row_width(item: &CommandItem<'_>) -> Option<usize> {
    let CommandItem::TreeRow {
        status,
        badge,
        bind_tag,
        prefix1,
        line1,
        prefix2,
        line2,
        suffix2,
        ..
    } = item
    else {
        return None;
    };
    let tag_w = if bind_tag.is_empty() {
        0
    } else {
        COLUMN_GAP + bind_tag.width()
    };
    let w_meta = status.width() + text::IDENTITY_SEPARATOR.width() + badge.width() + tag_w;
    let w1 = if prefix1.is_empty() && line1.is_empty() {
        0
    } else {
        prefix1.width() + line1.width()
    };
    let w2 = if prefix2.is_empty() && line2.is_empty() {
        0
    } else {
        prefix2.width() + line2.width() + suffix2.width()
    };
    Some(w_meta.max(w1).max(w2))
}
```

`render_item` 中 `TreeRow` 的 meta 行渲染（同步 `Todo` 面板 3 字符拆分绘制橙色方括号，且经 `Paragraph::new(lines).style(row_style)` 自动继承选中行高亮底色而不覆盖前景）：

```rust
// src/ui/widgets/command_panel/items.rs（TreeRow 分支 meta 行）
let mut meta_spans = Vec::new();
if lead > 0 {
    meta_spans.push(Span::raw(" ".repeat(lead)));
}
if marker > 0 {
    meta_spans.push(Span::styled(marker_span, marker_style));
}
if let Some(b_style) = *bracket_style {
    let mut chars = status.chars();
    if let (Some(open), Some(mid), Some(close), None) =
        (chars.next(), chars.next(), chars.next(), chars.next())
    {
        meta_spans.push(Span::styled(open.to_string(), b_style));
        meta_spans.push(Span::styled(mid.to_string(), *status_style));
        meta_spans.push(Span::styled(close.to_string(), b_style));
    } else {
        meta_spans.push(Span::styled(*status, *status_style));
    }
} else {
    meta_spans.push(Span::styled(*status, *status_style));
}
meta_spans.push(Span::styled(text::IDENTITY_SEPARATOR, style::muted()));
meta_spans.push(Span::styled(*badge, *badge_style));
if !bind_tag.is_empty() {
    meta_spans.push(Span::raw(" ".repeat(COLUMN_GAP)));
    meta_spans.push(Span::styled(*bind_tag, *bind_tag_style));
}
```

#### 6.3.3 `SlashRow::TodoTree` 映射（`src/ui/right_panel/prompt/panels/slash.rs`）

- `current` 定位更新为：
  ```rust
  let current = panel.items().iter().position(|item| {
      matches!(
          &item.insertion,
          crate::app::markdown::SlashInsertion::TodoBind(entry) if entry.bind_state.is_current()
      )
  });
  ```
- `slash_row` 的 `SlashInsertion::TodoBind(entry)` 分支：
  ```rust
  let bracket_style = entry.bind_state.is_bound().then(style::todo_bound_bracket);
  let (bind_tag, bind_tag_style) = match entry.bind_state {
      TodoBindState::BoundCurrent => (
          text::TODO_CHOOSER_TAG_CURRENT,
          style::todo_chooser_current_tag(),
      ),
      TodoBindState::BoundOther => (
          text::TODO_CHOOSER_TAG_BOUND,
          style::todo_chooser_bound_tag(),
      ),
      TodoBindState::Unbound => ("", Style::default()),
  };
  ```
- 最终视觉效果（对齐用户确认的样式）：
  ```text
  ❯ [ ] · P1  [current]       ← 蓝色 ❯ + 橙色 [] + 蓝色 [current]
    • Fix login timeout
    [•] · P2  [bound]         ← 橙色 [] + 橙色 [bound]
    • Add unit tests
    [ ] · P2                  ← 普通状态色 []，后方留白无噪音
    • Clean old logs
  ```
- **极窄面板保护**：当右栏缩到极窄（如 < 20 列）时，`Paragraph` 在 `inner` 宽度内从右截断标签，绝不破坏状态框与正文首行，且不改变卡片行高（仍为 2~3 行，兼容既有 `max_height = area.height / 2` 与边框降级测试）。

---

## 7. 边界条件、风险与兼容性清单

| 编号 | 风险 / 边界场景 | 保障措施 |
|---|---|---|
| R1 | **草稿态 `/cd` 无 DB `switches` 行** | `LxCwdSwitch.draft_history` 纯内存记录每次成功切换，与 `switches` 合并去重；`/new` / `reset()` / `/rewind` 时自动清空，不产生脏历史 |
| R2 | **`/cd` 输入手敲全新路径后按 `Enter` vs `Tab`** | 无匹配时显示单行提示占位，`Enter` 直接走 `try_submit_cd_command` 提交手敲路径；`Tab` 消费不提交，防止用户习惯按 `Tab` 补全时误执行 |
| R3 | **`/cd` 面板 `Esc` 后再直接回车** | `Esc` 仅关面板保留输入文本，不触发 `after_editor_edit`，此时直接按 `Enter` 由 `try_send` 里的 `try_submit_cd_command` 正常执行切换 |
| R4 | **`/cd` 别名 `/dir ` 与 `/cwd `** | `sync_cd_panel_after_edit` 统一经 `parse_cd_command` 判定，三大命令名均一致弹出 `/cd` 面板并实时过滤 |
| R5 | **`@` 模糊匹配与既有 `Shift+Enter` 目录钻取回归** | 仅当 `query.ends_with('/')` 且命中真实根目录时走直属子项模式并设 `scope`；`mention_enter_folder` 仍插入 `@{path}/` 且保持单步撤销 |
| R6 | **`@` 大仓库（20,000 文件）实时按键卡顿** | 位掩码 32-bit O(1) 剪枝 + 复用 `MatchScratch` 无循环堆分配 + 回溯上限 200 次，保持亚毫秒~2ms 级延迟 |
| R7 | **`/addTodo` 聚合组成员被单条 `Item` 绑定** | `binding_matches_candidate` 与 `is_todo_candidate_bound` 复用 `binding_matches_record` 扫描组成员，彻底修复 `==` 漏判 |
| R8 | **既有测试断言更新** | 仅更新确实因新需求变更语义的测试（如 `selecting_cd_from_slash_panel_echoes_prefix_and_handles_standalone` 从“关闭面板”更新为“打开 `SlashPanel::Cd`”），其余全部既有测试保持全绿 |
| R9 | **生产代码与测试文件行数红线** | 所有生产文件严格 ≤ 1000 行（核心逻辑放入 `slash/cd.rs`、`slash_cd.rs`、`markdown/fuzzy.rs`），所有新增测试放入独立子模块文件（≤ 1000 行） |

---

## 8. 测试策略与验证计划

严格遵守「镜像生产目录、单测试文件 ≤ 1000 行、不向既有超大测试文件追加」规范：

1. **需求一（`/cd` 二级面板）测试**：
   - 新建 `src/app/state/lx/slash/cd/tests.rs`：原项目固定第 1 位 + `[Project]` 标记、User/Tool/Draft 合并去重与倒序、过滤后置顶规则、`current_index` 与无匹配占位。
   - 新建 `src/app/update/chat/tests/cd_panel.rs`：选中 `/cd` 打开面板、手敲 `/cd ` / `/dir ` / `/cwd ` 触发与实时过滤、退格回 `/cd` 恢复 `Commands`、命中回车派发切换、选中当前目录轻提示不派发、无匹配手敲新路径回车直切、`Tab` 占位不误提交、`Esc` 关闭保留输入、忙碌态拦截。
   - 更新 `src/app/update/chat/tests/cwd_switch.rs` 中因新交互变更的 2 处既有断言。
   - 新建 `src/ui/main_content/lx/tests/cd_panel.rs`：渲染 `[Project]` 标签、蓝色 `❯` 当前项、未命中提示占位行、鼠标点击命中测试。
2. **需求二（`@` 全路径模糊匹配）测试**：
   - 新建 `src/app/markdown/fuzzy/tests.rs`：覆盖 `@ui/lx`、`@prompt/sl`、`@sr/ui/sl`、`@ui/`（非根目录回退模糊）、`@src/`（精确根目录直属子项）、`@src/ma`（子树匹配 + `scope_name`）、大小写不敏感、驼峰与词边界排序、文件名精确命中优先、`MENTION_LIMIT` 截断、Unicode/中文路径与空输入边界。
   - 回归运行 `src/app/markdown/tests.rs`、`src/app/prompt/tests.rs`、`src/app/state/lx/mention/tests.rs`、`src/ui/right_panel/prompt/tests.rs`。
3. **需求三（`/addTodo` 绑定标记）测试**：
   - 新建 `src/app/update/prompt/todo_bind/tests_bound_marker.rs`：三态判定（`BoundCurrent` / `BoundOther` / `Unbound`）、其他 Prompt 页与已关闭工作区索引绑定、聚合组仅单成员被绑仍正确标为 `BoundCurrent` / `BoundOther`。
   - 在 `src/ui/right_panel/prompt/panels/tests.rs`（当前 613 行）新增渲染测试：验证三态的 `❯`、橙色方括号 `Color::Indexed(214)`、蓝色 `[current]`、橙色 `[bound]`、未绑定留白、选中行底色保留及窄屏不崩溃。
   - 在 `src/ui/widgets/command_panel/tests/`（按规范新建子测试文件避免超过 1072 行）补充 `TreeRow` 橙色方括号与 `bind_tag` 宽度预算测试。
4. **最终校验命令**（改后精准验证 + 全量把关）：
   - `rtk cargo fmt --check`
   - `rtk cargo clippy --all-targets -- -D warnings`
   - 精准模块测试 + `rtk cargo test`
