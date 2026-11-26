//! lx 输入框 `@` 提及面板：贴输入框上沿、与输入框等宽的候选浮层。
//!
//! 渲染、点击、悬停与滚轮共用同一份纯几何（`layout`）；只读状态、只写 Buffer。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::prompt::MentionTab;
use crate::app::state::Lx;
use crate::app::state::lx::LxMentionView;
use crate::ui::mention::{self, MENTION_DETAIL_MARGIN};
use crate::ui::text;
use crate::ui::widgets::command_panel::{
    self, CommandItem, CommandPanelView, PanelContextLine, PanelLayout, PanelPlacement, PanelTab,
};

/// 面板最多显示的内容行数；对齐 codex `MAX_POPUP_ROWS`（8），保证浮层观感统一。
pub(crate) const MAX_POPUP_ROWS: u16 = 8;
/// 面板顶部占用的行数（1 行上方空行间隔 + 1 行顶部蓝色横线，无底边框）。
pub(super) const PANEL_BORDER_ROWS: u16 = 2;
/// 面板底部快捷键提示块占用的行数（1 行空行间隔 + 1 行提示）。
pub(super) const PANEL_FOOTER_ROWS: u16 = 2;

/// 提及面板条目文本：候选文件/目录/skill/MCP/subagent（双行）或状态行（单行）。
enum PanelRow {
    File(mention::MentionRow),
    Inline { label: String, preview: String },
    Status(&'static str),
}

impl PanelRow {
    /// 组装命令面板条目。
    fn item(&self) -> CommandItem<'_> {
        match self {
            Self::File(row) => row.item(),
            Self::Inline { label, preview } => CommandItem::Inline {
                label,
                preview,
                tag: "",
            },
            Self::Status(label) => CommandItem::Inline {
                label,
                preview: "",
                tag: "",
            },
        }
    }
}

/// 提及面板渲染数据：条目、高亮、上方可用行预算、顶栏 Tab 与标题右侧目录名。
#[derive(Default)]
struct PanelData {
    rows: Vec<PanelRow>,
    active: usize,
    anchor: Option<usize>,
    viewport: Option<usize>,
    /// 当前进入的目录末段名；未进入文件夹或非 Files Tab 时 None（绘制在顶边右侧）。
    scope: Option<String>,
    /// 是否为交互候选（可点击采纳）；状态行时为 false。
    interactive: bool,
    tabs: Vec<PanelTab<'static>>,
    /// 面板标题；None 用默认 `Mention`。
    title: Option<&'static str>,
    /// 面板底部快捷键提示；None 用默认提及提示。
    footer: Option<&'static str>,
    /// 面板顶栏下方的固定上下文/输入行（如 `@External` 模型面板的 `Model:` 搜索输入框）。
    context_lines: Vec<PanelContextLine<'static>>,
}

impl PanelData {
    /// 组装条目视图。
    fn items(&self) -> Vec<CommandItem<'_>> {
        self.rows.iter().map(PanelRow::item).collect()
    }
}

/// 提及面板纯几何：面板矩形、内容区、首个可见条目与可见条目数、滚动条命中区。
///
/// 以输入框为唯一定位依据：`x` 与 `width` 等于输入框，底边紧贴输入框顶边，向上占用
/// 可用行；空间不足（放不下顶线 + 一行）或面板不存在时返回 None。
pub(crate) fn layout(area: Rect, lx: &Lx) -> Option<PanelLayout> {
    if super::approval::visible(lx) {
        return None;
    }
    let editor = lx.active_editor();
    let input = super::input_rect(area, lx)?;
    let data = panel_data(editor, input.width)?;
    let items = data.items();
    command_panel::layout(
        panel_area(area, input),
        &view(&items, &data, input, area, editor),
    )
}

