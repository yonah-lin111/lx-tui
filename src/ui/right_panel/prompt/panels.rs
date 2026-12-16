//! prompt 浮层面板渲染：粘贴选择、字母快捷、文件提及、斜杠与块命令的只读映射。
//!
//! 状态由 app 层维护；这里只把状态映射为命令面板条目并计算布局/命中，不修改任何状态。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::markdown::MentionEntry;
use crate::app::prompt::{PasteAction, Prompt, TextPasteAction};
use crate::ui::text;
use crate::ui::widgets::command_panel::{self, CommandItem, CommandPanelView, PanelLayout};

mod slash;

use self::slash::{SlashRow, render_slash_panel_with_types, slash_row_items};
pub use self::slash::{slash_item_at, slash_layout, slash_panel_rect, slash_tab_at};
#[cfg(test)]
use self::slash::{slash_items, slash_panel_data};

/// 粘贴面板渲染数据：操作行、高亮、显式视口、禁用掩码与锚点行。
struct PastePanelData {
    rows: Vec<(String, String)>,
    active: usize,
    viewport: Option<usize>,
    anchor_row: u16,
    disabled: Option<Vec<bool>>,
}

/// 文本粘贴面板渲染数据；面板未打开或光标滚出视口返回 None。
fn text_paste_panel_data(prompt: &Prompt) -> Option<PastePanelData> {
    let panel = prompt.text_paste_panel()?;
    let (anchor_row, _) = prompt.cursor_cell()?;
    let count = text::text_paste_lines(panel.line_count);
    let fold_hint = if panel.collapse_enabled() {
        count.clone()
    } else {
        text::TEXT_PASTE_TOO_LARGE.to_string()
    };
    let rows = panel
        .actions
        .iter()
        .map(|action| {
            let hint = match action {
                TextPasteAction::Raw => count.clone(),
                TextPasteAction::Fold(_) => fold_hint.clone(),
            };
            (action.label().into_owned(), hint)
        })
        .collect();
    Some(PastePanelData {
        rows,
        active: panel.active(),
        viewport: panel.viewport(),
        anchor_row,
        disabled: Some(panel.disabled_mask()),
    })
}

/// 路径粘贴面板渲染数据；面板未打开或光标滚出视口返回 None。
fn paste_panel_data(prompt: &Prompt) -> Option<PastePanelData> {
    if let Some(data) = text_paste_panel_data(prompt) {
        return Some(data);
    }
    let panel = prompt.paste_panel()?;
    let (anchor_row, _) = prompt.cursor_cell()?;
    let count = text::paste_item_count(panel.candidates.len());
    let rows = PasteAction::ALL
        .iter()
        .map(|action| match action {
            PasteAction::Reference => (
                text::PASTE_ACTION_REFERENCE.to_string(),
                if panel.reference_enabled() {
                    count.clone()
                } else {
                    text::PASTE_REFERENCE_UNSUPPORTED.to_string()
                },
            ),
            PasteAction::Path => (text::PASTE_ACTION_PATH.to_string(), count.clone()),
        })
        .collect();
    Some(PastePanelData {
        rows,
        active: panel.active(),
        viewport: None,
        anchor_row,
        disabled: None,
    })
}

/// 粘贴面板条目：单行（操作名 + 说明，无来源标签）。
fn paste_items<'a>(data: &'a PastePanelData) -> Vec<CommandItem<'a>> {
    data.rows
        .iter()
        .map(|(label, preview)| CommandItem::Inline {
            label,
            preview,
            tag: "",
        })
        .collect()
}

/// 粘贴面板视图：锚定光标行，显式视口优先，否则窗口跟随高亮；标题固定；不设高度上限。
fn paste_view<'a>(items: &'a [CommandItem<'a>], data: &'a PastePanelData) -> CommandPanelView<'a> {
    CommandPanelView {
        current: None,
        items,
        active: data.active,
        window_anchor: Some(data.active),
        window_start: data.viewport,
        anchor_row: data.anchor_row,
        max_height: None,
        title: Some(text::PASTE_PANEL_TITLE),
        right_title: None,
        footer: Some(text::LX_PASTE_PANEL_FOOTER),
        disabled: data.disabled.as_deref(),
        ..Default::default()
    }
}

/// 面板布局区域：向右缩进跳过左侧色条槽 `PROMPT_BLOCK_GUTTER_LEFT`，避免遮盖 `▎`。
fn panel_content_area(area: Rect) -> Rect {
    let offset = crate::ui::right_panel::prompt::geometry::PROMPT_BLOCK_GUTTER_LEFT.min(area.width);
    Rect {
        x: area.x.saturating_add(offset),
        width: area.width.saturating_sub(offset),
        ..area
    }
}

