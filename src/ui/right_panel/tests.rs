//! 单元测试；仅测试构建编译。
//!
//! 渲染走 `crate::ui::render`（与 `ui::tests` 同款），这样容器底边框的折叠按钮
//! 也参与断言；几何用 `layout::compute` 复算，与生产渲染同一份状态输入。

use super::*;
use crate::app::state::AppState;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::{Color, Modifier};

const SCREEN: Rect = Rect {
    x: 0,
    y: 0,
    width: 100,
    height: 24,
};

fn view_for(state: &AppState) -> crate::ui::layout::ViewLayout {
    crate::ui::layout::compute(
        SCREEN,
        &crate::ui::test_support::desktop_config(),
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    )
}

fn render_buffer(state: &AppState) -> ratatui::buffer::Buffer {
    let config = crate::ui::test_support::desktop_config();
    let mut terminal =
        Terminal::new(TestBackend::new(100, 24)).expect("test backend is infallible");
    if let Err(error) = terminal.draw(|frame| crate::ui::render(frame, state, &config)) {
        panic!("draw failed: {error}");
    }
    terminal.backend().buffer().clone()
}

/// 容器某一行的文本（按容器列范围裁剪）。
fn panel_row(
    buffer: &ratatui::buffer::Buffer,
    view: &crate::ui::layout::ViewLayout,
    y: u16,
) -> String {
    (view.right_panel.x..view.right_panel.right())
        .map(|x| buffer[(x, y)].symbol())
        .collect()
}

#[test]
fn tabs_render_on_top_border_with_accent_active() {
    let mut state = AppState::demo();
    state.prompt_width = 52;
    let view = view_for(&state);
    let buffer = render_buffer(&state);
    let rects = tab_rects(view.right_panel);
    assert_eq!(rects.len(), 5, "宽度充足时五个 tab 都在: {rects:?}");
    let (prompt_tab, prompt_rect) = rects[0];
    let (docs_tab, _docs_rect) = rects[1];
    let (todo_tab, todo_rect) = rects[2];
    let (web_tab, _web_rect) = rects[3];
    let (files_tab, _files_rect) = rects[4];
    assert_eq!(files_tab, RightTab::Files);
    assert_eq!(prompt_tab, RightTab::Prompt, "默认激活 Prompt");
    assert_eq!(docs_tab, RightTab::Docs);
    assert_eq!(todo_tab, RightTab::Todo);
    assert_eq!(web_tab, RightTab::Web);

    // 顶边框整行含五个 tab 文案与 `│` 分隔符。
    let border = panel_row(&buffer, &view, view.right_panel.y);
    assert!(
        border.contains("┌ Prompt │ Docs │ Todo │ Web │ Files ─"),
        "{border:?}"
    );
    assert!(border.contains(text::RIGHT_TAB_PROMPT_LABEL), "{border:?}");
    assert!(border.contains(text::RIGHT_TAB_DOCS_LABEL), "{border:?}");
    assert!(border.contains(text::RIGHT_TAB_TODO_LABEL), "{border:?}");
    assert!(border.contains(text::RIGHT_TAB_WEB_LABEL), "{border:?}");

    // 激活 tab：`right_tab_active`（深青蓝实心块 + 亮白字 + 加粗）。
    let active = style::right_tab_active();
    let cell = &buffer[(prompt_rect.x, prompt_rect.y)];
    assert_eq!(Some(cell.bg), active.bg, "{cell:?}");
    assert_eq!(Some(cell.fg), active.fg, "{cell:?}");
    assert!(cell.modifier.contains(Modifier::BOLD), "{cell:?}");
    let label_cell = &buffer[(prompt_rect.x + 1, prompt_rect.y)];
    assert_eq!(label_cell.bg, Color::Indexed(24), "{label_cell:?}");
    assert_eq!(label_cell.fg, Color::Indexed(255), "{label_cell:?}");
    assert!(
        label_cell.modifier.contains(Modifier::BOLD),
        "{label_cell:?}"
    );
    // 必须与顶部标签栏的选中样式区分开：撞色会让人分不清当前工作区与当前面板。
    assert_ne!(
        style::right_tab_active().bg,
        style::selected_item().bg,
        "右侧容器 tab 不得复用顶部标签栏的青色实心底"
    );

    // 非激活 tab：muted（dim、无前景无背景、不加粗）。
    let muted = &buffer[(todo_rect.x, todo_rect.y)];
    assert_eq!(muted.bg, Color::Reset, "{muted:?}");
    assert!(
        muted.modifier.contains(Modifier::DIM),
        "非激活 tab 必须 dim: {muted:?}"
    );
    assert!(
        !muted.modifier.contains(Modifier::BOLD),
        "非激活 tab 不得加粗: {muted:?}"
    );

    // 聚焦态边框是 accent（Cyan 加粗）：`muted()` 不带前景，若不先重置本格，
    // 非激活 tab 会继承开边框的青色加粗，看起来也亮着。见 `paint_tabs`。
    let mut focused = AppState::demo();
    focused.prompt_width = 52;
    focused.set_focus(crate::app::state::FocusedContainer::Prompt);
    let buffer = render_buffer(&focused);
    let muted = &buffer[(todo_rect.x, todo_rect.y)];
    assert_eq!(
        muted.fg,
        Color::Reset,
        "聚焦时非激活 tab 仍须弱化: {muted:?}"
    );
    assert!(
        !muted.modifier.contains(Modifier::BOLD),
        "聚焦时非激活 tab 不得继承边框加粗: {muted:?}"
    );
    let active_cell = &buffer[(prompt_rect.x, prompt_rect.y)];
    assert_eq!(
        active_cell.bg,
        Color::Indexed(24),
        "激活 tab 仍为深青蓝实心块: {active_cell:?}"
    );
}

