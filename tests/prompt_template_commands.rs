//! 集成测试：prompt 模板斜杠命令全链路。
//!
//! 覆盖：输入 `/add` 弹出 Templates 面板 → 回车整行插入标准模板块 → markdown 高亮
//! 呈现（命令分色、标题下划线）→ 点击 `[todo]`/`[⌫]`/`[✕]` 按钮操作 → 单步撤销。

use lx_tui::app::actions::EditorCommand;
use lx_tui::app::markdown::{SlashCommandId, slash_template_content};
use lx_tui::app::state::AppState;
use lx_tui::app::update;
use lx_tui::config::Config;
use lx_tui::tiling;
use lx_tui::ui;
use lx_tui::ui::right_panel::prompt::geometry;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};

const WIDTH: u16 = 140;
const HEIGHT: u16 = 30;

/// 宽字符占用的后一格会被 ratatui diff 跳过（不写入后端缓冲），整行断言时排除。
fn wide_spacer(buffer: &ratatui::buffer::Buffer, x: u16, y: u16) -> bool {
    use unicode_width::UnicodeWidthStr;
    x > 0 && buffer[(x - 1, y)].symbol().width() > 1
}

/// 构造已同步几何的宽屏 prompt 场景；prompt 加宽保证模板块按钮可见。
fn ready_state() -> (AppState, Config, ui::layout::ViewLayout) {
    // 固定 140 列桌面几何：压低紧凑阈值，避免默认 160 列进入单列。
    let config = Config {
        narrow_width: 80,
        ..Config::default()
    };
    let mut state = AppState::demo();
    state.prompt_width = 80;
    let screen = Rect::new(0, 0, WIDTH, HEIGHT);
    let view = ui::layout::compute(
        screen,
        &config,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    );
    let mut rects = tiling::pane_rects(
        &state.active_tab().layout,
        view.main_content,
        config.min_pane_width,
        config.min_pane_height,
    );
    rects.push((state.prompt.id(), view.right_panel));
    update::resize_panes(&mut state, &rects);
    (state, config, view)
}

fn draw(state: &AppState, config: &Config) -> Terminal<TestBackend> {
    let mut terminal =
        Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("test backend is infallible");
    terminal
        .draw(|frame| ui::render(frame, state, config))
        .expect("draw succeeds");
    terminal
}

/// 屏幕行文本。
fn line_text(terminal: &Terminal<TestBackend>, y: u16) -> String {
    let buffer = terminal.backend().buffer();
    (0..WIDTH).map(|x| buffer[(x, y)].symbol()).collect()
}

/// 行内子串起始单元格列：`str::find` 返回字节偏移，需换算为字符（单元格）数。
fn cell_x(row: &str, needle: &str) -> u16 {
    let byte = row.find(needle).expect("needle in row");
    row[..byte].chars().count() as u16
}

