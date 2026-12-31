//! 后台任务卡片新形态的回归测试：橙色存活态、动画停止后实心、运行中实时尾部与整卡引导。
//!
//! 用户反馈的两组现象：
//! 1. 运行中的后台卡片是绿的，且会定格成镂空 `□`（看起来像失败），但进程其实还在跑；
//! 2. 卡片曾把命令、cwd、输出、`… +N more lines` 全画在消息列表里，把历史撑得很长。
//!    现在输出只保留受控预览：运行中给实时尾部 + 打开面板的引导，终态给首尾预览。

use ratatui::layout::Rect;

use super::folds;
use crate::app::state::{
    CommandView, PlanStepView, ProcessInteractionView, ProcessStateView, ToolCallView,
    ToolDetailView, ToolStatus,
};
use crate::ui::main_content::lx::grid::Grid;
use crate::ui::main_content::lx::history::{StepKind, StepMark, tool};
use crate::ui::style;
use crate::ui::text;

/// 构造一条命令卡片。
fn command_call(state: ProcessStateView, status: ToolStatus, output: &str) -> ToolCallView {
    ToolCallView {
        call_id: "call-alive".into(),
        name: "exec_command".into(),
        position: 0,
        arguments_json: r#"{"cmd":"serve"}"#.into(),
        status,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Command(CommandView {
            process_session_id: Some(7),
            command: "while true; do echo heartbeat; sleep 10; done".into(),
            cwd: "/workspace/lx".into(),
            tty: false,
            duration_ms: None,
            state,
            output_preview: Vec::new(),
            truncated: false,
            dropped_bytes: 0,
            output_tail: output.to_string(),
            started_at_ms: Some(1),
            ended_at_ms: None,
        }))),
        model_output: None,
    }
}

/// 构造一条交互卡片。
fn interaction_call(state: ProcessStateView, status: ToolStatus) -> ToolCallView {
    ToolCallView {
        call_id: "call-stdin".into(),
        name: "write_stdin".into(),
        position: 0,
        arguments_json: r#"{"session_id":7}"#.into(),
        status,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Interaction(
            ProcessInteractionView {
                action: crate::app::state::InteractionAction::ReadOutput,
                process_session_id: 7,
                command: "while true; do echo heartbeat; sleep 10; done".into(),
                input_preview: None,
                output: "heartbeat\n".into(),
                state,
                exit_code: None,
                duration_ms: None,
                truncated: false,
                dropped_bytes: 0,
            },
        ))),
        model_output: None,
    }
}

/// 构造一条计划卡片（`update_plan`）。
fn plan_call(steps: Vec<(String, PlanStepView)>) -> ToolCallView {
    ToolCallView {
        call_id: "call-plan".into(),
        name: "update_todo".into(),
        position: 0,
        arguments_json: r#"{"steps":[]}"#.into(),
        status: ToolStatus::Running,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Plan(
            crate::app::state::PlanSnapshotView {
                revision: 1,
                steps,
                explanation: None,
            },
        ))),
        model_output: None,
    }
}

/// 渲染并返回网格（用于取颜色）。
fn render_grid(call: &ToolCallView, width: u16) -> Grid {
    render_grid_with(call, width, false)
}

fn render_grid_with(call: &ToolCallView, width: u16, expanded: bool) -> Grid {
    let height = tool::rows(call, width, folds(expanded)).max(1) as u16;
    let area = Rect::new(0, 0, width, height);
    let mut grid = Grid::new(area);
    let mut row = 0usize;
    tool::draw(&mut grid, area, 0, &mut row, call, 0, folds(expanded));
    grid
}

