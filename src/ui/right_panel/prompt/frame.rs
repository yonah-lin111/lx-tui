//! Prompt 面板体：工具栏、标题行、正文/树/页列表视图、滚动条与页码控件命中。

use ratatui::Frame;
use ratatui::layout::Rect;

use crate::app::prompt::todo_selection::TodoTextPos;
use crate::app::prompt::{PromptEditing, PromptMode, page_display_title, page_rows};
use crate::app::state::{AgentPromptPairState, AppState, RightTab};

use crate::ui::{layout, text, widgets};

/// 编辑视图标题：绑定条目的名称；临时提示词显示固定标题；无绑定不显示。
pub(crate) fn prompt_edit_title(state: &AppState) -> Option<String> {
    let panel = &state.prompt_owner().prompt_panel;
    match panel.editing? {
        PromptEditing::Item(id) => panel.tree.item(id).map(|item| item.name.clone()),
        PromptEditing::Temp(_) => Some(text::PROMPT_DRAFT_TITLE.to_string()),
    }
}

/// 本页 `&&&` 模板块状态（编辑视图标题行的状态标签；无闭合块时 None）。
///
/// 未闭合的 `&&&` 不显示标签：`toggle_template_status` 无法改写缺少合法 `--end` 的块。
fn prompt_template_status(state: &AppState) -> Option<crate::app::markdown::TemplateStatus> {
    crate::app::markdown::block_spans(state.prompt.text())
        .into_iter()
        .find(|span| span.kind == crate::app::markdown::BlockKind::Template && span.closed)
        .map(|span| span.status)
}

/// 标题行标题来源：树视图无标题（纯分割线），编辑视图与页列表视图展示标题与页信息。
enum TitleSource {
    Tree,
    Editor {
        title: Option<String>,
        draft: bool,
        page: Option<PromptPageHeader>,
        status: Option<crate::app::markdown::TemplateStatus>,
        pair_state: Option<AgentPromptPairState>,
    },
    Pages {
        title: Option<String>,
        draft: bool,
        page: Option<PromptPageHeader>,
    },
}

/// 读当前面板的标题行来源（名称与页信息按所有权持有，供调用方借用组装）。
fn title_source(state: &AppState) -> TitleSource {
    let panel = &state.prompt_owner().prompt_panel;
    let draft = matches!(panel.editing, Some(PromptEditing::Temp(_)));
    match panel.mode {
        PromptMode::Tree => TitleSource::Tree,
        PromptMode::Editor => TitleSource::Editor {
            title: prompt_edit_title(state),
            draft,
            page: prompt_page_header(state),
            status: prompt_template_status(state),
            pair_state: state.prompt_agent_pair_state(),
        },
        PromptMode::Pages => TitleSource::Pages {
            title: prompt_edit_title(state),
            draft,
            page: prompt_page_header(state),
        },
    }
}

/// 页信息 → 标题行渲染/命中数据。
fn page_header_data(page: Option<&PromptPageHeader>) -> Option<super::PageHeaderData<'_>> {
    page.map(|page| super::PageHeaderData {
        current: page.current,
        total: page.total,
        name: &page.name,
        arrows: page.arrows,
    })
}

/// 显示中编辑目标的页信息：当前序号（1 起）、总页数、副标题（页名或 `pages`）与是否显示箭头。
pub(crate) struct PromptPageHeader {
    pub(crate) current: usize,
    pub(crate) total: usize,
    pub(crate) name: String,
    pub(crate) arrows: bool,
}

/// 读显示中编辑目标的页信息；树视图或未绑定目标时为 None。
pub(crate) fn prompt_page_header(state: &AppState) -> Option<PromptPageHeader> {
    let panel = &state.workspaces.get(state.prompt_workspace())?.prompt_panel;
    let (pages, active) = panel.editing_pages()?;
    match panel.mode {
        PromptMode::Tree => None,
        PromptMode::Editor => {
            let index = pages.iter().position(|page| page.id == active).unwrap_or(0);
            let page = pages.get(index)?;
            Some(PromptPageHeader {
                current: index + 1,
                total: pages.len(),
                name: page_display_title(page, index, state.prompt.text()),
                arrows: true,
            })
        }
        PromptMode::Pages => {
            let rows = page_rows(pages, active, panel.pages_view.search.text());
            // 无匹配行时计数为 `0/m`，与列表正文的 `no matching pages` 保持一致。
            let current = rows
                .get(panel.pages_view.selected)
                .and_then(|row| pages.iter().position(|page| page.id == row.page))
                .map(|index| index + 1)
                .unwrap_or(0);
            Some(PromptPageHeader {
                current,
                total: pages.len(),
                name: text::PROMPT_PAGES_LABEL.to_string(),
                arrows: false,
            })
        }
    }
}