/// 提及面板顶部 Tab 命中：返回被点中的 Tab 索引；面板未打开或未命中返回 None。
pub(crate) fn tab_at(area: Rect, lx: &Lx, column: u16, row: u16) -> Option<usize> {
    if super::approval::visible(lx) || lx.mention().external_models_open() {
        return None;
    }
    let layout = layout(area, lx)?;
    command_panel::tab_at(&layout, column, row)
}

/// 提及条目命中：返回可见条目索引；面板未打开、状态行或未命中返回 None。
pub(crate) fn item_at(area: Rect, lx: &Lx, column: u16, row: u16) -> Option<usize> {
    if super::approval::visible(lx) {
        return None;
    }
    let editor = lx.active_editor();
    let input = super::input_rect(area, lx)?;
    let data = panel_data(editor, input.width)?;
    if !data.interactive {
        return None;
    }
    let items = data.items();
    let layout = command_panel::layout(
        panel_area(area, input),
        &view(&items, &data, input, area, editor),
    )?;
    command_panel::item_at(&layout, &items, column, row)
}

/// 绘制提及面板；面板未打开或空间不足时不绘制。
pub(crate) fn render(area: Rect, buf: &mut Buffer, lx: &Lx) {
    if super::approval::visible(lx) {
        return;
    }
    let editor = lx.active_editor();
    let Some(input) = super::input_rect(area, lx) else {
        return;
    };
    let Some(data) = panel_data(editor, input.width) else {
        return;
    };
    let items = data.items();
    command_panel::render(
        panel_area(area, input),
        buf,
        &view(&items, &data, input, area, editor),
    );
}

/// 面板可用区域：左边缘对齐输入框，纵向仍以窗格内容区为界。
fn panel_area(area: Rect, input: Rect) -> Rect {
    Rect {
        x: input.x,
        width: input.width,
        ..area
    }
}

/// 提及面板顶栏 Tab 文案。
fn tab_label(tab: MentionTab) -> &'static str {
    match tab {
        MentionTab::Files => text::MENTION_TAB_FILES,
        MentionTab::RefDir => text::MENTION_TAB_REF_DIR,
        MentionTab::Skills => text::MENTION_TAB_SKILLS,
        MentionTab::Mcp => text::MENTION_TAB_MCP,
        MentionTab::Subagents => text::MENTION_TAB_SUBAGENTS,
        MentionTab::External => text::hybrid::MENTION_TAB_EXTERNAL,
    }
}