#[test]
fn tabs_stay_on_border_and_follow_active_tab_on_todo() {
    // tab 行是容器画的，不属于 Prompt 面板体：切到 Todo 后顶边框必须照画，
    // 且高亮跟着 active 走（paint_tabs 一旦被挪进 Prompt 分支，这行会整行空白）。
    let mut state = AppState::demo();
    state.prompt_width = 52;
    state.right_tab = RightTab::Todo;
    let view = view_for(&state);
    let buffer = render_buffer(&state);
    let rects = tab_rects(view.right_panel);
    assert_eq!(rects.len(), 5, "Todo 下五个 tab 仍应绘制: {rects:?}");
    let border = panel_row(&buffer, &view, view.right_panel.y);
    assert!(border.contains(text::RIGHT_TAB_PROMPT_LABEL), "{border:?}");
    assert!(border.contains(text::RIGHT_TAB_DOCS_LABEL), "{border:?}");
    assert!(border.contains(text::RIGHT_TAB_TODO_LABEL), "{border:?}");

    let todo = rects
        .iter()
        .find(|(tab, _)| *tab == RightTab::Todo)
        .map(|(_, rect)| *rect)
        .expect("todo tab");
    let prompt = rects
        .iter()
        .find(|(tab, _)| *tab == RightTab::Prompt)
        .map(|(_, rect)| *rect)
        .expect("prompt tab");
    assert_eq!(
        buffer[(todo.x + 1, todo.y)].bg,
        Color::Indexed(24),
        "Todo 为激活 tab"
    );
    assert_eq!(
        buffer[(prompt.x, prompt.y)].bg,
        Color::Reset,
        "Prompt 退为非激活"
    );
}

#[test]
fn hovered_inactive_tab_uses_hover_style() {
    // 悬停是第三档样式：既不等于激活块，也不等于 muted。
    let mut state = AppState::demo();
    state.prompt_width = 44;
    state.right_tab_hover = Some(RightTab::Todo);
    let view = view_for(&state);
    let buffer = render_buffer(&state);
    let todo = tab_rects(view.right_panel)
        .into_iter()
        .find(|(tab, _)| *tab == RightTab::Todo)
        .map(|(_, rect)| rect)
        .expect("todo tab");
    let cell = &buffer[(todo.x, todo.y)];
    let hover = style::right_tab_hover();
    assert_eq!(
        Some(cell.bg),
        hover.bg,
        "悬停未激活 tab 用 right_tab_hover 底色: {cell:?}"
    );
    assert_eq!(Some(cell.fg), hover.fg, "{cell:?}");
    assert!(
        !cell.modifier.contains(Modifier::BOLD),
        "悬停不等于激活：不加粗: {cell:?}"
    );
    assert_ne!(
        Some(cell.bg),
        style::right_tab_active().bg,
        "悬停不得复用激活底色"
    );
}