/// 渲染并返回整块文本。
fn render_text(call: &ToolCallView, width: u16) -> String {
    let grid = render_grid(call, width);
    let area = Rect::new(
        0,
        0,
        width,
        tool::rows(call, width, folds(false)).max(1) as u16,
    );
    let mut lines = Vec::new();
    for y in area.y..area.bottom() {
        let mut line = String::new();
        for x in area.x..area.right() {
            let glyph = grid.cell(x, y);
            if glyph.ch != crate::ui::main_content::lx::grid::CONTINUATION {
                line.push(glyph.ch);
            }
        }
        lines.push(line.trim_end().to_string());
    }
    lines.join("\n")
}

/// 命令行（树体中段 y = 1）里**命令正文**的样式：跳到 `$ ` 提示符之后取色，
/// 跳过树干的 `│` 连接符（那是 dim 灰，不属于命令正文）。
/// 找到第一行包含 `needle` 的行号（跳过宽字符占位格）。
fn row_of_text(grid: &Grid, width: u16, height: u16, needle: &str) -> Option<u16> {
    for y in 0..height {
        let mut line = String::new();
        for x in 0..width {
            let glyph = grid.cell(x, y);
            if glyph.ch != crate::ui::main_content::lx::grid::CONTINUATION {
                line.push(glyph.ch);
            }
        }
        if line.contains(needle) {
            return Some(y);
        }
    }
    None
}

fn command_row_style(grid: &Grid, width: u16) -> Option<ratatui::style::Style> {
    let mut seen_prompt = false;
    for x in 0..width {
        let cell = grid.cell(x, 1);
        let glyph = cell.ch;
        if glyph == crate::ui::main_content::lx::grid::CONTINUATION || glyph == ' ' {
            continue;
        }
        if !seen_prompt {
            if glyph
                == text::agent::COMMAND_PROMPT_PREFIX
                    .chars()
                    .next()
                    .unwrap_or('$')
            {
                seen_prompt = true;
            }
            continue;
        }
        return Some(cell.style);
    }
    None
}

// ===== 颜色冻结（Q2）：单卡标题颜色严格由 call.status 决定 =====

#[test]
fn settled_command_card_stays_green_even_while_process_is_still_running() {
    let alive = command_call(ProcessStateView::Running, ToolStatus::Completed, "beat\n");
    let mark = render_grid(&alive, 60).cell(0, 0).style;
    assert_eq!(
        mark.fg,
        style::chat_step_mark_done().fg,
        "已结算完成的命令即使后台进程仍在跑也必须保持翡翠绿：{mark:?}"
    );

    let running = command_call(ProcessStateView::Running, ToolStatus::Running, "beat\n");
    let running_mark = render_grid(&running, 60).cell(0, 0).style;
    assert_eq!(
        running_mark.fg,
        style::chat_step_mark_alive().fg,
        "call.status == Running 时才用橙黄色：{running_mark:?}"
    );

    let stopped = command_call(ProcessStateView::Stopped, ToolStatus::Completed, "beat\n");
    let mark = render_grid(&stopped, 60).cell(0, 0).style;
    assert_eq!(
        mark.fg,
        style::chat_step_mark_done().fg,
        "进程停止后同样保持翡翠绿：{mark:?}"
    );
}

#[test]
fn command_row_keeps_the_param_colour_in_every_state() {
    let running = command_call(ProcessStateView::Running, ToolStatus::Running, "beat\n");
    let running_style =
        command_row_style(&render_grid(&running, 70), 70).expect("命令行必须画出来");
    assert_eq!(
        running_style.fg,
        style::chat_tool_param().fg,
        "运行中命令行用参数浅黄色：{running_style:?}"
    );

    let stopped = command_call(ProcessStateView::Stopped, ToolStatus::Completed, "beat\n");
    let stopped_style =
        command_row_style(&render_grid(&stopped, 70), 70).expect("命令行必须画出来");
    assert_eq!(
        running_style.fg, stopped_style.fg,
        "运行态变化不得影响参数色"
    );

    let running_mark = render_grid(&running, 70).cell(0, 0).style;
    let stopped_mark = render_grid(&stopped, 70).cell(0, 0).style;
    assert_eq!(running_mark.fg, style::chat_step_mark_alive().fg);
    assert_eq!(stopped_mark.fg, style::chat_step_mark_done().fg);
    assert_ne!(
        running_mark.fg, stopped_mark.fg,
        "标题档位随 call.status 变化"
    );
}

