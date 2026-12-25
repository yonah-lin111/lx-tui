//! prompt 斜杠命令面板渲染：`/` 命令、`WorktreeChooser` 与 `/addTodo` 纵向卡片的只读映射、布局与命中。
//!
//! 状态由 app 层维护；这里只把状态映射为命令面板条目并计算布局/命中，不修改任何状态。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::prompt::Prompt;
use crate::ui::text;
use crate::ui::widgets::command_panel::{
    self, CommandItem, CommandPanelView, PanelLayout, TreeSubLine,
};

use super::panel_content_area;

/// `/addTodo` 选择面板聚合组中间子项（第 2 条且仍有第 3 条）树形前缀：4 格对齐首行 `P(n)`。
const TODO_CHOOSER_CHILD_MIDDLE: &str = "    ├─ ";
/// `/addTodo` 选择面板聚合组末位展示子项树形前缀：4 格对齐首行 `P(n)`。
const TODO_CHOOSER_CHILD_LAST: &str = "    └─ ";
/// `/addTodo` 选择面板单条 Todo 第 2 行续行对齐缩进（4 格，对齐首行 `P(n)`）。
const TODO_CHOOSER_SINGLE_CONT: &str = "    ";

/// `/addTodo` 纵向卡片第 2/3 行（单条续行或聚合组子成员）的拥有权快照。
pub(super) struct SlashRowSubLine {
    prefix: &'static str,
    text: String,
    type_prefix: Option<(usize, ratatui::style::Style)>,
    suffix: String,
}

impl SlashRowSubLine {
    fn as_tree_sub_line(&self) -> TreeSubLine<'_> {
        TreeSubLine {
            prefix: self.prefix,
            text: self.text.as_str(),
            type_prefix: self.type_prefix,
            suffix: self.suffix.as_str(),
        }
    }
}

/// `/addTodo` 纵向卡片条目载荷（装箱存储，避免拉大 `SlashRow` 枚举尺寸）。
pub(super) struct SlashTodoTree {
    status: &'static str,
    status_style: ratatui::style::Style,
    bracket_style: Option<ratatui::style::Style>,
    badge: &'static str,
    badge_style: ratatui::style::Style,
    line1: String,
    line1_type_prefix: Option<(usize, ratatui::style::Style)>,
    bind_tag: &'static str,
    bind_tag_style: ratatui::style::Style,
    sub1: Option<SlashRowSubLine>,
    sub2: Option<SlashRowSubLine>,
    prefix_style: ratatui::style::Style,
    text_style: ratatui::style::Style,
    suffix_style: ratatui::style::Style,
}

/// 斜杠命令面板条目：普通命令单行，`TodoChooser` 使用纵向卡片 `TodoTree` 布局。
pub(super) enum SlashRow {
    Inline {
        label: String,
        preview: String,
        tag: String,
    },
    TodoTree(Box<SlashTodoTree>),
}