/// 提及面板渲染数据；面板不显示时返回 None。
fn panel_data(lx: &Lx, width: u16) -> Option<PanelData> {
    let tab = lx.mention().tab();
    let tabs: Vec<PanelTab<'static>> = lx
        .mention_tabs()
        .iter()
        .map(|tab| PanelTab {
            label: tab_label(*tab),
            active: lx.mention().tab() == *tab,
        })
        .collect();
    let status = |label: &'static str| PanelData {
        rows: vec![PanelRow::Status(label)],
        active: 0,
        anchor: None,
        viewport: None,
        scope: None,
        interactive: false,
        tabs: tabs.clone(),
        ..PanelData::default()
    };
    if let Some(picker) = lx.mention().external_model_picker() {
        let filtered = picker.filtered_indices();
        let custom = picker.custom_model();
        let (rows, interactive) = if !filtered.is_empty() {
            let rows = filtered
                .iter()
                .filter_map(|index| picker.options.get(*index))
                .map(|option| {
                    let current = picker.current.as_deref() == Some(option.value.as_str());
                    let label = format!(
                        "{} {}",
                        if current { "●" } else { "○" },
                        text::chat::single_line_label(&option.name)
                    );
                    PanelRow::Inline {
                        label,
                        preview: option.value.clone(),
                    }
                })
                .collect();
            (rows, true)
        } else if let Some(custom_id) = custom {
            (
                vec![PanelRow::Inline {
                    label: format!("Use custom model: {custom_id}"),
                    preview: "custom".to_string(),
                }],
                true,
            )
        } else {
            let hint = if picker.options.is_empty() {
                "Type a model id and press Enter"
            } else {
                text::LX_SLASH_NO_MATCHES
            };
            (vec![PanelRow::Status(hint)], false)
        };
        let input_line = if picker.filter.is_empty() {
            PanelContextLine::new("Model:", "█ Type to filter or enter model id...")
        } else {
            PanelContextLine::emphasized("Model:", format!("{}█", picker.filter))
        };
        return Some(PanelData {
            rows,
            active: picker.window.active,
            anchor: Some(picker.window.anchor),
            viewport: picker.window.viewport,
            scope: Some(picker.provider.clone()),
            interactive,
            tabs: Vec::new(),
            title: Some(text::LX_MODEL_PANEL_TITLE),
            footer: Some(text::LX_SLASH_PANEL_FOOTER),
            context_lines: vec![input_line],
        });
    }
    let detail_width = usize::from(width).saturating_sub(MENTION_DETAIL_MARGIN);
    match (tab, lx.mention().view(&lx.input, lx.cursor)) {
        (_, LxMentionView::Hidden) => None,
        (MentionTab::Files, LxMentionView::Loading) => Some(status(text::LX_MENTION_LOADING)),
        (MentionTab::Files, LxMentionView::Empty) => Some(status(text::LX_MENTION_EMPTY)),
        (MentionTab::Files, LxMentionView::Items) => {
            let panel = lx.mention().panel()?;
            Some(PanelData {
                rows: panel
                    .items()
                    .iter()
                    .map(|entry| PanelRow::File(mention::file_row(entry, detail_width)))
                    .collect(),
                active: panel.active(),
                anchor: Some(panel.anchor()),
                viewport: panel.viewport(),
                scope: panel.scope_name().map(str::to_string),
                interactive: true,
                tabs,
                ..PanelData::default()
            })
        }
        (MentionTab::RefDir, LxMentionView::Empty | LxMentionView::Loading) => {
            Some(status(text::MENTION_REF_DIR_EMPTY))
        }
        (MentionTab::RefDir, LxMentionView::Items) => {
            let filtered = lx.mention().filtered_ref_folders();
            if filtered.is_empty() {
                return Some(status(text::MENTION_REF_DIR_EMPTY));
            }
            Some(PanelData {
                rows: filtered
                    .iter()
                    .map(|folder| {
                        let name = folder.display_name();
                        let path_str = folder.path.display().to_string();
                        PanelRow::File(mention::folder_row(&name, &path_str, detail_width))
                    })
                    .collect(),
                active: lx.mention().ref_active(),
                anchor: Some(lx.mention().ref_anchor()),
                viewport: lx.mention().ref_viewport(),
                scope: None,
                interactive: true,
                tabs,
                ..PanelData::default()
            })
        }
        (MentionTab::Skills, LxMentionView::Empty | LxMentionView::Loading) => {
            Some(status(text::MENTION_SKILLS_EMPTY))
        }
        (MentionTab::Skills, LxMentionView::Items) => {
            let filtered = lx.mention().filtered_skills();
            if filtered.is_empty() {
                return Some(status(text::MENTION_SKILLS_EMPTY));
            }
            Some(PanelData {
                rows: filtered
                    .iter()
                    .map(|skill| {
                        PanelRow::File(mention::skill_row(
                            &skill.name,
                            &skill.description,
                            detail_width,
                        ))
                    })
                    .collect(),
                active: lx.mention().ref_active(),
                anchor: Some(lx.mention().ref_anchor()),
                viewport: lx.mention().ref_viewport(),
                scope: None,
                interactive: true,
                tabs,
                ..PanelData::default()
            })
        }
        (MentionTab::Mcp, LxMentionView::Empty | LxMentionView::Loading) => {
            Some(status(text::MENTION_MCP_EMPTY))
        }
        (MentionTab::Mcp, LxMentionView::Items) => {
            let filtered = lx.mention().filtered_mcp_servers();
            if filtered.is_empty() {
                return Some(status(text::MENTION_MCP_EMPTY));
            }
            Some(PanelData {
                rows: filtered
                    .iter()
                    .map(|server| {
                        PanelRow::File(mention::mcp_row(&server.name, &server.detail, detail_width))
                    })
                    .collect(),
                active: lx.mention().ref_active(),
                anchor: Some(lx.mention().ref_anchor()),
                viewport: lx.mention().ref_viewport(),
                scope: None,
                interactive: true,
                tabs,
                ..PanelData::default()
            })
        }
        (MentionTab::Subagents, LxMentionView::Empty | LxMentionView::Loading) => {
            Some(status(text::MENTION_SUBAGENTS_EMPTY))
        }
        (MentionTab::Subagents, LxMentionView::Items) => {
            let filtered = lx.mention().filtered_subagents();
            if filtered.is_empty() {
                return Some(status(text::MENTION_SUBAGENTS_EMPTY));
            }
            Some(PanelData {
                rows: filtered
                    .iter()
                    .map(|item| PanelRow::File(mention::subagent_row(item, detail_width)))
                    .collect(),
                active: lx.mention().ref_active(),
                anchor: Some(lx.mention().ref_anchor()),
                viewport: lx.mention().ref_viewport(),
                scope: None,
                interactive: true,
                tabs,
                ..PanelData::default()
            })
        }
        (MentionTab::External, LxMentionView::Empty | LxMentionView::Loading) => {
            Some(status(text::hybrid::MENTION_EXTERNAL_EMPTY))
        }
        (MentionTab::External, LxMentionView::Items) => {
            let filtered = lx.mention().filtered_external();
            if filtered.is_empty() {
                return Some(status(text::hybrid::MENTION_EXTERNAL_EMPTY));
            }
            Some(PanelData {
                rows: filtered
                    .iter()
                    .map(|item| PanelRow::File(mention::external_agent_row(item, detail_width)))
                    .collect(),
                active: lx.mention().ref_active(),
                anchor: Some(lx.mention().ref_anchor()),
                viewport: lx.mention().ref_viewport(),
                scope: None,
                interactive: true,
                tabs,
                ..PanelData::default()
            })
        }
    }
}