#[test]
fn slash_command_inserts_template_with_highlight_and_buttons() {
    let (mut state, config, view) = ready_state();
    update::focus_prompt(&mut state);
    let area = geometry::prompt_text_rect(view.right_panel);

    for ch in "/add".chars() {
        update::apply_editor(&mut state, EditorCommand::InsertChar(ch));
    }
    let panel =
        ui::right_panel::prompt::slash_layout(&state.prompt, area).expect("slash panel opens");
    assert_eq!(
        panel.rect.height, 8,
        "查询 add 命中 add 与 addTodo（顶栏 3 + 内容 2 + 底栏 3）"
    );
    assert_eq!(
        state.prompt.slash_panel().map(|panel| panel.items().len()),
        Some(2)
    );
    assert_eq!(
        state
            .prompt
            .slash_panel()
            .and_then(|panel| panel.items().first())
            .map(|item| item.name.as_str()),
        Some("add")
    );
    let terminal = draw(&state, &config);
    assert!(
        line_text(&terminal, panel.rect.y + 1).contains("/Command"),
        "面板标题"
    );

    update::apply_editor(&mut state, EditorCommand::Newline);
    let (content, _) = slash_template_content(SlashCommandId::Add);
    assert_eq!(state.prompt.text(), content);
    assert!(state.prompt.slash_panel().is_none());

    // 高亮：命令名绿色加粗；标题独立成行 Cyan 下划线；左侧色条固定 lx 粉。
    let terminal = draw(&state, &config);
    let start_row = (area.y..area.bottom())
        .find(|y| line_text(&terminal, *y).contains("addTemplate"))
        .expect("template start row visible");
    let row = line_text(&terminal, start_row);
    assert_eq!(
        terminal.backend().buffer()[(area.x, start_row)].symbol(),
        "▎"
    );
    assert_eq!(
        terminal.backend().buffer()[(area.x, start_row)].fg,
        ui::style::LX_PINK,
        "&&& 色条固定 lx 粉"
    );
    let command_x = cell_x(&row, "addTemplate");
    let command_range = command_x..command_x + "addTemplate".len() as u16;
    let command = &terminal.backend().buffer()[(command_x, start_row)];
    assert_eq!(command.fg, Color::Indexed(120), "row={row:?}");
    assert_eq!(command.bg, Color::Indexed(22), "row={row:?}");
    assert!(command.modifier.contains(Modifier::BOLD));
    assert!(!row.contains("{title:"), "标题不在起始行: {row}");

    let title_row = line_text(&terminal, start_row + 1);
    assert!(title_row.contains("{title: }"), "{title_row}");
    let title_x = cell_x(&title_row, "{");
    let title = &terminal.backend().buffer()[(title_x, start_row + 1)];
    assert_eq!(title.fg, Color::Cyan);
    assert!(title.modifier.contains(Modifier::UNDERLINED));

    // 模板块除命令名徽标外保持透明背景：起始行仅命令名带深绿底，标题行全透明。
    for y in [start_row, start_row + 1] {
        for x in area.x..area.right() {
            if wide_spacer(terminal.backend().buffer(), x, y) {
                continue;
            }
            let expected = if y == start_row && command_range.contains(&x) {
                Color::Indexed(22)
            } else {
                Color::Reset
            };
            assert_eq!(
                terminal.backend().buffer()[(x, y)].bg,
                expected,
                "todo 保持透明底色（仅命令名带底色）({x},{y})"
            );
        }
    }

    // 块内动作按钮常显；状态标签只在标题行。
    let buttons = ui::right_panel::prompt::template_buttons(&state.prompt, area);
    assert_eq!(buttons.len(), 3, "宽屏下复制/清理/删除按钮可见");
    let row = line_text(&terminal, start_row);
    assert!(!row.contains("[todo]"), "{row}");
    assert!(row.contains(ui::text::TEMPLATE_BUTTON_COPY), "{row}");
    assert!(row.contains(ui::text::TEMPLATE_BUTTON_CLEAN), "{row}");
    assert!(row.contains(ui::text::TEMPLATE_BUTTON_DEL), "{row}");

    // 切换状态后色条颜色保持 lx 粉，背景仅命令名保留深绿底、其余透明。
    update::toggle_template_status(&mut state, 0);
    let terminal = draw(&state, &config);
    assert_eq!(
        terminal.backend().buffer()[(area.x, start_row)].fg,
        ui::style::LX_PINK,
        "&&& 色条固定 lx 粉"
    );
    for x in area.x..area.right() {
        if wide_spacer(terminal.backend().buffer(), x, start_row) {
            continue;
        }
        let expected = if command_range.contains(&x) {
            Color::Indexed(22)
        } else {
            Color::Reset
        };
        assert_eq!(
            terminal.backend().buffer()[(x, start_row)].bg,
            expected,
            "in_progress 保持透明底色（仅命令名带底色）({x})"
        );
    }
}

#[test]
fn narrow_prompt_keeps_buttons_and_ellipsizes_header() {
    let config = Config {
        narrow_width: 80,
        ..Config::default()
    };
    let mut state = AppState::demo();
    state.prompt_width = 32;
    let screen = Rect::new(0, 0, WIDTH, HEIGHT);
    let view = ui::layout::compute(
        screen,
        &config,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    );
    let mut rects = tiling::pane_rects(
        &state.active_tab().layout,
        view.main_content,
        config.min_pane_width,
        config.min_pane_height,
    );
    rects.push((state.prompt.id(), view.right_panel));
    update::resize_panes(&mut state, &rects);
    update::focus_prompt(&mut state);
    let (content, _) = slash_template_content(SlashCommandId::Add);
    update::apply_editor(&mut state, EditorCommand::InsertText(content.into()));

    let area = geometry::prompt_text_rect(view.right_panel);
    let terminal = draw(&state, &config);
    let start_row = (area.y..area.bottom())
        .find(|y| line_text(&terminal, *y).contains(ui::text::TEMPLATE_BUTTON_COPY))
        .expect("窄屏动作按钮行可见");
    let row = line_text(&terminal, start_row);
    assert!(
        row.contains(ui::text::TEMPLATE_BUTTON_COPY),
        "窄屏动作按钮不隐藏: {row}"
    );
    assert!(row.contains(ui::text::TEMPLATE_BUTTON_DEL), "{row}");
    assert!(row.contains('…'), "左上内容省略号截断: {row}");
    assert!(!row.contains("--start"), "正文让位按钮: {row}");
}

#[test]
fn slash_panel_shows_all_candidates_for_bare_slash() {
    let (mut state, config, view) = ready_state();
    update::focus_prompt(&mut state);
    let area = geometry::prompt_text_rect(view.right_panel);
    update::apply_editor(&mut state, EditorCommand::InsertChar('/'));
    let panel =
        ui::right_panel::prompt::slash_layout(&state.prompt, area).expect("slash panel opens");
    assert_eq!(
        panel.rect.height, 13,
        "空查询展示全部 7 个候选（5 个内置模板 + supplement + addTodo）+ 标题行、底栏与上下边框"
    );
    let terminal = draw(&state, &config);
    let text: String = (panel.rect.y..panel.rect.bottom())
        .map(|y| line_text(&terminal, y))
        .collect::<Vec<_>>()
        .join("\n");
    for label in [
        "/add",
        "/bug",
        "/common",
        "/refactor",
        "/style",
        "/supplement",
        "/addTodo",
    ] {
        assert!(text.contains(label), "缺少候选 {label}: {text}");
    }
}

