use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;

use crate::app::state::{AppState, FocusedContainer, PaneView, RightTab};
use crate::chat::tools::preview::{
    GrillMeAnswer, GrillMeQuestion, GrillMeRoundPayload, PreviewPayload,
};
use crate::ui::text;

use super::*;

fn render_preview(state: &AppState, area: Rect) -> (ratatui::buffer::Buffer, Option<(u16, u16)>) {
    let backend = TestBackend::new(area.width, area.height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut cursor = None;
    terminal
        .draw(|frame| {
            cursor = render(frame, area, state);
        })
        .expect("draw");
    (terminal.backend().buffer().clone(), cursor)
}

#[test]
fn non_lx_pane_renders_english_empty_state_and_no_cursor() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Preview;
    state.set_focus(FocusedContainer::Preview);
    let area = Rect::new(0, 0, 50, 16);
    let (buf, cursor) = render_preview(&state, area);
    assert!(cursor.is_none());
    let rendered: String = (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains(text::PREVIEW_EMPTY_NO_LX));
}

#[test]
fn pending_round_yields_cursor_only_when_focused_and_locked_round_yields_none() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Preview;
    let payload = PreviewPayload::GrillMe(GrillMeRoundPayload {
        title: "Frontier".to_string(),
        questions: vec![GrillMeQuestion {
            id: "Q1".to_string(),
            title: "DB".to_string(),
            body: "Use SQLite?".to_string(),
            recommended: "Yes".to_string(),
            example: None,
            options: Vec::new(),
        }],
    });
    {
        let pane = state.active_pane_mut().unwrap();
        pane.view = PaneView::Lx;
        pane.lx.chat.session_id = Some("ses_123456".to_string());
        pane.lx
            .preview
            .push_pending("call-1".to_string(), 1, payload);
    }

    let area = Rect::new(0, 0, 52, 20);
    // 未聚焦不得交出硬件光标
    state.set_focus(FocusedContainer::Panes);
    let (_, cursor_unfocused) = render_preview(&state, area);
    assert!(cursor_unfocused.is_none());

    // 聚焦且选中自定义输入槽后交出硬件光标，并且整行输入框带 modal_input 暗底色。
    state.set_focus(FocusedContainer::Preview);
    {
        let pane = state.active_pane_mut().unwrap();
        pane.lx.preview.rounds[0].drafts[0].selected_option = 1; // custom slot (0 preset options -> slot 1)
    }
    let (buf_focused, cursor_focused) = render_preview(&state, area);
    let (cx, cy) = cursor_focused.expect("custom slot must yield cursor");
    assert_eq!(
        buf_focused[(cx, cy)].bg,
        ratatui::style::Color::Indexed(236),
        "输入框整行必须带 modal_input 暗底色"
    );

    // 锁定为 Submitted 只读态后，即便聚焦且展开也不得交出硬件光标
    {
        let pane = state.active_pane_mut().unwrap();
        pane.lx.preview.rounds[0].lock_submitted(
            vec![GrillMeAnswer {
                id: "Q1".to_string(),
                accepted_recommended: true,
                answer: "Yes".to_string(),
            }],
            None,
            1_700_000_000_000,
        );
        pane.lx.preview.rounds[0].collapsed = false;
    }
    let (_, cursor_locked) = render_preview(&state, area);
    assert!(cursor_locked.is_none());
}

#[test]
fn terminal_hosted_lx_native_pane_renders_preview_rounds_instead_of_empty_state() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Preview;
    state.set_focus(FocusedContainer::Preview);
    let payload = PreviewPayload::GrillMe(GrillMeRoundPayload {
        title: "Terminal Lx Round".to_string(),
        questions: vec![GrillMeQuestion {
            id: "Q1".to_string(),
            title: "Plugin unit".to_string(),
            body: "What is a plugin?".to_string(),
            recommended: "Skill directory".to_string(),
            example: None,
            options: Vec::new(),
        }],
    });
    {
        let pane = state.active_pane_mut().unwrap();
        pane.view = PaneView::Terminal;
        pane.agent = Some(crate::detect::PaneAgentSnapshot {
            kind: crate::detect::AgentKind::Lx,
            state: crate::detect::AgentState::Working,
            title: Some("lx-native".to_string()),
        });
        pane.set_agent_session(
            crate::detect::AgentKind::Lx,
            Some(crate::app::state::pane::AgentSessionBinding {
                session_id: "sess-18f062979b0d8470-0".to_string(),
                title: Some("lx-native".to_string()),
                manual: false,
            }),
        );
        pane.lx
            .preview
            .push_pending("call-term-lx".to_string(), 1, payload);
        pane.lx.preview.rounds[0].drafts[0].selected_option = 1;
    }

    let area = Rect::new(0, 0, 52, 20);
    let (buf, cursor) = render_preview(&state, area);
    assert!(
        cursor.is_some(),
        "终端内 lx-native 待作答轮次聚焦时应交出光标"
    );
    let rendered: String = (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!rendered.contains(text::PREVIEW_EMPTY_NO_LX));
    assert!(rendered.contains("Plugin unit"));
}