#[test]
fn tabs_drop_trailing_when_narrow() {
    // 只够一个 tab（Prompt 8 列 + 起排 2 列 + 右边角 1 列）：丢掉尾部的 Todo。
    let mut state = AppState::demo();
    state.prompt_width = 12;
    let view = view_for(&state);
    assert_eq!(view.right_panel.width, 12, "布局至少保留最小窗格宽度");
    let rects = tab_rects(view.right_panel);
    assert_eq!(rects.len(), 1, "只保留 Prompt: {rects:?}");
    assert_eq!(rects[0].0, RightTab::Prompt);
    let buffer = render_buffer(&state);
    let border = panel_row(&buffer, &view, view.right_panel.y);
    assert!(border.contains(text::RIGHT_TAB_PROMPT_LABEL), "{border:?}");
    assert!(
        !border.contains(text::RIGHT_TAB_TODO_LABEL),
        "尾部 tab 必须丢弃: {border:?}"
    );
    assert!(
        !border.contains('│'),
        "只剩单个 tab 时不得残留多余竖线分隔符: {border:?}"
    );

    // 连 Prompt 都放不下：整排 tab 不画，顶边框两端圆角仍在。
    state.prompt_width = 10;
    let view = view_for(&state);
    assert_eq!(view.right_panel.width, 10);
    assert!(tab_rects(view.right_panel).is_empty(), "放不下任何 tab");
    let buffer = render_buffer(&state);
    let border = panel_row(&buffer, &view, view.right_panel.y);
    assert!(!border.contains(text::RIGHT_TAB_PROMPT_LABEL), "{border:?}");
    assert!(!border.contains(text::RIGHT_TAB_TODO_LABEL), "{border:?}");
    assert!(border.starts_with('┌'), "左直角仍在: {border:?}");
    assert!(border.ends_with('┐'), "右直角仍在: {border:?}");
}

#[test]
fn tabs_never_touch_the_right_corner() {
    // 扫遍可达宽度：tab 与右角之间必须恒有 1 列 `─`。
    // 只判"不压住 ┐"时，宽 11 与 18 会出现 `┌─ Prompt ┐`（实测），要求 >= right-1 才挡住。
    for width in 10..=24u16 {
        let mut state = AppState::demo();
        state.prompt_width = width;
        let view = view_for(&state);
        let panel = view.right_panel;
        let buffer = render_buffer(&state);
        let row: Vec<String> = (panel.x..panel.right())
            .map(|x| buffer[(x, panel.y)].symbol().to_string())
            .collect();
        let rendered = row.join("");

        for (index, (tab, rect)) in tab_rects(panel).into_iter().enumerate() {
            assert!(
                rect.right() < panel.right().saturating_sub(1),
                "宽 {width}: 第 {index} 个 tab({tab:?}) 必须给右角前留 1 列 `─`: {rendered}"
            );
        }
        if !tab_rects(panel).is_empty() {
            assert_eq!(
                row[usize::from(panel.width - 2)],
                text::DIVIDER_MID,
                "宽 {width}: 右角前一列必须是 `─`: {rendered}"
            );
        }
        assert!(
            rendered.starts_with('┌') && rendered.ends_with('┐'),
            "宽 {width}: 直角完整: {rendered}"
        );
    }
}

#[test]
fn tab_hit_areas() {
    let mut state = AppState::demo();
    state.prompt_width = 52;
    let view = view_for(&state);
    let panel = view.right_panel;
    let row = panel.y;
    let rects = tab_rects(panel);
    assert_eq!(rects.len(), 5);
    let rows = render_buffer(&state);

    for (tab, rect) in &rects {
        assert_eq!(tab_at(panel, rect.x, row), Some(*tab), "tab 起点命中");
        assert_eq!(
            tab_at(panel, rect.right() - 1, row),
            Some(*tab),
            "tab 文字区右端命中"
        );
    }

    // tab 之间的那一列 `│` 不是命中区。
    let gap = rects[0].1.right();
    assert_eq!(rows[(gap, row)].symbol(), "│", "tab 之间使用 `│` 分隔");
    assert_eq!(tab_at(panel, gap, row), None, "分隔符不命中");

    // 顶边框右侧空白属于容器控件区，但不算 tab。
    assert_eq!(tab_at(panel, panel.right() - 2, row), None);
    assert_eq!(tab_at(panel, panel.right() - 1, row), None);

    // 顶边框整行都是 tab 行；其他行不是。
    assert!(tab_row_at(panel, panel.x, row));
    assert!(tab_row_at(panel, panel.right() - 1, row));
    assert!(!tab_row_at(panel, panel.x, row + 1));
    assert!(!tab_row_at(panel, panel.x, panel.bottom() - 1));
}

