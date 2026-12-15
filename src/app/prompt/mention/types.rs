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
    Remote,
}

impl MentionTab {
    /// `lx` 主输入框（Native）完整 Tab 列表（6 项）。
    pub const ALL: [Self; 6] = [
        Self::Files,
        Self::RefDir,
        Self::Skills,
        Self::Mcp,
        Self::Subagents,
        Self::Remote,
    ];

    /// `lx` Hybrid 入口完整 Tab 列表（7 项，含 `External` 与 `Remote`）。
    pub const HYBRID_ALL: [Self; 7] = [
        Self::Files,
        Self::RefDir,
        Self::Skills,
        Self::Mcp,
        Self::Subagents,
        Self::External,
        Self::Remote,
    ];

    /// 右侧 `Prompt` 编辑器与 Agents 追问 Tab 列表（5 项，含 `Remote`，不含会话态 `Subagents` 与 `External`）。
    pub const PROMPT_ALL: [Self; 5] = [
        Self::Files,
        Self::RefDir,
        Self::Skills,
        Self::Mcp,
        Self::Remote,
    ];

    /// 右侧 `Docs` 编辑器 Tab 列表（4 项，不开放 `Remote`）。
    pub const DOCS_ALL: [Self; 4] = [Self::Files, Self::RefDir, Self::Skills, Self::Mcp];

    /// `OpenClaw` Automation 入口 Tab 列表（4 项，不展示 `Remote`）。
    pub const OPENCLAW_ALL: [Self; 4] = [Self::Files, Self::RefDir, Self::Skills, Self::Mcp];

    /// 由顶栏 Tab 下标解析（Native）。
    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    /// 由 Hybrid 顶栏 Tab 下标解析。
    pub fn from_hybrid_index(index: usize) -> Option<Self> {
        Self::HYBRID_ALL.get(index).copied()
    }

    /// 由右侧 `Prompt` 顶栏 Tab 下标解析。
    pub fn from_prompt_index(index: usize) -> Option<Self> {
        Self::PROMPT_ALL.get(index).copied()
    }

    /// 由右侧 `Docs` 顶栏 Tab 下标解析。
    pub fn from_docs_index(index: usize) -> Option<Self> {
        Self::DOCS_ALL.get(index).copied()
    }

    /// 在给定允许列表中向后循环切换。
    pub fn next_in(self, tabs: &[Self]) -> Self {
        if tabs.is_empty() {
            return self;
        }
        match tabs.iter().position(|tab| *tab == self) {
            Some(index) => tabs[(index + 1) % tabs.len()],
            None => tabs[0],
        }
    }

    /// 在给定允许列表中向前循环切换。
    pub fn prev_in(self, tabs: &[Self]) -> Self {
        if tabs.is_empty() {
            return self;
        }
        match tabs.iter().position(|tab| *tab == self) {
            Some(index) => tabs[(index + tabs.len() - 1) % tabs.len()],
            None => tabs[tabs.len() - 1],
        }
    }

    /// `lx` 主输入框向后循环切换。
    pub fn next(self) -> Self {
        self.next_in(&Self::ALL)
    }

    /// `lx` 主输入框向前循环切换。
    pub fn prev(self) -> Self {
        self.prev_in(&Self::ALL)
    }

    /// 右侧 `Prompt` 编辑器向后循环切换。
    pub fn next_prompt(self) -> Self {
        self.next_in(&Self::PROMPT_ALL)
    }

    /// 右侧 `Prompt` 编辑器向前循环切换。
    pub fn prev_prompt(self) -> Self {
        self.prev_in(&Self::PROMPT_ALL)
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

/// `@` 面板 `Remote` Tab 的候选条目（只读 `config/remote.json` 静态配置，不判断连接状态）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMentionEntry {
    pub host_id: String,
    pub name: String,
    pub detail: String,
}

/// 将 `RemoteSettings` 转为 `@` 面板 `Remote` Tab 展示条目。
pub fn remote_mention_entries(
    settings: &crate::config::remote::RemoteSettings,
) -> Vec<RemoteMentionEntry> {
    settings
        .hosts
        .iter()
        .map(|host| {
            let os = host
                .os
                .map(crate::config::remote::RemoteOs::as_str)
                .unwrap_or("unknown");
            let auth = match host.auth_type {
                crate::config::remote::RemoteAuthType::Password => "password",
                crate::config::remote::RemoteAuthType::Publickey => "publickey",
            };
            let target = host.target_addr();
            let detail = if host.name.trim().is_empty() {
                format!("{os} · {target} · {auth}")
            } else {
                format!("{os} · {target} · {auth} · {}", host.name.trim())
            };
            RemoteMentionEntry {
                host_id: host.id.clone(),
                name: host.display_target(),
                detail,
            }
        })
        .collect()
}
