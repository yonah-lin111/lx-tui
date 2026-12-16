//! lx 输入框 `@` 提及面板：贴输入框上沿、与输入框等宽的候选浮层。
//!
//! 渲染、点击、悬停与滚轮共用同一份纯几何（`layout`）；只读状态、只写 Buffer。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::prompt::MentionTab;
use crate::app::state::Lx;
use crate::app::state::lx::LxMentionView;
use crate::app::state::lx::mention::ExternalModelStage;
use crate::ui::mention::{self, MENTION_DETAIL_MARGIN};
use crate::ui::style;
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

/// 绘制提及面板；当二级外部模型面板处于第一级（带搜索输入框）且聚焦时，返回相对 `area` 的硬件光标 `(row, col)`。
pub(crate) fn render(area: Rect, buf: &mut Buffer, lx: &Lx, focused: bool) -> Option<(u16, u16)> {
    if super::approval::visible(lx) {
        return None;
    }
    let editor = lx.active_editor();
    let input = super::input_rect(area, lx)?;
    let data = panel_data(editor, input.width)?;
    let items = data.items();
    let panel_rect = command_panel::render(
        panel_area(area, input),
        buf,
        &view(&items, &data, input, area, editor),
    )?;
    let picker = editor.mention().external_model_picker()?;
    if picker.in_variants() {
        return None;
    }
    // 预留的 context_lines 首行位于 `panel_rect.y + PANEL_BORDER_ROWS`，对齐 Subagent 后台搜索框样式。
    let search_y = panel_rect.y.saturating_add(PANEL_BORDER_ROWS);
    let search_x = panel_rect.x.saturating_add(2);
    let search_w = panel_rect
        .right()
        .saturating_sub(search_x)
        .saturating_sub(1);
    if search_y >= panel_rect.bottom() || search_w == 0 {
        return None;
    }
    let (abs_y, abs_x) = draw_external_model_search_row(
        buf,
        Rect::new(search_x, search_y, search_w, 1),
        &picker.filter,
        focused,
    )?;
    Some((abs_y.saturating_sub(area.y), abs_x.saturating_sub(area.x)))
}