#[test]
fn todo_panel_renders_toolbar_and_placeholder() {
    let mut state = AppState::demo();
    state.prompt_width = 56;
    state.right_tab = RightTab::Todo;
    let view = view_for(&state);
    let buffer = render_buffer(&state);
    let inner = crate::tiling::pane_inner_rect(view.right_panel);

    // 工具栏行：左端依次是 `[≡] [global] [cur]`，右端依次为 `[+] [sort]`。
    let list_button = todo::button_rect(
        view.right_panel,
        &state,
        crate::app::tooltip::TodoButton::List,
    )
    .expect("[≡] visible");
    let list_label: String = (list_button.x..list_button.right())
        .map(|x| buffer[(x, list_button.y)].symbol())
        .collect();
    assert_eq!(list_label, text::TODO_LIST_LABEL);

    let global_button = todo::button_rect(
        view.right_panel,
        &state,
        crate::app::tooltip::TodoButton::Global,
    )
    .expect("[global] visible");
    let global_label: String = (global_button.x..global_button.right())
        .map(|x| buffer[(x, global_button.y)].symbol())
        .collect();
    assert_eq!(global_label, text::TODO_GLOBAL_LABEL);
    assert_eq!(
        buffer[(global_button.x, global_button.y)].style(),
        ratatui::style::Style::default()
            .fg(Color::Reset)
            .bg(Color::Reset)
            .underline_color(Color::Reset)
            .patch(style::accent()),
        "demo 默认处于 Global 作用域，[global] 高亮"
    );

    let current_button = todo::button_rect(
        view.right_panel,
        &state,
        crate::app::tooltip::TodoButton::Current,
    )
    .expect("[cur] visible");
    let current_label: String = (current_button.x..current_button.right())
        .map(|x| buffer[(x, current_button.y)].symbol())
        .collect();
    assert_eq!(current_label, text::TODO_CURRENT_LABEL);

    let new_button = todo::button_rect(
        view.right_panel,
        &state,
        crate::app::tooltip::TodoButton::New,
    )
    .expect("[+] visible");
    let label: String = (new_button.x..new_button.right())
        .map(|x| buffer[(x, new_button.y)].symbol())
        .collect();
    assert_eq!(label, text::TODO_NEW_LABEL);

    let sort_button = todo::button_rect(
        view.right_panel,
        &state,
        crate::app::tooltip::TodoButton::Sort,
    )
    .expect("[sort] visible");
    let sort_label: String = (sort_button.x..sort_button.right())
        .map(|x| buffer[(x, sort_button.y)].symbol())
        .collect();
    assert_eq!(sort_label, text::TODO_SORT_LABEL);

    // 分割线行：两端 `├` / `┤`，左侧内嵌所选年月日，右侧内嵌当前周跨度。
    let divider_y = inner.y + crate::ui::right_panel::prompt::geometry::PROMPT_TOOLBAR_HEIGHT;
    assert_eq!(
        buffer[(view.right_panel.x, divider_y)].symbol(),
        text::DIVIDER_LEFT_JOIN
    );
    assert_eq!(
        buffer[(view.right_panel.right() - 1, divider_y)].symbol(),
        text::DIVIDER_RIGHT_JOIN
    );
    let divider_text: String = (inner.x..inner.right())
        .map(|x| buffer[(x, divider_y)].symbol())
        .collect();
    let expected_date = state.todo.selected_date().replace('-', "/");
    assert!(
        divider_text.contains(&expected_date),
        "分割线左侧必须包含 yyyy/mm/dd: {divider_text:?}"
    );

    // 空列表：内容区首行是占位文案，其余行空白。
    let list = todo::list_rect(view.right_panel);
    let first_row: String = (list.x..list.right())
        .map(|x| buffer[(x, list.y)].symbol())
        .collect();
    assert!(first_row.contains(text::TODO_EMPTY), "{first_row:?}");
    for y in (list.y + 1)..list.bottom() {
        for x in list.x..list.right() {
            assert_eq!(buffer[(x, y)].symbol(), " ", "空态其余行必须空白");
        }
    }
}

