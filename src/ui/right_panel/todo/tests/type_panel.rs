//! `/` 类型命令面板渲染与几何：青色强调边框、框内 `/Command` + Tab 顶栏、
//! 呼吸空行、彩色候选 + 右对齐 tag、多行编辑上下锚定、空态居中、底栏提示与滚动条。

use super::*;
use crate::app::state::todo::TodoTypeTab;
use crate::config::todo::{CustomTodoType, TodoTypeColor, TodoTypesConfig};

fn replace(state: &mut AppState, count: usize) {
    let today = state.todo.today_date().to_string();
    let records = (0..count)
        .map(|index| {
            TodoRecord::new_on(
                &today,
                format!("item {index}"),
                TodoStatus::Todo,
                TodoPriority::P1,
                i64::try_from(index).unwrap_or_default(),
            )
        })
        .collect();
    state.todo.replace(records);
}

fn todo_state() -> AppState {
    let mut state = AppState::demo();
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    state
}

fn type_slash(state: &mut AppState) {
    assert!(crate::app::update::apply_todo_key(
        state,
        crate::input::TodoKey::Char('/')
    ));
}

fn type_text(state: &mut AppState, text: &str) {
    for ch in text.chars() {
        crate::app::update::apply_todo_key(state, crate::input::TodoKey::Char(ch));
    }
}

fn line_text(buffer: &Buffer, rect: Rect) -> String {
    (rect.x..rect.right())
        .map(|x| buffer[(x, rect.y)].symbol())
        .collect()
}

#[test]
fn panel_spans_list_width_and_opens_below_the_editing_row() {
    let mut state = todo_state();
    replace(&mut state, 8);
    begin_edit(&mut state, TodoEdit::new(None, "", 0));
    type_slash(&mut state);

    let area = panel(40);
    let layout = type_panel_layout(area, &state).expect("panel layout");
    let list = list_rect(area);
    assert_eq!(layout.rect.x, list.x, "左对齐列表内容区");
    assert_eq!(layout.rect.width, list.width, "占满列表内容区整宽");
    assert_eq!(layout.rect.y, list.y.saturating_add(1), "首行编辑行下方");
    assert_eq!(layout.rect.height, 8, "下方 8 行空间：6 行框体 + 2 行候选");
    assert_eq!(layout.visible, 2);
}

#[test]
fn panel_flips_above_and_never_covers_multiline_editing_row() {
    let mut state = todo_state();
    replace(&mut state, 8);
    begin_edit(&mut state, TodoEdit::new(None, "", 7));
    type_slash(&mut state);

    let area = panel(40);
    let rect = type_panel_rect(area, &state).expect("panel visible");
    let list = list_rect(area);
    let edit_y = list.y.saturating_add(7);
    assert!(
        rect.bottom() <= edit_y,
        "上方锚定不得覆盖编辑行: {rect:?} vs {edit_y}"
    );
    assert_eq!(rect.width, list.width, "上方锚定时仍占满整宽");

    // 多行软折编辑条目：下方打开贴底缘，翻转上方贴顶缘，绝不覆盖编辑行任一视觉行。
    let mut multi = todo_state();
    replace(&mut multi, 8);
    let long_tail = " word".repeat(12);
    begin_edit(&mut multi, TodoEdit::new(None, format!("/{long_tail}"), 0));
    multi.todo.edit_input_mut().expect("editing").set_cursor(1);
    multi.todo.sync_type_panel();
    assert!(multi.todo.type_panel_open());
    let multi_area = Rect::new(0, 0, 32, 20);
    let (buf, _) = render_panel(&multi, multi_area);
    let below_rect = type_panel_rect(multi_area, &multi).expect("below multiline");
    let multi_list = list_rect(multi_area);
    assert!(
        below_rect.y > multi_list.y + 1,
        "多行编辑条目下方展开必须跳过全部编辑视觉行: {below_rect:?} vs list.y={}",
        multi_list.y
    );
    // 编辑行首行仍完整保留在面板上方。
    let first_edit_row = line_text(
        &buf,
        Rect::new(multi_list.x, multi_list.y, multi_list.width, 1),
    );
    assert!(first_edit_row.contains('/'), "{first_edit_row:?}");

    // 底部多行编辑条目翻转上方时，底边紧贴编辑首行之上。
    let mut bottom_multi = todo_state();
    replace(&mut bottom_multi, 12);
    begin_edit(
        &mut bottom_multi,
        TodoEdit::new(None, format!("/{long_tail}"), 12),
    );
    bottom_multi
        .todo
        .edit_input_mut()
        .expect("editing")
        .set_cursor(1);
    bottom_multi.todo.sync_type_panel();
    crate::app::update::resolve_todo_viewport(&mut bottom_multi, multi_area);
    bottom_multi.todo.scroll_to_edit();
    assert!(bottom_multi.todo.type_panel_open());
    let (above_buf, _) = render_panel(&bottom_multi, multi_area);
    let above_rect = type_panel_rect(multi_area, &bottom_multi).expect("above multiline");
    assert!(
        above_rect.bottom() <= multi_list.bottom().saturating_sub(3),
        "上方翻转底边不得覆盖 3 行多行编辑条目: {above_rect:?} vs list_bottom={}",
        multi_list.bottom()
    );
    let edit_first_row = line_text(
        &above_buf,
        Rect::new(multi_list.x, above_rect.bottom(), multi_list.width, 1),
    );
    assert!(
        edit_first_row.contains('/'),
        "编辑首行紧贴面板底边之下且未被覆盖: {edit_first_row:?}"
    );
}

