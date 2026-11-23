//! `@` Todo 类型命令面板：几何、命中与渲染。
//!
//! 完全复用 `ui::widgets::command_panel`（青色强调边框、框内 `@Command  All · Built-in · Custom`
//! 顶栏、1 行呼吸空白、右侧 `[built-in]`/`[custom]` 标签、底栏快捷键提示与溢出滚动条）。
//! 面板占满列表内容区整宽，贴在编辑行（支持 1~3 行软折）下方（下方空间不足时翻转到上方），
//! 绝不覆盖编辑行本身；渲染只读状态：命中与绘制共用同一套布局计算。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::state::AppState;
use crate::app::state::todo::TodoTypeTab;
use crate::config::todo::TodoTypeEntry;
use crate::ui::widgets::command_panel::{
    self, CommandItem, CommandPanelView, PanelLayout, PanelPlacement, PanelTab,
};
use crate::ui::{style, text};

use super::{effective_list_rect, layout_visible_items};

/// 面板最小可用宽度（列，含边框）。
const MIN_WIDTH: u16 = 12;

/// 面板布局输入快照：子画布、锚点行、放置偏好与候选数据。
struct TypePanelData {
    sub_area: Rect,
    anchor_row: u16,
    placement: PanelPlacement,
    width: u16,
    max_height: u16,
    tab: TodoTypeTab,
    candidates: Vec<TodoTypeEntry>,
    labels: Vec<String>,
    active: usize,
    anchor: usize,
    viewport: Option<usize>,
}

impl TypePanelData {
    fn items(&self) -> Vec<CommandItem<'_>> {
        if self.candidates.is_empty() {
            return vec![CommandItem::Inline {
                label: text::TODO_TYPE_PANEL_EMPTY,
                preview: "",
                tag: "",
            }];
        }
        self.candidates
            .iter()
            .zip(self.labels.iter())
            .map(|(entry, label)| {
                let swatch = style::todo_type_swatch(entry.color);
                let tag = if entry.builtin {
                    text::TODO_TYPE_PANEL_BUILTIN
                } else {
                    text::TODO_TYPE_PANEL_CUSTOM
                };
                CommandItem::Stacked {
                    icon: Some(text::TODO_TYPE_PANEL_MARKER),
                    icon_style: swatch,
                    label: label.as_str(),
                    label_style: swatch,
                    detail: "",
                    tag,
                }
            })
            .collect()
    }
}

fn panel_tabs(tab: TodoTypeTab) -> [PanelTab<'static>; 3] {
    [
        PanelTab {
            label: text::TODO_TYPE_PANEL_TAB_ALL,
            active: tab == TodoTypeTab::All,
        },
        PanelTab {
            label: text::TODO_TYPE_PANEL_TAB_BUILTIN,
            active: tab == TodoTypeTab::BuiltIn,
        },
        PanelTab {
            label: text::TODO_TYPE_PANEL_TAB_CUSTOM,
            active: tab == TodoTypeTab::Custom,
        },
    ]
}