/// 粘贴面板布局；面板未打开或空间不足返回 None。
pub fn paste_layout(prompt: &Prompt, area: Rect) -> Option<PanelLayout> {
    let area = panel_content_area(area);
    let data = paste_panel_data(prompt)?;
    let items = paste_items(&data);
    command_panel::layout(area, &paste_view(&items, &data))
}

/// 粘贴面板命中：返回被点中的操作索引；面板未打开或未命中返回 None。
pub fn paste_item_at(prompt: &Prompt, area: Rect, column: u16, row: u16) -> Option<usize> {
    let area = panel_content_area(area);
    let data = paste_panel_data(prompt)?;
    let items = paste_items(&data);
    let layout = command_panel::layout(area, &paste_view(&items, &data))?;
    command_panel::item_at(&layout, &items, column, row)
}

/// 粘贴面板矩形；用于滚轮命中。
pub fn paste_panel_rect(prompt: &Prompt, area: Rect) -> Option<Rect> {
    paste_layout(prompt, area).map(|layout| layout.rect)
}

/// 字母快捷面板渲染数据：候选行、高亮、显式视口与锚点行。
struct ReferPanelData {
    rows: Vec<SlashRow>,
    active: usize,
    viewport: Option<usize>,
    anchor_row: u16,
}

/// 字母快捷面板渲染数据；面板未打开或光标滚出视口返回 None。
fn refer_panel_data(prompt: &Prompt) -> Option<ReferPanelData> {
    let panel = prompt.refer_panel()?;
    let (anchor_row, _) = prompt.cursor_cell()?;
    Some(ReferPanelData {
        rows: panel
            .items()
            .iter()
            .map(|candidate| SlashRow::Inline {
                label: candidate.name.clone(),
                preview: candidate.text.clone(),
                tag: candidate.tag.label().to_string(),
            })
            .collect(),
        active: panel.active(),
        viewport: panel.viewport(),
        anchor_row,
    })
}