#[test]
fn thin_top_left_border_top_right_badges_wrapped_round_title_and_blank_gap() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Preview;
    state.set_focus(FocusedContainer::Preview);
    let long_title =
        "Long Round Title That Must Wrap Completely Without Being Truncated In Narrow Panel";
    let payload = PreviewPayload::GrillMe(GrillMeRoundPayload {
        title: long_title.to_string(),
        questions: vec![
            GrillMeQuestion {
                id: "Q1".to_string(),
                title: "First question".to_string(),
                body: "First body line".to_string(),
                recommended: "First rec".to_string(),
                example: None,
                options: vec!["Opt A".to_string()],
            },
            GrillMeQuestion {
                id: "Q2".to_string(),
                title: "Second question".to_string(),
                body: "Second body line".to_string(),
                recommended: "Second rec".to_string(),
                example: None,
                options: vec!["Opt B".to_string()],
            },
        ],
    });
    {
        let pane = state.active_pane_mut().unwrap();
        pane.view = PaneView::Lx;
        pane.lx.chat.session_id = Some("ses_layout".to_string());
        pane.lx
            .preview
            .push_pending("call-layout".to_string(), 1, payload);
    }
    // 勾选 Q1 后，Q1 应显示右上角 `● ✓`（聚焦且已答），Q2 显示 `○`（未答且未聚焦）。
    assert!(crate::app::update::preview::select_option_slot(
        &mut state, 0, 1
    ));

    let area = Rect::new(0, 0, 42, 34);
    let (buf, _) = render_preview(&state, area);
    let rows: Vec<String> = (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect();
    let rendered = rows.join("\n");

    // 1. 顶部 Round 标题完整换行，不得被截断
    assert!(
        rendered.contains("Narrow Panel"),
        "Round 标题末尾必须完整换行可见: {rendered}"
    );
    // 2. 问题 item 顶部 `▂` 边框：激活题使用非青色暖琥珀橙 (Indexed(173))，非激活题暗灰
    let top_bar_indices: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.contains("▂▂"))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(top_bar_indices.len(), 2, "两道题各应有一条顶部 ▂ 边框");
    assert!(!rendered.contains('┃'), "不得再使用粗竖条边框");
    let q1_bar_y = top_bar_indices[0] as u16;
    assert_eq!(
        buf[(4, q1_bar_y)].fg,
        ratatui::style::Color::Indexed(173),
        "激活题顶部 ▂ 边框必须使用暖琥珀橙高亮而非青色"
    );
    // 3. Question N 独占首行且右上角仅显示单个 [✓]/[○]（无 [●]/[ ]），title 位于下一行
    let q1_idx = rows
        .iter()
        .position(|r| r.contains("Question 1") && r.contains("[✓]") && !r.contains("[●]"))
        .expect("Question 1 row with single [✓] badge");
    assert_eq!(top_bar_indices[0] + 1, q1_idx, "Q1 顶边 ▂ 应紧贴首行上方");
    assert!(
        rows[q1_idx + 1].contains("First question"),
        "title 必须位于 Question 1 的下一行: next={:?}",
        rows[q1_idx + 1]
    );
    let q2_idx = rows
        .iter()
        .position(|r| r.contains("Question 2") && r.contains("[○]") && !r.contains("[ ]"))
        .expect("Question 2 row with single [○] badge");
    assert_eq!(top_bar_indices[1] + 1, q2_idx, "Q2 顶边 ▂ 应紧贴首行上方");
    assert!(
        rows[q2_idx + 1].contains("Second question"),
        "title 必须位于 Question 2 的下一行: next={:?}",
        rows[q2_idx + 1]
    );
    // 4. 新结构标签：Recommended: / Answer:，无 → 箭头
    assert!(rendered.contains("Recommended:"));
    assert!(rendered.contains("Answer:"));
    assert!(!rendered.contains("→ Recommended"));
    // 5. Round 第一个 item（Q1 顶边）顶部不隔空行，Q2 顶边之前必须空一行
    assert!(
        !rows[top_bar_indices[0] - 1].trim().is_empty(),
        "Round 第一个 item 顶部不得隔空行: prev={:?}",
        rows[top_bar_indices[0] - 1]
    );
    assert!(
        rows[top_bar_indices[1] - 1]
            .trim_matches(|c: char| c.is_whitespace() || c == '▐')
            .is_empty(),
        "相邻问题 item 之间必须空一行: prev={:?}",
        rows[top_bar_indices[1] - 1]
    );
    // 6. 双击选词与三击选行文本提取
    let title_screen_y = (q1_idx + 1) as u16;
    let cell = content_cell(area, &state, 5, title_screen_y).expect("title cell");
    let word_range = unit_cell_range(
        area,
        &state,
        cell,
        crate::app::selection::SelectionUnit::Word,
    );
    assert_eq!(selected_text(area, &state, word_range), "First");
    let line_range = unit_cell_range(
        area,
        &state,
        cell,
        crate::app::selection::SelectionUnit::Line,
    );
    assert_eq!(selected_text(area, &state, line_range), "First question");
    // 7. 展开有效 Round 时底部仅显示 Accept All + Submit Round（无 Cancel、无快捷键提示）；折叠后隐藏
    assert!(rendered.contains(text::PREVIEW_BTN_SUBMIT));
    assert!(!rendered.contains("Cancel"));
    assert!(!rendered.contains("Ctrl+Enter"));
    assert!(crate::app::update::preview::toggle_round_collapsed(
        &mut state, 0
    ));
    let (collapsed_buf, _) = render_preview(&state, area);
    let collapsed_rendered: String = (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| collapsed_buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !collapsed_rendered.contains(text::PREVIEW_BTN_SUBMIT),
        "有效 Round 折叠后不得显示底部操作按钮: {collapsed_rendered}"
    );
}