#[test]
fn bottom_identity_tracks_active_tab_and_todo_scope() {
    use crate::app::state::todo::TodoScope;

    let mut state = AppState::demo();
    state.prompt_width = 56;
    state.workspaces[0].name = "main-proj".into();
    state.workspaces[0].cwd = Some(std::path::PathBuf::from("/tmp/main-proj"));
    state.workspaces[0].git = None;
    let view = view_for(&state);
    let bottom_y = view.right_panel.bottom() - 1;
    let identity = state.workspaces[0].identity();

    let prompt_bottom = panel_row(&render_buffer(&state), &view, bottom_y);
    assert!(
        prompt_bottom.contains(identity.project.as_str()),
        "Prompt 底边框含身份标签: {prompt_bottom:?}"
    );
    assert!(
        prompt_bottom.contains(text::RIGHT_COLLAPSE_LABEL),
        "底边框含折叠按钮: {prompt_bottom:?}"
    );

    // 切到 Todo 且作用域为 Global：底边框显示 Global，折叠按钮保留。
    state.right_tab = RightTab::Todo;
    assert!(state.todo.active_scope().is_global());
    let todo_global_bottom = panel_row(&render_buffer(&state), &view, bottom_y);
    assert!(
        todo_global_bottom.contains(text::TODO_SCOPE_GLOBAL),
        "Todo Global 底边框应显示 Global: {todo_global_bottom:?}"
    );
    assert!(todo_global_bottom.contains(text::RIGHT_COLLAPSE_LABEL));

    // 切到已打开工作区作用域：显示工作区身份。
    assert!(
        state
            .todo
            .select_scope(TodoScope::Workspace(std::path::PathBuf::from(
                "/tmp/main-proj"
            )))
    );
    let todo_ws_bottom = panel_row(&render_buffer(&state), &view, bottom_y);
    assert!(
        todo_ws_bottom.contains("main-proj"),
        "Todo 工作区作用域底边框应显示工作区名: {todo_ws_bottom:?}"
    );

    // 切到未打开历史工作区作用域：追加 ` (closed)`。
    assert!(
        state
            .todo
            .select_scope(TodoScope::Workspace(std::path::PathBuf::from(
                "/tmp/archived-repo"
            )))
    );
    let todo_closed_bottom = panel_row(&render_buffer(&state), &view, bottom_y);
    assert!(
        todo_closed_bottom.contains("archived-repo (closed)"),
        "Todo 历史关闭工作区底边框应显示 `(closed)`: {todo_closed_bottom:?}"
    );

    // 切回 Prompt：底边框立即恢复 Prompt 所属工作区身份。
    state.right_tab = RightTab::Prompt;
    let restored_prompt = panel_row(&render_buffer(&state), &view, bottom_y);
    assert_eq!(restored_prompt, prompt_bottom);
}

#[test]
fn edit_border_stays_grey_regardless_of_template_status() {
    let mut state = AppState::demo();
    state.prompt_width = 56;
    state
        .prompt
        .set_text("&&& addTemplate --start\n{title: T}\n&&& addTemplate --end in_progress");
    let view = view_for(&state);
    let panel = view.right_panel;
    let buffer = render_buffer(&state);
    let divider_y = crate::ui::right_panel::prompt::geometry::prompt_divider_rect(panel)
        .expect("divider")
        .y;
    let bottom_y = panel.bottom() - 1;

    // 外框不随模板块状态染色：分割线两端与两侧竖边保持暗灰。
    assert_eq!(buffer[(panel.x, divider_y)].symbol(), "\u{251c}");
    assert!(
        buffer[(panel.x, divider_y)]
            .modifier
            .contains(Modifier::DIM),
        "分割线左端保持灰色"
    );
    assert!(
        buffer[(panel.right() - 1, divider_y)]
            .modifier
            .contains(Modifier::DIM),
        "分割线右端保持灰色"
    );
    for y in (divider_y + 1)..bottom_y {
        let cell = &buffer[(panel.x, y)];
        if cell.symbol() == "\u{2502}" {
            assert!(
                cell.modifier.contains(Modifier::DIM),
                "左竖边 y={y} 保持灰色"
            );
        }
    }
}

#[test]
fn title_row_colors_page_title_by_template_status_in_editor_view() {
    let mut state = AppState::demo();
    state.prompt_width = 56;
    state
        .prompt
        .set_text("&&& addTemplate --start\n{title: T}\n&&& addTemplate --end in_progress");
    let view = view_for(&state);
    let panel = view.right_panel;
    let row_y = crate::ui::right_panel::prompt::geometry::prompt_divider_rect(panel)
        .expect("divider")
        .y;
    let buffer = render_buffer(&state);
    let row = panel_row(&buffer, &view, row_y);
    assert!(!row.contains("[run]"), "不绘制 [run] 按钮: {row}");
    let rect = crate::ui::right_panel::prompt::frame::prompt_status_rect(panel, &state)
        .expect("page title rect");
    assert_eq!(
        buffer[(rect.x, row_y)].fg,
        Color::Yellow,
        "in_progress 页名文字为黄色"
    );

    // Tree 视图：标题行不显示页名状态。
    state.workspaces[0].prompt_panel.mode = crate::app::prompt::PromptMode::Tree;
    let buffer = render_buffer(&state);
    let row = panel_row(&buffer, &view, row_y);
    assert!(!row.contains("· T"), "{row}");
}

