//! 单元测试；仅测试构建编译。
use super::*;
use crate::app::state::{AskAnsweredView, ToolDetailView, ToolStatus};
use crate::ui::text::agent as text_agent;

fn ask() -> ToolCallView {
    ToolCallView {
        call_id: "call-ask".into(),
        name: "ask".into(),
        position: 0,
        arguments_json: "{}".into(),
        status: ToolStatus::Completed,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Ask(AskDetailView {
            questions: vec![
                AskAnsweredView {
                    id: "layout".into(),
                    header: "布局".into(),
                    question: "你要哪种布局？".into(),
                    answers: vec!["双栏".into()],
                    note: None,
                },
                AskAnsweredView {
                    id: "theme".into(),
                    header: "主题".into(),
                    question: "深色还是浅色？".into(),
                    answers: vec!["深色".into(), "用青色".into()],
                    note: None,
                },
            ],
            pending: false,
            overall_note: None,
        }))),
        model_output: None,
    }
}

fn flat(call: &ToolCallView, width: u16, expanded: bool) -> String {
    let height = rows(call, width, expanded).max(1) as u16;
    let rect = Rect::new(0, 0, width, height);
    let mut grid = Grid::new(rect);
    let mut row = 0;
    draw(&mut grid, rect, 0, &mut row, call, 0, false, expanded);
    assert_eq!(row, rows(call, width, expanded));
    let mut out = String::new();
    for y in 0..height {
        for x in 0..width {
            let glyph = grid.cell(x, y);
            if glyph.ch != crate::ui::main_content::lx::grid::CONTINUATION {
                out.push(glyph.ch);
            }
        }
        out.push('\n');
    }
    out
}

#[test]
fn shows_question_text_directly_without_tab_header() {
    let call = ask();
    let text = flat(&call, 60, false);
    assert!(text.contains("你要哪种布局？"), "{text}");
    assert!(text.contains("深色还是浅色？"), "{text}");
    assert!(text.contains("双栏"), "{text}");
    assert!(!text.contains("Q1: 布局"), "不显示短 tab header：{text}");
    assert!(!text.contains("Q2: 主题"), "不显示短 tab header：{text}");
    let body: String = text.lines().skip(1).collect::<Vec<_>>().join("\n");
    assert!(!body.contains('·'), "问答摘要不拼 `·`：{text}");
}

#[test]
fn answers_are_tree_nodes() {
    let call = ask();
    let text = flat(&call, 60, false);
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[1].starts_with(text_agent::TREE_BRANCH), "{text}");
    assert!(lines[1].contains("Q1: 你要哪种布局？"), "{text}");
    assert!(lines[2].starts_with(text_agent::TREE_BAR), "{text}");
    assert!(lines[2].contains("A1: 双栏"), "{text}");
    assert!(lines[3].starts_with(text_agent::TREE_LEAF), "{text}");
    assert!(lines[3].contains("Q2: 深色还是浅色？"), "{text}");
    assert!(lines[4].starts_with(text_agent::TREE_PAD), "{text}");
    assert!(lines[4].contains("A2: 深色, 用青色"), "{text}");
    let Some(ToolDetailView::Ask(view)) = call.detail.as_deref() else {
        panic!("missing ask detail");
    };
    let rendered = tree::layout(&[Section::fixed(nodes(view))], 60).rows;
    assert_eq!(
        rendered[0].segments[0].style,
        style::chat_ask_question_prefix()
    );
    assert_eq!(
        rendered[0].segments[1].style,
        style::chat_ask_question_text()
    );
    assert_eq!(
        rendered[1].segments[0].style,
        style::chat_ask_answer_prefix()
    );
    assert_eq!(rendered[1].segments[1].style, style::chat_ask_answer_text());
}

#[test]
fn running_card_only_says_waiting() {
    let mut call = ask();
    call.status = ToolStatus::Running;
    call.detail = None;
    assert_eq!(rows(&call, 60, false), 1, "运行中只有标题行");
    let text = flat(&call, 60, false);
    assert!(text.contains("Ask"), "标题必须显示动词：{text:?}");
    assert!(
        text.contains("waiting for you"),
        "运行中必须等待作答：{text:?}"
    );
}

#[test]
fn failed_without_detail_renders_error_line_and_is_not_expandable() {
    let mut call = ask();
    call.status = ToolStatus::Failed;
    call.detail = None;
    call.error = Some("ask requires between 1 and 3 questions".into());
    assert_eq!(
        rows(&call, 60, false),
        2,
        "失败无 detail 时应渲染标题 + 错误行"
    );
    let text = flat(&call, 60, false);
    assert!(
        text.contains("ask requires between 1 and 3 questions"),
        "失败原因必须展示在卡片内：{text:?}"
    );
    assert!(!super::super::has_expandable_content(&call, 60));
    assert!(super::super::card_regions(&call, 60, super::super::Folds::default(), 2).is_empty());
}