#[test]
fn preview_header_renders_grill_sub_tab_and_hits_even_when_empty() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Preview;
    state.set_focus(FocusedContainer::Preview);
    {
        let pane = state.active_pane_mut().unwrap();
        pane.view = PaneView::Lx;
        pane.lx.chat.session_id = Some("ses_empty".to_string());
    }
    let area = Rect::new(0, 0, 44, 16);
    let (buf, cursor) = render_preview(&state, area);
    assert!(cursor.is_none());

    let header_row: String = (0..area.width).map(|x| buf[(x, 1)].symbol()).collect();
    assert!(
        header_row.contains(text::PREVIEW_TAB_GRILL),
        "空态下顶栏依然必须显示 Grill 子 Tab: {header_row:?}"
    );
    let inner = tiling::pane_inner_rect(area);
    let rects = tab_rects(inner, &state.active_pane().unwrap().lx.preview);
    assert_eq!(rects.len(), 1);
    assert_eq!(rects[0].0, PreviewTab::Grill);
    assert_eq!(
        hit_at(area, &state, rects[0].1.x + 1, rects[0].1.y),
        Some(PreviewHit::SwitchTab(PreviewTab::Grill))
    );
}

#[test]
fn grill_supplemental_notes_card_renders_hits_yields_cursor_and_shows_readonly_after_submit() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Preview;
    state.set_focus(FocusedContainer::Preview);
    let payload = PreviewPayload::GrillMe(GrillMeRoundPayload {
        title: "Notes Round".to_string(),
        questions: vec![GrillMeQuestion {
            id: "Q1".to_string(),
            title: "Scope".to_string(),
            body: "Pick scope".to_string(),
            recommended: "Minimal".to_string(),
            example: None,
            options: Vec::new(),
        }],
    });
    {
        let pane = state.active_pane_mut().unwrap();
        pane.view = PaneView::Lx;
        pane.lx.chat.session_id = Some("ses_notes".to_string());
        pane.lx
            .preview
            .push_pending("call-notes".to_string(), 1, payload);
    }

    let area = Rect::new(0, 0, 56, 30);
    let (buf, _) = render_preview(&state, area);
    let rows: Vec<String> = (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect();
    let notes_title_y =
        rows.iter()
            .position(|r| r.contains(text::PREVIEW_NOTES_TITLE))
            .expect("Pending 轮次底部必须渲染 Additional notes (optional)") as u16;
    assert_eq!(
        hit_at(area, &state, 6, notes_title_y),
        Some(PreviewHit::FocusNotes)
    );
    assert_eq!(
        hit_at(area, &state, 6, notes_title_y + 1),
        Some(PreviewHit::FocusNotes)
    );

    // 聚焦补充说明框并输入内容：顶部强调条高亮且交出硬件光标
    assert!(crate::app::update::preview::focus_notes(&mut state));
    assert!(crate::app::update::preview::insert_char(&mut state, 'h'));
    assert!(crate::app::update::preview::insert_char(&mut state, 'i'));
    let (buf_focused, cursor) = render_preview(&state, area);
    let (cx, cy) = cursor.expect("聚焦底部补充说明框时必须交出硬件光标");
    assert_eq!(cy, notes_title_y + 1);
    assert_eq!(
        buf_focused[(cx, cy)].bg,
        ratatui::style::Color::Indexed(236)
    );
    assert_eq!(
        buf_focused[(4, notes_title_y - 1)].fg,
        ratatui::style::Color::Indexed(173),
        "聚焦补充说明卡片时顶部 ▂ 边框必须暖琥珀橙高亮"
    );

    // 锁定后展开查看：非空 submitted_notes 以只读文本回显，且不交出光标
    {
        let pane = state.active_pane_mut().unwrap();
        pane.lx.preview.rounds[0].lock_submitted(
            vec![GrillMeAnswer {
                id: "Q1".to_string(),
                accepted_recommended: true,
                answer: "Minimal".to_string(),
            }],
            Some("Extra context for agent".to_string()),
            1_700_000_000_000,
        );
        pane.lx.preview.rounds[0].collapsed = false;
    }
    let (buf_locked, cursor_locked) = render_preview(&state, area);
    assert!(cursor_locked.is_none());
    let locked_text: String = (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf_locked[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(locked_text.contains(text::PREVIEW_NOTES_LABEL));
    assert!(locked_text.contains("Extra context for agent"));
    assert!(!locked_text.contains(text::PREVIEW_NOTES_TITLE));

    // 无补充说明的已提交轮次不显示 Additional notes:
    {
        let pane = state.active_pane_mut().unwrap();
        pane.lx.preview.rounds[0].submitted_notes = None;
    }
    let (buf_no_notes, _) = render_preview(&state, area);
    let no_notes_text: String = (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf_no_notes[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!no_notes_text.contains(text::PREVIEW_NOTES_LABEL));
}

#[test]
fn grill_sections_have_blank_gaps_and_bottom_overscroll_padding() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Preview;
    state.set_focus(FocusedContainer::Preview);
    let payload = PreviewPayload::GrillMe(GrillMeRoundPayload {
        title: "Spacing Round".to_string(),
        questions: vec![GrillMeQuestion {
            id: "Q1".to_string(),
            title: "Layout".to_string(),
            body: "Body line".to_string(),
            recommended: "Rec line".to_string(),
            example: Some("Example line".to_string()),
            options: vec!["Opt A".to_string()],
        }],
    });
    {
        let pane = state.active_pane_mut().unwrap();
        pane.view = PaneView::Lx;
        pane.lx.chat.session_id = Some("ses_spacing".to_string());
        pane.lx
            .preview
            .push_pending("call-spacing".to_string(), 1, payload);
    }

    let area = Rect::new(0, 0, 56, 36);
    let (buf, _) = render_preview(&state, area);
    let rows: Vec<String> = (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect();
    let is_blank = |s: &str| {
        s.trim_matches(|c: char| c.is_whitespace() || c == '▐')
            .is_empty()
    };

    let rec_y = rows
        .iter()
        .position(|r| r.contains(text::PREVIEW_REC_PREFIX))
        .expect("Recommended row");
    assert!(
        is_blank(&rows[rec_y - 1]),
        "Recommended 前必须空一行: prev={:?}",
        rows[rec_y - 1]
    );
    let ex_y = rows
        .iter()
        .position(|r| r.contains(text::PREVIEW_EXAMPLE_PREFIX))
        .expect("Example row");
    assert!(
        is_blank(&rows[ex_y - 1]),
        "Example 前必须空一行: prev={:?}",
        rows[ex_y - 1]
    );
    let ans_y = rows
        .iter()
        .position(|r| r.contains(text::PREVIEW_ANSWER_PREFIX))
        .expect("Answer row");
    assert!(
        is_blank(&rows[ans_y - 1]),
        "Answer 前必须空一行: prev={:?}",
        rows[ans_y - 1]
    );

    // 底部约半屏滚动留白：即使内容未超出视口高度，只要加上半屏留白超出 body_h，仍允许向下滚动将末尾卡片抬高。
    let compact_area = Rect::new(0, 0, 56, 26);
    let mscroll = max_scroll(compact_area, &state);
    assert!(
        mscroll > 0,
        "Preview 应包含底部滚动留白，允许把底部补充说明滚到视野中上部"
    );
}