#[test]
fn compact_fullscreen_right_panel_uses_full_bottom_border_for_identity() {
    let mut state = AppState::demo();
    state.workspaces[0].name = "compact-wt".into();
    state.workspaces[0].cwd = Some(std::path::PathBuf::from("/tmp/project-repo/.wt"));
    state.workspaces[0].git = Some(crate::app::state::WorkspaceGit {
        repo_root: std::path::PathBuf::from("/tmp/project-repo"),
        checkout_path: std::path::PathBuf::from("/tmp/project-repo/.wt"),
        is_linked: true,
        branch: Some("feat".into()),
        main_branch: Some("dev".into()),
    });
    state.set_focus(crate::app::state::FocusedContainer::Prompt);
    let config = crate::config::Config::default();
    // "project-repo · b:dev · wt:compact-wt" 占 36 列；紧凑格式仅扣左右角 2 列，
    // 总宽 44 时可用内文 42 列完整显示，若仍为隐藏的 [pin]/[▶] 预留 10–12 列则会截断 wt:。
    let view = crate::ui::layout::compute_with_panel(
        Rect::new(0, 0, 44, 20),
        &config,
        false,
        24,
        false,
        30,
        false,
        false,
        state.compact_panel(),
    );
    assert!(view.compact);
    let mut terminal = Terminal::new(TestBackend::new(44, 20)).expect("backend");
    let mut cache = crate::ui::RenderCache::default();
    terminal
        .draw(|frame| {
            render(frame, &view, &state, &mut cache);
        })
        .expect("draw right panel");
    let buffer = terminal.backend().buffer();
    let bottom = view.right_panel.bottom() - 1;
    let row: String = (0..44).map(|x| buffer[(x, bottom)].symbol()).collect();
    assert!(
        row.contains("└project-repo · b:dev · wt:compact-wt─"),
        "紧凑模式底边框应遵循紧凑格式并利用全部可用宽度完整显示 wt: {row}"
    );
}

#[test]
fn desktop_bottom_identity_keeps_one_dash_gap_before_collapse_when_pin_is_hidden() {
    let mut state = AppState::demo();
    state.workspaces[0].name = "lx-tui".into();
    state.workspaces[0].git = None;
    // 面板宽 10，[pin] 隐藏（需 >= 11），[▶] 在列 6..9；"lx-tui" 占 6 列，若漏留 1 格 `─` 会紧贴 `[▶]`。
    state.prompt_width = 10;
    let view = view_for(&state);
    assert!(!view.compact);
    assert_eq!(view.right_panel.width, 10);
    assert!(
        crate::ui::controls::prompt_pin_button(view.right_panel, false).is_none(),
        "宽 10 时 [pin] 应隐藏"
    );
    let buffer = render_buffer(&state);
    let bottom = view.right_panel.bottom() - 1;
    let row = panel_row(&buffer, &view, bottom);
    assert!(
        row.ends_with("─[▶]┘"),
        "身份标签与 `[▶]` 之间必须至少留 1 格 `─`: {row:?}"
    );
    assert!(!row.contains("lx-tui["), "短项目名不得紧贴 `[▶]`: {row:?}");
}

