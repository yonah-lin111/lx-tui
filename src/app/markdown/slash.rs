//! 斜杠命令：触发识别、内置/自定义候选过滤、插入内容与面板状态。

use super::blocks::BlockContext;
use super::template::{parse_template_end_line, parse_template_start_line};
use super::{line_end, line_start, open_fence};

/// 斜杠模板命令标识；面板展示短名，模板块使用长名。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlashCommandId {
    Add,
    Bug,
    Common,
    Refactor,
    Style,
}

impl SlashCommandId {
    /// 全部内置命令（面板候选顺序）。
    pub const ALL: [SlashCommandId; 5] = [
        SlashCommandId::Add,
        SlashCommandId::Bug,
        SlashCommandId::Common,
        SlashCommandId::Refactor,
        SlashCommandId::Style,
    ];

    /// 面板短名（不含 `/`）。
    pub fn short_name(self) -> &'static str {
        match self {
            SlashCommandId::Add => "add",
            SlashCommandId::Bug => "bug",
            SlashCommandId::Common => "common",
            SlashCommandId::Refactor => "refactor",
            SlashCommandId::Style => "style",
        }
    }

    /// 长别名，同时是模板块命令名（不含 `/`）。
    pub fn long_name(self) -> &'static str {
        match self {
            SlashCommandId::Add => "addTemplate",
            SlashCommandId::Bug => "bugTemplate",
            SlashCommandId::Common => "commonTemplate",
            SlashCommandId::Refactor => "refactorTemplate",
            SlashCommandId::Style => "styleTemplate",
        }
    }

    /// 由命令名解析（兼容短名与长名）；未知命令返回 None。
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|id| id.short_name() == name || id.long_name() == name)
    }
}

/// 斜杠命令触发：`line_start..line_end` 为命令行范围，`query` 为 `/` 与光标之间的输入。
/// 普通命令整行替换；补充块只清 `/` + query，保留行内其他内容（如粘贴 chip）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashTrigger {
    pub line_start: usize,
    pub line_end: usize,
    pub cursor: usize,
    pub query: String,
}

/// 解析光标处的斜杠命令触发：整行仅有前导空格/制表符、`/` 与命令字符，且光标在行尾。
///
/// 未闭合围栏内不触发；模板块内允许触发（`/gitWorkTree` 需要在块内绑定），
/// 可见候选按作用域过滤（内置模板与模板块命令仅在块外，模板作用域 Markdown
/// 仅在块内）。
pub fn slash_trigger(text: &str, cursor: usize) -> Option<SlashTrigger> {
    if cursor > text.len() || !text.is_char_boundary(cursor) {
        return None;
    }
    let start = line_start(text, cursor);
    let end = line_end(text, cursor);
    if cursor != end {
        return None;
    }
    let line = &text[start..end];
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let query = line[indent..].strip_prefix('/')?;
    if !query
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return None;
    }
    if open_fence(&text[..start]).is_some() {
        return None;
    }
    Some(SlashTrigger {
        line_start: start,
        line_end: end,
        cursor,
        query: query.to_string(),
    })
}

/// `/gitWorkTree` 选中后的命令行回显文本：先把整行换成规范命令文本，再打开二级选择器
/// （对齐 lx-agent 选择型命令：回显命令文本后打开二级面板）。末尾保留一个空格：该行不再是
/// 命令触发（`slash_trigger` 只认纯命令字符），选择器关闭后命令行保持惰性、不会重新弹面板。
pub const WORKTREE_COMMAND_LINE: &str = "/gitWorkTree ";
/// `/addTodo` 选中后的命令行回显文本；后续输入的关键词直接用于过滤今日 Todo 候选。
pub const TODO_COMMAND_LINE: &str = "/addTodo ";