/// 斜杠命令面板渲染数据：条目、高亮索引、当前已绑定项、窗口锚点/显式视口、锚点行、面板模式与顶部 Tab。
pub(super) struct SlashPanelData {
    rows: Vec<SlashRow>,
    pub(super) active: usize,
    pub(super) current: Option<usize>,
    anchor: usize,
    viewport: Option<usize>,
    anchor_row: u16,
    title: &'static str,
    pub(super) placeholder: bool,
    pub(super) is_todo_chooser: bool,
    pub(super) tabs: Option<[command_panel::PanelTab<'static>; 2]>,
}

/// 斜杠命令面板渲染数据（使用默认内置 Todo 类型色板，供布局命中与单测复用）；面板未打开或光标滚出视口返回 None。
pub(super) fn slash_panel_data(prompt: &Prompt, panel_width: u16) -> Option<SlashPanelData> {
    slash_panel_data_with_types(
        prompt,
        panel_width,
        &crate::config::todo::TodoTypesConfig::default(),
    )
}

/// 携带 Todo 类型色板的斜杠命令面板渲染数据；面板未打开或光标滚出视口返回 None。
pub(super) fn slash_panel_data_with_types(
    prompt: &Prompt,
    panel_width: u16,
    todo_types: &crate::config::todo::TodoTypesConfig,
) -> Option<SlashPanelData> {
    use crate::app::markdown::{SlashPanelKind, TodoChooserTab};
    use unicode_width::UnicodeWidthStr;
    let panel = prompt.slash_panel()?;
    let (anchor_row, _) = prompt.cursor_cell()?;
    let is_todo_chooser = matches!(panel.kind(), SlashPanelKind::TodoChooser { .. });
    let title = match panel.kind() {
        SlashPanelKind::Commands => text::SLASH_PANEL_TITLE,
        SlashPanelKind::WorktreeChooser { .. } => text::WORKTREE_PANEL_TITLE,
        SlashPanelKind::TodoChooser { .. } => text::TODO_PANEL_TITLE,
    };
    let tabs = match panel.kind() {
        SlashPanelKind::TodoChooser {
            tab,
            workspace_empty,
        } => Some([
            command_panel::PanelTab {
                label: if *workspace_empty {
                    text::TODO_CHOOSER_TAB_WORKSPACE_EMPTY
                } else {
                    text::TODO_CHOOSER_TAB_WORKSPACE
                },
                active: *tab == TodoChooserTab::Workspace,
            },
            command_panel::PanelTab {
                label: text::TODO_CHOOSER_TAB_GLOBAL,
                active: *tab == TodoChooserTab::Global,
            },
        ]),
        _ => None,
    };
    let placeholder = panel.items().iter().all(|item| {
        matches!(
            item.insertion,
            crate::app::markdown::SlashInsertion::Placeholder
        )
    });
    let current = panel.items().iter().position(|item| {
        matches!(
            &item.insertion,
            crate::app::markdown::SlashInsertion::TodoBind(entry) if entry.bind_state.is_current()
        )
    });
    // 面板内容区可用列数：扣除左右边框(2)、左内边距(1)、lead(1)、滚动条(1)及可选 `❯ ` 标记列。
    let marker_cols = if current.is_some() {
        text::CURRENT_ITEM_MARKER.width() + 1
    } else {
        0
    };
    let content_avail = usize::from(panel_width)
        .saturating_sub(marker_cols + 5)
        .max(1);
    Some(SlashPanelData {
        rows: panel
            .items()
            .iter()
            .map(|item| slash_row(item, content_avail, todo_types))
            .collect(),
        active: panel.active(),
        current,
        anchor: panel.anchor(),
        viewport: panel.viewport(),
        anchor_row,
        title,
        placeholder,
        is_todo_chooser,
        tabs,
    })
}

/// 匹配单条 Todo 文本行首 `<type>:` 前缀并返回 `(前缀字符数, 着色样式)`；未命中返回 `None`。
fn match_todo_type_prefix(
    raw: &str,
    status: crate::db::todo::TodoStatus,
    todo_types: &crate::config::todo::TodoTypesConfig,
) -> Option<(usize, ratatui::style::Style)> {
    let (entry, len) = todo_types.match_prefix(raw)?;
    Some((
        len,
        crate::ui::style::todo_type_prefix(entry.color, status, false),
    ))
}

/// 单条候选的渲染行：`/addTodo` 选择器采用树形同款对齐（无日期、无 `[todo]` 标签）。
fn slash_row(
    item: &crate::app::markdown::SlashItem,
    content_avail: usize,
    todo_types: &crate::config::todo::TodoTypesConfig,
) -> SlashRow {
    use crate::app::markdown::{CommandSource, SlashInsertion, TodoBindState};
    use crate::db::PromptTodoBinding;
    use crate::db::todo::TodoStatus;
    use crate::ui::style;
    use ratatui::style::Style;
    use unicode_width::UnicodeWidthStr;
    // tag 存纯文案，方括号由命令面板渲染层统一包裹。
    let tag = item.source.label().to_string();
    match item.source {
        CommandSource::Git => {
            let (label, preview, tag) = match &item.insertion {
                SlashInsertion::WorktreeChooser => (
                    text::SLASH_WORKTREE_LABEL.to_string(),
                    text::SLASH_WORKTREE_PREVIEW.to_string(),
                    tag,
                ),
                SlashInsertion::Placeholder => (item.preview.clone(), String::new(), String::new()),
                _ => (item.name.clone(), item.preview.clone(), tag),
            };
            SlashRow::Inline {
                label,
                preview,
                tag,
            }
        }
        CommandSource::Todo => match &item.insertion {
            SlashInsertion::TodoChooser => SlashRow::Inline {
                label: text::SLASH_TODO_LABEL.to_string(),
                preview: text::SLASH_TODO_PREVIEW.to_string(),
                tag,
            },
            SlashInsertion::RemoveTodo => SlashRow::Inline {
                label: text::SLASH_REMOVE_TODO_LABEL.to_string(),
                preview: text::SLASH_REMOVE_TODO_PREVIEW.to_string(),
                tag,
            },
            SlashInsertion::TodoBind(entry) => {
                let status = match entry.status {
                    TodoStatus::Todo => text::TODO_STATUS_TODO,
                    TodoStatus::InProgress => text::TODO_STATUS_IN_PROGRESS,
                    TodoStatus::Done => text::TODO_STATUS_DONE,
                };
                let status_style = match entry.status {
                    TodoStatus::Todo => style::todo_status_open(),
                    TodoStatus::InProgress => style::todo_status_active(),
                    TodoStatus::Done => style::todo_status_done(),
                };
                let bracket_style = entry.bind_state.is_bound().then(style::todo_bound_bracket);
                let (bind_tag, bind_tag_style) = match entry.bind_state {
                    TodoBindState::BoundCurrent => (
                        text::TODO_CHOOSER_TAG_CURRENT,
                        style::todo_chooser_current_tag(),
                    ),
                    TodoBindState::BoundOther => (
                        text::TODO_CHOOSER_TAG_BOUND,
                        style::todo_chooser_bound_tag(),
                    ),
                    TodoBindState::Unbound => ("", Style::default()),
                };
                let first_raw = entry.members.first().map_or("", |m| m.text.as_str());
                let badge = entry.priority.as_str();
                let badge_style = style::todo_priority_badge(entry.priority, entry.status);
                let prefix_style = style::todo_group_connector(entry.status);
                // 与右侧 Todo 面板及 Plan 步骤统一：未完成默认、进行中黄色、已完成灰色。
                let text_style = match entry.status {
                    TodoStatus::Todo => style::text(),
                    TodoStatus::InProgress => style::todo_status_active(),
                    TodoStatus::Done => style::todo_status_done(),
                };
                // 首行固定前缀宽度：`"[ ] "(4) + "P1 "(3) = 7` 列；若放得下 `bind_tag`，再预留 `1 + bind_tag.width()`。
                let head_fixed = status.width() + 1 + badge.width() + 1;
                let head_avail = content_avail.saturating_sub(head_fixed);
                let tag_reserve = if !bind_tag.is_empty()
                    && head_avail
                        >= first_raw
                            .width()
                            .min(command_panel::TREE_ROW_MIN_LINE1_WIDTH)
                            + 1
                            + bind_tag.width()
                {
                    1 + bind_tag.width()
                } else {
                    0
                };
                let first_w = head_avail.saturating_sub(tag_reserve).max(1);
                let (line1, line1_type_prefix, sub1, sub2) =
                    if matches!(entry.binding, PromptTodoBinding::Group(_)) {
                        let line1 = text::truncate_to_width(first_raw, first_w);
                        let line1_type_prefix =
                            match_todo_type_prefix(first_raw, entry.status, todo_types);
                        let sub1 = entry.members.get(1).map(|m1| {
                            let prefix = if entry.members.len() >= 3 {
                                TODO_CHOOSER_CHILD_MIDDLE
                            } else {
                                TODO_CHOOSER_CHILD_LAST
                            };
                            let child_w = content_avail.saturating_sub(prefix.width()).max(1);
                            SlashRowSubLine {
                                prefix,
                                text: text::truncate_to_width(&m1.text, child_w),
                                type_prefix: match_todo_type_prefix(
                                    &m1.text,
                                    entry.status,
                                    todo_types,
                                ),
                                suffix: String::new(),
                            }
                        });
                        let sub2 = entry.members.get(2).map(|m2| {
                            let prefix = TODO_CHOOSER_CHILD_LAST;
                            let suffix = if entry.members.len() > 3 {
                                format!(" (+{})", entry.members.len() - 3)
                            } else {
                                String::new()
                            };
                            let third_w = content_avail
                                .saturating_sub(prefix.width() + suffix.width())
                                .max(1);
                            SlashRowSubLine {
                                prefix,
                                text: text::truncate_to_width(&m2.text, third_w),
                                type_prefix: match_todo_type_prefix(
                                    &m2.text,
                                    entry.status,
                                    todo_types,
                                ),
                                suffix,
                            }
                        });
                        (line1, line1_type_prefix, sub1, sub2)
                    } else {
                        let cont_w = content_avail
                            .saturating_sub(TODO_CHOOSER_SINGLE_CONT.width())
                            .max(1);
                        let wrapped = crate::app::prompt::geometry::wrap_clamped_indented(
                            first_raw, first_w, cont_w, 2,
                        );
                        let line1 = wrapped.first().cloned().unwrap_or_default();
                        let full_type_prefix =
                            match_todo_type_prefix(first_raw, entry.status, todo_types);
                        let line1_chars = line1.chars().count();
                        let sub1 = wrapped.get(1).filter(|line| !line.is_empty()).map(|line| {
                            let cont_prefix = full_type_prefix.and_then(|(len, style)| {
                                let rem = len.saturating_sub(line1_chars);
                                (rem > 0).then_some((rem, style))
                            });
                            SlashRowSubLine {
                                prefix: TODO_CHOOSER_SINGLE_CONT,
                                text: line.clone(),
                                type_prefix: cont_prefix,
                                suffix: String::new(),
                            }
                        });
                        (line1, full_type_prefix, sub1, None)
                    };
                SlashRow::TodoTree(Box::new(SlashTodoTree {
                    status,
                    status_style,
                    bracket_style,
                    badge,
                    badge_style,
                    line1,
                    line1_type_prefix,
                    bind_tag,
                    bind_tag_style,
                    sub1,
                    sub2,
                    prefix_style,
                    text_style,
                    suffix_style: style::muted(),
                }))
            }
            SlashInsertion::Placeholder => SlashRow::Inline {
                label: item.preview.clone(),
                preview: String::new(),
                tag: String::new(),
            },
            _ => SlashRow::Inline {
                label: item.name.clone(),
                preview: item.preview.clone(),
                tag,
            },
        },
        _ => SlashRow::Inline {
            label: item.label(),
            preview: item.preview.clone(),
            tag,
        },
    }
}

/// 斜杠命令面板条目：支持单行指令与树形 Todo 选择条目。
pub(super) fn slash_items<'a>(data: &'a SlashPanelData) -> Vec<CommandItem<'a>> {
    slash_row_items(&data.rows)
}