/// 标题行几何：工具栏下一行**整行**（含两侧边框列）；表头隐藏时为 None。
pub fn title_row(panel: Rect) -> Option<Rect> {
    crate::ui::right_panel::prompt::geometry::prompt_divider_rect(panel).map(|row| Rect {
        x: panel.x,
        width: panel.width,
        ..row
    })
}

/// 坐标是否落在标题行（标题/页控件所在的控件区）。
pub fn prompt_title_at(panel: Rect, column: u16, row: u16) -> bool {
    title_row(panel).is_some_and(|title| title.contains((column, row).into()))
}

/// 命中 prompt 工具栏页控件（编辑视图与页列表视图）。
pub fn prompt_page_control_at(
    panel: Rect,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<super::PageControl> {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return None;
    }
    let bar = crate::ui::right_panel::prompt::geometry::prompt_toolbar_rect(panel)?;
    let (title, page) = match title_source(state) {
        TitleSource::Editor { title, page, .. } | TitleSource::Pages { title, page, .. } => {
            (title, page)
        }
        TitleSource::Tree => return None,
    };
    let page = page.as_ref()?;
    let data = super::TitleRowData {
        title: Some(title.as_deref().unwrap_or("")),
        draft: false,
        page: page_header_data(Some(page)),
        pair_state: None,
    };
    super::page_control_at(bar, &data, column, row)
}

/// 标题行页名状态矩形（渲染、点击切换状态与 tooltip 共用）；编辑视图且本页存在 `&&&` 时非空。
pub fn prompt_status_rect(panel: Rect, state: &AppState) -> Option<Rect> {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return None;
    }
    let area = title_row(panel)?;
    let TitleSource::Editor {
        title,
        draft,
        page,
        status,
        pair_state,
    } = title_source(state)
    else {
        return None;
    };
    let _status = status?;
    let data = super::TitleRowData {
        title: title.as_deref().or(Some("")),
        draft,
        page: page_header_data(page.as_ref()),
        pair_state,
    };
    super::status_rect(area, &data)
}

/// 命中标题行状态标签时返回其矩形（点击循环块状态，不移动正文光标）。
pub fn prompt_status_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<Rect> {
    let rect = prompt_status_rect(panel, state)?;
    rect.contains((column, row).into()).then_some(rect)
}

/// 标题行最右侧 `[⇄]` 同步图标矩形（渲染与点击命中共用）；仅 Editor 视图且当前页绑定了 Agent 时非空。
pub fn prompt_sync_rect(panel: Rect, state: &AppState) -> Option<Rect> {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return None;
    }
    let area = title_row(panel)?;
    let TitleSource::Editor {
        title,
        draft,
        page,
        pair_state,
        ..
    } = title_source(state)
    else {
        return None;
    };
    let data = super::TitleRowData {
        title: title.as_deref().or(Some("")),
        draft,
        page: page_header_data(page.as_ref()),
        pair_state,
    };
    super::sync_rect(area, &data)
}

/// 命中标题行最右侧 `[⇄]` 同步图标时返回其矩形。
pub fn prompt_sync_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<Rect> {
    let rect = prompt_sync_rect(panel, state)?;
    rect.contains((column, row).into()).then_some(rect)
}

/// 解析显示中 Prompt 面板当前的绑定 Todo 及其视觉布局（仅 `Editor` 模式生效）。
pub(crate) fn bound_todo_for_panel(
    panel: Rect,
    state: &AppState,
) -> Option<(
    crate::app::state::todo::ResolvedTodoBinding,
    crate::ui::right_panel::prompt::geometry::BoundTodoLayout,
)> {
    let prompt_panel = &state.prompt_owner().prompt_panel;
    if prompt_panel.mode != PromptMode::Editor {
        return None;
    }
    let binding = crate::app::update::current_editing_page_todo_binding(state)?;
    let inner = crate::tiling::pane_inner_rect(panel);
    let body = crate::ui::right_panel::prompt::geometry::prompt_body_rect(inner);
    let content_width = crate::ui::right_panel::prompt::geometry::body_text_rect(body).width;
    let resolved = state.todo.resolve_bound_todo(&binding);
    let layout =
        crate::ui::right_panel::prompt::geometry::bound_todo_layout(&resolved, content_width);
    Some((resolved, layout))
}