#[test]
fn panel_renders_cyan_border_header_tabs_breathing_rows_tags_and_footer() {
    let mut state = todo_state();
    replace(&mut state, 3);
    begin_edit(&mut state, TodoEdit::new(None, "", 0));
    type_slash(&mut state);

    let area = panel(50);
    let layout = type_panel_layout(area, &state).expect("panel layout");
    let rect = layout.rect;
    let (buffer, _) = render_panel(&state, area);

    // 青色强调边框。
    assert_eq!(
        buffer[(rect.x, rect.y)].fg,
        style::accent().fg.unwrap_or(Color::Reset),
        "边框采用青色强调色"
    );

    // 框内首行：`/Command` + `All · Built-in · Custom` 三个 Tab。
    let header_y = rect.y + 1;
    let header = line_text(&buffer, Rect::new(rect.x + 1, header_y, rect.width - 2, 1));
    assert!(
        header.contains(text::SLASH_PANEL_TITLE),
        "顶栏包含 /Command: {header:?}"
    );
    assert!(header.contains(text::TODO_TYPE_PANEL_TAB_ALL), "{header:?}");
    assert!(
        header.contains(text::TODO_TYPE_PANEL_TAB_BUILTIN),
        "{header:?}"
    );
    assert!(
        header.contains(text::TODO_TYPE_PANEL_TAB_CUSTOM),
        "{header:?}"
    );

    // 3 个 Tab 槽位均可命中，且默认高亮 `All`。
    assert_eq!(layout.tabs.len(), 3);
    for (idx, slot) in layout.tabs.iter().enumerate() {
        assert_eq!(
            type_panel_tab_at(area, &state, slot.x, slot.y),
            Some(idx),
            "Tab {idx} 命中"
        );
    }
    assert_eq!(
        buffer[(layout.tabs[0].x + 1, header_y)].bg,
        style::right_tab_active().bg.unwrap_or(Color::Reset),
        "All 默认激活"
    );
    assert_ne!(
        buffer[(layout.tabs[1].x + 1, header_y)].bg,
        style::right_tab_active().bg.unwrap_or(Color::Reset),
        "Built-in 未激活"
    );

    // 顶栏下方与底栏上方各 1 行呼吸空白。
    let top_breath = line_text(
        &buffer,
        Rect::new(rect.x + 1, rect.y + 2, rect.width - 2, 1),
    );
    assert!(top_breath.trim().is_empty(), "顶栏呼吸空行: {top_breath:?}");
    let bottom_breath = line_text(
        &buffer,
        Rect::new(rect.x + 1, rect.bottom() - 3, rect.width - 2, 1),
    );
    assert!(
        bottom_breath.trim().is_empty(),
        "底栏呼吸空行: {bottom_breath:?}"
    );

    // 框内底栏快捷键提示。
    let footer = line_text(
        &buffer,
        Rect::new(rect.x + 1, rect.bottom() - 2, rect.width - 2, 1),
    );
    assert!(
        footer.contains(text::TODO_TYPE_PANEL_FOOTER),
        "框内底栏提示: {footer:?}"
    );

    let content = layout.content;
    assert_eq!(content.y, rect.y + 3);
    assert_eq!(
        buffer[(content.x + 2, content.y)].symbol(),
        text::TODO_TYPE_PANEL_MARKER,
        "圆点位于内边距之后"
    );
    let row0 = line_text(&buffer, Rect::new(content.x, content.y, content.width, 1));
    assert!(row0.contains("add:"), "首行候选 add: {row0:?}");
    assert!(
        row0.contains("[built-in]"),
        "内置类型带方括号标签: {row0:?}"
    );
    let row1 = line_text(
        &buffer,
        Rect::new(content.x, content.y + 1, content.width, 1),
    );
    assert!(row1.contains("bug:"), "第二行候选 bug: {row1:?}");

    let selection_bg = style::overlay_selection().bg.expect("selection bg");
    for x in [
        content.x + 1,
        content.x + content.width / 2,
        content.right().saturating_sub(1),
    ] {
        assert_eq!(
            buffer[(x, content.y)].bg,
            selection_bg,
            "高亮行铺满整行内容区（列 {x}）"
        );
    }
    assert_ne!(
        buffer[(content.x + 1, content.y + 1)].bg,
        selection_bg,
        "非高亮行不铺选中底色"
    );
}

