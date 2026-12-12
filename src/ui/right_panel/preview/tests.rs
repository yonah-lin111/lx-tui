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
fn tab_switch_keeps_constant_layout_height_shows_active_and_scrolls_into_viewport() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Preview;
    state.set_focus(FocusedContainer::Preview);
    let payload = PreviewPayload::GrillMe(GrillMeRoundPayload {
        title: "Scroll Test".to_string(),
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
        pane.lx.chat.session_id = Some("ses_scroll".to_string());
        pane.lx
            .preview
            .push_pending("call-scroll".to_string(), 1, payload);
    }

    // 高度恒定断言：切焦前后总行数严格相等（绝不因焦点变化变形）。
    let built_q1 = build_lines(&state.active_pane().unwrap().lx.preview.rounds, 48);
    assert!(crate::app::update::preview::step_question(&mut state, 1));
    let built_q2 = build_lines(&state.active_pane().unwrap().lx.preview.rounds, 48);
    assert_eq!(built_q1.lines.len(), built_q2.lines.len());

    // 窄高度触发滚动条时，聚焦 Q2 必须自动滚入视口并显示 ACTIVE 标识。
    let short_area = Rect::new(0, 0, 50, 14);
    let (buf, _) = render_preview(&state, short_area);
    let rendered: String = (0..short_area.height)
        .map(|y| {
            (0..short_area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("ACTIVE"), "聚焦题必须显示 ACTIVE 标识");
    assert!(
        rendered.contains("Second question"),
        "Tab 跳到 Q2 后视口必须自动滚入 Q2: {rendered}"
    );
}
