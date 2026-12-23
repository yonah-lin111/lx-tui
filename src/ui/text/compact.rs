//! 紧凑布局的用户可见文案。

use crate::app::state::RightTab;

/// 顶部导航行左侧：打开工作区与 Agents 全屏栏。
pub const COMPACT_LEFT_LABEL: &str = "[ws]";
/// 顶部导航行左侧（后台存在运行中或阻塞 Agent 时）。
pub const COMPACT_LEFT_ACTIVE_LABEL: &str = "[ws*]";
/// 顶部导航行右侧默认回退文案（无状态纯布局测试用）。
pub const COMPACT_RIGHT_LABEL: &str = "[panel]";
/// 紧凑顶栏窄宽退出短按钮（`28 <= width < 54`）。
pub const COMPACT_EXIT_SHORT_LABEL: &str = "[x]";

/// 紧凑顶栏右侧按钮文案：直接显示当前激活的右栏页名。
pub const fn compact_right_label(tab: RightTab) -> &'static str {
    match tab {
        RightTab::Prompt => "[Prompt]",
        RightTab::Docs => "[Docs]",
        RightTab::Todo => "[Todo]",
        RightTab::Web => "[Web]",
        RightTab::Files => "[Files]",
    }
}

/// 紧凑顶栏退出按钮文案按总宽渐进退化：
/// - `width >= 54`：`Some("[EXIT]")`
/// - `28 <= width < 54`：`Some("[x]")`
/// - `width < 28`：`None`
pub const fn compact_exit_label(area_width: u16) -> Option<&'static str> {
    if area_width >= 54 {
        Some(super::EXIT_LABEL)
    } else if area_width >= 28 {
        Some(COMPACT_EXIT_SHORT_LABEL)
    } else {
        None
    }
}