/// 按查询过滤候选：内置命令 + 自定义命令 + `/gitWorkTree`。
///
/// 可见范围由块上下文与本页是否已有 `&&&` 决定：内置模板命令与自定义 `AgentBlock`
/// 仅在普通正文且本页尚无 `&&&` 时出现；`/supplement` 与自定义 `SuppleBlock` 任意位置
/// 可见（页内存在未闭合块时隐藏）；`/gitWorkTree` 仅在 `&&&`/`+++` 内且有 git 元数据时出现。
/// globally 作用域的自定义 Markdown 任意位置出现，template 作用域仅在 `&&&`/`+++` 内。
/// 空查询返回全部，排序稳定按打分降序，同分内置优先。
pub fn slash_filter(custom: &[SlashItem], context: SlashContext, query: &str) -> Vec<SlashItem> {
    let query = query.to_lowercase();
    let mut candidates: Vec<SlashItem> = Vec::new();
    match context.context {
        BlockContext::Normal => {
            if !context.template_present {
                candidates.extend(SlashCommandId::ALL.into_iter().map(SlashItem::builtin));
            }
            if !context.unclosed_block {
                candidates.push(SlashItem::builtin_supplement());
            }
            candidates.push(SlashItem::todo());
            if context.page_todo_bound {
                candidates.push(SlashItem::remove_todo());
            }
        }
        BlockContext::Template | BlockContext::Supple => {
            candidates.push(SlashItem::builtin_title());
            if !context.unclosed_block {
                candidates.push(SlashItem::builtin_supplement());
            }
            if context.worktree_available {
                candidates.push(SlashItem::worktree());
            }
            candidates.push(SlashItem::todo());
            if context.page_todo_bound {
                candidates.push(SlashItem::remove_todo());
            }
        }
    }
    candidates.extend(
        custom
            .iter()
            .filter(|item| match &item.insertion {
                // 完整 `&&&` 模板块：仅在块外且本页尚无 `&&&` 时插入。
                SlashInsertion::AgentBlock { .. } => {
                    context.context == BlockContext::Normal && !context.template_present
                }
                // 完整 `+++` 补充块：任意位置可见（确认时插到下一个块之前；无下一个块时追加到固定落点）；
                // 页内存在未闭合块时隐藏，避免新块被吞进未闭合块内部。
                SlashInsertion::SuppleBlock { .. } => !context.unclosed_block,
                // template 作用域的 Markdown：仅在 `&&&`/`+++` 内。
                SlashInsertion::Raw(_) => match item.scope {
                    SlashScope::Global => true,
                    SlashScope::Template => {
                        matches!(
                            context.context,
                            BlockContext::Template | BlockContext::Supple
                        )
                    }
                },
                _ => false,
            })
            .cloned(),
    );
    let mut scored: Vec<(u32, usize, SlashItem)> = candidates
        .into_iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let score = slash_score(&item, &query);
            (score > 0).then_some((score, index, item))
        })
        .collect();
    scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    scored.into_iter().map(|(_, _, item)| item).collect()
}

/// 短名优先的模糊打分；分层与数值对齐 `mention_score`（文件名优先）：
/// 精确 > 短名前缀 > 长名前缀 > 短名包含 > 短名子序列 > 长名包含 > 长名子序列。
pub(super) fn slash_score(item: &SlashItem, query: &str) -> u32 {
    if query.is_empty() {
        return 1;
    }
    let short = item.name.to_lowercase();
    let long = item.preview.to_lowercase();
    if short == query {
        return 5000;
    }
    if !long.is_empty() && long == query {
        return 4000;
    }
    if short.starts_with(query) {
        return 3000;
    }
    if !long.is_empty() && long.starts_with(query) {
        return 2000;
    }
    if short.contains(query) {
        return 1800;
    }
    if let Some(span) = super::subsequence_span(&short, query) {
        return 1200.max(1500_u32.saturating_sub(span * 10));
    }
    if !long.is_empty() && long.contains(query) {
        return 800;
    }
    if !long.is_empty()
        && let Some(span) = super::subsequence_span(&long, query)
    {
        return 100.max(500_u32.saturating_sub(span));
    }
    0
}

/// 自定义模板块正文：`&&& <name> --start` + `{title: …}` 标题占位行 + 正文
/// + 底部空行 + `&&& <name> --end`。
///
/// 正文若自带完整块结构会先规范化，避免嵌套起止行；光标偏移落在标题占位符的
/// `}` 之前；标题缺省时值为空。
pub fn agent_block_content(command: &str, title: Option<&str>, body: &str) -> (String, usize) {
    // 标题值不得含花括号，否则 {title: …} 行不可解析。
    let title = title.unwrap_or_default().trim().replace(['{', '}'], "");
    let title = title.as_str();
    let body = normalize_block_body(body);
    // 标题行与正文之间固定空一行（渲染为块边框分割线，与 `{wt:}` 上方一致）；
    // 正文与结束行之间固定空一行（块底部留白，正文为空时与标题下空行合并为一行）。
    let content = if body.is_empty() {
        format!("&&& {command} --start\n{{title: {title}}}\n\n&&& {command} --end")
    } else {
        format!("&&& {command} --start\n{{title: {title}}}\n\n{body}\n\n&&& {command} --end")
    };
    let cursor = title_cursor(&content);
    (content, cursor)
}