/// 候选行 → 面板条目（斜杠与字母快捷共用）。
pub(super) fn slash_row_items(rows: &[SlashRow]) -> Vec<CommandItem<'_>> {
    rows.iter()
        .map(|row| match row {
            SlashRow::Inline {
                label,
                preview,
                tag,
            } => CommandItem::Inline {
                label: label.as_str(),
                preview: preview.as_str(),
                tag: tag.as_str(),
            },
            SlashRow::TodoTree(tree) => CommandItem::TreeRow {
                status: tree.status,
                status_style: tree.status_style,
                bracket_style: tree.bracket_style,
                badge: tree.badge,
                badge_style: tree.badge_style,
                line1: tree.line1.as_str(),
                line1_type_prefix: tree.line1_type_prefix,
                bind_tag: tree.bind_tag,
                bind_tag_style: tree.bind_tag_style,
                sub1: tree.sub1.as_ref().map(SlashRowSubLine::as_tree_sub_line),
                sub2: tree.sub2.as_ref().map(SlashRowSubLine::as_tree_sub_line),
                prefix_style: tree.prefix_style,
                text_style: tree.text_style,
                suffix_style: tree.suffix_style,
            },
        })
        .collect()
}

/// 斜杠命令面板视图：窗口锚定面板状态，显式视口优先；选择器换标题，`/addTodo` 与 `Mention` 共享半高上限。
fn slash_view<'a>(
    items: &'a [CommandItem<'a>],
    data: &'a SlashPanelData,
    max_height: Option<u16>,
) -> CommandPanelView<'a> {
    CommandPanelView {
        current: data.current,
        items,
        active: data.active,
        window_anchor: Some(data.anchor),
        window_start: data.viewport,
        anchor_row: data.anchor_row,
        max_height,
        // Todo 选择器顶栏直接展示 `Workspace │ Global` 双 Tab，省出标题列宽避免标准右栏把 Global 挤出。
        title: data.tabs.is_none().then_some(data.title),
        tabs: data.tabs.as_ref().map(|t| &t[..]),
        right_title: None,
        footer: Some(text::COMMAND_PANEL_FOOTER),
        hide_active_marker: data.placeholder,
        ..Default::default()
    }
}

