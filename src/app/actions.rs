//! 输入行为定义；应用级快捷键仅保留退出，其余编辑键仅在 prompt 聚焦时生效。

/// 一次可应用的应用级行为。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// 请求退出：首次展示全局 toast，确认窗口内再次请求才退出。
    RequestQuit,
    ToggleSidebar,
    TogglePrompt,
    /// 折叠/展开右列主区（prompt 在左时）。
    TogglePanes,
    ToggleAgents,
}

/// 浮层按键；仅在浮层打开时产生，按浮层种类过滤后交给 update。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayKey {
    Esc,
    Up,
    Down,
    Enter,
    Char(char),
    Clear,
    /// Ctrl/Cmd+X：剪切当前选区（复制到剪贴板并删除，记一步撤销）。
    Cut,
    Backspace,
    Delete,
    Left,
    Right,
    /// Ctrl/Alt+← / Alt+B：左移一个词。
    WordLeft,
    /// Ctrl/Alt+→ / Alt+F：右移一个词。
    WordRight,
    Home,
    End,
    /// Ctrl+A：移到行首。
    LineStart,
    /// Ctrl/Cmd+Shift+A：全选输入框。
    SelectAll,
    /// Ctrl+E：移到行尾。
    LineEnd,
    /// Ctrl+U：删除至行首。
    DeleteToLineStart,
    /// Ctrl+K：删除至行尾。
    DeleteToLineEnd,
    /// Ctrl+W / Ctrl/Alt+Backspace：向前删词。
    DeleteWordBackward,
    /// Alt+D / Ctrl+Delete：向后删词。
    DeleteWordForward,
    /// Ctrl/Cmd+Z：撤销文本编辑。
    Undo,
    /// Ctrl+Shift+Z / Ctrl+Y：重做文本编辑。
    Redo,
    /// PageUp / PageDown：UI 组件查看弹窗右侧预览翻页。
    PageUp,
    PageDown,
    /// Shift+Enter：引用文件夹内容弹窗进入高亮目录（沿用 @ 面板语义）。
    EnterFolder,
    /// Ctrl+Z：引用文件夹内容弹窗回退上层搜索范围。
    Back,
    /// Ctrl+C：引用文件夹内容弹窗复制高亮项引用（沿用参考面板的高亮项复制快捷键）。
    Copy,
    /// Ctrl/Cmd+D 或 Del：引用文件夹目录弹窗移除高亮记录（打开删除确认）。
    Remove,
    /// Ctrl/Cmd+R：`/connect` 模态刷新模型目录。
    Refresh,
    /// Tab / Shift+Tab：Todo 移动弹窗切换单条或整组模式。
    Tab,
}