/// 内置补充块正文（`/supplement`）。
pub const SUPPLEMENT_COMMAND: &str = "supplement";

const SUPPLEMENT_BODY: &str =
    "## Supplementary Requirements\n\n- Reference: \n- Requirements: \n  - \n- Notes: \n  - ";

/// 补充块规范正文：`+++ <name> --start` + 标题行 + 空行 + 正文 + 底部空行
/// + `+++ <name> --end`。
///
/// 光标偏移落在标题占位符的 `}` 之前；标题缺省时值为空。
pub fn supple_block_content(command: &str, title: Option<&str>, body: &str) -> (String, usize) {
    let title = title.unwrap_or_default().trim().replace(['{', '}'], "");
    let body = body.trim_end();
    let content = if body.is_empty() {
        format!("+++ {command} --start\n{{title: {title}}}\n\n+++ {command} --end")
    } else {
        format!("+++ {command} --start\n{{title: {title}}}\n\n{body}\n\n+++ {command} --end")
    };
    let cursor = title_cursor(&content);
    (content, cursor)
}

/// 候选命令的插入内容与光标偏移；补充块由 `Prompt::insert_supple_block` 决定落点。
/// 选择器条目与占位行返回 None。
pub fn slash_insertion(item: &SlashItem) -> Option<(String, usize)> {
    match &item.insertion {
        SlashInsertion::BuiltinTemplate(id) => {
            let (content, cursor) = slash_template_content(*id);
            Some((content.to_string(), cursor))
        }
        SlashInsertion::DocsBuiltin(id) => Some(super::docs_slash_content(*id)),
        SlashInsertion::Raw(body) => Some((body.clone(), body.len())),
        SlashInsertion::AgentBlock {
            command,
            title,
            body,
        } => Some(agent_block_content(command, title.as_deref(), body)),
        SlashInsertion::SuppleBlock {
            command,
            title,
            body,
        } => Some(supple_block_content(command, title.as_deref(), body)),
        SlashInsertion::WorktreeChooser
        | SlashInsertion::WorktreeBinding { .. }
        | SlashInsertion::TodoChooser
        | SlashInsertion::TodoBind(_)
        | SlashInsertion::RemoveTodo
        | SlashInsertion::Placeholder
        | SlashInsertion::GenerateBlockTitle => None,
    }
}

/// 规范化粘贴/输入的自定义模板块文本。
///
/// 完整的 `&&& x --start … &&& x --end` 保持单一配对；仅起点行时补结束行；
/// 完全无块结构时整体作为块正文。返回正文（不含起止行），由插入侧重新包壳。
pub fn normalize_block_body(body: &str) -> String {
    let lines: Vec<&str> = body.trim().split('\n').collect();
    let start = lines.first().copied().unwrap_or_default();
    if parse_template_start_line(start).is_none() {
        return body.trim().to_string();
    }
    let end = lines.last().copied().unwrap_or_default();
    let (from, to) = if lines.len() >= 2 && parse_template_end_line(end).is_some() {
        (1, lines.len() - 1)
    } else {
        (1, lines.len())
    };
    // 正文自带的标题行剥离，由插入侧重新包壳，避免出现两行标题；空白由 trim 处理。
    let from = if lines
        .get(from)
        .is_some_and(|line| super::template::is_title_line(line))
    {
        from + 1
    } else {
        from
    };
    // 尾部的绑定行同样剥离（重新包壳后绑定由 `/gitWorkTree` 重写）。
    let mut to = to;
    let last = |index: usize| {
        index
            .checked_sub(1)
            .and_then(|index| lines.get(index).copied())
    };
    if last(to).is_some_and(|line| super::template::parse_worktree_line(line).is_some())
        && to > from
    {
        to -= 1;
    }
    lines[from.min(to)..to].join("\n").trim_end().to_string()
}

