use ratatui::layout::Rect;

use crate::app::state::{AssistantStepView, ChatMessageView, ChatPartView, Lx};
use crate::chat::events::PartKind;
use crate::ui::main_content::lx::history;
use crate::ui::main_content::lx::{Grid, PaneCache};

fn async_answer_message(id: &str, text: String) -> ChatMessageView {
    ChatMessageView {
        id: id.into(),
        sequence: 1,
        kind: "chat".into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index: 1,
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: text,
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
    }
}

fn render_lines(lx: &Lx, width: u16, height: u16) -> Vec<String> {
    let area = Rect::new(0, 0, width, height);
    let mut cache = PaneCache::default();
    let mut grid = Grid::new(area);
    let _ = history::render(&mut grid, area, lx, 0, &mut cache);
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect()
}

#[test]
fn async_answer_renders_as_diamond_system_card_not_user_bubble() {
    let payload = r#"<user_answer call_id="call-1">{"questions":[{"id":"layout","header":"Layout","question":"Choose layout?","answers":["Two columns"]}]}</user_answer>"#;
    let msg = async_answer_message("msg-async-1", payload.into());
    assert!(msg.is_async_answer());
    assert!(crate::app::state::is_synthetic_report_history_text(payload));

    let mut lx = Lx::new();
    lx.chat.messages.push(msg);

    let area = Rect::new(0, 0, 72, 12);
    let mut cache = PaneCache::default();
    let lay = history::layout(area, &lx, &mut cache);
    assert!(
        !lay.messages[0].is_user,
        "◆ Async answer 系统卡片不得标记为普通用户气泡"
    );

    let rendered = render_lines(&lx, area.width, area.height).join("\n");
    assert!(
        rendered.contains("◆ Async answer · 1 question"),
        "{rendered}"
    );
    assert!(rendered.contains("Q1: Choose layout?"), "{rendered}");
    assert!(rendered.contains("A1: Two columns"), "{rendered}");
    assert!(!rendered.contains("<user_answer"), "{rendered}");
}
