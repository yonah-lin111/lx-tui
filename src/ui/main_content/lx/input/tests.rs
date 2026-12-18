use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};

use super::*;
use crate::ui::main_content::lx::history::PaneCache;
use crate::ui::main_content::lx::{layout, render};
use crate::ui::style::{SESSION_TITLE_PALETTE, session_title_badge};

fn color_rgb(color: Color) -> (u8, u8, u8) {
    match color {
        Color::Rgb(r, g, b) => (r, g, b),
        other => panic!("expected Color::Rgb, got {other:?}"),
    }
}

fn relative_luminance((r, g, b): (u8, u8, u8)) -> f64 {
    fn channel(c: u8) -> f64 {
        let s = f64::from(c) / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
}

/// 计算 WCAG 2.1 相对亮度对比度。
fn contrast_ratio(a: Color, b: Color) -> f64 {
    let l1 = relative_luminance(color_rgb(a));
    let l2 = relative_luminance(color_rgb(b));
    let (bright, dark) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (bright + 0.05) / (dark + 0.05)
}

#[test]
fn session_title_palette_uses_soft_dark_bg_and_clear_pastel_fg() {
    for (idx, &(bg, fg)) in SESSION_TITLE_PALETTE.iter().enumerate() {
        assert_ne!(bg, fg, "slot {idx}: bg and fg must differ");
        let bg_lum = relative_luminance(color_rgb(bg));
        assert!(
            bg_lum <= 0.04,
            "slot {idx}: background must stay dark and non-glaring (lum <= 0.04), got {bg_lum:.4} for {bg:?}"
        );
        let ratio = contrast_ratio(bg, fg);
        assert!(
            (5.5..=10.0).contains(&ratio),
            "slot {idx}: contrast must be clear yet soft (5.5..=10.0), got {ratio:.2} for bg={bg:?}, fg={fg:?}"
        );
        let style = session_title_badge(idx as u8);
        assert_eq!(style.bg, Some(bg));
        assert_eq!(style.fg, Some(fg));
        assert!(style.sub_modifier.contains(Modifier::DIM));
        assert!(style.sub_modifier.contains(Modifier::REVERSED));
        assert!(style.sub_modifier.contains(Modifier::HIDDEN));
    }
}

#[test]
fn main_input_hides_session_title_and_renders_colored_permission_without_bg() {
    use crate::config::sandbox::SandboxMode;

    let area = Rect::new(0, 0, 60, 16);
    let mut lx = Lx::new();
    lx.chat.session_id = Some("sess-1".into());
    lx.chat.set_session_title(Some("Fix auth bug".into()));

    for (mode, expected_label, expected_fg) in [
        (SandboxMode::ReadOnly, "Read Only", Color::Green),
        (
            SandboxMode::WorkspaceWrite,
            "Workspace Write",
            Color::Yellow,
        ),
        (SandboxMode::DangerFullAccess, "Full Access", Color::Red),
    ] {
        lx.sandbox_mode = Some(mode);
        let input = layout(area, &lx).input.expect("input rect");
        let mut buf = Buffer::empty(area);
        let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());

        let top_y = input.y;
        let top_line: String = (input.x..input.right())
            .map(|x| buf[(x, top_y)].symbol())
            .collect();
        assert!(
            !top_line.contains("Fix auth bug"),
            "主 agent 输入框右上角不得再显示会话标题：{top_line:?}"
        );
        let expected_segment = format!("─build · {expected_label}─");
        assert!(
            top_line.ends_with(&expected_segment),
            "主输入框右上角应显示工作模式与权限名称 {expected_segment:?}：{top_line:?}"
        );
        assert_eq!(buf[(input.right() - 1, top_y)].symbol(), "─");
        assert_eq!(buf[(input.x, top_y)].symbol(), "─");

        let label_w = display_width(expected_label) as u16;
        let start_x = input.right() - 1 - label_w;
        for x in start_x..(input.right() - 1) {
            let cell = &buf[(x, top_y)];
            assert_eq!(
                cell.bg,
                Color::Reset,
                "权限标签不得带背景色 at col {x}: {cell:?}"
            );
            assert_eq!(
                cell.fg, expected_fg,
                "权限 {expected_label} 应使用指定前景色 at col {x}: {cell:?}"
            );
            assert!(!cell.modifier.contains(Modifier::DIM));
            assert!(!cell.modifier.contains(Modifier::BOLD));
        }
    }
}