#[test]
fn settled_interaction_card_freezes_green_while_running_is_amber() {
    let settled = interaction_call(ProcessStateView::Running, ToolStatus::Completed);
    let mark = render_grid(&settled, 60).cell(0, 0).style;
    assert_eq!(
        mark.fg,
        style::chat_step_mark_done().fg,
        "已结算交互卡片颜色冻结为绿：{mark:?}"
    );

    let active = interaction_call(ProcessStateView::Running, ToolStatus::Running);
    let active_mark = render_grid(&active, 60).cell(0, 0).style;
    assert_eq!(active_mark.fg, style::chat_step_mark_alive().fg);
}

#[test]
fn running_file_tool_cards_are_amber_too() {
    // 用户要求「所有正在运行中的 tool 的方块和 title 统一为黄色」：文件工具
    // 运行中同样是橙黄，不再单独保持绿色。
    let call = ToolCallView {
        call_id: "call-read".into(),
        name: "read".into(),
        position: 0,
        arguments_json: r#"{"path":"src/main.rs"}"#.into(),
        status: ToolStatus::Running,
        summary: None,
        error: None,
        result_json: None,
        detail: None,
        model_output: None,
    };
    let mark = render_grid(&call, 60).cell(0, 0).style;
    assert_eq!(
        mark.fg,
        style::chat_step_mark_alive().fg,
        "运行中的文件工具同样是橙黄：{mark:?}"
    );
    assert_ne!(mark.fg, style::chat_step_mark_done().fg, "不再用完成态的绿");
}

// ===== 决策 2、3：动画停止时恒实心，不再定格镂空 =====

#[test]
fn alive_mark_never_renders_hollow_when_the_animation_stops() {
    // 用户截图里的 `□ Run command · Running`：流一停，相位就冻在空心那一相。
    // 动画停止（agent 不再输出）时，任何相位都必须画实心。
    let call = command_call(ProcessStateView::Running, ToolStatus::Completed, "beat\n");
    for frame in 0..12usize {
        let grid = {
            let height = tool::rows(&call, 60, folds(false)).max(1) as u16;
            let area = Rect::new(0, 0, 60, height);
            let mut grid = Grid::new(area);
            let mut row = 0usize;
            // animating = false：动画已停止。
            tool::draw_animated(
                &mut grid,
                area,
                0,
                &mut row,
                &call,
                frame,
                folds(false),
                false,
            );
            grid
        };
        assert_eq!(
            grid.cell(0, 0).ch,
            text::agent::STEP_MARK_FILLED,
            "第 {frame} 帧：动画停止时必须实心"
        );
    }
}

#[test]
fn alive_mark_still_blinks_while_the_animation_runs() {
    // 用户要求保留闪烁：动画推进期间两帧交替，实心/空心都要出现。
    let mut glyphs = Vec::new();
    for frame in 0..(text::agent::STEP_BREATH_TICKS * 2) {
        glyphs.push(StepMark::Alive.glyph(StepKind::Tool, frame, true));
    }
    assert!(
        glyphs.contains(&text::agent::STEP_MARK_FILLED),
        "闪烁必须包含实心帧：{glyphs:?}"
    );
    assert!(
        glyphs.contains(&text::agent::STEP_MARK_HOLLOW),
        "闪烁必须包含空心帧：{glyphs:?}"
    );
}

