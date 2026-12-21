//! `◆ Build approved` 系统卡片渲染、非用户气泡判定与折叠展开测试。

use ratatui::layout::Rect;

use crate::app::state::{AssistantStepView, ChatMessageView, ChatPartView, Lx};
use crate::chat::events::PartKind;
use crate::chat::work_mode::{ReviewBody, ReviewedFile, build_approved_execution_prompt};
use crate::ui::main_content::lx::grid::Grid;
use crate::ui::main_content::lx::history::{self, CardKind, PaneCache};

fn build_approved_message(id: &str, text: String) -> ChatMessageView {
    ChatMessageView {
        id: id.into(),
        role: "user".into(),
        status: "complete".into(),
        kind: "chat".into(),
        turn_index: 1,
        sequence: 2,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: text,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
                provider_metadata_json: None,
            },
        }],
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        turn_output_tokens: None,
        decode_ms: None,
        duration_ms: None,
        shell: None,
        reports: Vec::new(),
        attachments: Vec::new(),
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
fn build_approved_prompt_renders_as_diamond_system_card_not_user_bubble() {
    let body = ReviewBody::Documents {
        files: vec![ReviewedFile {
            path: "docs/feature/smoke-plan/design.md".into(),
            sha256: "abc".into(),
            bytes: 120,
        }],
    };
    let prompt = build_approved_execution_prompt(
        "Smoke plan",
        &body,
        "12345678abcdef",
        Some("Start with phase 1"),
        true,
    );
    let msg = build_approved_message("msg-build-1", prompt.clone());
    assert!(msg.is_build_approved());
    assert!(crate::app::state::is_synthetic_report_history_text(&prompt));

    let mut lx = Lx::new();
    lx.chat.messages.push(msg);

    let area = Rect::new(0, 0, 84, 24);
    let mut cache = PaneCache::default();
    let lay = history::layout(area, &lx, &mut cache);
    assert!(
        !lay.messages[0].is_user,
        "◆ Build approved 系统卡片不得标记为普通用户气泡（不铺用户底色、不进置顶行）"
    );
    assert!(
        lay.cards
            .iter()
            .any(|c| matches!(c.kind, CardKind::BuildApproved { ref message_id } if message_id == "msg-build-1")),
        "折叠态应登记可点击的 BuildApproved 展开面：{:?}",
        lay.cards
    );

    let collapsed = render_lines(&lx, 84, 24).join("\n");
    assert!(
        collapsed.contains("◆ Build approved · compacted · v:12345678"),
        "标题必须使用 ◆ 系统事件标识：{collapsed}"
    );
    assert!(
        collapsed.contains("plan → build · Smoke plan"),
        "元信息必须显示 plan → build 与计划标题：{collapsed}"
    );
    assert!(
        collapsed.contains("docs: docs/feature/smoke-plan/design.md"),
        "元信息必须展示审定文档路径：{collapsed}"
    );
    assert!(
        collapsed.contains("note: Start with phase 1"),
        "带用户草稿时元信息必须展示用户附言：{collapsed}"
    );
    assert!(
        !collapsed.lines().any(|line| line.starts_with("> ")),
        "绝不能渲染成 `> ` 普通用户消息：{collapsed}"
    );

    // 展开后应完整展示注入给模型的提示正文，且不含原始 XML 包装标签。
    lx.chat.toggle_section(
        "msg-build-1",
        "build_approved",
        crate::app::state::CardSection::Body,
    );
    let expanded = render_lines(&lx, 84, 24).join("\n");
    assert!(
        expanded.contains("Additional user instructions:"),
        "展开态应显示完整注入提示词：{expanded}"
    );
    assert!(
        !expanded.contains("<build_approved"),
        "卡片正文不应裸露内部 XML 标签：{expanded}"
    );
}
