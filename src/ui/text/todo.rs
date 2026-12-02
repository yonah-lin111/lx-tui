//! 右侧容器 Todo 面板的全部文案。

/// 工具栏按钮。
pub const TODO_LIST_LABEL: &str = "[≡]";
pub const TODO_BACK_LABEL: &str = "[/]";
pub const TODO_GLOBAL_LABEL: &str = "[global]";
pub const TODO_CURRENT_LABEL: &str = "[cur]";
pub const TODO_NEW_LABEL: &str = "[+]";
pub const TODO_SORT_LABEL: &str = "[sort]";

/// 作用域列表管理视图文案。
pub const TODO_SCOPE_GLOBAL: &str = "Global";
pub const TODO_SCOPE_CLOSED_TAG: &str = " (closed)";
pub const TODO_SCOPE_CURRENT_MARK: &str = " ●";
pub const TODO_SCOPE_SEARCH_PLACEHOLDER: &str = "search workspaces…";
pub const TODO_SCOPE_NO_MATCHES: &str = "no matching workspaces";

/// `/addTodo` 顶部双 Tab 文案。
pub const TODO_CHOOSER_TAB_WORKSPACE: &str = "Workspace";
pub const TODO_CHOOSER_TAB_WORKSPACE_EMPTY: &str = "Workspace (none)";
pub const TODO_CHOOSER_TAB_GLOBAL: &str = "Global";
/// `/addTodo` 选择器：已绑定到当前正在编辑 Prompt 页的短标签。
pub const TODO_CHOOSER_TAG_CURRENT: &str = "[current]";
/// `/addTodo` 选择器：已被其他 Prompt 页绑定的短标签。
pub const TODO_CHOOSER_TAG_BOUND: &str = "[bound]";

/// 状态框（三态各 3 列；`[ ]` 内含一个空格，与 markdown 任务列表口径一致）。
pub const TODO_STATUS_TODO: &str = "[ ]";
pub const TODO_STATUS_IN_PROGRESS: &str = "[~]";
pub const TODO_STATUS_DONE: &str = "[x]";

/// 空态文案。
pub const TODO_EMPTY: &str = "no todos yet";
/// 新建编辑行的占位文案（输入框为空时显示，与页重命名同口径）。
pub const TODO_EDIT_PLACEHOLDER: &str = "new todo";

/// `/` 类型命令面板顶栏 Tab 文案。
pub const TODO_TYPE_PANEL_TAB_ALL: &str = "All";
pub const TODO_TYPE_PANEL_TAB_BUILTIN: &str = "Built-in";
pub const TODO_TYPE_PANEL_TAB_CUSTOM: &str = "Custom";
/// `/` 类型命令面板底栏快捷键提示。
pub const TODO_TYPE_PANEL_FOOTER: &str = "↔ tab · ↑↓ select · ↵ confirm · esc close";
/// `/` 类型命令面板空态。
pub const TODO_TYPE_PANEL_EMPTY: &str = "No matching types";
/// 类型候选行首圆点。
pub const TODO_TYPE_PANEL_MARKER: &str = "●";
/// 内置类型标签。
pub const TODO_TYPE_PANEL_BUILTIN: &str = "built-in";
/// 自定义类型标签。
pub const TODO_TYPE_PANEL_CUSTOM: &str = "custom";

/// 一周快速切日带（Week Strip）与右上角翻周控件。
pub const TODO_DIVIDER_SEP: &str = " · ";
pub const TODO_DAY_PREV_LABEL: &str = "‹";
pub const TODO_DAY_NEXT_LABEL: &str = "›";
pub const TODO_WEEK_PREV_LABEL: &str = "<";
pub const TODO_WEEK_NEXT_LABEL: &str = ">";
pub const TODO_TODAY_DOT: &str = "•";

/// 历史未完成顺延横幅（Rollover Banner）。
pub const TODO_ROLLOVER_ACTION_LABEL: &str = "[move to today]";
pub const TODO_ROLLOVER_SHORT_ACTION_LABEL: &str = "[move]";
pub const TODO_ROLLOVER_DISMISS_LABEL: &str = "[x]";

/// 顺延完成后的 Toast 提示文案。
pub fn toast_todo_rollover(count: usize) -> String {
    if count == 1 {
        "Moved 1 uncompleted todo to today".to_string()
    } else {
        format!("Moved {count} uncompleted todos to today")
    }
}

/// 清理某作用域已完成 Todo 后的 Toast 提示文案。
pub fn toast_todo_cleared_completed(count: usize, label: &str) -> String {
    if count == 1 {
        format!("Cleared 1 completed todo in {label}")
    } else {
        format!("Cleared {count} completed todos in {label}")
    }
}

/// 将某工作区全部 Todo 移入 Global 后的 Toast 提示文案。
pub fn toast_todo_moved_all_global(count: usize, label: &str) -> String {
    if count == 1 {
        format!("Moved 1 todo from {label} to Global")
    } else {
        format!("Moved {count} todos from {label} to Global")
    }
}