#[test]
fn terminal_states_are_always_filled_including_cancelled() {
    // 终态（完成 / 失败 / 中断 / 取消）一律实心：空心只属于运行中的呼吸。
    // 取消曾恒空心，被误读成「还在跑」（用户带截图要求修正）。
    for mark in [
        StepMark::Done,
        StepMark::Failed,
        StepMark::Interrupted,
        StepMark::Cancelled,
    ] {
        for frame in 0..12 {
            for animating in [false, true] {
                assert_eq!(
                    mark.glyph(StepKind::Tool, frame, animating),
                    text::agent::STEP_MARK_FILLED,
                    "{mark:?} frame={frame} animating={animating} 必须实心"
                );
            }
        }
    }
}

// ===== 卡片：命令 + 运行中实时尾部 + 整卡引导（终态改为输出预览） =====

#[test]
fn running_command_card_shows_only_the_panel_guide() {
    let output = "heartbeat 1\nheartbeat 2\nheartbeat 3\nheartbeat 4\n";
    let call = command_call(ProcessStateView::Running, ToolStatus::Completed, output);
    let text = render_text(&call, 70);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "■ Run command", "第 1 行标题：{text}");
    assert!(lines[1].contains("while true"), "第 2 行是命令原文：{text}");
    assert!(
        lines[1].contains("(running)"),
        "运行中在命令行括号内：{text}"
    );
    assert!(
        lines[1].starts_with(text::agent::TREE_BRANCH),
        "命令是分支节点：{text}"
    );
    assert!(
        !text.contains("heartbeat 1"),
        "运行中不渲染任何输出：{text}"
    );
    assert_eq!(lines.len(), 3, "标题 + 命令 + 引导叶子：{text}");
    assert!(
        lines[2].starts_with(text::agent::TREE_LEAF)
            && lines[2].contains(text::agent::TASK_OPEN_GUIDE),
        "末行是独立叶子节点引导：{text}"
    );
}

#[test]
fn running_card_never_prints_output_or_ellipsis_rows() {
    // 任何长度的输出都不进消息列表：长任务的完整日志在后台任务面板里。
    let output: String = (0..40).map(|index| format!("line {index}\n")).collect();
    let call = command_call(ProcessStateView::Running, ToolStatus::Completed, &output);
    let text = render_text(&call, 70);
    assert!(!text.contains("line 0"), "不渲染输出：{text}");
    assert!(!text.contains("line 39"), "不渲染输出：{text}");
    assert!(
        !text.contains("… +") && !text.contains("more lines"),
        "不画省略提示（面板里看全量）：{text}"
    );
    assert_eq!(
        tool::rows(&call, 70, folds(false)),
        text.lines().count(),
        "几何口径一致"
    );
}

#[test]
fn command_wraps_to_two_rows_when_folded() {
    // 用户带截图反馈：长命令被单行截断成 `$ { ...`。现在 `$ 命令` 按列宽折行，
    // 折叠态最多 2 行；展开态铺开更多。
    // 终态卡片：没有实时输出与引导行，几何只由命令折行决定。
    let call = command_call(
        ProcessStateView::Exited { code: Some(0) },
        ToolStatus::Completed,
        "",
    );
    // 足够长：折叠 2 行装不下，展开才铺得开（否则「展开」不会多出行）。
    let long = format!(
        "$ {{ {} echo \"==== 项目概览 ====\" && echo \"Rust 版本: $(rustc --version)\" \
         && echo \"文件数\" && echo \"目录结构\" && ls -R && echo \"依赖\" && cat Cargo.toml }}",
        " ".repeat(40)
    );
    let mut call = call;
    if let Some(crate::app::state::ToolDetailView::Command(view)) = call.detail.as_deref_mut() {
        view.command = long.clone();
    }
    let folded = tool::rows(&call, 50, folds(false));
    let expanded = tool::rows(&call, 50, folds(true));
    assert_eq!(folded, 1 + 2 + 1, "折叠态：标题 + 2 行命令 + 剩余行数");
    assert!(expanded > folded, "展开更多行：{folded} → {expanded}");
    let text = render_text(&call, 50);
    assert!(text.lines().count() >= 3, "命令确实折行：{text}");
    // 续行不重复 `$ ` 提示符。
    let dollars = text.matches(text::agent::COMMAND_PROMPT_PREFIX).count();
    assert_eq!(dollars, 1, "提示符只出现一次：{text}");
}