#[test]
fn todo_bottom_border_uses_manual_primary_name_and_prefers_primary_over_worktree() {
    use crate::app::state::todo::TodoScope;
    use crate::app::state::{WorkspaceGit, WorkspaceHistoryEntry};
    use std::path::PathBuf;

    let mut state = AppState::demo();
    state.prompt_width = 56;
    state.right_tab = RightTab::Todo;

    let repo_root = PathBuf::from("/tmp/blog-repo");
    let wt_path = PathBuf::from("/tmp/blog-repo/.worktrees/feat");
    let other_path = PathBuf::from("/tmp/other-proj");

    // 1) 非 linked 主工作区手动改名为 MyBlog：Todo 顶部分割线与底边框必须一致显示 MyBlog。
    state.workspaces[0].name = "MyBlog".into();
    state.workspaces[0].name_is_manual = true;
    state.workspaces[0].cwd = Some(repo_root.clone());
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: repo_root.clone(),
        checkout_path: repo_root.clone(),
        is_linked: false,
        branch: Some("main".into()),
        main_branch: Some("main".into()),
    });
    assert!(
        state
            .todo
            .select_scope(TodoScope::Workspace(repo_root.clone()))
    );

    let view = view_for(&state);
    let bottom_y = view.right_panel.bottom() - 1;
    let divider_y = crate::tiling::pane_inner_rect(view.right_panel).y
        + crate::ui::right_panel::prompt::geometry::PROMPT_TOOLBAR_HEIGHT;
    let buffer = render_buffer(&state);
    let top_divider = panel_row(&buffer, &view, divider_y);
    let bottom = panel_row(&buffer, &view, bottom_y);
    assert!(top_divider.contains("MyBlog"), "{top_divider:?}");
    assert!(bottom.contains("MyBlog"), "{bottom:?}");
    assert!(!bottom.contains("blog-repo"), "{bottom:?}");

    // 2) 同 repo_key 下 linked worktree 排在主 checkout 前，且 prompt_workspace 指向其它仓库：
    // 底边框应优先选用非 linked 主工作区，不带随机 wt: 标签。
    let mut primary = Workspace::single_terminal("MyBlog".into(), Some(repo_root.clone()));
    primary.name_is_manual = true;
    primary.git = Some(WorkspaceGit {
        repo_root: repo_root.clone(),
        checkout_path: repo_root.clone(),
        is_linked: false,
        branch: Some("main".into()),
        main_branch: Some("main".into()),
    });
    let mut linked = Workspace::single_terminal("feat-wt".into(), Some(wt_path.clone()));
    linked.git = Some(WorkspaceGit {
        repo_root: repo_root.clone(),
        checkout_path: wt_path,
        is_linked: true,
        branch: Some("feat".into()),
        main_branch: Some("main".into()),
    });
    let other = Workspace::single_terminal("other-proj".into(), Some(other_path));
    state.workspaces = vec![linked, primary, other];
    state.active_workspace = 2;

    let buffer = render_buffer(&state);
    let bottom = panel_row(&buffer, &view, bottom_y);
    assert!(bottom.contains("MyBlog"), "{bottom:?}");
    assert!(!bottom.contains("wt:"), "{bottom:?}");
    assert!(!bottom.contains("feat-wt"), "{bottom:?}");

    // 3) 已关闭历史工作区直接复用 todo_scope_label：显示历史手动名 + (closed)。
    let archived = PathBuf::from("/tmp/archived-blog");
    state.workspace_history.loaded = true;
    state.workspace_history.entries = vec![WorkspaceHistoryEntry {
        name: "ArchivedBlog".into(),
        path: archived.clone(),
        exists: false,
        name_is_manual: true,
        position: 0,
        trusted: true,
        git: None,
        remote_host_id: None,
    }];
    assert!(state.todo.select_scope(TodoScope::Workspace(archived)));
    let buffer = render_buffer(&state);
    let bottom = panel_row(&buffer, &view, bottom_y);
    assert!(bottom.contains("ArchivedBlog (closed)"), "{bottom:?}");
}

#[test]
fn tabs_drop_web_before_todo_and_web_bottom_hides_pin_with_active_workspace_identity() {
    let mut state = AppState::demo();
    state.workspaces[0].name = "ws-one".into();
    state.workspaces[0].git = None;
    state
        .workspaces
        .push(crate::app::state::Workspace::single_terminal(
            "ws-two".into(),
            Some(std::path::PathBuf::from("/tmp/ws-two")),
        ));
    state.workspaces[1].git = None;
    state.prompt_pinned = Some(0);
    state.active_workspace = 1;

    // 中等窄宽度：32 列在 [<]/[>] 滚动窗口内放下 Prompt + Docs + Todo，24 列放下 Prompt + Docs。
    state.prompt_width = 32;
    let view = view_for(&state);
    let rects = tab_rects(view.right_panel);
    assert_eq!(
        rects.iter().map(|(tab, _)| *tab).collect::<Vec<_>>(),
        vec![RightTab::Prompt, RightTab::Docs, RightTab::Todo],
        "窄宽度首页窗口应先放 Prompt + Docs + Todo: {rects:?}"
    );
    state.prompt_width = 24;
    let view = view_for(&state);
    let rects = tab_rects(view.right_panel);
    assert_eq!(
        rects.iter().map(|(tab, _)| *tab).collect::<Vec<_>>(),
        vec![RightTab::Prompt, RightTab::Docs],
        "更窄宽度首页窗口保留 Prompt 与 Docs: {rects:?}"
    );

    // 切到 Web Tab：底边框隐藏 [pin] 并展示当前激活工作区身份（忽略 prompt_pinned）。
    state.prompt_width = 50;
    state.right_tab = RightTab::Web;
    state.set_focus(crate::app::state::FocusedContainer::Web);
    let view = view_for(&state);
    let buffer = render_buffer(&state);
    let bottom = panel_row(&buffer, &view, view.right_panel.bottom() - 1);
    assert!(bottom.contains("ws-two"), "{bottom:?}");
    assert!(!bottom.contains("ws-one"), "{bottom:?}");
    assert!(!bottom.contains("[pin]"), "{bottom:?}");
    assert!(!bottom.contains("[unpin]"), "{bottom:?}");
    assert!(bottom.ends_with("─[▶]┘"), "{bottom:?}");
    assert!(!crate::ui::controls::prompt_pin_at(&view, &state, 0, 0));
}

