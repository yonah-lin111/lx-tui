//! 右侧容器 Todo 面板的语义样式。

use ratatui::style::{Color, Modifier, Style};

use crate::config::todo::TodoTypeColor;
use crate::db::todo::{TodoPriority, TodoStatus};

use super::{accent, muted, right_tab_active, text};

/// 待办行状态框：默认正文色（未完成，不强调）。
pub fn todo_status_open() -> Style {
    text()
}

/// 进行中行状态框（`[~]`）：黄色高亮（正文与连接符保持默认色）。
pub fn todo_status_active() -> Style {
    Style::default().fg(Color::Yellow)
}

/// 已完成行的状态框、优先级、树连线、圆点等结构元素：压暗灰色，不显示删除线。
pub fn todo_status_done() -> Style {
    muted()
}

/// 已完成行的内容文本：压暗灰色并加删除线。
pub fn todo_text_done() -> Style {
    muted().add_modifier(Modifier::CROSSED_OUT)
}

/// 已绑定 Prompt 页的 Todo 状态框方括号（Amber：一眼识别跨工作区绑定）。
pub fn todo_bound_bracket() -> Style {
    Style::default().fg(Color::Indexed(214))
}

/// `/addTodo` 选择器：当前页已绑定标签（与左侧 `❯` 一致的青色强调色）。
pub fn todo_chooser_current_tag() -> Style {
    accent()
}

/// `/addTodo` 选择器：其他页已绑定标签（与已绑定状态框方括号一致的橙色 Amber）。
pub fn todo_chooser_bound_tag() -> Style {
    todo_bound_bracket()
}

/// 聚合组树形连接符样式（`├─ / └─ / │`）：未完成与进行中保持默认正文色，已完成压暗（不加删除线以免糊掉框线）。
pub fn todo_group_connector(status: TodoStatus) -> Style {
    match status {
        TodoStatus::Todo | TodoStatus::InProgress => todo_status_open(),
        TodoStatus::Done => todo_status_done(),
    }
}

/// 周感知带：已完成计数（Green，与 agent 成功标记同一语义色）。
pub fn todo_bar_done() -> Style {
    Style::default().fg(Color::Green)
}

/// 优先级徽标样式（各档拥有专属深暗背景色与高对比度明亮前景色，互不干扰可读性；已完成时压暗）。
pub fn todo_priority_badge(priority: TodoPriority, status: TodoStatus) -> Style {
    if status == TodoStatus::Done {
        return todo_status_done();
    }
    match priority {
        TodoPriority::P0 => Style::default()
            .fg(Color::Indexed(210))
            .bg(Color::Indexed(52))
            .add_modifier(Modifier::BOLD),
        TodoPriority::P1 => Style::default()
            .fg(Color::Indexed(221))
            .bg(Color::Indexed(58))
            .add_modifier(Modifier::BOLD),
        TodoPriority::P2 => Style::default()
            .fg(Color::Indexed(117))
            .bg(Color::Indexed(24))
            .add_modifier(Modifier::BOLD),
        TodoPriority::P3 => Style::default()
            .fg(Color::Indexed(250))
            .bg(Color::Indexed(236)),
    }
}

/// 周感知带：当前选中日期高亮块。
pub fn todo_week_day_selected() -> Style {
    right_tab_active()
}

/// 周感知带：今日标记色。
pub fn todo_week_day_today() -> Style {
    accent()
}

/// 顺延横幅提示文字样式。
pub fn todo_rollover_banner() -> Style {
    Style::default().fg(Color::Indexed(221))
}

/// 顺延横幅动作按钮样式。
pub fn todo_rollover_button() -> Style {
    accent()
}

/// 行首 `<type>:` 前缀：按类型色着色；拖拽源压暗；已完成项压暗并加删除线。
pub fn todo_type_prefix(color: TodoTypeColor, status: TodoStatus, dimmed: bool) -> Style {
    if dimmed {
        return muted();
    }
    let base = Style::default().fg(Color::Indexed(color.ansi_256()));
    if status == TodoStatus::Done {
        return base.add_modifier(Modifier::DIM | Modifier::CROSSED_OUT);
    }
    base
}

/// 类型色块（`/` 面板的圆点与别名）：只染前景，不改底色。
pub fn todo_type_swatch(color: TodoTypeColor) -> Style {
    Style::default().fg(Color::Indexed(color.ansi_256()))
}