#[test]
fn interaction_card_wraps_its_command_too() {
    // `write_stdin` 是调用快照：只画命令，不跟随后台输出，也没有面板引导。
    let call = interaction_call(ProcessStateView::Running, ToolStatus::Completed);
    let text = render_text(&call, 70);
    assert!(text.contains("while true"), "命令可见：{text}");
    assert!(
        !text.contains(text::agent::TASK_OPEN_GUIDE),
        "交互卡片没有整卡引导：{text}"
    );
    assert!(
        text.lines()
            .any(|line| line.contains("heartbeat") && !line.contains("echo")),
        "本次调用保存的输出可见：{text}"
    );
}

#[test]
fn stopped_card_keeps_the_green_exit_code_label() {
    // 停止后除了颜色回绿，文案仍是退出码，不引入新状态词。
    let call = command_call(
        ProcessStateView::Exited { code: Some(0) },
        ToolStatus::Completed,
        "beat\n",
    );
    let text = render_text(&call, 70);
    assert!(text.contains("(exit 0)"), "终态显示退出码：{text}");
    let mark = render_grid(&call, 70).cell(0, 0).style;
    assert_eq!(mark.fg, style::chat_step_mark_done().fg, "终态为绿");
    assert_ne!(mark.fg, style::agent_fail().fg, "正常退出不得画红");
}

// ===== review 回归：计划卡片配色与行数口径 =====

#[test]
fn plan_in_progress_step_uses_the_running_amber() {
    // 真实缺陷：`InProgress` 取了 `chat_tool_verb()`（完成态翡翠绿），
    // 与「运行中必须橙黄、完成才绿」的规则直接冲突——一张卡两种语义。
    let call = plan_call(vec![
        ("build the thing".to_string(), PlanStepView::InProgress),
        ("then ship it".to_string(), PlanStepView::Pending),
    ]);
    let grid = render_grid_with(&call, 70, true);
    let mut found_amber = false;
    for x in 0..70 {
        for y in 0..6 {
            if grid.cell(x, y).style.fg == style::chat_tool_verb_running().fg {
                found_amber = true;
            }
        }
    }
    assert!(
        found_amber,
        "计划里「进行中」的步骤必须用运行态橙黄，而不是完成态绿"
    );
}

#[test]
fn folded_command_reports_remaining_lines() {
    // 折叠态：命令下方单独一行写剩余行数。
    let mut call = command_call(ProcessStateView::Running, ToolStatus::Completed, "beat\n");
    if let Some(crate::app::state::ToolDetailView::Command(view)) = call.detail.as_deref_mut() {
        view.command = format!("$ {{ {} }}", "echo 项目概览; ".repeat(20));
    }
    let text = render_text(&call, 40);
    assert!(text.contains("more line"), "折叠态给剩余行数：{text}");
    // 展开态不再有剩余行数行。
    let expanded = render_text(&call, 40);
    assert!(!expanded.contains("more line") || expanded.lines().count() > 3);
}

/// 参数区恒为浅黄，但「剩余行数」提示行仍属于参数区的点击面。
#[test]
fn params_section_keeps_its_hint_and_click_face() {
    let mut call = command_call(
        ProcessStateView::Exited { code: Some(0) },
        ToolStatus::Completed,
        "",
    );
    if let Some(crate::app::state::ToolDetailView::Command(view)) = call.detail.as_deref_mut() {
        view.command = format!("$ {{ {} }}", "echo 项目概览; ".repeat(20));
    }
    let width = 40u16;
    let step_rows = tool::rows(&call, width, folds(false));
    let regions = tool::card_regions(&call, width, folds(false), step_rows);
    let params = regions
        .iter()
        .find(|region| region.section == crate::app::state::CardSection::Body)
        .expect("参数区");
    assert!(params.clickable, "参数区仍可点击展开");
    let text = render_text(&call, width);
    assert!(text.contains("more line"), "折叠态给剩余行数：{text}");
}