/// 字母快捷面板视图：锚定光标行，显式视口优先，否则窗口跟随高亮；标题固定。
fn refer_view<'a>(items: &'a [CommandItem<'a>], data: &ReferPanelData) -> CommandPanelView<'a> {
    CommandPanelView {
        current: None,
        items,
        active: data.active,
        window_anchor: Some(data.active),
        window_start: data.viewport,
        anchor_row: data.anchor_row,
        max_height: None,
        title: Some(text::REFER_PANEL_TITLE),
        right_title: None,
        footer: Some(text::COMMAND_PANEL_FOOTER),
        ..Default::default()
    }
}

/// 字母快捷面板布局；面板未打开或空间不足返回 None。
pub fn refer_layout(prompt: &Prompt, area: Rect) -> Option<PanelLayout> {
    let area = panel_content_area(area);
    let data = refer_panel_data(prompt)?;
    let items = slash_row_items(&data.rows);
    command_panel::layout(area, &refer_view(&items, &data))
}

/// 字母快捷面板命中：返回被点中的候选索引；面板未打开或未命中返回 None。
pub fn refer_item_at(prompt: &Prompt, area: Rect, column: u16, row: u16) -> Option<usize> {
    let area = panel_content_area(area);
    let data = refer_panel_data(prompt)?;
    let items = slash_row_items(&data.rows);
    let layout = command_panel::layout(area, &refer_view(&items, &data))?;
    command_panel::item_at(&layout, &items, column, row)
}

/// 字母快捷面板矩形；用于滚轮命中。
pub fn refer_panel_rect(prompt: &Prompt, area: Rect) -> Option<Rect> {
    refer_layout(prompt, area).map(|layout| layout.rect)
}

/// 提及条目父路径可用宽度：面板最宽占满文本区，扣除两侧边框、滚动条列与行内前导空格。
const MENTION_DETAIL_MARGIN: usize = crate::ui::mention::MENTION_DETAIL_MARGIN;

/// 绘制浮层面板（使用默认内置 Todo 类型配色，供单测复用）。
#[cfg(test)]
pub(super) fn render_panels(buf: &mut Buffer, area: Rect, prompt: &Prompt) {
    render_panels_with_todo_types(
        buf,
        area,
        prompt,
        &crate::config::todo::TodoTypesConfig::default(),
    );
}

/// 绘制浮层面板：粘贴选择优先，其次文件提及、字母快捷、斜杠命令，最后块命令；
/// 状态由 app 层维护，这里只做只读映射。
pub(super) fn render_panels_with_todo_types(
    buf: &mut Buffer,
    area: Rect,
    prompt: &Prompt,
    todo_types: &crate::config::todo::TodoTypesConfig,
) {
    let area = panel_content_area(area);
    if let Some(data) = paste_panel_data(prompt) {
        let items = paste_items(&data);
        command_panel::render(area, buf, &paste_view(&items, &data));
        return;
    }
    if let Some(data) = mention_panel_data(prompt, area.width) {
        let items = data.items();
        command_panel::render(area, buf, &mention_view(&items, &data, area.height / 2));
        return;
    }
    if let Some(data) = refer_panel_data(prompt) {
        let items = slash_row_items(&data.rows);
        command_panel::render(area, buf, &refer_view(&items, &data));
        return;
    }
    if render_slash_panel_with_types(buf, area, prompt, todo_types) {
        return;
    }
    let Some(data) = block_panel_data(prompt) else {
        return;
    };
    let items = block_items(&data);
    command_panel::render(area, buf, &block_view(&items, &data));
}

/// 块命令面板渲染数据：条目文本、高亮索引、窗口锚点/显式视口与锚点行。
struct BlockPanelData {
    texts: Vec<(String, String)>,
    active: usize,
    anchor: usize,
    viewport: Option<usize>,
    anchor_row: u16,
}

/// 块命令面板渲染数据；面板未打开或光标滚出视口返回 None。
fn block_panel_data(prompt: &Prompt) -> Option<BlockPanelData> {
    let panel = prompt.panel()?;
    let (anchor_row, _) = prompt.cursor_cell()?;
    Some(BlockPanelData {
        texts: panel
            .items()
            .iter()
            .map(|id| text::block_command_text(*id))
            .collect(),
        active: panel.active(),
        anchor: panel.anchor(),
        viewport: panel.viewport(),
        anchor_row,
    })
}

/// 块命令面板条目：单行（名称 + 右侧预览，无来源标签）。
fn block_items<'a>(data: &'a BlockPanelData) -> Vec<CommandItem<'a>> {
    data.texts
        .iter()
        .map(|(label, preview)| CommandItem::Inline {
            label,
            preview,
            tag: "",
        })
        .collect()
}