/// 标准模板文本与光标偏移（偏移相对模板起点，落在 `{title: }` 的 `}` 之前）。
///
/// 标题占位符独立成行（`--start` 的下一行行首），避免与起止行标记和操作按钮挤在一行。
pub fn slash_template_content(id: SlashCommandId) -> (&'static str, usize) {
    let content = match id {
        SlashCommandId::Add => ADD_TEMPLATE,
        SlashCommandId::Bug => BUG_TEMPLATE,
        SlashCommandId::Common => COMMON_TEMPLATE,
        SlashCommandId::Refactor => REFACTOR_TEMPLATE,
        SlashCommandId::Style => STYLE_TEMPLATE,
    };
    (content, title_cursor(content))
}

const ADD_TEMPLATE: &str = "&&& addTemplate --start\n{title: }\n\n# Add Requirement\n\n- Reference: \n- Location: \n- Description: \n- Requirements: \n  - \n- Notes: \n  - \n\n&&& addTemplate --end";

const BUG_TEMPLATE: &str = "&&& bugTemplate --start\n{title: }\n\n# Fix Bug\n\n- Reference: \n- Location: \n- Description: \n- Reproduction: \n- Requirements: \n  - \n- Expectations: \n- Notes: \n  - \n\n&&& bugTemplate --end";

const COMMON_TEMPLATE: &str = "&&& commonTemplate --start\n{title: }\n\n# Execute Task\n\n- Reference: \n- Location: \n- Requirements: \n  - \n- Expectations: \n- Notes: \n  - \n\n&&& commonTemplate --end";

const REFACTOR_TEMPLATE: &str = "&&& refactorTemplate --start\n{title: }\n\n# Refactor Feature\n\n- Reference: \n- Location: \n- Goal: \n- Requirements: \n  - \n- Notes: \n  - \n\n&&& refactorTemplate --end";

const STYLE_TEMPLATE: &str = "&&& styleTemplate --start\n{title: }\n\n# Design Style\n\n- Reference: \n- Location: \n- Requirements: \n  - \n- Expectations: \n- Notes: \n  - \n\n&&& styleTemplate --end";

/// 标题占位符内的光标偏移：`{title: }` 的 `}` 前；无占位符回退文末。
fn title_cursor(content: &str) -> usize {
    content
        .find("{title:")
        .and_then(|start| content[start..].find('}').map(|offset| start + offset))
        .unwrap_or(content.len())
}

/// 命令来源：决定面板右侧 `[Built-in]` / `[User]` / `[Project]` / `[wt]` / `[todo]` 标签；
/// Git 来源即 worktree 相关行（`/gitWorkTree` 与其选择器条目），用 `wt` 更达意。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandSource {
    BuiltIn,
    User,
    Project,
    Git,
    Todo,
}

impl CommandSource {
    /// 标签文案（不含方括号，由 UI 层包裹）。
    pub fn label(self) -> &'static str {
        match self {
            CommandSource::BuiltIn => "Built-in",
            CommandSource::User => "User",
            CommandSource::Project => "Project",
            CommandSource::Git => "wt",
            CommandSource::Todo => crate::ui::text::SLASH_TAG_TODO,
        }
    }
}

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

/// `/addTodo` 单个成员的展示快照（优先级 + 单行文本）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoChooserMember {
    pub priority: crate::db::todo::TodoPriority,
    pub text: String,
}

/// `/addTodo` 二级选择器条目载荷（含展示所需状态、优先级与各成员快照，纯内存快照）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoChooserEntry {
    pub binding: crate::db::PromptTodoBinding,
    pub status: crate::db::todo::TodoStatus,
    /// 组级最高优先级（兼容摘要与单条回退）。
    pub priority: crate::db::todo::TodoPriority,
    /// 单条为 1 项，聚合组为各成员（顺序与 Todo 面板一致）。
    pub members: Vec<TodoChooserMember>,
    pub bind_state: TodoBindState,
}