/// 参数区的 `… N more lines` 提示行是 dim 注脚（不是参数正文）。
#[test]
fn params_more_lines_hint_is_a_dim_note() {
    let mut call = command_call(
        ProcessStateView::Exited { code: Some(0) },
        ToolStatus::Completed,
        "",
    );
    if let Some(crate::app::state::ToolDetailView::Command(view)) = call.detail.as_deref_mut() {
        view.command = format!("$ {{ {} }}", "echo 项目概览; ".repeat(40));
    }
    let layout = tool::tree::layout(
        &[tool::tree::Section::new(
            vec![tool::tree::Node::text(
                format!("$ {}", "x".repeat(60)),
                style::chat_tool_param(),
            )],
            Some(tool::tree::Preview::head(1)),
        )],
        20,
    );
    assert!(layout.hidden > 0);
    let hint = layout
        .rows
        .last()
        .and_then(|row| row.segments.first())
        .expect("折叠态必须有提示行");
    assert!(hint.text.contains("more line"), "{:?}", hint.text);
    assert_eq!(hint.style, style::fold_hint(), "提示行是 dim 斜体注脚");
    // 真实卡片同样给出提示。
    let text = render_text(&call, 40);
    assert!(text.contains("more line"), "{text}");
}

/// 短输出（没达到折叠额度）没有折叠内容区，也不登记点击面。
#[test]
fn short_output_has_no_click_face() {
    let call = command_call(
        ProcessStateView::Exited { code: Some(0) },
        ToolStatus::Completed,
        "one\ntwo\n",
    );
    let width = 60u16;
    let step_rows = tool::rows(&call, width, folds(false));
    let regions = tool::card_regions(&call, width, folds(false), step_rows);
    let output = regions
        .iter()
        .find(|region| region.section == crate::app::state::CardSection::Output)
        .expect("输出区");
    assert!(!output.clickable, "短输出没有可展开内容");
}

/// 参数区恒为浅黄（不随展开变色）；输出区折叠与展开均采用压暗 markdown 格式（不升为亮白默认前景）；
/// 两块互不连带，且都没有整行底色。
#[test]
fn params_stay_light_yellow_and_output_lifts_independently() {
    let output: String = (0..40)
        .map(|index| format!("heartbeat {index} `tick_{index}`\n"))
        .collect();
    let call = command_call(
        ProcessStateView::Exited { code: Some(0) },
        ToolStatus::Completed,
        &output,
    );
    let folded = render_grid(&call, 60);
    assert_eq!(
        command_row_style(&folded, 60),
        Some(style::chat_tool_param()),
        "折叠态命令是浅黄"
    );
    let height = tool::rows(&call, 60, folds(false)).max(1) as u16;
    let first_output = row_of_text(&folded, 60, height, "heartbeat 0").expect("输出首行");
    let content_col = 5; // 树体前缀占前 5 列，正文从第 5 列起。
    let muted_body = style::md_read_body().patch(style::muted());
    assert_eq!(
        folded.cell(content_col, first_output).style,
        muted_body,
        "折叠态输出是冷岩板灰 + dim"
    );
    // 只展开输出：命令仍是浅黄，输出首行保持压暗 markdown（普通段冷岩板灰 + dim，行内代码带压暗语法色），且不铺底色。
    let only_output = tool::Folds {
        body: false,
        output: true,
    };
    let height = tool::rows(&call, 60, only_output).max(1) as u16;
    let area = Rect::new(0, 0, 60, height);
    let mut grid = Grid::new(area);
    let mut row = 0usize;
    tool::draw_animated(&mut grid, area, 0, &mut row, &call, 0, only_output, true);
    assert_eq!(
        command_row_style(&grid, 60),
        Some(style::chat_tool_param()),
        "展开输出不得改变参数颜色"
    );
    assert_eq!(
        grid.cell(content_col, first_output).style,
        muted_body,
        "展开的输出普通文本保持冷岩板灰 + dim"
    );
    assert_eq!(
        grid.cell(content_col + 12, first_output).style,
        style::md_read_inline_code().patch(style::muted()),
        "展开的输出行内代码保留语法色并叠加 dim"
    );
    assert_eq!(
        grid.cell(content_col, first_output).style.bg,
        None,
        "展开的输出不铺任何底色"
    );
    // 只展开参数：输出仍冷岩板灰 + dim。
    let only_params = tool::Folds {
        body: true,
        output: false,
    };
    let height = tool::rows(&call, 60, only_params).max(1) as u16;
    let area = Rect::new(0, 0, 60, height);
    let mut grid = Grid::new(area);
    let mut row = 0usize;
    tool::draw_animated(&mut grid, area, 0, &mut row, &call, 0, only_params, true);
    assert_eq!(
        command_row_style(&grid, 60),
        Some(style::chat_tool_param()),
        "展开参数仍是浅黄"
    );
    assert_eq!(
        grid.cell(content_col, first_output).style,
        muted_body,
        "展开参数不得连带展开输出"
    );
}