/// 绘制斜杠命令面板（调用方已通过 `panel_content_area` 缩进）；面板未打开或光标滚出视口时返回 `false`。
pub(super) fn render_slash_panel_with_types(
    buf: &mut Buffer,
    area: Rect,
    prompt: &Prompt,
    todo_types: &crate::config::todo::TodoTypesConfig,
) -> bool {
    let Some(data) = slash_panel_data_with_types(prompt, area.width, todo_types) else {
        return false;
    };
    let items = slash_items(&data);
    let max_height = data.is_todo_chooser.then_some(area.height / 2);
    command_panel::render(area, buf, &slash_view(&items, &data, max_height));
    true
}

/// 斜杠命令面板布局；面板未打开或空间不足返回 None。
pub fn slash_layout(prompt: &Prompt, area: Rect) -> Option<PanelLayout> {
    let area = panel_content_area(area);
    let data = slash_panel_data(prompt, area.width)?;
    let items = slash_items(&data);
    let max_height = data.is_todo_chooser.then_some(area.height / 2);
    command_panel::layout(area, &slash_view(&items, &data, max_height))
}

/// 斜杠命令面板顶边框 Tab 命中：返回被点中的 Tab 下标；面板未打开、无 Tab 或未命中返回 None。
pub fn slash_tab_at(prompt: &Prompt, area: Rect, column: u16, row: u16) -> Option<usize> {
    let layout = slash_layout(prompt, area)?;
    command_panel::tab_at(&layout, column, row)
}

/// 斜杠命令面板命中：返回被点中的条目索引；面板未打开或未命中返回 None。
pub fn slash_item_at(prompt: &Prompt, area: Rect, column: u16, row: u16) -> Option<usize> {
    let area = panel_content_area(area);
    let data = slash_panel_data(prompt, area.width)?;
    if data.placeholder {
        return None;
    }
    let items = slash_items(&data);
    let max_height = data.is_todo_chooser.then_some(area.height / 2);
    let layout = command_panel::layout(area, &slash_view(&items, &data, max_height))?;
    command_panel::item_at(&layout, &items, column, row)
}

/// 斜杠命令面板矩形；用于滚轮命中。
pub fn slash_panel_rect(prompt: &Prompt, area: Rect) -> Option<Rect> {
    slash_layout(prompt, area).map(|layout| layout.rect)
}
