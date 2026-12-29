//! 全局按钮 tooltip 模型：悬停停留后显示、目标变化重置计时、离开立即清除。
//!
//! 渲染锚点不存绝对坐标，由 ui 侧按当前几何重算；模型只持有目标与计时。

use std::time::{Duration, Instant};

/// 悬停停留多久后显示。
pub const TOOLTIP_DELAY: Duration = Duration::from_millis(400);

/// 模板块动作按钮种类；与 ui 侧 `TemplateBlockButton` 一一对应，避免 app 依赖 ui。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateButtonKind {
    Copy,
    Clean,
    Delete,
}

/// 补充块按钮种类；与 ui 侧 `BlockButton` 一一对应。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockButtonKind {
    Copy,
    Clean,
    Delete,
}

/// 可触发 tooltip 的按钮目标；文案映射由 `text::tooltip_hint` 穷尽匹配。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TooltipTarget {
    CollapseSidebar,
    CollapsePrompt,
    /// 主区折叠按钮（prompt 在左时的右列面板）。
    CollapsePanes,
    CollapseAgents,
    WorkspaceMode,
    AddWorkspace,
    AddTab,
    TabScrollLeft,
    TabScrollRight,
    /// 紧凑顶栏左栏入口（`[ws]` / `[ws*]`）。
    CompactLeft,
    /// 紧凑顶栏右栏入口（`[Prompt]` / `[Docs]` / `[Todo]` / `[Web]` / `[Files]`）。
    CompactRight,
    /// 右栏顶边框 Tab 向左滚动按钮（`[<]`）。
    RightTabScrollLeft,
    /// 右栏顶边框 Tab 向右滚动按钮（`[>]`）。
    RightTabScrollRight,
    Exit,
    /// 主区与 prompt 分隔线中点的交换按钮。
    SwapPromptSide,
    PromptMode,
    PromptTempPrompt,
    /// `[rec]`：开关最近修改页面抽屉。
    PromptRecent,
    /// 最近修改页面抽屉右上角 `[x]` 关闭按钮。
    PromptRecentClose,
    /// Prompt 底部固定 Todo 栏右上角 `[▼]`/`[▲]` 折叠按钮。
    PromptTodoCollapse,
    /// Prompt 底部固定 Todo 栏右上角 `[↗]` 跳转按钮。
    PromptTodoJump,
    /// Prompt 底部固定 Todo 栏右上角 `[✕]` 取消绑定按钮。
    PromptTodoUnbind,
    /// 工具栏页控件：上一页 `‹`、页码 `n/m`（开关页列表）、下一页 `›`。
    PromptPagePrev,
    PromptPageCounter,
    PromptPageNext,
    /// 编辑视图工具栏的引用文件夹按钮。
    PromptFolders,
    PromptUndo,
    PromptRedo,
    PromptSave,
    PromptPin,
    DocsMode,
    DocsNew,
    DocsUndo,
    DocsRedo,
    DocsFolders,
    DocsSave,
    /// 侧栏底边框统一 Web 控制台入口 `[WEB]`。
    SidebarWeb,
    /// 引用文件夹内容搜索弹窗标题行的原始路径复制按钮。
    ReferencedSearchCopyPath,
    /// 右侧容器 Todo 面板的工具栏按钮。
    TodoButton(TodoButton),
    /// 右侧容器 Todo 面板的切日与翻周按钮（`‹` / `›` / `<` / `>`）。
    TodoDayPrev,
    TodoDayNext,
    TodoWeekPrev,
    TodoWeekNext,
    /// Todo 顺延横幅 `[move to today]` / `[move]` 按钮。
    TodoRolloverMove,
    /// Todo 顺延横幅 `[x]` 忽略按钮。
    TodoRolloverDismiss,
    /// 右侧容器 Files 面板顶栏 `[fav]` 收藏抽屉开关。
    FilesFavorites,
    /// 右侧容器 Files 面板顶栏 `[H]` / `[H*]` 隐藏文件开关。
    FilesHidden,
    /// 右侧容器 Files 面板顶栏 `[R]` 刷新按钮。
    FilesRefresh,
    /// Files 收藏抽屉右上角 `[x]` 关闭按钮。
    FilesFavoritesClose,
    /// Files 预览顶栏返回列表按钮。
    FilesPreviewBack,
    /// Files 预览顶栏 `[Copy]` 复制路径按钮。
    FilesPreviewCopy,
    /// prompt 标题行的页名（本页有已闭合 `&&&` 时点击循环状态）。
    PromptTemplateStatus,
    /// prompt 标题行最右侧的 `[⇄]` 配对同步按钮。
    PromptAgentSync,
    /// prompt 文本区内的模板块按钮；`line` 为块起始逻辑行。
    TemplateButton {
        line: usize,
        button: TemplateButtonKind,
    },
    /// prompt 文本区内的补充块按钮；`line` 为块起始逻辑行。
    BlockButton {
        line: usize,
        button: BlockButtonKind,
    },
    /// lx 底部状态行右侧会话累计费用金额（悬停展示 Main / Subagents / BTW 构成与计价覆盖率）。
    LxSessionCost(crate::tiling::PaneId),
    /// lx 底部状态行上下文占用数字（仅 Native / Hybrid 主会话）。
    LxContext(crate::tiling::PaneId),
}

/// Todo 工具栏按钮（渲染几何与命中、tooltip 目标共用一份定义）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoButton {
    List,
    Global,
    Current,
    New,
    Sort,
}

/// 鼠标当前悬停的按钮；到显示时刻前只计时不渲染。
#[derive(Debug)]
pub struct Tooltip {
    pub target: TooltipTarget,
    visible_at: Instant,
    visible: bool,
}

impl Tooltip {
    /// 从 `now` 起计时。
    pub fn new(target: TooltipTarget, now: Instant) -> Self {
        Self {
            target,
            visible_at: now + TOOLTIP_DELAY,
            visible: false,
        }
    }

    /// 是否已到显示时刻。
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// 到时提升为可见；返回是否发生变化。
    pub fn reveal(&mut self, now: Instant) -> bool {
        if self.visible || now < self.visible_at {
            return false;
        }
        self.visible = true;
        true
    }

    /// 下一次到期时间；已可见时不再有定时事件。
    pub fn next_deadline(&self) -> Option<Instant> {
        (!self.visible).then_some(self.visible_at)
    }
}

#[cfg(test)]
mod tests;