/// Prompt 正文区完整几何分割（同步扣减 `recent` 抽屉与底部固定 Todo 栏）。
pub fn prompt_split(
    panel: Rect,
    state: &AppState,
) -> crate::ui::right_panel::prompt::geometry::PromptBodySplit {
    let panel_state = &state.prompt_owner().prompt_panel;
    let recent_count = crate::app::prompt::recent_page_count(panel_state, live_editor(state));
    let todo_rows = bound_todo_for_panel(panel, state).map_or(0, |(_, layout)| layout.rows.len());
    crate::ui::right_panel::prompt::geometry::prompt_body_split_with_todo(
        panel,
        panel_state.recent_open,
        recent_count,
        todo_rows,
        panel_state.todo_collapsed,
    )
}

/// 上方主视图实际可交互/渲染区域（已扣除表头、滚动条槽、recent 抽屉与底部 Todo 栏）。
pub fn prompt_main_rect(panel: Rect, state: &AppState) -> Rect {
    prompt_split(panel, state).main
}

/// 底部最近页面抽屉当前是否实际展开可见（打开标志为真且高度未被半屏规则压制）。
pub fn prompt_recent_visible(panel: Rect, state: &AppState) -> bool {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return false;
    }
    let panel_state = &state.prompt_owner().prompt_panel;
    if !panel_state.recent_open {
        return false;
    }
    prompt_split(panel, state).recent_divider.is_some()
}