#[test]
fn main_input_hides_permission_for_ai_web_and_narrow_width() {
    use crate::app::state::LxEntry;
    use crate::config::sandbox::SandboxMode;

    // 1. AiWeb 不走本地沙箱，主输入框右上角不绘制沙箱权限名称，而是绘制 Prompt 注入态标识。
    let area = Rect::new(0, 0, 60, 16);
    let mut lx = Lx::new();
    lx.entry = LxEntry::AiWeb;
    lx.sandbox_mode = Some(SandboxMode::DangerFullAccess);
    let input = layout(area, &lx).input.expect("input rect");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let top_row: String = (input.x..input.right())
        .map(|x| buf[(x, input.y)].symbol())
        .collect();
    assert!(!top_row.contains("Full Access"), "{top_row:?}");
    assert!(top_row.ends_with("─Prompt: None─"), "{top_row:?}");

    // 2. 极窄宽度放不下权限名时安全省略，不越界不破坏边框。
    let narrow = Rect::new(0, 0, 14, 12);
    let mut narrow_lx = Lx::new();
    narrow_lx.sandbox_mode = Some(SandboxMode::WorkspaceWrite);
    let narrow_input = layout(narrow, &narrow_lx).input.expect("narrow input");
    let mut narrow_buf = Buffer::empty(narrow);
    let _ = render(
        narrow,
        &mut narrow_buf,
        &narrow_lx,
        false,
        None,
        &mut PaneCache::default(),
    );
    assert_eq!(narrow_buf[(narrow_input.x, narrow_input.y)].symbol(), "─");
    assert_eq!(
        narrow_buf[(narrow_input.right() - 1, narrow_input.y)].symbol(),
        "─"
    );
}

#[test]
fn btw_and_subagent_composer_keep_top_right_title_badges() {
    use crate::app::state::lx::btw::BtwQaSummary;
    use crate::app::state::lx::{SubagentRun, TaskPage, TaskTab};
    use crate::chat::agent::AgentRole;
    use crate::db::chat::SubagentRecord;
    use crate::ui::main_content::lx::grid::Grid;

    let rect = Rect::new(0, 0, 60, 5);

    // 1. BTW composer 顶边框右上角继续保留 `QA N · <title>` 胶囊。
    let mut lx_btw = Lx::new();
    lx_btw.btw.qa.push(BtwQaSummary {
        qa_id: "qa-1".into(),
        title: "Investigate OAuth".into(),
        has_thread: true,
        status: "done".into(),
    });
    lx_btw.btw.ensure_thread("qa-1");
    lx_btw.btw.editing = true;
    lx_btw.task = Some(TaskPage {
        tab: TaskTab::Btw,
        ..Default::default()
    });
    let mut btw_grid = Grid::new(rect);
    let _ = crate::ui::main_content::lx::task::draw_list(
        &mut btw_grid,
        rect,
        lx_btw.task.as_ref().expect("task"),
        &lx_btw,
        true,
    );
    let btw_top: String = (rect.x..rect.right())
        .map(|x| btw_grid.cell(x, rect.y).ch)
        .collect();
    assert!(
        btw_top.contains("QA 1 · Investigate OAuth"),
        "BTW 输入框右上角标题不得受影响: {btw_top:?}"
    );
    assert!(
        !btw_top.contains("Workspace Write"),
        "BTW 输入框不得混入主权限标签: {btw_top:?}"
    );

    // 2. Subagent composer 顶边框右上角继续保留 `<nickname> [role] · <mode>` 胶囊。
    let mut lx_sub = Lx::new();
    lx_sub
        .agents
        .runs
        .push(SubagentRun::from_record(&SubagentRecord {
            agent_id: "agent-1".into(),
            nickname: Some("Curie".into()),
            agent_path: "/root/curie".into(),
            parent_session_id: "root".into(),
            child_session_id: "child-sub".into(),
            spawn_message_id: None,
            role: AgentRole::Explorer,
            model_provider: String::new(),
            model_id: String::new(),
            model_variant: None,
            title: "Scan repo".into(),
            status: "done".into(),
            created_at_ms: 1,
            completed_at_ms: Some(2),
            report_json: None,
            report_delivered: false,
        }));
    lx_sub.agents.ensure_composer("agent-1");
    lx_sub.task = Some(TaskPage {
        tab: TaskTab::Agents,
        agent_edit: Some("agent-1".into()),
        ..Default::default()
    });
    let mut sub_grid = Grid::new(rect);
    let _ = crate::ui::main_content::lx::task::draw_list(
        &mut sub_grid,
        rect,
        lx_sub.task.as_ref().expect("task"),
        &lx_sub,
        true,
    );
    let sub_top: String = (rect.x..rect.right())
        .map(|x| sub_grid.cell(x, rect.y).ch)
        .collect();
    assert!(
        sub_top.contains("Curie [explorer] · private"),
        "Subagent 输入框右上角标题不得受影响: {sub_top:?}"
    );
    assert!(
        !sub_top.contains("Workspace Write"),
        "Subagent 输入框不得混入主权限标签: {sub_top:?}"
    );
}