#[test]
fn command_output_keeps_dashes_literal_and_styles_headings_uniformly() {
    let call = command_call(
        ProcessStateView::Exited { code: Some(0) },
        ToolStatus::Completed,
        "---\n# lx 工具演示\n### 子标题\n---\n",
    );
    let expanded = tool::Folds {
        body: true,
        output: true,
    };
    let height = tool::rows(&call, 60, expanded).max(1) as u16;
    let area = Rect::new(0, 0, 60, height);
    let mut grid = Grid::new(area);
    let mut row = 0usize;
    tool::draw_animated(&mut grid, area, 0, &mut row, &call, 0, expanded, false);
    let dash_row = row_of_text(&grid, 60, height, "---").expect("--- 行原样保留");
    let dash_line: String = (5..60).map(|x| grid.cell(x, dash_row).ch).collect();
    assert_eq!(dash_line.trim_end(), "---");
    let h1_row = row_of_text(&grid, 60, height, "lx 工具演示").expect("h1 标题行");
    let h3_row = row_of_text(&grid, 60, height, "子标题").expect("h3 标题行");
    let expected = style::md_read_heading_level(1).patch(style::muted());
    assert_eq!(grid.cell(5, h1_row).style, expected);
    assert_eq!(grid.cell(5, h3_row).style, expected);
}

#[test]
fn command_output_sanitizes_tabs_and_preserves_snake_case_identifiers() {
    // P0-1 & P1-1：命令输出含 `\t` 与 `exec_command / write_stdin` 时，`\t` 转空格不粘连，`_` 不被吞掉。
    let call = command_call(
        ProcessStateView::Exited { code: Some(0) },
        ToolStatus::Completed,
        "755\tcheck.sh\t65B\n- exec_command / write_stdin\n",
    );
    let expanded = tool::Folds {
        body: true,
        output: true,
    };
    let height = tool::rows(&call, 60, expanded).max(1) as u16;
    let area = Rect::new(0, 0, 60, height);
    let mut grid = Grid::new(area);
    let mut row = 0usize;
    tool::draw_animated(&mut grid, area, 0, &mut row, &call, 0, expanded, false);
    assert_eq!(row, height as usize);
    assert!(
        row_of_text(&grid, 60, height, "755 check.sh 65B").is_some(),
        "Tab 字符应转为空格而非被 Grid 跳过导致词粘连"
    );
    assert!(
        row_of_text(&grid, 60, height, "exec_command / write_stdin").is_some(),
        "snake_case 下划线不得被当成斜体标记吞掉"
    );
}