#[test]
fn empty_answers_and_zero_width_do_not_panic() {
    let mut call = ask();
    call.detail = Some(Box::new(ToolDetailView::Ask(AskDetailView {
        questions: vec![AskAnsweredView {
            id: "layout".into(),
            header: "布局".into(),
            question: "布局？".into(),
            answers: Vec::new(),
            note: None,
        }],
        pending: false,
        overall_note: None,
    })));
    let text = flat(&call, 40, false);
    assert!(text.contains(text_agent::ASK_NO_ANSWER), "{text}");
    assert_eq!(rows(&call, 0, false), 0);
    call.detail = Some(Box::new(ToolDetailView::Ask(AskDetailView {
        questions: Vec::new(),
        pending: false,
        overall_note: None,
    })));
    assert_eq!(rows(&call, 40, false), 1);
}

#[test]
fn qa_colors_use_wheat_gold_question_and_slate_answer_hierarchy() {
    use ratatui::style::Modifier;

    let mut call = ask();
    call.detail = Some(Box::new(ToolDetailView::Ask(AskDetailView {
        questions: vec![
            AskAnsweredView {
                id: "layout".into(),
                header: "Layout".into(),
                question: "Which layout?".into(),
                answers: vec!["Split".into()],
                note: None,
            },
            AskAnsweredView {
                id: "extra".into(),
                header: "Optional".into(),
                question: "Extra note?".into(),
                answers: Vec::new(),
                note: None,
            },
        ],
        pending: false,
        overall_note: None,
    })));
    let rect = Rect::new(0, 0, 60, rows(&call, 60, false).max(1) as u16);
    let mut grid = Grid::new(rect);
    let mut row = 0;
    draw(&mut grid, rect, 0, &mut row, &call, 0, false, false);

    // 树前缀占 5 列（`  ├─ ` / `  │  ` / `  └─ ` / `     `）：
    // Row 1: `Q1: Which layout?` -> Q1: 与题干统一深麦黄，前缀加粗、题干不加粗
    assert_eq!(grid.cell(5, 1).ch, 'Q');
    assert_eq!(grid.cell(5, 1).style, style::chat_ask_question_prefix());
    assert!(grid.cell(5, 1).style.add_modifier.contains(Modifier::BOLD));
    assert_eq!(grid.cell(9, 1).ch, 'W');
    assert_eq!(grid.cell(9, 1).style, style::chat_ask_question_text());
    assert!(!grid.cell(9, 1).style.add_modifier.contains(Modifier::BOLD));
    assert_eq!(grid.cell(5, 1).style.fg, grid.cell(9, 1).style.fg);

    // Row 2: `A1: Split` -> A1: 与回答统一深岩灰，前缀加粗、回答不加粗
    assert_eq!(grid.cell(5, 2).ch, 'A');
    assert_eq!(grid.cell(5, 2).style, style::chat_ask_answer_prefix());
    assert!(grid.cell(5, 2).style.add_modifier.contains(Modifier::BOLD));
    assert_eq!(grid.cell(9, 2).ch, 'S');
    assert_eq!(grid.cell(9, 2).style, style::chat_ask_answer_text());
    assert!(!grid.cell(9, 2).style.add_modifier.contains(Modifier::BOLD));
    assert_eq!(grid.cell(5, 2).style.fg, grid.cell(9, 2).style.fg);

    // Row 4: `A2: (no answer)` -> A2: 深岩灰加粗，(no answer) 压暗 muted()
    assert_eq!(grid.cell(5, 4).ch, 'A');
    assert_eq!(grid.cell(5, 4).style, style::chat_ask_answer_prefix());
    assert_eq!(grid.cell(9, 4).ch, '(');
    assert_eq!(grid.cell(9, 4).style, style::chat_ask_no_answer());
}

#[test]
fn ask_card_renders_per_question_and_overall_notes() {
    let call = ToolCallView {
        call_id: "call-ask-notes".into(),
        name: "ask".into(),
        position: 0,
        arguments_json: "{}".into(),
        status: ToolStatus::Completed,
        summary: None,
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Ask(AskDetailView {
            questions: vec![
                AskAnsweredView {
                    id: "layout".into(),
                    header: "Layout".into(),
                    question: "Which layout?".into(),
                    answers: vec!["Split".into()],
                    note: Some("keep sidebar".into()),
                },
                AskAnsweredView {
                    id: "theme".into(),
                    header: "Theme".into(),
                    question: "Light or dark?".into(),
                    answers: vec!["Dark".into()],
                    note: None,
                },
            ],
            pending: false,
            overall_note: Some("prioritize minimal diff".into()),
        }))),
        model_output: None,
    };
    let text = flat(&call, 80, false);
    assert!(text.contains("Note: keep sidebar"), "{text}");
    assert!(
        text.contains("Overall note: prioritize minimal diff"),
        "{text}"
    );
    assert_eq!(rows(&call, 80, false), text.lines().count());
}