#[test]
fn lx_input_renders_folded_chip_and_expanded_preview_with_selection() {
    let area = Rect::new(0, 0, 50, 14);
    let mut lx = Lx::new();
    let tok = crate::app::paste::encode_pasted_text("alpha\nbeta\ngamma");
    lx.insert_str(&format!("ask {tok}"));

    let input = layout(area, &lx).input.expect("input rect");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let text_y = input.y + 1;
    let content_x = input.x + INPUT_PREFIX;

    // Plain prefix "ask " has default bg, collapsed chip starts at content_x + 4 with `[` in Yellow BOLD on Indexed(236).
    assert_eq!(buf[(content_x, text_y)].symbol(), "a");
    assert_eq!(buf[(content_x, text_y)].bg, Color::Reset);
    assert_eq!(buf[(content_x + 4, text_y)].symbol(), "[");
    assert_eq!(buf[(content_x + 4, text_y)].fg, Color::Yellow);
    assert_eq!(buf[(content_x + 4, text_y)].bg, Color::Indexed(236));
    assert!(
        buf[(content_x + 4, text_y)]
            .modifier
            .contains(Modifier::BOLD)
    );

    // Expand chip and select "beta" on line 1 (display offset 10..14 in "ask alpha\nbeta\ngamma").
    let id = crate::app::paste::folded_tokens(&lx.input)[0].id;
    lx.toggle_paste(id, 0);
    lx.set_preview_selection(Some((10, 14)));

    let input_exp = layout(area, &lx).input.expect("input rect");
    let mut buf_exp = Buffer::empty(area);
    let _ = render(
        area,
        &mut buf_exp,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let exp_y0 = input_exp.y + 1;
    let exp_y1 = input_exp.y + 2;

    // Row 0 keeps "ask " with Reset bg, then "alpha" with Indexed(236) bg.
    assert_eq!(buf_exp[(content_x, exp_y0)].symbol(), "a");
    assert_eq!(buf_exp[(content_x, exp_y0)].bg, Color::Reset);
    assert_eq!(buf_exp[(content_x + 4, exp_y0)].symbol(), "a");
    assert_eq!(buf_exp[(content_x + 4, exp_y0)].bg, Color::Indexed(236));

    // Row 1 ("beta") starts at content_x with Indexed(236) bg and REVERSED modifier from preview_selection.
    assert_eq!(buf_exp[(content_x, exp_y1)].symbol(), "b");
    assert_eq!(buf_exp[(content_x, exp_y1)].bg, Color::Indexed(236));
    assert!(
        buf_exp[(content_x, exp_y1)]
            .modifier
            .contains(Modifier::REVERSED)
    );
}

#[test]
fn lx_input_top_and_bottom_rules_use_explicit_gray_while_preserving_rule_badges() {
    let area = Rect::new(0, 0, 60, 14);
    let mut lx = Lx::new();
    lx.chat.session_id = Some("sess-rule".into());
    lx.chat.set_session_title(Some("Title".into()));
    lx.chat
        .queue
        .push(crate::app::state::lx::chat::QueuedSubmission::Chat {
            draft: "next".into(),
        });

    let input = layout(area, &lx).input.expect("input rect");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());

    let expected_fg = crate::ui::style::lx_input_rule().fg.expect("explicit gray");
    let top_y = input.y;
    let bottom_y = input.bottom() - 1;

    // 顶/底分割线除右侧模式+权限名称/`1 queued` 之外的每一列均为显式灰、透明底且无 DIM。
    let badge_w = display_width("build · Workspace Write") as u16;
    let badge_x = input.right() - 1 - badge_w;
    for x in input.x..input.right() {
        if x >= badge_x && x < badge_x + badge_w {
            continue;
        }
        let cell = &buf[(x, top_y)];
        assert_eq!(cell.symbol(), "─", "top rule at ({x},{top_y})");
        assert_eq!(cell.fg, expected_fg, "top rule fg at ({x},{top_y})");
        assert_eq!(cell.bg, Color::Reset, "top rule bg at ({x},{top_y})");
        assert!(
            !cell.modifier.contains(Modifier::DIM),
            "top rule no DIM at ({x},{top_y})"
        );
    }

    let queued_w = display_width("1 queued") as u16;
    let queued_x = input.right() - 1 - queued_w;
    for x in input.x..input.right() {
        if x >= queued_x && x < queued_x + queued_w {
            continue;
        }
        let cell = &buf[(x, bottom_y)];
        assert_eq!(cell.symbol(), "─", "bottom rule at ({x},{bottom_y})");
        assert_eq!(cell.fg, expected_fg, "bottom rule fg at ({x},{bottom_y})");
        assert_eq!(cell.bg, Color::Reset, "bottom rule bg at ({x},{bottom_y})");
        assert!(
            !cell.modifier.contains(Modifier::DIM),
            "bottom rule no DIM at ({x},{bottom_y})"
        );
    }

    // 顶分割线权限与底分割线 `1 queued` 贴右对齐并保持各自原有样式。
    assert_ne!(buf[(badge_x, top_y)].fg, expected_fg);
    assert_eq!(buf[(queued_x, bottom_y)].symbol(), "1");
    assert!(buf[(queued_x, bottom_y)].modifier.contains(Modifier::DIM));

    // Shell mode 与排队同时存在：宽屏显示完整 `Shell mode · 1 queued`，窄屏降级保 `Shell mode`。
    lx.replace_input("!ls");
    let mut shell_buf = Buffer::empty(area);
    let _ = render(
        area,
        &mut shell_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let shell_bottom: String = (input.x..input.right())
        .map(|x| shell_buf[(x, bottom_y)].symbol())
        .collect();
    assert!(
        shell_bottom.contains("Shell mode · 1 queued"),
        "shell+queue={shell_bottom:?}"
    );
    assert_eq!(
        shell_buf[(input.x, bottom_y)].fg,
        expected_fg,
        "shell 模式左端分割线仍保持显式灰"
    );

    let narrow = Rect::new(0, 0, 20, 14);
    let narrow_input = layout(narrow, &lx).input.expect("narrow input");
    let mut narrow_buf = Buffer::empty(narrow);
    let _ = render(
        narrow,
        &mut narrow_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let narrow_bottom: String = (narrow_input.x..narrow_input.right())
        .map(|x| narrow_buf[(x, narrow_input.bottom() - 1)].symbol())
        .collect();
    assert!(
        narrow_bottom.contains("Shell mode") && !narrow_bottom.contains("queued"),
        "窄宽下优先保留 Shell mode 指示: {narrow_bottom:?}"
    );
}

#[test]
fn input_draw_rejects_degenerate_rects_without_panicking_or_overflowing() {
    let lx = Lx::new();
    for rect in [
        Rect::new(0, 0, 0, 0),
        Rect::new(0, 0, 1, 1),
        Rect::new(2, 2, 8, 2),
        Rect::new(2, 2, 1, 3),
    ] {
        let grid_area = Rect::new(0, 0, 20, 10);
        let mut grid = Grid::new(grid_area);
        let cursor = draw(&mut grid, rect, &lx, true, 0, 5);
        assert!(cursor.is_none(), "退化矩形 {rect:?} 不得返回光标");
        if rect.height < 3 || rect.width == 0 {
            for y in grid_area.y..grid_area.bottom() {
                for x in grid_area.x..grid_area.right() {
                    assert_eq!(
                        grid.cell(x, y).ch,
                        ' ',
                        "height < 3 或 width == 0 不得写入网格 at ({x},{y}) for {rect:?}"
                    );
                }
            }
        } else {
            // width == 1, height == 3：不越过 rect.right() 写入外边距列。
            assert_eq!(grid.cell(rect.right(), rect.y + 1).ch, ' ');
        }
    }

    // visible 超过 rect.height - 2 时必须钳制，绝不覆盖底分割线或下沿外侧行。
    let mut multi = Lx::new();
    multi.resize(20, 10);
    multi.insert_str("line1\nline2\nline3\nline4");
    let mut grid = Grid::new(Rect::new(0, 0, 30, 8));
    let box_rect = Rect::new(2, 1, 20, 4);
    let _ = draw(&mut grid, box_rect, &multi, true, 0, 10);
    assert_eq!(grid.cell(box_rect.x + 2, box_rect.bottom() - 1).ch, '─');
    assert_eq!(grid.cell(box_rect.x + 2, box_rect.bottom()).ch, ' ');
}

#[test]
fn permission_label_shows_auto_approve_suffix_and_degrades_when_narrow() {
    let mut lx = Lx::new();
    lx.sandbox_allow_all = true;

    // 宽屏：显示 `─Workspace Write · Auto-approve─`（最右保留 1 格 `─`）。
    let wide = Rect::new(0, 0, 60, 14);
    let input = layout(wide, &lx).input.expect("input rect");
    let mut buf = Buffer::empty(wide);
    let _ = render(wide, &mut buf, &lx, true, None, &mut PaneCache::default());
    let top_row: String = (input.x..input.right())
        .map(|x| buf[(x, input.y)].symbol())
        .collect();
    assert!(
        top_row.ends_with("─build · Workspace Write · Auto-approve─"),
        "wide top rule must show Auto-approve suffix: {top_row}"
    );

    // 窄宽（28 列，放不下完整后缀但放得下 `build · Workspace Write`）：降级隐藏后缀保留模式与权限名。
    let narrow = Rect::new(0, 0, 28, 14);
    let narrow_input = layout(narrow, &lx).input.expect("narrow input rect");
    let mut narrow_buf = Buffer::empty(narrow);
    let _ = render(
        narrow,
        &mut narrow_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let narrow_top: String = (narrow_input.x..narrow_input.right())
        .map(|x| narrow_buf[(x, narrow_input.y)].symbol())
        .collect();
    assert!(
        narrow_top.ends_with("─build · Workspace Write─"),
        "narrow top rule should fall back to mode + sandbox label: {narrow_top}"
    );
    assert!(
        !narrow_top.contains("Auto-approve"),
        "narrow top rule must drop Auto-approve suffix: {narrow_top}"
    );

    // 复位后恢复纯模式标签。
    lx.sandbox_allow_all = false;
    let mut reset_buf = Buffer::empty(wide);
    let _ = render(
        wide,
        &mut reset_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let reset_top: String = (input.x..input.right())
        .map(|x| reset_buf[(x, input.y)].symbol())
        .collect();
    assert!(!reset_top.contains("Auto-approve"), "{reset_top}");
}

#[test]
fn input_draw_renders_list_hanging_indent_and_hang_cursor() {
    use crate::ui::main_content::lx::grid::Grid;

    let mut lx = Lx::new();
    lx.resize(12, 10);
    lx.insert_str("- hello world!\n- next");
    lx.cursor = 11; // "wor" into continuation row "world!" (hang = 2)

    let box_rect = Rect::new(0, 0, 15, 7); // content_x = 2, content_w = 12
    let mut grid = Grid::new(box_rect);
    let cursor = draw(&mut grid, box_rect, &lx, true, 0, 5);
    let content_x = box_rect.x + INPUT_PREFIX;

    // Row 1 (y = 2) is continuation row with hang = 2: first 2 cols blank, then "world!".
    assert_eq!(grid.cell(content_x, 2).ch, ' ');
    assert_eq!(grid.cell(content_x + 1, 2).ch, ' ');
    let cont_text: String = (0..6)
        .map(|dx| grid.cell(content_x + 2 + dx, 2).ch)
        .collect();
    assert_eq!(cont_text, "world!");

    // Row 2 (y = 3) renders next list item "- next" directly without a virtual blank row.
    let next_text: String = (0..6).map(|dx| grid.cell(content_x + dx, 3).ch).collect();
    assert_eq!(next_text, "- next");

    // Cursor x includes hang (2) + "wor" (3) = content_x + 5.
    assert_eq!(cursor, Some((2, content_x + 5)));
}

#[test]
fn lx_input_renders_template_command_and_field_without_bg() {
    let area = Rect::new(0, 0, 32, 20);
    let mut lx = Lx::new();
    let probe = layout(area, &lx).input.expect("input rect");
    let content_w = probe.width - INPUT_PREFIX - INPUT_SCROLLBAR;
    lx.resize(content_w, 12);
    lx.insert_str(
        "&&& addTemplate --start\n- Requirements: alpha beta gamma\n&&& addTemplate --end\n+++ supplement --start\n+++ supplement --end",
    );

    let input = layout(area, &lx).input.expect("input rect");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());

    let content_x = input.x + INPUT_PREFIX;
    let start_y = input.y + 1;
    let field_y = input.y + 2;
    let wrap_y = input.y + 3;
    let end_y = input.y + 4;
    let supple_start_y = input.y + 5;
    let supple_end_y = input.y + 6;

    // 起始行与结束行：`addTemplate` 保留暗绿前景并加粗，整行透明不铺底色。
    let cmd_x = content_x + 4;
    let cmd_len = "addTemplate".len() as u16;
    for y in [start_y, end_y] {
        for x in cmd_x..cmd_x + cmd_len {
            let cell = &buf[(x, y)];
            assert_eq!(cell.fg, Color::Indexed(71), "命令前景 ({x},{y})");
            assert_eq!(cell.bg, Color::Reset, "命令不铺背景 ({x},{y})");
            assert!(cell.modifier.contains(Modifier::BOLD), "命令加粗 ({x},{y})");
        }
        for x in input.x..input.right() {
            assert_eq!(buf[(x, y)].bg, Color::Reset, "整行 ({x},{y}) 不得铺底色");
        }
    }

    // 补充块起止行：`supplement` 保留柔品红前景并加粗，整行透明不铺底色。
    let supple_len = "supplement".len() as u16;
    for y in [supple_start_y, supple_end_y] {
        for x in cmd_x..cmd_x + supple_len {
            let cell = &buf[(x, y)];
            assert_eq!(cell.fg, Color::Indexed(219), "补充命令前景 ({x},{y})");
            assert_eq!(cell.bg, Color::Reset, "补充命令不铺背景 ({x},{y})");
            assert!(
                cell.modifier.contains(Modifier::BOLD),
                "补充命令加粗 ({x},{y})"
            );
        }
        for x in input.x..input.right() {
            assert_eq!(
                buf[(x, y)].bg,
                Color::Reset,
                "补充块整行 ({x},{y}) 不得铺底色"
            );
        }
    }

    // 字段行：`- Requirements:` 全段保留预设前景色（不加粗），整行保持透明底。
    assert_eq!(buf[(content_x, field_y)].symbol(), "-");
    assert_eq!(buf[(content_x, field_y)].fg, Color::Indexed(114));
    assert_eq!(buf[(content_x, field_y)].bg, Color::Reset);
    assert_eq!(buf[(content_x + 1, field_y)].fg, Color::Indexed(114));
    assert_eq!(buf[(content_x + 1, field_y)].bg, Color::Reset);

    let name_x = content_x + 2;
    let name_len = "Requirements".len() as u16;
    for x in name_x..name_x + name_len {
        let cell = &buf[(x, field_y)];
        assert_eq!(cell.fg, Color::Indexed(114), "字段名前景 ({x},{field_y})");
        assert_eq!(cell.bg, Color::Reset, "字段名不铺背景 ({x},{field_y})");
        assert!(!cell.modifier.contains(Modifier::BOLD), "字段名不加粗");
    }
    let colon_x = name_x + name_len;
    assert_eq!(buf[(colon_x, field_y)].symbol(), ":");
    assert_eq!(buf[(colon_x, field_y)].fg, Color::Indexed(114));
    assert_eq!(buf[(colon_x, field_y)].bg, Color::Reset);
    for x in (colon_x + 1)..input.right() {
        assert_eq!(
            buf[(x, field_y)].bg,
            Color::Reset,
            "冒号后正文 ({x},{field_y}) 透明"
        );
    }

    // 软换行续行（hang = 2）：前导缩进空白与正文及行尾全透明。
    assert_eq!(buf[(content_x, wrap_y)].symbol(), " ");
    assert_eq!(buf[(content_x + 1, wrap_y)].symbol(), " ");
    for x in input.x..input.right() {
        assert_eq!(
            buf[(x, wrap_y)].bg,
            Color::Reset,
            "续行 ({x},{wrap_y}) 不得泄漏底色"
        );
    }
}

#[test]
fn top_rule_renders_abbreviated_cwd_in_muted_or_accent_on_welcome_and_chat() {
    use crate::app::state::{AssistantStepView, ChatMessageView, ChatPartView};

    let Some(home) = crate::platform::home_dir() else {
        return;
    };
    let startup = home.join("projects/alpha");
    let switched = home.join("projects/beta");

    let area = Rect::new(0, 0, 80, 16);
    let mut lx = Lx::new();
    lx.set_mention_root(Some(startup));

    // 1. 启动工作区未切换：左侧 `~` 缩写路径用 `muted`（DIM + 默认前景）。
    let input = layout(area, &lx).input.expect("input rect");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let top_row: String = (input.x..input.right())
        .map(|x| buf[(x, input.y)].symbol())
        .collect();
    assert!(
        top_row.starts_with("─~/projects/alpha──"),
        "未切换时左侧应绘制 ~ 缩写路径并保留前导 ─: {top_row:?}"
    );
    assert!(
        top_row.ends_with("─build · Workspace Write─"),
        "{top_row:?}"
    );
    let label_start = input.x + 1;
    let label_w = display_width("~/projects/alpha") as u16;
    for x in label_start..label_start + label_w {
        let cell = &buf[(x, input.y)];
        assert_eq!(cell.fg, Color::Reset, "未切换 cwd 使用默认前景 at col {x}");
        assert_eq!(cell.bg, Color::Reset);
        assert!(cell.modifier.contains(Modifier::DIM));
        assert!(!cell.modifier.contains(Modifier::BOLD));
    }

    // 2. 已切换工作目录（且在聊天历史态 `build_chat` 下）：使用 `lx_cwd_switched`（accent）。
    lx.cwd_switch.active_cwd = Some(switched);
    lx.chat.messages.push(ChatMessageView {
        sequence: 0,
        id: "u0".into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index: 0,
        kind: "chat".into(),
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: crate::chat::events::PartKind::Text,
                content: "hello".into(),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            },
        }],
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    });
    let chat_input = layout(area, &lx).input.expect("chat input rect");
    let mut chat_buf = Buffer::empty(area);
    let _ = render(
        area,
        &mut chat_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let chat_top: String = (chat_input.x..chat_input.right())
        .map(|x| chat_buf[(x, chat_input.y)].symbol())
        .collect();
    assert!(
        chat_top.starts_with("─~/projects/beta──"),
        "切换后聊天态左侧应绘制新 cwd: {chat_top:?}"
    );
    let switched_w = display_width("~/projects/beta") as u16;
    let expected_style = crate::ui::style::lx_cwd_switched();
    for x in (chat_input.x + 1)..(chat_input.x + 1 + switched_w) {
        let cell = &chat_buf[(x, chat_input.y)];
        assert_eq!(cell.fg, expected_style.fg.unwrap_or(Color::Reset));
        assert!(cell.modifier.contains(Modifier::BOLD));
        assert!(!cell.modifier.contains(Modifier::DIM));
    }
}

#[test]
fn top_rule_middle_truncates_and_hides_cwd_on_narrow_widths() {
    use std::path::PathBuf;

    let mut lx = Lx::new();
    lx.cwd_switch.active_cwd = Some(PathBuf::from(
        "/var/tmp/very-long-workspace-directory-name/subproject",
    ));

    // 1. 较窄宽度（总宽 40 → input 宽 36）：中间截断 cwd 且右侧模式+权限标签前至少留 2 个 `─`。
    let narrow = Rect::new(0, 0, 40, 14);
    let narrow_input = layout(narrow, &lx).input.expect("narrow input rect");
    let mut narrow_buf = Buffer::empty(narrow);
    let _ = render(
        narrow,
        &mut narrow_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let narrow_top: String = (narrow_input.x..narrow_input.right())
        .map(|x| narrow_buf[(x, narrow_input.y)].symbol())
        .collect();
    assert!(narrow_top.starts_with('─'), "{narrow_top:?}");
    assert!(
        narrow_top.ends_with("──build · Workspace Write─"),
        "cwd 与 build · Workspace Write 之间必须保留至少 2 个 ─: {narrow_top:?}"
    );
    let cwd_part = narrow_top
        .strip_prefix('─')
        .and_then(|s| s.strip_suffix("──build · Workspace Write─"))
        .expect("cwd segment");
    assert!(
        cwd_part.contains('…'),
        "超宽 cwd 必须中间省略: {cwd_part:?}"
    );

    // 2. 极窄宽度（总宽 28）：隐藏 cwd，保留 `build · Workspace Write`。
    let ultra_narrow = Rect::new(0, 0, 28, 14);
    let ultra_input = layout(ultra_narrow, &lx).input.expect("ultra input rect");
    let mut ultra_buf = Buffer::empty(ultra_narrow);
    let _ = render(
        ultra_narrow,
        &mut ultra_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let ultra_top: String = (ultra_input.x..ultra_input.right())
        .map(|x| ultra_buf[(x, ultra_input.y)].symbol())
        .collect();
    assert!(
        ultra_top.ends_with("─build · Workspace Write─") && !ultra_top.contains("projects"),
        "可用宽度不足时必须隐藏 cwd 而保留完整工作模式与权限标签: {ultra_top:?}"
    );

    // 3. Plan 模式与更窄宽度降级：先保留完整 `plan · Workspace Write`，极窄只保留完整 `plan`，再窄不画残词。
    lx.work_mode = crate::chat::work_mode::WorkMode::Plan;
    let plan_wide = Rect::new(0, 0, 60, 14);
    let plan_input = layout(plan_wide, &lx).input.expect("plan input");
    let mut plan_buf = Buffer::empty(plan_wide);
    let _ = render(
        plan_wide,
        &mut plan_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let plan_top: String = (plan_input.x..plan_input.right())
        .map(|x| plan_buf[(x, plan_input.y)].symbol())
        .collect();
    assert!(
        plan_top.ends_with("─plan · Workspace Write─"),
        "{plan_top:?}"
    );

    let mode_only = Rect::new(0, 0, 14, 14);
    let mode_input = layout(mode_only, &lx).input.expect("mode input");
    let mut mode_buf = Buffer::empty(mode_only);
    let _ = render(
        mode_only,
        &mut mode_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let mode_top: String = (mode_input.x..mode_input.right())
        .map(|x| mode_buf[(x, mode_input.y)].symbol())
        .collect();
    assert!(
        mode_top.ends_with("─plan─") && !mode_top.contains("Workspace"),
        "极窄宽应降级保留完整 plan 模式标签: {mode_top:?}"
    );
}

#[test]
fn cd_commands_render_muted_path_argument_hint_until_argument_typed() {
    let area = Rect::new(0, 0, 80, 16);
    for prefix in ["/cd ", "/dir ", "/cwd "] {
        let mut lx = Lx::new();
        lx.insert_str(prefix);

        let input = layout(area, &lx).input.expect("input rect");
        let mut buf = Buffer::empty(area);
        let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());

        let text_y = input.y + 1;
        let row: String = (input.x..input.right())
            .map(|x| buf[(x, text_y)].symbol())
            .collect();
        let trimmed_cmd = prefix.trim();
        assert!(
            row.contains(&format!("{trimmed_cmd}  [path]")),
            "{prefix:?} 后应渲染 `[path]` 参数提示: {row:?}"
        );
        let bracket_x = (input.x..input.right())
            .find(|&x| buf[(x, text_y)].symbol() == "[")
            .expect("`[path]` start");
        assert!(
            buf[(bracket_x, text_y)].modifier.contains(Modifier::DIM),
            "`[path]` 必须为 muted 样式"
        );
    }

    // 输入路径参数后，`[path]` 提示立即消失。
    let mut typed = Lx::new();
    typed.insert_str("/cd ../other");
    let input = layout(area, &typed).input.expect("input rect");
    let mut buf = Buffer::empty(area);
    let _ = render(
        area,
        &mut buf,
        &typed,
        true,
        None,
        &mut PaneCache::default(),
    );
    let row: String = (input.x..input.right())
        .map(|x| buf[(x, input.y + 1)].symbol())
        .collect();
    assert!(
        !row.contains("[path]"),
        "输入路径参数后不应再显示 `[path]`: {row:?}"
    );

    // 兼容辅助 `draw_permission_label` 仅绘制右侧权限标签、不写左侧 cwd。
    let rect = Rect::new(0, 0, 40, 3);
    let mut grid = Grid::new(rect);
    for x in rect.x..rect.right() {
        grid.set(x, rect.y, RULE, crate::ui::style::lx_input_rule());
    }
    draw_permission_label(
        &mut grid,
        rect,
        crate::config::sandbox::SandboxMode::ReadOnly,
        false,
    );
    let top: String = (rect.x..rect.right())
        .map(|x| grid.cell(x, rect.y).ch)
        .collect();
    assert!(top.ends_with("─Read Only─"), "{top:?}");
    assert!(top.starts_with("──"), "{top:?}");
}

#[test]
fn ai_web_prompt_border_badge_renders_three_states_and_downgrades_on_narrow_width() {
    use crate::app::state::AiWebPromptIndicator;

    let mut grid = Grid::new(Rect::new(0, 0, 40, 3));
    let rect = Rect::new(0, 0, 40, 3);
    let reset = |grid: &mut Grid, r: Rect| {
        for x in r.x..r.right() {
            grid.set(x, r.y, RULE, crate::ui::style::lx_input_rule());
        }
    };

    reset(&mut grid, rect);
    draw_ai_web_prompt_label(&mut grid, rect, AiWebPromptIndicator::Active);
    let active_top: String = (rect.x..rect.right()).map(|x| grid.cell(x, 0).ch).collect();
    assert!(active_top.ends_with("─Prompt: On─"), "{active_top:?}");
    let green_x = rect.right() - 1 - display_width("Prompt: On") as u16;
    assert_eq!(grid.cell(green_x, 0).style.fg, Some(Color::Green));
    assert!(
        !grid
            .cell(green_x, 0)
            .style
            .add_modifier
            .contains(Modifier::DIM)
    );

    reset(&mut grid, rect);
    draw_ai_web_prompt_label(&mut grid, rect, AiWebPromptIndicator::Off);
    let off_top: String = (rect.x..rect.right()).map(|x| grid.cell(x, 0).ch).collect();
    assert!(off_top.ends_with("─Prompt: Off─"), "{off_top:?}");

    reset(&mut grid, rect);
    draw_ai_web_prompt_label(&mut grid, rect, AiWebPromptIndicator::Unconfigured);
    let none_top: String = (rect.x..rect.right()).map(|x| grid.cell(x, 0).ch).collect();
    assert!(none_top.ends_with("─Prompt: None─"), "{none_top:?}");

    // 窄宽 10 列：Active 降级为 `Prompt`、Off 降级为 `Off`、Unconfigured 降级为 `None`；极窄 7 列：隐藏保留完整横线
    let narrow = Rect::new(0, 0, 10, 3);
    let mut narrow_grid = Grid::new(narrow);
    reset(&mut narrow_grid, narrow);
    draw_ai_web_prompt_label(&mut narrow_grid, narrow, AiWebPromptIndicator::Active);
    let narrow_top: String = (0..10).map(|x| narrow_grid.cell(x, 0).ch).collect();
    assert_eq!(narrow_top, "───Prompt─", "{narrow_top:?}");

    reset(&mut narrow_grid, narrow);
    draw_ai_web_prompt_label(&mut narrow_grid, narrow, AiWebPromptIndicator::Off);
    let narrow_off_top: String = (0..10).map(|x| narrow_grid.cell(x, 0).ch).collect();
    assert_eq!(narrow_off_top, "──────Off─", "{narrow_off_top:?}");

    reset(&mut narrow_grid, narrow);
    draw_ai_web_prompt_label(&mut narrow_grid, narrow, AiWebPromptIndicator::Unconfigured);
    let narrow_none_top: String = (0..10).map(|x| narrow_grid.cell(x, 0).ch).collect();
    assert_eq!(narrow_none_top, "─────None─", "{narrow_none_top:?}");

    let tiny = Rect::new(0, 0, 7, 3);
    let mut tiny_grid = Grid::new(tiny);
    reset(&mut tiny_grid, tiny);
    draw_ai_web_prompt_label(&mut tiny_grid, tiny, AiWebPromptIndicator::Active);
    let tiny_top: String = (0..7).map(|x| tiny_grid.cell(x, 0).ch).collect();
    assert_eq!(tiny_top, "───────", "{tiny_top:?}");
}

#[test]
fn lx_input_does_not_italicize_underscores() {
    let area = Rect::new(0, 0, 50, 10);
    let mut lx = Lx::new();
    let sample = "file_version in read_versions";
    lx.insert_str(sample);

    let input = layout(area, &lx).input.expect("input rect");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let text_y = input.y + 1;
    let content_x = input.x + INPUT_PREFIX;
    for (offset, ch) in sample.chars().enumerate() {
        let cell = &buf[(content_x + offset as u16, text_y)];
        assert_eq!(cell.symbol(), ch.to_string());
        assert!(
            !cell.modifier.contains(Modifier::ITALIC),
            "underscore identifier char `{ch}` at offset {offset} must not be italic"
        );
    }
}