/// 块命令面板视图：窗口锚定面板状态，显式视口优先，不设高度上限；顶边左侧为 `Markdown` 标题。
fn block_view<'a>(items: &'a [CommandItem<'a>], data: &BlockPanelData) -> CommandPanelView<'a> {
    CommandPanelView {
        current: None,
        items,
        active: data.active,
        window_anchor: Some(data.anchor),
        window_start: data.viewport,
        anchor_row: data.anchor_row,
        max_height: None,
        title: Some(text::BLOCK_PANEL_TITLE),
        right_title: None,
        footer: Some(text::COMMAND_PANEL_FOOTER),
        ..Default::default()
    }
}

/// 块命令面板布局；面板未打开或空间不足返回 None。
pub fn panel_layout(prompt: &Prompt, area: Rect) -> Option<PanelLayout> {
    let area = panel_content_area(area);
    let data = block_panel_data(prompt)?;
    let items = block_items(&data);
    command_panel::layout(area, &block_view(&items, &data))
}

/// 块命令面板命中：返回被点中的条目索引；面板未打开或未命中返回 None。
pub fn panel_item_at(prompt: &Prompt, area: Rect, column: u16, row: u16) -> Option<usize> {
    let area = panel_content_area(area);
    let data = block_panel_data(prompt)?;
    let items = block_items(&data);
    let layout = command_panel::layout(area, &block_view(&items, &data))?;
    command_panel::item_at(&layout, &items, column, row)
}

/// 块命令面板矩形；用于滚轮命中。
pub fn panel_rect(prompt: &Prompt, area: Rect) -> Option<Rect> {
    panel_layout(prompt, area).map(|layout| layout.rect)
}

/// 提及面板布局；面板未打开或空间不足返回 None。
pub fn mention_layout(prompt: &Prompt, area: Rect) -> Option<PanelLayout> {
    let area = panel_content_area(area);
    let data = mention_panel_data(prompt, area.width)?;
    let items = data.items();
    command_panel::layout(area, &mention_view(&items, &data, area.height / 2))
}

/// 提及面板顶边框 Tab 命中：返回被点中的 Tab 索引；面板未打开或未命中返回 None。
pub fn mention_tab_at(prompt: &Prompt, area: Rect, column: u16, row: u16) -> Option<usize> {
    let layout = mention_layout(prompt, area)?;
    command_panel::tab_at(&layout, column, row)
}

/// 提及面板命中：返回被点中的条目索引；面板未打开或未命中返回 None。
pub fn mention_item_at(prompt: &Prompt, area: Rect, column: u16, row: u16) -> Option<usize> {
    let area = panel_content_area(area);
    let data = mention_panel_data(prompt, area.width)?;
    if matches!(data.rows.first(), Some(MentionRowText::Empty(_))) {
        return None;
    }
    let items = data.items();
    let layout = command_panel::layout(area, &mention_view(&items, &data, area.height / 2))?;
    command_panel::item_at(&layout, &items, column, row)
}

/// 提及面板矩形；用于滚轮命中。
pub fn mention_panel_rect(prompt: &Prompt, area: Rect) -> Option<Rect> {
    mention_layout(prompt, area).map(|layout| layout.rect)
}

/// 坐标是否落在任意已打开的 Prompt 命令面板（粘贴 / `@` 提及 / 快捷引用 / `/` 斜杠 / 块命令）矩形内。
pub fn command_panel_contains(prompt: &Prompt, area: Rect, column: u16, row: u16) -> bool {
    let pos = (column, row).into();
    paste_panel_rect(prompt, area).is_some_and(|r| r.contains(pos))
        || mention_panel_rect(prompt, area).is_some_and(|r| r.contains(pos))
        || refer_panel_rect(prompt, area).is_some_and(|r| r.contains(pos))
        || slash_panel_rect(prompt, area).is_some_and(|r| r.contains(pos))
        || panel_rect(prompt, area).is_some_and(|r| r.contains(pos))
}

/// 提及面板条目：文件候选（图标 + 文件名 + 父目录明细）、取根选择（单行）或空状态（单行置灰）。
enum MentionRowText {
    File(crate::ui::mention::MentionRow),
    Choice { label: &'static str },
    Empty(&'static str),
}

impl MentionRowText {
    /// 组装条目视图：文件双行展示（目录按目录色），取根选择单行，空状态置灰单行。
    fn item(&self) -> CommandItem<'_> {
        match self {
            Self::File(row) => row.item(),
            Self::Choice { label } => CommandItem::Inline {
                label,
                preview: "",
                tag: "",
            },
            Self::Empty(label) => CommandItem::Inline {
                label,
                preview: "",
                tag: "",
            },
        }
    }
}

/// 提及面板渲染数据：条目、高亮索引、窗口锚点/显式视口、锚点行、当前目录名与标题。
struct MentionPanelData {
    rows: Vec<MentionRowText>,
    active: usize,
    anchor: usize,
    viewport: Option<usize>,
    anchor_row: u16,
    /// 当前进入的目录末段名；未进入文件夹时 None。
    scope: Option<String>,
    /// 面板标题：`Files`，选定取根后追加 `-[main]` / `-[wt]`。
    title: String,
    /// 取根选择器：两项单行、不显示目录导航页脚。
    chooser: bool,
    tab: crate::app::prompt::MentionTab,
    tabs: Vec<command_panel::PanelTab<'static>>,
    root_label: Option<&'static str>,
}

impl MentionPanelData {
    /// 组装条目视图；图标列固定占位，标签与明细借用自身文本。
    fn items(&self) -> Vec<CommandItem<'_>> {
        self.rows.iter().map(MentionRowText::item).collect()
    }
}

fn prompt_tab_label(tab: crate::app::prompt::MentionTab) -> &'static str {
    use crate::app::prompt::MentionTab;
    match tab {
        MentionTab::Files => text::MENTION_TAB_FILES,
        MentionTab::RefDir => text::MENTION_TAB_REF_DIR,
        MentionTab::Skills => text::MENTION_TAB_SKILLS,
        MentionTab::Mcp => text::MENTION_TAB_MCP,
        MentionTab::Remote => text::MENTION_TAB_REMOTE,
        MentionTab::Subagents => text::MENTION_TAB_SUBAGENTS,
        MentionTab::External => text::hybrid::MENTION_TAB_EXTERNAL,
    }
}