/// 绘制 `@External` 模型面板过滤输入框（复用 Subagent 后台 `draw_search_row` 样式：`> ` + 单行视口 + 真实光标）。
fn draw_external_model_search_row(
    buf: &mut Buffer,
    rect: Rect,
    input: &crate::app::overlay::TextInput,
    focused: bool,
) -> Option<(u16, u16)> {
    if rect.width == 0 || rect.height == 0 {
        return None;
    }
    let mut x = rect.x;
    let icon_w = u16::try_from(text::INPUT_PREFIX_ICON.width()).unwrap_or(0);
    buf.set_stringn(
        x,
        rect.y,
        text::INPUT_PREFIX_ICON,
        usize::from(rect.width),
        style::accent(),
    );
    x = x.saturating_add(icon_w);
    if x < rect.right() {
        buf.set_stringn(x, rect.y, " ", 1, style::text());
        x = x.saturating_add(1);
    }
    let text_x = x;
    let width = usize::from(rect.right().saturating_sub(x));
    let view = crate::ui::widgets::input::view(input.text(), input.cursor(), width);
    if input.text().is_empty() {
        buf.set_stringn(
            x,
            rect.y,
            text::agent::EXTERNAL_MODEL_SEARCH_PLACEHOLDER,
            width,
            style::muted(),
        );
    } else {
        for span in crate::ui::widgets::input::build_styled_spans(
            view.visible,
            view.start_char,
            input.selection(),
        ) {
            let avail = usize::from(rect.right().saturating_sub(x));
            if avail == 0 {
                break;
            }
            buf.set_stringn(x, rect.y, span.content.as_ref(), avail, span.style);
            x = x
                .saturating_add(u16::try_from(span.content.width()).unwrap_or(0))
                .min(rect.right());
        }
    }
    focused.then(|| {
        (
            rect.y,
            text_x
                .saturating_add(view.cursor_col)
                .min(rect.right().saturating_sub(1)),
        )
    })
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
        MentionTab::Remote => text::MENTION_TAB_REMOTE,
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
        match &picker.stage {
            ExternalModelStage::Variants { model, variants } => {
                let is_current_model = picker.current_model_base() == Some(model.as_str());
                let cur_variant = if is_current_model {
                    picker.current_variant()
                } else {
                    None
                };
                let rows = variants
                    .iter()
                    .map(|variant| {
                        let current = is_current_model
                            && match cur_variant {
                                Some(cur) => cur.eq_ignore_ascii_case(variant),
                                None => variant.eq_ignore_ascii_case("default"),
                            };
                        PanelRow::Inline {
                            label: format!(
                                "{} {}",
                                if current {
                                    text::agent::STEP_MARK_DOT_FILLED
                                } else {
                                    text::agent::STEP_MARK_DOT_HOLLOW
                                },
                                variant
                            ),
                            preview: String::new(),
                        }
                    })
                    .collect();
                return Some(PanelData {
                    rows,
                    active: picker.window.active,
                    anchor: Some(picker.window.anchor),
                    viewport: picker.window.viewport,
                    scope: Some(model.clone()),
                    interactive: !variants.is_empty(),
                    tabs: Vec::new(),
                    title: Some(text::LX_MODEL_VARIANT_PANEL_TITLE),
                    footer: Some(text::LX_SLASH_PANEL_FOOTER),
                    context_lines: Vec::new(),
                });
            }
            ExternalModelStage::Models => {
                let filtered = picker.filtered_indices();
                let custom = picker.custom_model();
                let current_base = picker.current_model_base();
                let (rows, interactive) = if !filtered.is_empty() {
                    let rows = filtered
                        .iter()
                        .filter_map(|index| picker.options.get(*index))
                        .map(|option| {
                            let current = picker.current.as_deref() == Some(option.value.as_str())
                                || current_base == Some(option.value.as_str());
                            let label = format!(
                                "{} {}",
                                if current {
                                    text::agent::STEP_MARK_DOT_FILLED
                                } else {
                                    text::agent::STEP_MARK_DOT_HOLLOW
                                },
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
                            label: text::agent::external_model_custom_label(custom_id),
                            preview: text::agent::EXTERNAL_MODEL_CUSTOM_TAG.to_string(),
                        }],
                        true,
                    )
                } else {
                    let hint = if picker.options.is_empty() {
                        text::agent::EXTERNAL_MODEL_EMPTY_HINT
                    } else {
                        text::LX_SLASH_NO_MATCHES
                    };
                    (vec![PanelRow::Status(hint)], false)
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
                    // 预留 1 行给 Subagent 后台同款的 `> ` 过滤输入框（由 `draw_external_model_search_row` 绘制）。
                    context_lines: vec![PanelContextLine::new("", "")],
                });
            }
        }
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
                footer: Some(text::agent::LX_MENTION_FOOTER_EXTERNAL),
                ..PanelData::default()
            })
        }
        (MentionTab::Remote, LxMentionView::Empty | LxMentionView::Loading) => {
            Some(status(text::MENTION_REMOTE_EMPTY))
        }
        (MentionTab::Remote, LxMentionView::Items) => {
            let filtered = lx.mention_filtered_remote_hosts();
            if filtered.is_empty() {
                return Some(status(text::MENTION_REMOTE_EMPTY));
            }
            Some(PanelData {
                rows: filtered
                    .iter()
                    .map(|host| {
                        PanelRow::File(mention::mcp_row(&host.name, &host.detail, detail_width))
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
    let extra_context = if data.context_lines.is_empty() {
        0
    } else {
        u16::try_from(data.context_lines.len())
            .unwrap_or(u16::MAX)
            .saturating_add(1)
    };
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
        disabled_label_style: None,
        context_lines: &data.context_lines,
    }
}
