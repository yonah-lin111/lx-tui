//! `@` 提及面板枚举与数据条目类型。

/// @ 面板取根选择：绑定 linked worktree 时先选主 checkout 或绑定 checkout。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MentionRootChoice {
    Main,
    Worktree,
}

impl MentionRootChoice {
    /// 全部选项；面板按此顺序展示（0 = main，1 = wt）。
    pub const ALL: [Self; 2] = [Self::Main, Self::Worktree];

    /// 条目与面板标题后缀文案。
    pub fn label(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Worktree => "wt",
        }
    }
}

/// @ 命令面板顶栏 Tab。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MentionTab {
    #[default]
    Files,
    RefDir,
    Skills,
    Mcp,
    Subagents,
    External,
}

impl MentionTab {
    /// `lx` 主输入框（Native）完整 Tab 列表（5 项）。
    pub const ALL: [Self; 5] = [
        Self::Files,
        Self::RefDir,
        Self::Skills,
        Self::Mcp,
        Self::Subagents,
    ];

    /// `lx` Hybrid 入口完整 Tab 列表（6 项，含 `External`）。
    pub const HYBRID_ALL: [Self; 6] = [
        Self::Files,
        Self::RefDir,
        Self::Skills,
        Self::Mcp,
        Self::Subagents,
        Self::External,
    ];

    /// 右侧 `Prompt` 编辑器 Tab 列表（保持 4 项，不含会话态 `Subagents` 与 `External`）。
    pub const PROMPT_ALL: [Self; 4] = [Self::Files, Self::RefDir, Self::Skills, Self::Mcp];

    /// 由顶栏 Tab 下标（0..5）解析。
    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    /// 由 Hybrid 顶栏 Tab 下标（0..6）解析。
    pub fn from_hybrid_index(index: usize) -> Option<Self> {
        Self::HYBRID_ALL.get(index).copied()
    }

    /// 由右侧 `Prompt` 顶栏 Tab 下标（0..4）解析。
    pub fn from_prompt_index(index: usize) -> Option<Self> {
        Self::PROMPT_ALL.get(index).copied()
    }

    /// `lx` 主输入框向后循环切换（5 Tab）。
    pub fn next(self) -> Self {
        match self {
            Self::Files => Self::RefDir,
            Self::RefDir => Self::Skills,
            Self::Skills => Self::Mcp,
            Self::Mcp => Self::Subagents,
            Self::Subagents | Self::External => Self::Files,
        }
    }

    /// `lx` 主输入框向前循环切换（5 Tab）。
    pub fn prev(self) -> Self {
        match self {
            Self::Files => Self::Subagents,
            Self::RefDir => Self::Files,
            Self::Skills => Self::RefDir,
            Self::Mcp => Self::Skills,
            Self::Subagents | Self::External => Self::Mcp,
        }
    }

    /// 右侧 `Prompt` 编辑器向后循环切换（4 Tab）。
    pub fn next_prompt(self) -> Self {
        match self {
            Self::Files => Self::RefDir,
            Self::RefDir => Self::Skills,
            Self::Skills => Self::Mcp,
            Self::Mcp | Self::Subagents | Self::External => Self::Files,
        }
    }

    /// 右侧 `Prompt` 编辑器向前循环切换（4 Tab）。
    pub fn prev_prompt(self) -> Self {
        match self {
            Self::Files | Self::Subagents | Self::External => Self::Mcp,
            Self::RefDir => Self::Files,
            Self::Skills => Self::RefDir,
            Self::Mcp => Self::Skills,
        }
    }
}

/// `@` 面板 `MCP` Tab 的候选条目（纯数据，由事件层按生效配置同步）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpMentionEntry {
    pub name: String,
    pub detail: String,
}

impl McpMentionEntry {
    pub fn new(name: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            detail: detail.into(),
        }
    }
}