/// 候选命令的插入动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashInsertion {
    /// 内置命令：整行替换为内置模板块，光标落在标题占位符内。
    BuiltinTemplate(SlashCommandId),
    /// Docs 内置纯 Markdown 模板：整行替换为纯 Markdown 并把光标落到预定偏移。
    DocsBuiltin(super::DocsSlashId),
    /// 自定义 Markdown：整行替换为正文，光标落在正文末尾。
    Raw(String),
    /// 自定义模板块：整行替换为 `&&& <name> --start/--end` 块，光标落在标题内。
    AgentBlock {
        command: String,
        title: Option<String>,
        body: String,
    },
    /// 补充块：清理命令文字后插到下一个块之前；无下一个块时追加到固定落点，
    /// 光标落在新块标题内。
    SuppleBlock {
        command: String,
        title: Option<String>,
        body: String,
    },
    /// `/gitWorkTree`：不直接插入，打开二级 worktree 选择器。
    WorktreeChooser,
    /// 二级选择器条目：把对应分支写回块结束行上方的 `{wt:}` 行。
    /// 选择器条目确认写入的绑定：分支名与是否为主 checkout（主 checkout 表示解除绑定）。
    WorktreeBinding { branch: String, is_main: bool },
    /// `/addTodo`：打开二级 Todo 选择器（不写入正文）。
    TodoChooser,
    /// 二级 Todo 选择器条目：把当前编辑页绑定到指定单条或聚合组。
    TodoBind(TodoChooserEntry),
    /// `/removeTodo`：解除当前编辑页的 Todo 绑定（仅已绑定时出现）。
    RemoveTodo,
    /// 选择器占位行：不可确认。
    Placeholder,
    /// `/title`：为光标所在的 `&&&` 模板块或 `+++` 补充块生成标题（保留命令所在空行）。
    GenerateBlockTitle,
}

/// 自定义命令的 Markdown 插入范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlashScope {
    /// 任意位置可用。
    Global,
    /// 仅模板块内可用（模板作用域）。
    Template,
}

/// 一条斜杠候选命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashItem {
    /// 命令名（不含 `/`）；占位行为空串。
    pub name: String,
    pub source: CommandSource,
    pub insertion: SlashInsertion,
    /// 面板右侧预览列；空串表示无预览。
    pub preview: String,
    /// 自定义命令的可见范围；内置与选择器条目恒为 `Global`。
    pub scope: SlashScope,
    /// 是否可确认；选择器占位行（加载中/空列表）为 false。
    pub selectable: bool,
}

impl SlashItem {
    /// 内置命令候选：短名 + 长别名预览。
    pub fn builtin(id: SlashCommandId) -> Self {
        Self {
            name: id.short_name().to_string(),
            source: CommandSource::BuiltIn,
            insertion: SlashInsertion::BuiltinTemplate(id),
            preview: id.long_name().to_string(),
            scope: SlashScope::Template,
            selectable: true,
        }
    }

    /// 自定义 Markdown 命令。
    pub fn custom_markdown(
        name: &str,
        source: CommandSource,
        scope: SlashScope,
        body: &str,
        description: &str,
    ) -> Self {
        Self {
            name: name.to_string(),
            source,
            insertion: SlashInsertion::Raw(body.to_string()),
            preview: description.to_string(),
            scope,
            selectable: true,
        }
    }

    /// 自定义模板块命令。
    pub fn custom_block(
        name: &str,
        source: CommandSource,
        title: Option<&str>,
        body: &str,
        description: &str,
    ) -> Self {
        Self {
            name: name.to_string(),
            source,
            insertion: SlashInsertion::AgentBlock {
                command: name.to_string(),
                title: title.map(str::to_string),
                body: body.to_string(),
            },
            preview: description.to_string(),
            scope: SlashScope::Template,
            selectable: true,
        }
    }

    /// 自定义补充块命令（设置页 `block: supple`）。
    pub fn custom_supple(
        name: &str,
        source: CommandSource,
        title: Option<&str>,
        body: &str,
        description: &str,
    ) -> Self {
        Self {
            name: name.to_string(),
            source,
            insertion: SlashInsertion::SuppleBlock {
                command: name.to_string(),
                title: title.map(str::to_string),
                body: body.to_string(),
            },
            preview: description.to_string(),
            scope: SlashScope::Template,
            selectable: true,
        }
    }

    /// 内置 `/supplement` 候选（任意位置可见）。
    pub fn builtin_supplement() -> Self {
        Self {
            name: SUPPLEMENT_COMMAND.to_string(),
            source: CommandSource::BuiltIn,
            insertion: SlashInsertion::SuppleBlock {
                command: SUPPLEMENT_COMMAND.to_string(),
                title: None,
                body: SUPPLEMENT_BODY.to_string(),
            },
            preview: "supple".to_string(),
            scope: SlashScope::Template,
            selectable: true,
        }
    }