fn panel_data(panel: Rect, state: &AppState) -> Option<TypePanelData> {
    if !state.todo.type_panel_open() {
        return None;
    }
    let list = effective_list_rect(panel, state);
    if list.width < MIN_WIDTH || list.height < 3 {
        return None;
    }
    let visible = layout_visible_items(panel, state);
    let edit = state.todo.editing()?;
    let display = match &edit.target {
        None => edit.at,
        Some(id) => state.todo.items().iter().position(|item| item.id == *id)?,
    };
    let item = visible.items.iter().find(|item| item.display == display)?;
    let anchor_top = item.y;
    let anchor_bottom = item.y.saturating_add(item.rendered_rows);
    let below = list.bottom().saturating_sub(anchor_bottom);
    let above = anchor_top.saturating_sub(list.y);
    let candidates = state.todo.type_panel_candidates();
    let max_height = (list.height / 2)
        .max(8)
        .min(list.height.saturating_sub(1).max(3));
    let content_rows = u16::try_from(candidates.len().max(1)).unwrap_or(u16::MAX);
    let full_available = below.max(above).min(max_height);
    let chrome = if full_available >= 7 { 6u16 } else { 2 };
    let desired_below = content_rows.saturating_add(chrome).min(max_height);
    let place_below = below >= desired_below || below >= above;
    let (sub_area, anchor_row, placement) = if place_below {
        (
            Rect::new(
                list.x,
                anchor_bottom.saturating_sub(1),
                list.width,
                below.saturating_add(1),
            ),
            0,
            PanelPlacement::Auto,
        )
    } else {
        (
            Rect::new(list.x, list.y, list.width, above.saturating_add(1)),
            above,
            PanelPlacement::Above,
        )
    };
    let labels = candidates
        .iter()
        .map(|entry| format!("{}:", entry.name))
        .collect();
    Some(TypePanelData {
        sub_area,
        anchor_row,
        placement,
        width: list.width,
        max_height,
        tab: state.todo.type_panel_tab(),
        candidates,
        labels,
        active: state.todo.type_panel_active(),
        anchor: state.todo.type_panel_anchor(),
        viewport: state.todo.type_panel_viewport(),
    })
}

fn panel_view<'a>(
    items: &'a [CommandItem<'a>],
    tabs: &'a [PanelTab<'static>; 3],
    data: &TypePanelData,
) -> CommandPanelView<'a> {
    let empty = data.candidates.is_empty();
    CommandPanelView {
        items,
        active: if empty { 0 } else { data.active },
        current: None,
        window_anchor: Some(if empty { 0 } else { data.anchor }),
        window_start: if empty { None } else { data.viewport },
        anchor_row: data.anchor_row,
        max_height: Some(data.max_height),
        title: Some(text::MENTION_PANEL_TITLE),
        tabs: Some(tabs),
        right_title: None,
        footer: Some(text::TODO_TYPE_PANEL_FOOTER),
        width: Some(data.width),
        placement: data.placement,
        borderless: false,
        hide_active_marker: empty,
        ..Default::default()
    }
}

/// 面板完整布局；未打开、编辑行不可见或空间不足时返回 None。
pub fn type_panel_layout(panel: Rect, state: &AppState) -> Option<PanelLayout> {
    let data = panel_data(panel, state)?;
    let tabs = panel_tabs(data.tab);
    let items = data.items();
    command_panel::layout(data.sub_area, &panel_view(&items, &tabs, &data))
}

/// 面板矩形；未打开、编辑行不可见或空间不足时返回 None。
pub fn type_panel_rect(panel: Rect, state: &AppState) -> Option<Rect> {
    type_panel_layout(panel, state).map(|layout| layout.rect)
}

/// 命中的顶栏 Tab 下标；未打开或未命中返回 None。
pub fn type_panel_tab_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<usize> {
    let layout = type_panel_layout(panel, state)?;
    command_panel::tab_at(&layout, column, row)
}

/// 命中的候选下标（空态或未命中返回 None）。
pub fn type_panel_row_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<usize> {
    let data = panel_data(panel, state)?;
    if data.candidates.is_empty() {
        return None;
    }
    let tabs = panel_tabs(data.tab);
    let items = data.items();
    let layout = command_panel::layout(data.sub_area, &panel_view(&items, &tabs, &data))?;
    command_panel::item_at(&layout, &items, column, row)
}

/// 绘制面板：完全委托 `command_panel::render`。
pub fn render(panel: Rect, buf: &mut Buffer, state: &AppState) {
    let Some(data) = panel_data(panel, state) else {
        return;
    };
    let tabs = panel_tabs(data.tab);
    let items = data.items();
    command_panel::render(data.sub_area, buf, &panel_view(&items, &tabs, &data));
}