#[test]
fn panel_filters_candidates_and_shows_centered_empty_state() {
    let mut state = todo_state();
    replace(&mut state, 3);
    begin_edit(&mut state, TodoEdit::new(None, "", 0));
    type_text(&mut state, "/bu");

    let area = panel(50);
    let layout = type_panel_layout(area, &state).expect("panel layout");
    let (buffer, _) = render_panel(&state, area);
    let content = layout.content;
    let row0 = line_text(&buffer, Rect::new(content.x, content.y, content.width, 1));
    assert!(row0.contains("bug:"), "过滤后只显示 bug: {row0:?}");
    assert!(!row0.contains("add:"), "过滤后不显示 add: {row0:?}");
    assert_eq!(layout.rect.height, 7, "单候选面板：6 行框体 + 1 行内容");

    type_text(&mut state, "zzz");
    let empty_layout = type_panel_layout(area, &state).expect("empty panel still visible");
    let (empty_buffer, _) = render_panel(&state, area);
    let empty_row = line_text(
        &empty_buffer,
        Rect::new(
            empty_layout.content.x,
            empty_layout.content.y,
            empty_layout.content.width,
            1,
        ),
    );
    assert!(
        empty_row.contains(text::TODO_TYPE_PANEL_EMPTY),
        "空态文案居中显示: {empty_row:?}"
    );
    assert!(
        !empty_row.starts_with(text::TODO_TYPE_PANEL_EMPTY),
        "空态文案应水平居中而非贴左: {empty_row:?}"
    );
    assert_eq!(
        type_panel_row_at(
            area,
            &state,
            empty_layout.content.x + 1,
            empty_layout.content.y
        ),
        None,
        "空态行不可点击采纳"
    );

    // 切到 Custom Tab 且未配置自定义类型时也呈现空态。
    let mut custom_empty = todo_state();
    replace(&mut custom_empty, 3);
    begin_edit(&mut custom_empty, TodoEdit::new(None, "", 0));
    type_slash(&mut custom_empty);
    assert!(custom_empty.todo.set_type_panel_tab(TodoTypeTab::Custom));
    let custom_layout = type_panel_layout(area, &custom_empty).expect("custom empty visible");
    let (custom_buf, _) = render_panel(&custom_empty, area);
    let custom_row = line_text(
        &custom_buf,
        Rect::new(
            custom_layout.content.x,
            custom_layout.content.y,
            custom_layout.content.width,
            1,
        ),
    );
    assert!(custom_row.contains(text::TODO_TYPE_PANEL_EMPTY));
}