/// 清空某作用域全部 Todo 后的 Toast 提示文案。
pub fn toast_todo_cleared_all(count: usize, label: &str) -> String {
    if count == 1 {
        format!("Cleared 1 todo in {label}")
    } else {
        format!("Cleared {count} todos in {label}")
    }
}

/// 写库失败提示。
pub const TOAST_TODO_SAVE_FAILED: &str = "todo save failed";
/// 文本超出上限提示（提交前拦下，条目不会进列表）。
pub const TOAST_TODO_TOO_LONG: &str = "todo too long (max 500 chars)";
/// `Open prompt` 目标页已失效（被删除或工作区树不再包含该页）。
pub const TOAST_TODO_PROMPT_UNAVAILABLE: &str = "Prompt page unavailable";
/// `Open prompt` 目标页属于未打开的工作区。
pub const TOAST_TODO_PROMPT_WORKSPACE_CLOSED: &str = "Prompt workspace is not open";

/// 工具栏按钮与日程切日/翻周控件 hover 提示。
pub const TODO_TOOLTIP_LIST: &str = "open todo list (^l)";
pub const TODO_TOOLTIP_BACK: &str = "back to todos (^l)";
pub const TODO_TOOLTIP_GLOBAL: &str = "switch to global todos";
pub const TODO_TOOLTIP_CURRENT: &str = "switch to current workspace todos";
pub const TODO_TOOLTIP_NEW: &str = "new todo";
pub const TODO_TOOLTIP_SORT: &str = "sort by priority";
pub const TODO_TOOLTIP_DAY_PREV: &str = "previous day ([)";
pub const TODO_TOOLTIP_DAY_NEXT: &str = "next day (])";
pub const TODO_TOOLTIP_WEEK_PREV: &str = "previous week";
pub const TODO_TOOLTIP_WEEK_NEXT: &str = "next week";

/// Todo 右键菜单项与回退标题。
pub const MENU_TODO_NEW: &str = "New todo";
pub const MENU_TODO_EDIT: &str = "Edit";
pub const MENU_TODO_GROUP_NEXT: &str = "Group with next";
pub const MENU_TODO_SPLIT_GROUP: &str = "Split from group";
pub const MENU_TODO_UNGROUP_ALL: &str = "Ungroup all";
pub const MENU_TODO_PRIORITY: &str = "Cycle priority";
pub const MENU_TODO_MOVE: &str = "Move to...";
pub const MENU_TODO_UNBIND_PROMPT: &str = "Unbind prompt";
pub const MENU_TODO_DELETE: &str = "Delete";
pub const MENU_TODO_SORT: &str = "Sort by priority";
pub const MENU_TITLE_TODO_ITEM: &str = "Todo";
pub const MENU_TITLE_TODO_BLANK: &str = "Todos";

/// Move todo 模态弹窗文案与移动成功 Toast。
pub const MOVE_TODO_TITLE: &str = "Move todo";
pub const MOVE_TODO_FROM_PREFIX: &str = " · from ";
pub const MOVE_TODO_MODE_SINGLE: &str = "This item";
pub const MOVE_TODO_SEARCH_PLACEHOLDER: &str = "search workspace…";
pub const MOVE_TODO_EMPTY_TARGETS: &str = "No other workspaces";
pub const MOVE_TODO_NO_MATCHES: &str = "No matching workspaces";
pub const MOVE_TODO_CONFIRM: &str = " ↵ move ";
pub const MOVE_TODO_CANCEL: &str = " esc cancel ";

/// Move todo 弹窗聚合组模式按钮文案。
pub fn move_todo_mode_group_label(count: usize) -> String {
    format!("Entire group ({count})")
}

/// 移动单条 Todo 后的 Toast 提示文案。
pub fn todo_moved_single_toast(label: &str) -> String {
    format!("Moved to {label}")
}

/// 移动整组 Todo 后的 Toast 提示文案。
pub fn todo_moved_group_toast(count: usize, label: &str) -> String {
    format!("Moved {count} todos to {label}")
}

/// Todo 作用域列表右键菜单项及行内二次确认文案。
pub const MENU_TODO_SCOPE_OPEN: &str = "Open";
pub const MENU_TODO_SCOPE_CLEAR_DONE: &str = "Clear completed";
pub const MENU_TODO_SCOPE_MOVE_GLOBAL: &str = "Move all to Global";
pub const MENU_TODO_SCOPE_CLEAR_ALL: &str = "Clear all todos";
pub const MENU_CONFIRM_TODO_CLEAR_DONE: &str = "Confirm clear completed";
pub const MENU_CONFIRM_TODO_MOVE_GLOBAL: &str = "Confirm move all to Global";
pub const MENU_CONFIRM_TODO_CLEAR_ALL: &str = "Confirm clear all todos";

#[cfg(test)]
mod tests;
