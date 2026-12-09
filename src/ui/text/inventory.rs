//! 首页资源弹窗（`AGENTS.md` / `MCP Servers` / `Skills`）的用户可见文案。

use crate::app::overlay::LxInventoryKind;

/// 弹窗标题（基础名，多窗格时在右侧追加 `[Tn Pm]`）。
pub const LX_INVENTORY_TITLE_AGENTS_MD: &str = "AGENTS.md";
pub const LX_INVENTORY_TITLE_MCP: &str = "MCP Servers";
pub const LX_INVENTORY_TITLE_SKILLS: &str = "Skills";

/// 弹窗空态提示。
pub const LX_INVENTORY_EMPTY_AGENTS_MD: &str = "No active AGENTS.md files";
pub const LX_INVENTORY_EMPTY_MCP: &str = "No MCP servers configured";
pub const LX_INVENTORY_EMPTY_SKILLS: &str = "No skills found";

/// 弹窗底栏快捷键提示。
pub const LX_INVENTORY_FOOTER_MCP: &str =
    "[↑↓ select] [↵/space toggle] [⇧↵ open] [^c copy] [esc close]";
pub const LX_INVENTORY_FOOTER_FILE: &str = "[↑↓ select] [⇧↵ open] [^c copy] [esc close]";

/// 定位文件失败/缺失路径时的 Warning Toast 文案。
pub const LX_INVENTORY_PATH_NOT_FOUND: &str = "Path not found";

/// 按资源种类返回底栏快捷键提示。
pub const fn lx_inventory_footer(kind: LxInventoryKind) -> &'static str {
    match kind {
        LxInventoryKind::Mcp => LX_INVENTORY_FOOTER_MCP,
        LxInventoryKind::AgentsMd | LxInventoryKind::Skills => LX_INVENTORY_FOOTER_FILE,
    }
}

/// 组合弹窗标题：单窗格/独立窗口省略 `[Tn Pm]`，多窗格附加 `[Tn Pm]`。
pub fn lx_inventory_title(kind: LxInventoryKind, pane_badge: Option<&str>) -> String {
    let base = match kind {
        LxInventoryKind::AgentsMd => LX_INVENTORY_TITLE_AGENTS_MD,
        LxInventoryKind::Mcp => LX_INVENTORY_TITLE_MCP,
        LxInventoryKind::Skills => LX_INVENTORY_TITLE_SKILLS,
    };
    match pane_badge.filter(|badge| !badge.is_empty()) {
        Some(badge) => format!("{base} {badge}"),
        None => base.to_string(),
    }
}

/// 按资源种类返回空态文案。
pub const fn lx_inventory_empty(kind: LxInventoryKind) -> &'static str {
    match kind {
        LxInventoryKind::AgentsMd => LX_INVENTORY_EMPTY_AGENTS_MD,
        LxInventoryKind::Mcp => LX_INVENTORY_EMPTY_MCP,
        LxInventoryKind::Skills => LX_INVENTORY_EMPTY_SKILLS,
    }
}