/// lx 页输入命令；仅在焦点窗格显示 lx 页时产生。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LxInput {
    Char(char),
    /// Shift+Enter / Ctrl+Enter：换行（Enter 预留给发送）。
    Newline,
    /// Shift+Enter：`@` 提及面板高亮目录可进入时进入该目录；未消费时同 `Newline`。
    EnterFolder,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    /// 逻辑行首（Home 同义；保留给直接编辑分派）。
    LineStart,
    /// Ctrl+E：移到逻辑行尾。
    LineEnd,
    /// Shift+←：向左扩展一个字符的选区。
    SelectLeft,
    /// Shift+→：向右扩展一个字符的选区。
    SelectRight,
    /// Shift+Ctrl/Alt+← / Shift+Alt+B：向左扩展一个词的选区。
    SelectWordLeft,
    /// Shift+Ctrl/Alt+→ / Shift+Alt+F：向右扩展一个词的选区。
    SelectWordRight,
    /// Shift+Home：扩展到视觉行首。
    SelectHome,
    /// Shift+End：扩展到视觉行尾。
    SelectEnd,
    /// Shift+↑：向上扩展一个视觉行。
    SelectUp,
    /// Shift+↓：向下扩展一个视觉行。
    SelectDown,
    /// Ctrl/Cmd+Shift+A：全选输入框。
    SelectAll,
    /// Ctrl+Home / Cmd+↑：移到输入框开头。
    DocStart,
    /// Ctrl+End / Cmd+↓：移到输入框末尾。
    DocEnd,
    /// Ctrl+Shift+Home / Cmd+Shift+↑：扩展到输入框开头。
    SelectDocStart,
    /// Ctrl+Shift+End / Cmd+Shift+↓：扩展到输入框末尾。
    SelectDocEnd,
    /// Ctrl+← / Alt+B：左移一个词。
    WordLeft,
    /// Ctrl+→ / Alt+F：右移一个词。
    WordRight,
    /// Ctrl+U：删除到逻辑行首。
    DeleteToLineStart,
    /// Ctrl+K：删除到逻辑行尾。
    DeleteToLineEnd,
    /// Ctrl+W / Ctrl+Backspace / Alt+Backspace：向前删词。
    DeleteWordBackward,
    /// Ctrl+Delete / Alt+D：向后删词。
    DeleteWordForward,
    /// Ctrl+Z：撤销。
    Undo,
    /// Ctrl+Y / Ctrl+Shift+Z：重做。
    Redo,
    /// Ctrl+C：有选区时复制，`/resume` 打开时复制会话 id，审批面板打开时拒绝并停流，否则清空输入框。
    Clear,
    /// Cmd+C：纯复制（有可见选区时复制选区，`/resume` 历史面板打开时复制高亮会话 id，其余场景无副作用）。
    Copy,
    /// Ctrl/Cmd+X：剪切输入框选区（复制到剪贴板并删除，记一步撤销）。
    Cut,
    /// Tab：md 面板打开时采纳高亮候选。
    Tab,
    /// Shift+Tab：ask 面板「上一步」（Confirm → 末题 → 上一题）。
    PrevStep,
    /// Enter：md 面板打开时采纳高亮候选；否则预留给发送（当前不动作）。
    Enter,
    /// Esc：关闭 md 面板；无面板且在流中时停止生成。
    Escape,
    /// Ctrl+T：循环切换当前模型的思考档位（Native 与 AI Web）。
    CycleThinking,
    /// Ctrl+O：切换当前（或最近）工具卡片详情展开。
    ToggleToolDetail,
    /// Ctrl+F：`/resume` 历史面板打开时原地切换高亮会话的收藏状态。
    ToggleFavorite,
    /// Ctrl+D：停止后台任务面板里高亮的进程。
    ///
    /// **不能复用 `Delete`**：裸 `Delete` 键也映射到 `Delete`（行内向后删字符），
    /// 面板里把 `Delete` 当停止用会让用户「想删一行」时 SIGTERM 掉一个正在跑的服务。
    StopProcess,
    /// Ctrl+B：将当前前台运行中的 Shell 命令（Agent `exec_command` 或用户 `!cmd`）移至后台（不杀进程）。
    BackgroundShell,
    /// Alt+↑：按时间线选择上一张可展开工具卡片。
    SelectPrevTool,
    /// Alt+↓：按时间线选择下一张可展开工具卡片。
    SelectNextTool,
    /// PageUp / PageDown：后台任务面板里翻滚动上方的消息列表。
    PageUp,
    PageDown,
}

/// prompt 编辑器的输入命令；仅在 prompt 获得焦点时产生。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorCommand {
    InsertChar(char),
    InsertText(String),
    Newline,
    NewlineBelow,
    /// Shift+Enter：@ 面板高亮目录可进入时进入；未消费时同 `NewlineBelow`。
    EnterFolder,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    LineStart,
    LineEnd,
    /// Ctrl/Cmd+Shift+A：全选。
    SelectAll,
    WordLeft,
    WordRight,
    DeleteToLineStart,
    DeleteToLineEnd,
    DeleteWordBackward,
    DeleteWordForward,
    Indent,
    Outdent,
    /// Ctrl/Cmd+←：编辑视图切到上一页（首页原地不动，不循环）。
    PagePrev,
    /// Ctrl/Cmd+→：编辑视图切到下一页（末页原地不动，不循环）。
    PageNext,
    /// Ctrl/Cmd+Shift+→：编辑视图新建页。
    NewPage,
    /// Ctrl/Cmd+L：切换提示词树视图与编辑视图。
    TogglePromptList,
    /// Ctrl/Cmd+P：切换页列表视图与编辑视图。
    TogglePageList,
    /// Ctrl/Cmd+R：开关底部最近修改页面抽屉。
    ToggleRecentPages,
    Undo,
    Redo,
    Escape,
}