/// Prompt 面板体：编辑视图渲染 markdown 编辑器、树视图渲染提示词管理器、页视图渲染页目录。
pub(crate) fn render_body(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &AppState,
) -> Option<(u16, u16)> {
    if area.width == 0 || area.height == 0 {
        return None;
    }
    let focused = state.prompt_focused();
    let panel = &state.prompt_owner().prompt_panel;
    let mode = panel.mode;
    let recent_rows = recent_rows(state);
    let bound_todo = bound_todo_for_panel(area, state);
    let todo_rows_len = bound_todo
        .as_ref()
        .map_or(0, |(_, layout)| layout.rows.len());
    let split = crate::ui::right_panel::prompt::geometry::prompt_body_split_with_todo(
        area,
        panel.recent_open,
        recent_rows.len(),
        todo_rows_len,
        panel.todo_collapsed,
    );
    let title = title_source(state);
    let (title_text, draft, page, status, pair_state) = match &title {
        TitleSource::Tree => (None, false, None, None, None),
        TitleSource::Editor {
            title,
            draft,
            page,
            status,
            pair_state,
        } => (
            title.as_deref().or(Some("")),
            *draft,
            page.as_ref(),
            *status,
            *pair_state,
        ),
        TitleSource::Pages { title, draft, page } => (
            title.as_deref().or(Some("")),
            *draft,
            page.as_ref(),
            None,
            None,
        ),
    };
    let page_data = super::TitleRowData {
        title: title_text,
        draft,
        page: page_header_data(page),
        pair_state,
    };
    let show_ref_dir = !state.prompt_owner().is_remote();
    super::render_header_with_options(
        area,
        frame.buffer_mut(),
        &state.prompt,
        focused,
        mode,
        draft,
        page_data.page.as_ref(),
        show_ref_dir,
    );
    if split.recent_divider.is_some() {
        let counter = page_data
            .page
            .as_ref()
            .map(|page| text::page_counter(page.current, page.total));
        super::paint_recent_button(area, frame.buffer_mut(), mode, counter.as_deref(), true);
    }
    if let Some(row) = title_row(area) {
        super::paint_title_row(frame.buffer_mut(), row, &page_data, status);
    }
    let text_area = split.main;
    let list_cursor = match mode {
        PromptMode::Tree => super::tree::render(
            text_area,
            frame.buffer_mut(),
            &state.prompt_owner().prompt_panel,
            focused,
            state.prompt_tree_hover,
            state.prompt_drag.filter(|drag| drag.dragging),
        ),
        PromptMode::Pages => super::pages::render(
            text_area,
            frame.buffer_mut(),
            &state.prompt_owner().prompt_panel,
            focused,
            state.prompt_tree_hover,
        ),
        PromptMode::Editor => {
            super::render_with_config(
                text_area,
                frame.buffer_mut(),
                &state.prompt,
                state.selection_for(state.prompt.id()),
                &state.paste_config.custom_items,
                state.todo.types(),
            );
            None
        }
    };
    if let Some(scrollbar) = prompt_scrollbar_for(state, split.main_scrollbar) {
        widgets::scrollbar::render(frame, &scrollbar);
    }
    if let (Some(divider), Some(recent_text)) = (split.recent_divider, split.recent_text) {
        super::recent::render(
            frame.buffer_mut(),
            &super::recent::RecentRender {
                panel: area,
                divider,
                area: recent_text,
                rows: &recent_rows,
                scroll: state.prompt_owner().prompt_panel.recent_scroll,
                visible_entries: split.visible_entries,
                focused,
                hover: state.prompt_recent_hover,
                active: state.prompt_owner().prompt_panel.recent_active,
            },
        );
    }
    if let Some(gutter) = split.recent_scrollbar
        && split.visible_entries > 0
        && recent_rows.len() > split.visible_entries
        && let Some(scrollbar) = widgets::scrollbar::layout(
            gutter,
            recent_rows.len(),
            split.visible_entries,
            state.prompt_owner().prompt_panel.recent_scroll,
        )
    {
        widgets::scrollbar::render(frame, &scrollbar);
    }
    if let (Some(divider), Some((resolved, layout))) = (split.todo_divider, bound_todo.as_ref()) {
        super::todo_bar::render(
            frame.buffer_mut(),
            &super::todo_bar::TodoBarRender {
                panel: area,
                divider,
                area: split.todo_text,
                resolved,
                layout,
                scroll: state.prompt_owner().prompt_panel.todo_scroll,
                visible_rows: split.todo_visible_rows,
                collapsed: panel.todo_collapsed,
                focused,
                selection: crate::app::update::active_prompt_todo_selection(state),
                types: state.todo.types(),
            },
        );
        if let Some(gutter) = split.todo_scrollbar
            && split.todo_visible_rows > 0
            && layout.rows.len() > split.todo_visible_rows
            && let Some(scrollbar) = widgets::scrollbar::layout(
                gutter,
                layout.rows.len(),
                split.todo_visible_rows,
                state.prompt_owner().prompt_panel.todo_scroll,
            )
        {
            widgets::scrollbar::render(frame, &scrollbar);
        }
    }
    // 抽屉展开时键盘归 recent：不再在上方编辑器/搜索框绘制硬件光标。
    if split.recent_divider.is_some() {
        return None;
    }
    if matches!(mode, PromptMode::Tree | PromptMode::Pages) {
        // 树/页列表视图硬件光标落在搜索框输入位置（与模态输入框一致），未聚焦不显示。
        return focused.then_some(list_cursor).flatten();
    }
    let (row, col) = focused.then(|| state.prompt.cursor_cell()).flatten()?;
    Some((
        text_area.x + col.min(text_area.width.saturating_sub(1)),
        text_area.y + row.min(text_area.height.saturating_sub(1)),
    ))
}

/// 显示中编辑器的实时上下文（树视图无编辑绑定，不参与 recent 标题刷新）。
fn live_editor(state: &AppState) -> Option<crate::app::prompt::LiveEditor<'_>> {
    let panel = &state.prompt_owner().prompt_panel;
    if panel.mode == PromptMode::Tree {
        return None;
    }
    let editing = panel.editing?;
    let page = match editing {
        PromptEditing::Item(id) => panel.tree.item(id)?.active_page,
        PromptEditing::Temp(id) => panel.temp(id)?.active_page,
    };
    Some((editing, page, state.prompt.text()))
}

/// 当前工作区的最近页面行（按修改时间倒序）。
pub(crate) fn recent_rows(state: &AppState) -> Vec<crate::app::prompt::RecentPageRow> {
    crate::app::prompt::recent_page_rows(
        &state.prompt_owner().prompt_panel,
        live_editor(state),
        crate::platform::current_unix_secs(),
    )
}