/// 提及面板渲染数据；面板未打开或光标滚出视口返回 None。
fn mention_panel_data(prompt: &Prompt, width: u16) -> Option<MentionPanelData> {
    let (anchor_row, _) = prompt.cursor_cell()?;
    let detail_width = usize::from(width).saturating_sub(MENTION_DETAIL_MARGIN);
    let tab = prompt.mention_tab();
    let tabs: Vec<command_panel::PanelTab<'static>> = prompt
        .mention_tabs()
        .iter()
        .map(|candidate| command_panel::PanelTab {
            label: prompt_tab_label(*candidate),
            active: tab == *candidate,
        })
        .collect();
    if let Some(active) = prompt.mention_chooser() {
        return Some(MentionPanelData {
            rows: crate::app::prompt::MentionRootChoice::ALL
                .iter()
                .map(|choice| MentionRowText::Choice {
                    label: choice.label(),
                })
                .collect(),
            active,
            anchor: active,
            viewport: None,
            anchor_row,
            scope: None,
            title: text::MENTION_PANEL_TITLE.to_string(),
            chooser: true,
            tab,
            tabs,
            root_label: None,
        });
    }
    match tab {
        crate::app::prompt::MentionTab::Files => {
            if let Some(panel) = prompt.mention() {
                Some(MentionPanelData {
                    rows: panel
                        .items()
                        .iter()
                        .map(|entry| mention_row_text(entry, detail_width))
                        .collect(),
                    active: panel.active(),
                    anchor: panel.anchor(),
                    viewport: panel.viewport(),
                    anchor_row,
                    scope: panel.scope_name().map(str::to_string).or_else(|| {
                        (crate::app::markdown::mention_scope(&panel.trigger().query) == Some("/"))
                            .then(|| "/".to_string())
                    }),
                    title: mention_title(prompt),
                    chooser: false,
                    tab,
                    tabs,
                    root_label: prompt.mention_root_label(),
                })
            } else if prompt.mention_active() {
                let empty_label = match prompt.remote_mention_status() {
                    Some(crate::app::prompt::RemoteMentionStatus::Connecting) => {
                        text::REMOTE_MENTION_CONNECTING
                    }
                    Some(crate::app::prompt::RemoteMentionStatus::Disconnected) => {
                        text::REMOTE_MENTION_DISCONNECTED
                    }
                    Some(crate::app::prompt::RemoteMentionStatus::HostUnavailable) => {
                        text::REMOTE_MENTION_HOST_UNAVAILABLE
                    }
                    _ if prompt.mention_loading() => text::LX_MENTION_LOADING,
                    _ if prompt.remote_mention_error().is_some() => {
                        text::REMOTE_MENTION_SCAN_FAILED
                    }
                    _ => text::LX_MENTION_EMPTY,
                };
                Some(MentionPanelData {
                    rows: vec![MentionRowText::Empty(empty_label)],
                    active: 0,
                    anchor: 0,
                    viewport: None,
                    anchor_row,
                    scope: None,
                    title: mention_title(prompt),
                    chooser: false,
                    tab,
                    tabs,
                    root_label: prompt.mention_root_label(),
                })
            } else {
                None
            }
        }
        crate::app::prompt::MentionTab::RefDir => {
            if !prompt.mention_active() {
                return None;
            }
            let filtered = prompt.mention_filtered_ref_folders();
            let rows = if filtered.is_empty() {
                vec![MentionRowText::Empty(text::MENTION_REF_DIR_EMPTY)]
            } else {
                filtered
                    .iter()
                    .map(|folder| ref_folder_row_text(folder, detail_width))
                    .collect()
            };
            Some(MentionPanelData {
                rows,
                active: prompt.mention_ref_active(),
                anchor: prompt.mention_ref_anchor(),
                viewport: prompt.mention_ref_viewport(),
                anchor_row,
                scope: None,
                title: mention_title(prompt),
                chooser: false,
                tab,
                tabs,
                root_label: None,
            })
        }
        crate::app::prompt::MentionTab::Skills => {
            if !prompt.mention_active() {
                return None;
            }
            let filtered = prompt.mention_filtered_skills();
            let rows = if filtered.is_empty() {
                vec![MentionRowText::Empty(text::MENTION_SKILLS_EMPTY)]
            } else {
                filtered
                    .iter()
                    .map(|skill| {
                        MentionRowText::File(crate::ui::mention::skill_row(
                            &skill.name,
                            &skill.description,
                            detail_width,
                        ))
                    })
                    .collect()
            };
            Some(MentionPanelData {
                rows,
                active: prompt.mention_ref_active(),
                anchor: prompt.mention_ref_anchor(),
                viewport: prompt.mention_ref_viewport(),
                anchor_row,
                scope: None,
                title: mention_title(prompt),
                chooser: false,
                tab,
                tabs,
                root_label: None,
            })
        }
        crate::app::prompt::MentionTab::Mcp => {
            if !prompt.mention_active() {
                return None;
            }
            let filtered = prompt.mention_filtered_mcp_servers();
            let rows = if filtered.is_empty() {
                vec![MentionRowText::Empty(text::MENTION_MCP_EMPTY)]
            } else {
                filtered
                    .iter()
                    .map(|server| {
                        MentionRowText::File(crate::ui::mention::mcp_row(
                            &server.name,
                            &server.detail,
                            detail_width,
                        ))
                    })
                    .collect()
            };
            Some(MentionPanelData {
                rows,
                active: prompt.mention_ref_active(),
                anchor: prompt.mention_ref_anchor(),
                viewport: prompt.mention_ref_viewport(),
                anchor_row,
                scope: None,
                title: mention_title(prompt),
                chooser: false,
                tab,
                tabs,
                root_label: None,
            })
        }
        crate::app::prompt::MentionTab::Remote => {
            let filtered = prompt.mention_filtered_remote_hosts();
            let rows = if filtered.is_empty() {
                vec![MentionRowText::Empty(text::MENTION_REMOTE_EMPTY)]
            } else {
                filtered
                    .iter()
                    .map(|host| {
                        MentionRowText::File(crate::ui::mention::mcp_row(
                            &host.name,
                            &host.detail,
                            detail_width,
                        ))
                    })
                    .collect()
            };
            Some(MentionPanelData {
                rows,
                active: prompt.mention_ref_active(),
                anchor: prompt.mention_ref_anchor(),
                viewport: prompt.mention_ref_viewport(),
                anchor_row,
                scope: None,
                title: mention_title(prompt),
                chooser: false,
                tab,
                tabs,
                root_label: None,
            })
        }
        crate::app::prompt::MentionTab::Subagents | crate::app::prompt::MentionTab::External => {
            None
        }
    }
}