    /// 内置 `/title` 候选（仅在 `&&&` 与 `+++` 块内可见）。
    pub fn builtin_title() -> Self {
        Self {
            name: "title".to_string(),
            source: CommandSource::BuiltIn,
            insertion: SlashInsertion::GenerateBlockTitle,
            preview: "Generate block title".to_string(),
            scope: SlashScope::Template,
            selectable: true,
        }
    }

    /// `/gitWorkTree` 候选：打开二级 worktree 选择器。
    pub fn worktree() -> Self {
        Self {
            name: "gitWorkTree".to_string(),
            source: CommandSource::Git,
            insertion: SlashInsertion::WorktreeChooser,
            preview: String::new(),
            scope: SlashScope::Global,
            selectable: true,
        }
    }

    /// 选择器条目：确认后写回对应分支的 `{wt:}` 行。
    pub fn worktree_entry(candidate: &super::WorktreeCandidate) -> Self {
        Self {
            name: candidate.branch.clone(),
            source: CommandSource::Git,
            insertion: SlashInsertion::WorktreeBinding {
                branch: candidate.branch.clone(),
                is_main: candidate.is_main,
            },
            preview: candidate.path.display().to_string(),
            scope: SlashScope::Global,
            selectable: true,
        }
    }

    /// `/addTodo` 候选：打开二级 Todo 选择器。
    pub fn todo() -> Self {
        Self {
            name: "addTodo".to_string(),
            source: CommandSource::Todo,
            insertion: SlashInsertion::TodoChooser,
            preview: crate::ui::text::SLASH_TODO_PREVIEW.to_string(),
            scope: SlashScope::Global,
            selectable: true,
        }
    }

    /// `/removeTodo` 候选：解除当前页 Todo 绑定。
    pub fn remove_todo() -> Self {
        Self {
            name: "removeTodo".to_string(),
            source: CommandSource::Todo,
            insertion: SlashInsertion::RemoveTodo,
            preview: crate::ui::text::SLASH_REMOVE_TODO_PREVIEW.to_string(),
            scope: SlashScope::Global,
            selectable: true,
        }
    }

    /// Todo 选择器条目：绑定指定单条或聚合组。
    pub fn todo_entry(entry: TodoChooserEntry) -> Self {
        let label = entry
            .members
            .iter()
            .map(|member| member.text.as_str())
            .collect::<Vec<_>>()
            .join(" / ");
        Self {
            name: label,
            source: CommandSource::Todo,
            insertion: SlashInsertion::TodoBind(entry),
            preview: String::new(),
            scope: SlashScope::Global,
            selectable: true,
        }
    }

    /// Todo 选择器不可选占位行。
    pub fn todo_placeholder(label: &str) -> Self {
        Self {
            name: String::new(),
            source: CommandSource::Todo,
            insertion: SlashInsertion::Placeholder,
            preview: label.to_string(),
            scope: SlashScope::Global,
            selectable: false,
        }
    }

    /// 选择器占位行：不可确认，仅提示加载/空状态。
    pub fn placeholder(label: &str) -> Self {
        Self {
            name: String::new(),
            source: CommandSource::Git,
            insertion: SlashInsertion::Placeholder,
            preview: label.to_string(),
            scope: SlashScope::Global,
            selectable: false,
        }
    }

    /// 面板标签：`/` 前缀 + 命令名；选择器条目无 `/` 前缀。
    pub fn label(&self) -> String {
        match self.source {
            CommandSource::Git if !self.name.is_empty() => self.name.clone(),
            CommandSource::Todo
                if !matches!(
                    self.insertion,
                    SlashInsertion::TodoChooser | SlashInsertion::RemoveTodo
                ) && !self.name.is_empty() =>
            {
                self.name.clone()
            }
            _ if self.name.is_empty() => self.preview.clone(),
            _ => format!("/{}", self.name),
        }
    }
}