/// 指针是否落在最近页面抽屉区域（含分割线、空态与滚动条槽，不含下方的绑定 Todo 栏）。
pub fn prompt_recent_contains(panel: Rect, state: &AppState, column: u16, row: u16) -> bool {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return false;
    }
    let panel_state = &state.prompt_owner().prompt_panel;
    if !panel_state.recent_open {
        return false;
    }
    let split = prompt_split(panel, state);
    let Some(divider) = split.recent_divider else {
        return false;
    };
    let inner = crate::tiling::pane_inner_rect(panel);
    let bottom = split.todo_divider.map_or(inner.bottom(), |d| d.y);
    divider.x <= column && column < inner.right() && divider.y <= row && row < bottom
}

/// 命中最近页面抽屉右上角关闭按钮。
pub fn prompt_recent_close_at(panel: Rect, state: &AppState, column: u16, row: u16) -> bool {
    prompt_recent_close_rect(panel, state).is_some_and(|area| area.contains((column, row).into()))
}

/// 最近页面抽屉右上角关闭按钮矩形；抽屉收起、空间不足或宽度不够时为 None。
pub fn prompt_recent_close_rect(panel: Rect, state: &AppState) -> Option<Rect> {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return None;
    }
    let panel_state = &state.prompt_owner().prompt_panel;
    if !panel_state.recent_open {
        return None;
    }
    let split = prompt_split(panel, state);
    super::recent::close_rect(split.recent_divider?)
}

/// 命中最近页面抽屉条目（返回条目下标）；抽屉未展开、空态或不在内容区时为 None。
pub fn prompt_recent_row_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<usize> {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return None;
    }
    let panel_state = &state.prompt_owner().prompt_panel;
    if !panel_state.recent_open {
        return None;
    }
    let rows = recent_rows(state);
    let split = prompt_split(panel, state);
    let area = split.recent_text?;
    if !area.contains((column, row).into()) {
        return None;
    }
    let visible = split.visible_entries.max(1);
    let start = panel_state
        .recent_scroll
        .min(rows.len().saturating_sub(visible));
    let index = start + usize::from(row - area.y) / 2;
    (index < rows.len() && split.visible_entries > 0).then_some(index)
}

/// 最近页面抽屉独立滚动条几何（渲染与鼠标命中共用）。
pub fn prompt_recent_scrollbar(
    panel: Rect,
    state: &AppState,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return None;
    }
    let panel_state = &state.prompt_owner().prompt_panel;
    if !panel_state.recent_open {
        return None;
    }
    let rows = recent_rows(state);
    let split = prompt_split(panel, state);
    if split.visible_entries == 0 || rows.len() <= split.visible_entries {
        return None;
    }
    widgets::scrollbar::layout(
        split.recent_scrollbar?,
        rows.len(),
        split.visible_entries,
        panel_state.recent_scroll,
    )
}

/// 指针是否落在底部固定 Todo 栏区域（含分割线、正文与滚动条槽）。
pub fn prompt_todo_contains(panel: Rect, state: &AppState, column: u16, row: u16) -> bool {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return false;
    }
    let split = prompt_split(panel, state);
    let Some(divider) = split.todo_divider else {
        return false;
    };
    let inner = crate::tiling::pane_inner_rect(panel);
    divider.x <= column && column < inner.right() && divider.y <= row && row < inner.bottom()
}

/// 底部固定 Todo 栏右上角按钮组（折叠钮常驻，跳转钮在失效绑定时隐藏）。
pub fn prompt_todo_buttons(
    panel: Rect,
    state: &AppState,
) -> Option<super::todo_bar::DividerButtons> {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return None;
    }
    let split = prompt_split(panel, state);
    super::todo_bar::divider_buttons(split.todo_divider?, bound_todo_jumpable(state))
}

/// 底部固定 Todo 栏右上角 `[▼]`/`[▲]` 折叠按钮矩形。
pub fn prompt_todo_collapse_rect(panel: Rect, state: &AppState) -> Option<Rect> {
    prompt_todo_buttons(panel, state).map(|buttons| buttons.collapse)
}

/// 命中底部固定 Todo 栏 `[▼]`/`[▲]` 折叠按钮。
pub fn prompt_todo_collapse_at(panel: Rect, state: &AppState, column: u16, row: u16) -> bool {
    prompt_todo_collapse_rect(panel, state).is_some_and(|area| area.contains((column, row).into()))
}

/// 底部固定 Todo 栏右上角 `[↗]` 跳转按钮矩形；失效绑定或窄宽放不下时为 None。
pub fn prompt_todo_jump_rect(panel: Rect, state: &AppState) -> Option<Rect> {
    prompt_todo_buttons(panel, state)?.jump
}