/// 面板视图：强制与输入框等宽、紧贴输入框上方、视口优先于窗口锚点。
///
/// 高度按候选数自适应收缩，上限为 `MAX_POPUP_ROWS + PANEL_BORDER_ROWS + PANEL_FOOTER_ROWS`。
fn view<'a>(
    items: &'a [CommandItem<'a>],
    data: &'a PanelData,
    input: Rect,
    area: Rect,
    lx: &Lx,
) -> CommandPanelView<'a> {
    let above = input.y.saturating_sub(area.y);
    let extra_context = u16::try_from(data.context_lines.len()).unwrap_or(0);
    let cap = above.min(
        MAX_POPUP_ROWS
            .saturating_add(PANEL_BORDER_ROWS)
            .saturating_add(PANEL_FOOTER_ROWS)
            .saturating_add(extra_context),
    );
    let is_files = lx.mention_tab() == MentionTab::Files;
    CommandPanelView {
        items,
        active: data.active,
        current: None,
        window_anchor: data.anchor,
        window_start: data.viewport,
        anchor_row: above,
        max_height: Some(cap),
        fixed_height: false,
        title: Some(data.title.unwrap_or(text::MENTION_PANEL_TITLE)),
        tabs: Some(&data.tabs),
        right_title: data.scope.as_deref(),
        footer: Some(data.footer.unwrap_or(if is_files {
            text::LX_MENTION_FOOTER_FILES
        } else {
            text::LX_MENTION_FOOTER_REF_DIR
        })),
        width: Some(input.width),
        placement: PanelPlacement::Above,
        borderless: true,
        hide_active_marker: !data.interactive,
        disabled: None,
        context_lines: &data.context_lines,
    }
}