#[test]
fn panel_renders_custom_type_with_custom_tag_and_color() {
    let mut state = todo_state();
    assert!(state.todo.set_types(TodoTypesConfig {
        custom_types: vec![CustomTodoType {
            name: "perf".into(),
            color: TodoTypeColor::Yellow,
        }],
    }));
    replace(&mut state, 2);
    begin_edit(&mut state, TodoEdit::new(None, "", 0));
    type_text(&mut state, "/perf");

    let area = panel(50);
    let layout = type_panel_layout(area, &state).expect("panel visible");
    let (buffer, _) = render_panel(&state, area);
    let content = layout.content;
    let row = line_text(&buffer, Rect::new(content.x, content.y, content.width, 1));
    assert!(row.contains("perf:"), "{row:?}");
    assert!(row.contains("[custom]"), "自定义类型方括号标签: {row:?}");
    let name_x = content.x + 4;
    assert_eq!(
        buffer[(name_x, content.y)].fg,
        Color::Indexed(TodoTypeColor::Yellow.ansi_256())
    );
}

#[test]
fn overflowing_panel_renders_right_edge_thumb_and_row_hits() {
    let mut state = todo_state();
    let custom = (0..10)
        .map(|index| CustomTodoType {
            name: format!("tag{index}"),
            color: TodoTypeColor::Indigo,
        })
        .collect();
    assert!(state.todo.set_types(TodoTypesConfig {
        custom_types: custom
    }));
    replace(&mut state, 3);
    begin_edit(&mut state, TodoEdit::new(None, "", 0));
    type_slash(&mut state);

    let area = panel(50);
    let layout = type_panel_layout(area, &state).expect("panel visible");
    let (buffer, _) = render_panel(&state, area);
    let content = layout.content;
    assert_eq!(
        content.height, 2,
        "半高上限下保留两行候选: {:?}",
        layout.rect
    );
    let thumb = (content.y..content.bottom()).any(|y| buffer[(content.right(), y)].symbol() == "▐");
    assert!(thumb, "溢出时右缘绘制 thumb-only 滚动条");

    let first = type_panel_row_at(area, &state, content.x, content.y).expect("row 0");
    assert_eq!(first, 0);
    let second =
        type_panel_row_at(area, &state, content.x, content.bottom() - 1).expect("last visible row");
    assert_eq!(second, 1, "最后一个可见行映射到对应过滤下标");
    assert_eq!(
        type_panel_row_at(area, &state, content.right(), content.y),
        None,
        "滚动条列不参与候选命中"
    );
}

#[test]
fn narrow_panel_preserves_minimum_type_name_width_by_hiding_tags() {
    let mut state = todo_state();
    replace(&mut state, 3);
    begin_edit(&mut state, TodoEdit::new(None, "", 0));
    type_slash(&mut state);

    // panel(18) -> inner 18, 扣 1 列滚动条 -> list.width == 17。
    let area = panel(18);
    let list = list_rect(area);
    assert_eq!(list.width, 17);
    let layout = type_panel_layout(area, &state).expect("narrow panel still visible");
    let (buffer, _) = render_panel(&state, area);
    let content = layout.content;

    let row0 = line_text(&buffer, Rect::new(content.x, content.y, content.width, 1));
    let row1 = line_text(
        &buffer,
        Rect::new(content.x, content.y + 1, content.width, 1),
    );
    assert!(row0.contains("add:"), "窄宽下必须保留类型名 add:: {row0:?}");
    assert!(row1.contains("bug:"), "窄宽下必须保留类型名 bug:: {row1:?}");
    assert!(
        !row0.contains("[built-in]"),
        "空间不足时应隐藏右侧标签以保住类型名: {row0:?}"
    );
}