/// 面板候选的可见范围上下文。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlashContext {
    /// 光标处的块上下文。
    pub context: BlockContext,
    /// 显示中工作区是否具备 git 仓库元数据。
    pub worktree_available: bool,
    /// 本页已有 `&&&`（含未闭合）：隐藏一切生成 `&&&` 的命令。
    pub template_present: bool,
    /// 本页存在未闭合块：隐藏 `+++` 补充块命令，避免新块被吞进未闭合块。
    pub unclosed_block: bool,
    /// 当前编辑页是否已绑定 Todo（决定 `/removeTodo` 候选）。
    pub page_todo_bound: bool,
}

/// `/addTodo` 二级选择器顶部 Tab。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoChooserTab {
    Workspace,
    Global,
}

impl TodoChooserTab {
    /// 在 `Workspace` 与 `Global` 之间切换。
    pub fn toggle(self) -> Self {
        match self {
            Self::Workspace => Self::Global,
            Self::Global => Self::Workspace,
        }
    }

    /// 由顶栏 Tab 下标（0 = Workspace，1 = Global）解析。
    pub fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Workspace),
            1 => Some(Self::Global),
            _ => None,
        }
    }
}

/// 斜杠面板的显示模式：候选命令、worktree 选择器或 Todo 选择器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashPanelKind {
    Commands,
    /// worktree 选择器：绑定块的结束行索引 + 打开时命令行的整行文本（不含前导空白）；
    /// 光标离开该行或该行文本变化即失配关闭（对齐 lx-agent 的二级面板同步）。
    /// 列表由 `Prompt` 的 worktree 状态提供。
    WorktreeChooser {
        block_end_line: usize,
        line: String,
    },
    /// `/addTodo` 二级选择器：锚定命令行起始位置，支持顶部 Tab 与 `/addTodo <query>` 实时过滤。
    TodoChooser {
        tab: TodoChooserTab,
        /// 当前工作区未绑定或今日待办为空（左 Tab 显示 `Workspace (none)`）。
        workspace_empty: bool,
    },
}

/// 斜杠命令面板状态：触发、候选、高亮索引、窗口锚点与显式视口，模型同 `BlockPanel`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashPanel {
    trigger: SlashTrigger,
    kind: SlashPanelKind,
    items: Vec<SlashItem>,
    active: usize,
    anchor: usize,
    viewport: Option<usize>,
}

impl SlashPanel {
    /// 组装命令候选面板；`items` 不可为空，`active` 调用方保证在界内。
    pub fn new(trigger: SlashTrigger, items: Vec<SlashItem>, active: usize) -> Self {
        Self::with_kind(trigger, SlashPanelKind::Commands, items, active)
    }

    /// 组装指定模式的面板。
    pub fn with_kind(
        trigger: SlashTrigger,
        kind: SlashPanelKind,
        items: Vec<SlashItem>,
        active: usize,
    ) -> Self {
        Self {
            trigger,
            kind,
            items,
            active,
            anchor: active,
            viewport: None,
        }
    }

    /// 面板模式。
    pub fn kind(&self) -> &SlashPanelKind {
        &self.kind
    }

    /// 触发区间。
    pub fn trigger(&self) -> &SlashTrigger {
        &self.trigger
    }

    /// 二级选择器是否仍锚定在打开时的命令行：光标所在行的起始偏移与整行文本都不变
    /// （对齐 lx-agent：光标离开该行或该行内容变化即关闭）。
    pub fn worktree_anchored(&self, text: &str, cursor: usize) -> bool {
        let SlashPanelKind::WorktreeChooser { line, .. } = &self.kind else {
            return false;
        };
        if cursor > text.len() || !text.is_char_boundary(cursor) {
            return false;
        }
        let start = line_start(text, cursor);
        let end = line_end(text, cursor);
        start == self.trigger.line_start && text[start..end].trim_start() == line.as_str()
    }

    /// `/addTodo` 二级选择器是否仍锚定在同一命令行；返回更新后的触发区间与过滤词。
    pub fn todo_anchored_query(&self, text: &str, cursor: usize) -> Option<(SlashTrigger, String)> {
        if !matches!(self.kind, SlashPanelKind::TodoChooser { .. }) {
            return None;
        }
        if cursor > text.len() || !text.is_char_boundary(cursor) {
            return None;
        }
        let start = line_start(text, cursor);
        let end = line_end(text, cursor);
        if start != self.trigger.line_start {
            return None;
        }
        let trimmed = text[start..end].trim_start();
        let rest = if trimmed == "/addTodo" {
            ""
        } else {
            trimmed.strip_prefix("/addTodo ")?
        };
        let query = rest.trim().to_string();
        Some((
            SlashTrigger {
                line_start: start,
                line_end: end,
                cursor,
                query: query.clone(),
            },
            query,
        ))
    }