/// 构造引用文件夹条目展示。
fn ref_folder_row_text(
    folder: &crate::app::referenced::ReferencedFolder,
    detail_width: usize,
) -> MentionRowText {
    let name = folder.display_name();
    let path_str = folder.path.display().to_string();
    MentionRowText::File(crate::ui::mention::folder_row(
        &name,
        &path_str,
        detail_width,
    ))
}

/// 提及面板标题：绑定 linked worktree 且已选定取根时追加 `-[main]` / `-[wt]`。
fn mention_title(prompt: &Prompt) -> String {
    match prompt.mention_root_label() {
        Some(label) => format!("{}-[{label}]", text::MENTION_PANEL_TITLE),
        None => text::MENTION_PANEL_TITLE.to_string(),
    }
}

/// 提及面板视图：最大高度取容器（prompt 内容区）的一半；显式视口优先于窗口锚点。
///
/// 顶边为 Tab 标签页，右侧为当前目录名（未进入文件夹时不显示），底边为动态快捷键提示。
fn mention_view<'a>(
    items: &'a [CommandItem<'a>],
    data: &'a MentionPanelData,
    max_height: u16,
) -> CommandPanelView<'a> {
    let footer = if data.chooser {
        Some(text::COMMAND_PANEL_FOOTER)
    } else if data.tab == crate::app::prompt::MentionTab::Files {
        Some(text::MENTION_FOOTER_FILES)
    } else {
        Some(text::MENTION_FOOTER_REF_DIR)
    };
    let right_title = data.scope.as_deref().or(data.root_label);
    CommandPanelView {
        current: None,
        items,
        active: data.active,
        window_anchor: Some(data.anchor),
        window_start: data.viewport,
        anchor_row: data.anchor_row,
        max_height: Some(max_height),
        title: Some(data.title.as_str()),
        tabs: (!data.chooser).then_some(&data.tabs[..]),
        right_title,
        footer,
        hide_active_marker: matches!(data.rows.first(), Some(MentionRowText::Empty(_))),
        ..Default::default()
    }
}

/// 提及条目展示：第一行目录/文件图标 + 文件名（目录带 `/`），第二行 `└─ ` 前缀的父目录。
///
/// 父目录超出可用宽度时按显示列中间截断（保留路径首尾），对齐 opencode 的路径省略逻辑。
fn mention_row_text(entry: &MentionEntry, detail_width: usize) -> MentionRowText {
    MentionRowText::File(crate::ui::mention::file_row(entry, detail_width))
}

#[cfg(test)]
mod tests;
