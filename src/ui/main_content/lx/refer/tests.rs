//! 单元测试；仅测试构建编译。
use super::*;

fn lx_with_refer() -> Lx {
    let mut lx = Lx::new();
    lx.resize(80, 24);
    lx.chat.messages.push(crate::app::state::ChatMessageView {
        sequence: 0,
        id: "1".into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index: 0,
        kind: "chat".into(),
        shell: None,
        steps: vec![crate::app::state::AssistantStepView::Part {
            position: 0,
            part: crate::app::state::ChatPartView {
                kind: crate::chat::events::PartKind::Text,
                content: "@src/main.rs".into(),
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
    lx.insert_char('m');
    lx.insert_char('a');
    lx
}

#[test]
fn refer_panel_layout_and_item_at() {
    let area = Rect::new(0, 0, 80, 24);
    let lx = lx_with_refer();
    assert!(lx.refer_panel().is_some());

    let layout = layout(area, &lx).expect("layout exists");
    assert!(layout.rect.width > 0);
    assert!(layout.rect.height > 0);

    let hit = item_at(area, &lx, layout.rect.x + 2, layout.content.y);
    assert_eq!(hit, Some(0));

    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &lx);
}