#[test]
fn remote_workspace_prompt_renders_remote_identity_and_hides_ref_dir_button() {
    use crate::app::state::{Workspace, WorkspaceRemote};
    use crate::ui::right_panel::prompt::geometry::prompt_toolbar_button_at_with_options;

    let mut state = AppState::demo();
    let remote = Workspace::single_remote(
        "root@10.0.0.10".into(),
        WorkspaceRemote {
            host_id: "h1".into(),
            display_target: "root@10.0.0.10".into(),
            scope_key: std::path::PathBuf::from("remote://h1"),
            host_available: true,
        },
    );
    state.workspaces.push(remote);
    crate::app::update::switch_workspace(&mut state, 1);

    state.prompt_width = 48;
    let view = view_for(&state);
    let buffer = render_buffer(&state);
    let toolbar = panel_row(&buffer, &view, view.right_panel.y + 1);
    let bottom = panel_row(&buffer, &view, view.right_panel.bottom() - 1);

    assert!(
        !toolbar.contains(text::PROMPT_FOLDERS_LABEL),
        "Remote workspace must hide [refDir]: {toolbar:?}"
    );
    assert!(
        bottom.contains("remote: root@10.0.0.10"),
        "Bottom border must show remote target: {bottom:?}"
    );
    assert_eq!(
        prompt_toolbar_button_at_with_options(
            view.right_panel,
            view.right_panel.x + 20,
            view.right_panel.y + 1,
            state.prompt_owner().prompt_panel.mode,
            None,
            !state.prompt_owner().is_remote(),
        ),
        None
    );

    // 重命名后底边框同时显示别名与 remote target。
    state.workspaces[1].name = "prod-box".into();
    state.workspaces[1].name_is_manual = true;
    let buffer = render_buffer(&state);
    let bottom = panel_row(&buffer, &view, view.right_panel.bottom() - 1);
    assert!(
        bottom.contains("prod-box · remote: root@10.0.0.10"),
        "{bottom:?}"
    );

    // Remote 触发 @ 不应发起本地磁盘扫描。
    state.prompt.insert_str("@");
    assert!(state.prompt.take_mention_scan_request().is_none());
}

#[test]
fn right_tab_bar_scrolls_and_reveals_files_on_narrow_width_and_degrades_safely_when_tiny() {
    // 1. 宽右栏（>=42 列）：无滚动按钮，5 Tab 全显。
    let wide = Rect::new(0, 0, 44, 12);
    let wide_layout = tab_bar_layout(wide, RightTab::Prompt, 0);
    assert!(wide_layout.scroll_left.is_none());
    assert!(wide_layout.scroll_right.is_none());
    assert_eq!(wide_layout.tabs.len(), 5);
    assert_eq!(wide_layout.max_scroll, 0);

    // 2. 窄右栏（34 列）：显示 [<]/[>]，向右滚动可命中 Files，激活 Files 自动揭示。
    let narrow = Rect::new(0, 0, 34, 12);
    let layout0 = tab_bar_layout(narrow, RightTab::Prompt, 0);
    let left_btn = layout0.scroll_left.expect("scroll left");
    let right_btn = layout0.scroll_right.expect("scroll right");
    assert_eq!(
        tab_hit(narrow, RightTab::Prompt, 0, left_btn.x, left_btn.y),
        Some(RightTabHit::ScrollLeft)
    );
    assert_eq!(
        tab_hit(narrow, RightTab::Prompt, 0, right_btn.x, right_btn.y),
        Some(RightTabHit::ScrollRight)
    );
    let revealed = reveal_scroll_for(narrow, RightTab::Files, 0);
    assert!(revealed > 0);
    let layout_files = tab_bar_layout(narrow, RightTab::Files, revealed);
    let files_rect = layout_files
        .tabs
        .iter()
        .find_map(|(tab, rect)| (*tab == RightTab::Files).then_some(*rect))
        .expect("Files must be visible after reveal");
    assert_eq!(
        tab_hit(
            narrow,
            RightTab::Files,
            revealed,
            files_rect.x,
            files_rect.y
        ),
        Some(RightTabHit::Tab(RightTab::Files))
    );

    // 3. 极窄（14 列）：降级仅显当前激活 Tab，不 panic、不越界。
    let tiny = Rect::new(0, 0, 14, 12);
    let tiny_layout = tab_bar_layout(tiny, RightTab::Files, 0);
    assert!(tiny_layout.scroll_left.is_none());
    assert!(tiny_layout.scroll_right.is_none());
    assert_eq!(tiny_layout.tabs.len(), 1);
    assert_eq!(tiny_layout.tabs[0].0, RightTab::Files);
    assert!(tiny_layout.tabs[0].1.right() <= tiny.right());
}