/// 命中底部固定 Todo 栏 `[↗]` 跳转按钮。
pub fn prompt_todo_jump_at(panel: Rect, state: &AppState, column: u16, row: u16) -> bool {
    prompt_todo_jump_rect(panel, state).is_some_and(|area| area.contains((column, row).into()))
}

/// 底部固定 Todo 栏右上角 `[✕]` 取消绑定按钮矩形；窄宽放不下时为 None。
pub fn prompt_todo_unbind_rect(panel: Rect, state: &AppState) -> Option<Rect> {
    prompt_todo_buttons(panel, state)?.unbind
}

/// 命中底部固定 Todo 栏 `[✕]` 取消绑定按钮。
pub fn prompt_todo_unbind_at(panel: Rect, state: &AppState, column: u16, row: u16) -> bool {
    prompt_todo_unbind_rect(panel, state).is_some_and(|area| area.contains((column, row).into()))
}

/// 绑定 Todo 是否仍可跳转：失效绑定隐藏 `[↗]`。
fn bound_todo_jumpable(state: &AppState) -> bool {
    crate::app::update::current_editing_page_todo_binding(state).is_some_and(|binding| {
        !matches!(
            state.todo.resolve_bound_todo(&binding),
            crate::app::state::todo::ResolvedTodoBinding::Missing
        )
    })
}

/// 底部固定 Todo 栏可跳转正文区矩形（折叠态或失效占位返回 None）。
pub fn prompt_todo_body_rect(panel: Rect, state: &AppState) -> Option<Rect> {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return None;
    }
    let (resolved, layout) = bound_todo_for_panel(panel, state)?;
    if matches!(
        resolved,
        crate::app::state::todo::ResolvedTodoBinding::Missing
    ) {
        return None;
    }
    let split = prompt_split(panel, state);
    let todo_text = split.todo_text?;
    if todo_text.width == 0 || todo_text.height == 0 || split.todo_visible_rows == 0 {
        return None;
    }
    if layout.rows.len() <= split.todo_visible_rows
        && let Some(divider) = split.todo_divider
    {
        return Some(Rect {
            x: divider.x,
            width: divider.width.max(todo_text.width),
            ..todo_text
        });
    }
    Some(todo_text)
}

/// 屏幕坐标 → 底部固定 Todo 栏正文 `(layout 行, 文本列)`；不在可见正文行内时为 None。
pub fn prompt_todo_text_pos(
    panel: Rect,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<TodoTextPos> {
    todo_text_pos(panel, state, column, row, false)
}

/// 与 [`prompt_todo_text_pos`] 相同，但把越界坐标夹到可见正文边界（拖选使用）。
pub fn prompt_todo_text_pos_clamped(
    panel: Rect,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<TodoTextPos> {
    todo_text_pos(panel, state, column, row, true)
}

/// 屏幕坐标 → 按选区粒度计算底部固定 Todo 栏正文起止位置；不可选位置返回 None。
pub fn prompt_todo_unit_range(
    panel: Rect,
    state: &AppState,
    column: u16,
    row: u16,
    unit: crate::app::selection::SelectionUnit,
) -> Option<(TodoTextPos, TodoTextPos)> {
    todo_unit_range(panel, state, column, row, unit, false)
}

/// 与 [`prompt_todo_unit_range`] 相同，但把越界坐标夹到可见正文边界（拖选与滚轮跟随使用）。
pub fn prompt_todo_unit_range_clamped(
    panel: Rect,
    state: &AppState,
    column: u16,
    row: u16,
    unit: crate::app::selection::SelectionUnit,
) -> Option<(TodoTextPos, TodoTextPos)> {
    todo_unit_range(panel, state, column, row, unit, true)
}

/// 当前 Todo 正文选区文本（排除树形连接符与缩进）；无有效选区或空选区时为 None。
pub fn prompt_todo_copy_text(panel: Rect, state: &AppState) -> Option<String> {
    let selection = crate::app::update::active_prompt_todo_selection(state)?;
    let (_, layout) = bound_todo_for_panel(panel, state)?;
    crate::app::prompt::todo_selection::selection_text(&layout, selection)
}

fn todo_unit_range(
    panel: Rect,
    state: &AppState,
    column: u16,
    row: u16,
    unit: crate::app::selection::SelectionUnit,
    clamped: bool,
) -> Option<(TodoTextPos, TodoTextPos)> {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return None;
    }
    let (_, layout) = bound_todo_for_panel(panel, state)?;
    let split = prompt_split(panel, state);
    let divider = split.todo_divider?;
    let area = split.todo_text?;
    let scroll = state.prompt_owner().prompt_panel.todo_scroll;
    if clamped {
        super::todo_bar::unit_range_at_clamped(
            divider,
            area,
            &layout,
            scroll,
            split.todo_visible_rows,
            column,
            row,
            unit,
        )
    } else {
        super::todo_bar::unit_range_at(
            divider,
            area,
            &layout,
            scroll,
            split.todo_visible_rows,
            column,
            row,
            unit,
        )
    }
}

fn todo_text_pos(
    panel: Rect,
    state: &AppState,
    column: u16,
    row: u16,
    clamped: bool,
) -> Option<TodoTextPos> {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return None;
    }
    let (_, layout) = bound_todo_for_panel(panel, state)?;
    let split = prompt_split(panel, state);
    let divider = split.todo_divider?;
    let area = split.todo_text?;
    let scroll = state.prompt_owner().prompt_panel.todo_scroll;
    if clamped {
        super::todo_bar::text_cell_at_clamped(
            divider,
            area,
            &layout,
            scroll,
            split.todo_visible_rows,
            column,
            row,
        )
    } else {
        super::todo_bar::text_cell_at(
            divider,
            area,
            &layout,
            scroll,
            split.todo_visible_rows,
            column,
            row,
        )
    }
}