#[test]
fn panel_flips_above_instead_of_degrading_when_below_is_tighter_than_above() {
    let mut state = todo_state();
    replace(&mut state, 19);
    begin_edit(&mut state, TodoEdit::new(None, "", 13));
    // `/f` 命中 `fix`、`refactor`（2 个候选）：期望完整框体高度 6 + 2 = 8。
    type_text(&mut state, "/f");

    // 面板高 25 -> 列表高 20：第 13 行为编辑行时，above = 13、below = 6。
    let area = Rect::new(0, 0, 50, 25);
    let list = list_rect(area);
    assert_eq!(list.height, 20);
    let layout = type_panel_layout(area, &state).expect("panel layout");
    let edit_y = list.y.saturating_add(13);
    assert!(
        layout.rect.bottom() <= edit_y,
        "below=6 放不下完整 8 行框体且 above=13 更充裕，应向上翻转而非下方退化: {:?}",
        layout.rect
    );
    assert_eq!(
        layout.rect.height, 8,
        "向上翻转后保留完整 6 行框体 + 2 行候选"
    );
    assert_eq!(layout.tabs.len(), 3, "向上翻转后保留全部 3 个顶栏 Tab");

    let mut terminal =
        Terminal::new(TestBackend::new(area.width, area.height)).expect("test backend");
    terminal
        .draw(|frame| {
            let _ = render(frame, area, &state);
        })
        .expect("draw succeeds");
    let buffer = terminal.backend().buffer();
    let header = line_text(
        buffer,
        Rect::new(
            layout.rect.x + 1,
            layout.rect.y + 1,
            layout.rect.width - 2,
            1,
        ),
    );
    assert!(
        header.contains(text::SLASH_PANEL_TITLE),
        "向上翻转后顶栏包含 /Command: {header:?}"
    );
    assert!(header.contains(text::TODO_TYPE_PANEL_TAB_ALL), "{header:?}");
    assert!(
        header.contains(text::TODO_TYPE_PANEL_TAB_BUILTIN),
        "{header:?}"
    );
    assert!(
        header.contains(text::TODO_TYPE_PANEL_TAB_CUSTOM),
        "{header:?}"
    );
    let footer = line_text(
        buffer,
        Rect::new(
            layout.rect.x + 1,
            layout.rect.bottom().saturating_sub(2),
            layout.rect.width - 2,
            1,
        ),
    );
    assert!(
        footer.contains(text::TODO_TYPE_PANEL_FOOTER),
        "向上翻转后保留底栏快捷键提示: {footer:?}"
    );
}

#[test]
fn short_list_clamps_panel_height_below_list_height() {
    // 面板高 13 -> 列表高 8；无论在首行展开还是末行向上翻转，面板高度都不超过 list.height - 1。
    let area = Rect::new(0, 0, 50, 13);
    let list = list_rect(area);
    assert_eq!(list.height, 8);

    let mut top = todo_state();
    replace(&mut top, 8);
    begin_edit(&mut top, TodoEdit::new(None, "", 0));
    type_slash(&mut top);
    let top_layout = type_panel_layout(area, &top).expect("top panel layout");
    assert!(
        top_layout.rect.height < list.height,
        "短列表下面板高度不得覆盖编辑行: {:?} vs list.height={}",
        top_layout.rect,
        list.height
    );
    assert!(top_layout.rect.y > list.y);

    let mut bottom = todo_state();
    replace(&mut bottom, 8);
    begin_edit(&mut bottom, TodoEdit::new(None, "", 7));
    type_slash(&mut bottom);
    let bottom_layout = type_panel_layout(area, &bottom).expect("bottom panel layout");
    assert!(
        bottom_layout.rect.height < list.height,
        "短列表向上翻转同样受限于 list.height - 1: {:?} vs list.height={}",
        bottom_layout.rect,
        list.height
    );
    assert!(bottom_layout.rect.bottom() <= list.y + 7);
}

#[test]
fn leading_at_sign_does_not_render_type_panel() {
    let mut state = todo_state();
    replace(&mut state, 4);
    begin_edit(&mut state, TodoEdit::new(None, "", 0));
    type_text(&mut state, "@bug");

    let area = panel(50);
    assert!(
        type_panel_layout(area, &state).is_none(),
        "行首 `@` 不得渲染 Todo 类型面板"
    );
    assert!(type_panel_rect(area, &state).is_none());
}