#[test]
fn template_buttons_drive_clean_status_delete_with_single_undo() {
    let (mut state, config, view) = ready_state();
    update::focus_prompt(&mut state);
    let area = geometry::prompt_text_rect(view.right_panel);
    let (content, _) = slash_template_content(SlashCommandId::Add);
    update::apply_editor(&mut state, EditorCommand::InsertText(content.into()));

    // 复制正文不修改文本（标题占位行保留）。
    let body = update::copy_template_block(&mut state, 0).expect("body");
    assert!(body.starts_with("# Add Requirement"), "{body}");
    assert!(!body.contains("&&&"));

    // 标题行页名状态：循环 todo → in_progress，不绘制 [run] 按钮，页名文字变为黄色。
    let buttons = ui::right_panel::prompt::template_buttons(&state.prompt, area);
    assert!(update::cycle_page_template_status(&mut state));
    assert!(state.prompt.text().contains("--end in_progress"));
    let terminal = draw(&state, &config);
    let title_y = crate::ui::right_panel::prompt::frame::title_row(view.right_panel)
        .expect("title row")
        .y;
    assert!(!line_text(&terminal, title_y).contains("[run]"));
    let status_rect =
        crate::ui::right_panel::prompt::frame::prompt_status_rect(view.right_panel, &state)
            .expect("page title rect");
    assert_eq!(
        terminal.backend().buffer()[(status_rect.x, title_y)].fg,
        ratatui::style::Color::Yellow,
        "in_progress 页名文字变为黄色"
    );

    // 清理按钮：移除未填写的空项，保留正文标题与结束行。
    let clean = buttons
        .iter()
        .find(|hit| hit.button == ui::right_panel::prompt::TemplateBlockButton::Clean)
        .copied()
        .expect("clean button");
    update::clean_template_block(&mut state, clean.line);
    assert!(state.prompt.text().contains("# Add Requirement"));
    assert!(!state.prompt.text().contains("- Reference: "));
    assert!(state.prompt.text().contains("--end in_progress"));
    assert!(
        state.prompt.text().contains("\n\n&&& addTemplate --end"),
        "清理保留块底部空行: {}",
        state.prompt.text()
    );

    // 单步撤销恢复清理前内容。
    update::apply_editor(&mut state, EditorCommand::Undo);
    assert!(state.prompt.text().contains("- Reference: "));

    // 删除按钮：整块移除。
    let buttons = ui::right_panel::prompt::template_buttons(&state.prompt, area);
    let delete = buttons
        .iter()
        .find(|hit| hit.button == ui::right_panel::prompt::TemplateBlockButton::Delete)
        .copied()
        .expect("delete button");
    update::delete_template_block(&mut state, delete.line);
    assert_eq!(state.prompt.text(), "");
}

#[test]
fn file_mention_renders_as_underlined_accent() {
    let (mut state, config, view) = ready_state();
    update::focus_prompt(&mut state);
    update::apply_editor(&mut state, EditorCommand::InsertText("@src/app.rs".into()));

    let terminal = draw(&state, &config);
    let area = geometry::prompt_text_rect(view.right_panel);
    let cell = &terminal.backend().buffer()[(area.x, area.y)];
    assert_eq!(cell.symbol(), "@");
    // 提及/引用统一一档灰绿（不再按种类分色），下划线仍是“这是一处引用”的信号。
    assert_eq!(
        cell.fg,
        ui::style::markdown_file_mention()
            .fg
            .unwrap_or(Color::Reset)
    );
    assert!(cell.modifier.contains(Modifier::UNDERLINED));
}

#[test]
fn slash_trigger_suppressed_inside_existing_template() {
    let (mut state, _config, _view) = ready_state();
    update::focus_prompt(&mut state);
    for ch in "/bug".chars() {
        update::apply_editor(&mut state, EditorCommand::InsertChar(ch));
    }
    update::apply_editor(&mut state, EditorCommand::Newline);
    assert!(state.prompt.text().starts_with("&&& bugTemplate --start"));

    // 在起始行末尾换行后继续输入 `/bug`：位于模板块内部，模板插入类斜杠命令不再弹出。
    update::apply_editor(&mut state, EditorCommand::LineEnd);
    update::apply_editor(&mut state, EditorCommand::InsertChar('\n'));
    for ch in "/bug".chars() {
        update::apply_editor(&mut state, EditorCommand::InsertChar(ch));
    }
    assert!(
        state.prompt.slash_panel().is_none(),
        "模板块内不弹出模板类斜杠命令面板: {:?}",
        state.prompt.text()
    );
}