/// 底部固定 Todo 栏可见行数与总视觉行数 `(visible, total)`。
pub fn prompt_todo_metrics(panel: Rect, state: &AppState) -> Option<(usize, usize)> {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return None;
    }
    let (_, layout) = bound_todo_for_panel(panel, state)?;
    let split = prompt_split(panel, state);
    split.todo_divider?;
    if split.todo_visible_rows == 0 {
        return None;
    }
    Some((split.todo_visible_rows, layout.rows.len()))
}

/// 底部固定 Todo 栏独立滚动条几何（溢出时可见）。
pub fn prompt_todo_scrollbar(
    panel: Rect,
    state: &AppState,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return None;
    }
    let (_, layout) = bound_todo_for_panel(panel, state)?;
    let split = prompt_split(panel, state);
    if split.todo_visible_rows == 0 || layout.rows.len() <= split.todo_visible_rows {
        return None;
    }
    widgets::scrollbar::layout(
        split.todo_scrollbar?,
        layout.rows.len(),
        split.todo_visible_rows,
        state.prompt_owner().prompt_panel.todo_scroll,
    )
}

/// prompt 滚动条几何：文本溢出内容区时可见；渲染与鼠标命中共用。
///
/// Todo 停用时既不可见也不可命中。
pub fn prompt_scrollbar(
    view: &layout::ViewLayout,
    state: &AppState,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    if state.right_tab != RightTab::Prompt {
        return None;
    }
    let split = prompt_split(view.right_panel, state);
    prompt_scrollbar_for(state, split.main_scrollbar)
}

fn prompt_scrollbar_for(
    state: &AppState,
    gutter: Option<Rect>,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    let owner = state.prompt_owner();
    let gutter = match owner.prompt_panel.mode {
        // 树/页列表的搜索框与分割线固定不滚动：滚动条从主视图第 3 行开始。
        PromptMode::Tree | PromptMode::Pages => {
            let gutter = gutter?;
            Rect {
                y: gutter.y.saturating_add(
                    crate::ui::right_panel::prompt::geometry::PROMPT_TREE_HEADER_HEIGHT,
                ),
                height: gutter.height.saturating_sub(
                    crate::ui::right_panel::prompt::geometry::PROMPT_TREE_HEADER_HEIGHT,
                ),
                ..gutter
            }
        }
        PromptMode::Editor => gutter?,
    };
    if gutter.height == 0 {
        return None;
    }
    let (total, offset) = match owner.prompt_panel.mode {
        PromptMode::Tree => (owner.prompt_panel.rows().len(), owner.prompt_panel.scroll),
        PromptMode::Pages => (
            super::pages::panel_page_rows(&owner.prompt_panel).len(),
            owner.prompt_panel.pages_view.scroll,
        ),
        PromptMode::Editor => (
            state.prompt.visual_rows().len() + state.prompt.bottom_padding(),
            state.prompt.scroll(),
        ),
    };
    widgets::scrollbar::layout(gutter, total, usize::from(gutter.height), offset)
}
