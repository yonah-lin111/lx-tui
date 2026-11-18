//! 按钮 tooltip 文案与块命令面板文本映射。

use crate::app::markdown::BlockCommandId;
use crate::app::state::{AppState, PaneView};
use crate::app::tooltip::{BlockButtonKind, TemplateButtonKind, TooltipTarget};

use super::{
    BLOCK_CODE_LABEL, BLOCK_CODE_PREVIEW, BLOCK_HEADING_LABEL, BLOCK_ORDERED_LABEL,
    BLOCK_ORDERED_PREVIEW, BLOCK_QUOTE_LABEL, BLOCK_QUOTE_PREVIEW, BLOCK_TABLE_LABEL,
    BLOCK_TABLE_PREVIEW, BLOCK_TASK_LABEL, BLOCK_TASK_PREVIEW, BLOCK_UNORDERED_LABEL,
    BLOCK_UNORDERED_PREVIEW, PROMPT_TODO_COLLAPSE_TOOLTIP, PROMPT_TODO_EXPAND_TOOLTIP,
    TODO_TOOLTIP_NEW, TODO_TOOLTIP_SORT,
};

/// tooltip 边框标题；当前所有按钮共用一个固定标题。
pub const TOOLTIP_TITLE: &str = "Tooltip";

/// 按钮 tooltip 文案：显示点击后的动作，随按钮当前状态翻转（收起/展开、钉住、切换视图）。
pub fn tooltip_hint(target: TooltipTarget, state: &AppState) -> &'static str {
    match target {
        TooltipTarget::CollapseSidebar if state.sidebar_collapsed => "expand sidebar",
        TooltipTarget::CollapseSidebar => "collapse sidebar",
        TooltipTarget::CollapsePrompt if state.prompt_collapsed => "expand prompt",
        TooltipTarget::CollapsePrompt => "collapse prompt",
        TooltipTarget::CollapsePanes if state.panes_collapsed => "expand panes",
        TooltipTarget::CollapsePanes => "collapse panes",
        TooltipTarget::CollapseAgents if state.agents_collapsed => "expand agents",
        TooltipTarget::CollapseAgents => "collapse agents",
        TooltipTarget::PaneToggle(pane) => match state.pane_anywhere(pane).map(|pane| pane.view) {
            Some(PaneView::Lx) => "switch to terminal",
            Some(PaneView::Terminal) => "switch to lx",
            None => "switch view",
        },
        TooltipTarget::WorkspaceMode => match state.workspace_history.mode {
            crate::app::state::WorkspaceMode::Active => "open workspace history",
            crate::app::state::WorkspaceMode::History => "open active workspaces",
        },
        TooltipTarget::AddWorkspace => "new workspace",
        TooltipTarget::AddTab => "new tab",
        TooltipTarget::TabScrollLeft => "scroll tabs left",
        TooltipTarget::TabScrollRight => "scroll tabs right",
        TooltipTarget::Exit => "quit lx-tui",
        TooltipTarget::PromptMode => {
            if state.prompt_owner().prompt_panel.mode == crate::app::prompt::PromptMode::Editor {
                "open prompt list"
            } else {
                "open editor"
            }
        }
        TooltipTarget::PromptTempPrompt => "open temp prompt",
        TooltipTarget::PromptRecent => "recent pages (^r)",
        TooltipTarget::PromptRecentClose => "close recent (esc)",
        TooltipTarget::PromptTodoCollapse => {
            if state.prompt_owner().prompt_panel.todo_collapsed {
                PROMPT_TODO_EXPAND_TOOLTIP
            } else {
                PROMPT_TODO_COLLAPSE_TOOLTIP
            }
        }
        TooltipTarget::PromptPagePrev => "previous page (^←)",
        TooltipTarget::PromptPageCounter => {
            if state.prompt_owner().prompt_panel.mode == crate::app::prompt::PromptMode::Pages {
                "open editor"
            } else {
                "open page list (^p)"
            }
        }
        TooltipTarget::PromptPageNext => "next page (^→)",
        TooltipTarget::PromptUndo => "undo (^z)",
        TooltipTarget::PromptRedo => "redo (^y)",
        TooltipTarget::PromptSave => "mark saved",
        TooltipTarget::PromptPin if state.prompt_pinned.is_some() => "unpin prompt",
        TooltipTarget::PromptPin => "pin prompt",
        TooltipTarget::SwapPromptSide => "swap prompt side",
        TooltipTarget::SidebarWeb => "open web",
        TooltipTarget::PromptTemplateStatus => "cycle block status",
        TooltipTarget::TemplateButton { button, .. } => match button {
            TemplateButtonKind::Copy => "copy block",
            TemplateButtonKind::Clean => "clean block",
            TemplateButtonKind::Delete => "delete block",
        },
        TooltipTarget::PromptFolders => "referenced folders",
        TooltipTarget::TodoButton(button) => match button {
            crate::app::tooltip::TodoButton::New => TODO_TOOLTIP_NEW,
            crate::app::tooltip::TodoButton::Sort => TODO_TOOLTIP_SORT,
        },
        TooltipTarget::ReferencedSearchCopyPath => "copy path",
        TooltipTarget::BlockButton { button, .. } => match button {
            BlockButtonKind::Copy => "copy block",
            BlockButtonKind::Clean => "clean block",
            BlockButtonKind::Delete => "delete block",
        },
    }
}

/// 块命令面板条目（标签、预览）；标题带级别。
pub fn block_command_text(id: BlockCommandId) -> (String, String) {
    match id {
        BlockCommandId::Heading(level) => (
            format!("{BLOCK_HEADING_LABEL} {level}"),
            "#".repeat(usize::from(level)),
        ),
        BlockCommandId::UnorderedList => {
            (BLOCK_UNORDERED_LABEL.into(), BLOCK_UNORDERED_PREVIEW.into())
        }
        BlockCommandId::TaskList => (BLOCK_TASK_LABEL.into(), BLOCK_TASK_PREVIEW.into()),
        BlockCommandId::OrderedList => (BLOCK_ORDERED_LABEL.into(), BLOCK_ORDERED_PREVIEW.into()),
        BlockCommandId::Quote => (BLOCK_QUOTE_LABEL.into(), BLOCK_QUOTE_PREVIEW.into()),
        BlockCommandId::CodeBlock => (BLOCK_CODE_LABEL.into(), BLOCK_CODE_PREVIEW.into()),
        BlockCommandId::Table => (BLOCK_TABLE_LABEL.into(), BLOCK_TABLE_PREVIEW.into()),
    }
}