    /// 当前 `TodoChooser` 的活跃 Tab；非 `TodoChooser` 模式返回 None。
    pub fn todo_chooser_tab(&self) -> Option<TodoChooserTab> {
        match self.kind {
            SlashPanelKind::TodoChooser { tab, .. } => Some(tab),
            _ => None,
        }
    }

    /// 同步 `TodoChooser` 的活跃 Tab、工作区空态标记与候选列表，并把高亮落到首个可选项。
    pub fn set_todo_chooser_state(
        &mut self,
        tab: TodoChooserTab,
        workspace_empty: bool,
        items: Vec<SlashItem>,
    ) {
        if !matches!(self.kind, SlashPanelKind::TodoChooser { .. }) {
            return;
        }
        self.kind = SlashPanelKind::TodoChooser {
            tab,
            workspace_empty,
        };
        self.active = items.iter().position(|item| item.selectable).unwrap_or(0);
        self.anchor = self.active;
        self.viewport = None;
        self.items = items;
    }

    /// 刷新 `TodoChooser` 的触发区间（保持当前条目，等待 `update` 填充新候选）。
    pub fn set_trigger(&mut self, trigger: SlashTrigger) {
        self.trigger = trigger;
    }

    /// 用最新匹配项替换 `TodoChooser` 候选列表，并把高亮落到首个可选项。
    pub fn update_todo_chooser_items(&mut self, items: Vec<SlashItem>) {
        if !matches!(self.kind, SlashPanelKind::TodoChooser { .. }) {
            return;
        }
        self.active = items.iter().position(|item| item.selectable).unwrap_or(0);
        self.anchor = self.active;
        self.viewport = None;
        self.items = items;
    }

    /// 候选命令。
    pub fn items(&self) -> &[SlashItem] {
        &self.items
    }

    /// 条目总数。
    pub fn entry_count(&self) -> usize {
        self.items.len()
    }

    /// 是否可调整高亮（存在可选项）。
    pub fn has_selectable(&self) -> bool {
        self.items.iter().any(|item| item.selectable)
    }

    /// 按偏移移动到下一个可选项；占位行跳过；无可选项时不动。
    pub fn move_active_selectable(&mut self, delta: isize) {
        if !self.has_selectable() {
            return;
        }
        let len = self.items.len() as isize;
        let mut index = self.active as isize;
        for _ in 0..delta.unsigned_abs() {
            let step = if delta < 0 { -1 } else { 1 };
            for _ in 0..len {
                index = (index + step).rem_euclid(len);
                if self.items[index as usize].selectable {
                    break;
                }
            }
        }
        self.active = index as usize;
        self.anchor = self.active;
        self.viewport = None;
    }
    /// 高亮索引。
    pub fn active(&self) -> usize {
        self.active
    }

    /// 窗口锚点条目（窗口底部）。
    pub fn anchor(&self) -> usize {
        self.anchor
    }

    /// 滚轮滚动后的显式视口起点；跟随高亮时为 None。
    pub fn viewport(&self) -> Option<usize> {
        self.viewport
    }

    /// 直接设置高亮索引（鼠标悬停）；越界钳到末项，窗口锚点不动。
    pub fn set_active(&mut self, index: usize) {
        self.active = index.min(self.items.len().saturating_sub(1));
    }

    /// 按偏移循环移动高亮项；窗口锚点跟随高亮，显式视口清除。
    pub fn move_active(&mut self, delta: isize) {
        let len = self.items.len() as isize;
        self.active = (self.active as isize + delta).rem_euclid(len) as usize;
        self.anchor = self.active;
        self.viewport = None;
    }

    /// 滚轮滚动可见窗口：显式视口从 `base` 起偏移并钳制（不循环），高亮与锚点不动。
    pub fn scroll_viewport(&mut self, delta: isize, base: usize) -> bool {
        let max = self.items.len().saturating_sub(1) as isize;
        let next = (base.min(max as usize) as isize + delta).clamp(0, max) as usize;
        let changed = next != base;
        self.viewport = Some(next);
        changed
    }
}

#[cfg(test)]
mod tests;
