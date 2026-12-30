//! `◆ Build approved` 单消息双块渲染、同一 `PaneCache` 跨帧折叠缓存、置顶、复制与撤销高亮测试（U1–U16）。

use ratatui::layout::Rect;

use crate::app::state::{AssistantStepView, ChatMessageView, ChatPartView, Lx, RewindTargetKind};
use crate::chat::events::PartKind;
use crate::chat::work_mode::{
    ReviewBody, ReviewedFile, build_approved_execution_prompt, build_plan_context_execution_prompt,
};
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

fn assistant_message(id: &str, text: &str, status: &str) -> ChatMessageView {
    ChatMessageView {
        id: id.into(),
        role: "assistant".into(),
        status: status.into(),
        kind: "chat".into(),
        turn_index: 1,
        sequence: 3,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: text.into(),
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

fn render_lines_with_cache(
    lx: &Lx,
    width: u16,
    height: u16,
    scroll: usize,
    cache: &mut PaneCache,
) -> Vec<String> {
    let area = Rect::new(0, 0, width, height);
    let mut grid = Grid::new(area);
    let _ = history::render(&mut grid, area, lx, scroll, cache);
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

/// U1 + U11 + U12：单条 Build 交接消息渲染为「用户正文在上、空一行、`◆ Build approved` 卡片在下」；
/// 展开不重复 `note:` 或附言；同一 `PaneCache` 跨帧切换折叠/展开/收起时行数、下一条起点与字符实时一致。
#[test]
fn u1_u11_u12_build_approved_renders_two_blocks_and_invalidates_persistent_pane_cache() {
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
        Some("Start with phase 1.\nDo not change API yet."),
        true,
    );
    let msg = build_approved_message("msg-build-1", prompt.clone());
    assert!(msg.is_build_approved());
    assert!(crate::app::state::is_synthetic_report_history_text(&prompt));

    let mut lx = Lx::new();
    lx.chat.messages.push(msg);
    lx.chat.messages.push(assistant_message(
        "msg-asst-1",
        "Working on phase 1...",
        "streaming",
    ));

    let area = Rect::new(0, 0, 84, 30);
    let mut cache = PaneCache::default();

    // 帧 1：折叠态
    let lay_collapsed = history::layout(area, &lx, &mut cache);
    assert!(
        lay_collapsed.messages[0].is_user,
        "Build 交接轮包含上方用户正文，必须可作为置顶锚点"
    );
    assert!(
        lay_collapsed
            .cards
            .iter()
            .any(|c| matches!(c.kind, CardKind::BuildApproved { ref message_id } if message_id == "msg-build-1")),
    );
    assert!(lay_collapsed.cards.iter().any(
        |c| matches!(c.kind, CardKind::UserAction { ref message_id } if message_id == "msg-build-1")
    ),);
    let asst_start_collapsed = lay_collapsed.messages[1].start;
    let collapsed_lines = render_lines_with_cache(&lx, 84, 30, 0, &mut cache);
    let collapsed = collapsed_lines.join("\n");
    assert!(
        collapsed.contains("> Start with phase 1."),
        "上方必须以用户正文块展示完整附言：{collapsed}"
    );
    assert!(
        collapsed.contains("Do not change API yet."),
        "上方必须展示附言第二行：{collapsed}"
    );
    assert!(
        collapsed.contains("◆ Build approved · compacted · v:12345678"),
        "下方必须以 ◆ Build approved 系统卡展示：{collapsed}"
    );
    assert!(
        collapsed.contains("plan → build · Smoke plan"),
        "卡片元信息必须保留 plan → build 与标题：{collapsed}"
    );
    assert!(
        collapsed.contains("docs: docs/feature/smoke-plan/design.md"),
        "卡片元信息必须保留文档路径：{collapsed}"
    );
    assert!(
        !collapsed.contains("note: "),
        "卡片不再重复 note: 首行：{collapsed}"
    );
    // 正文与卡片之间恰好空一行。
    let note2_idx = collapsed_lines
        .iter()
        .position(|l| l.contains("Do not change API yet."))
        .expect("note line 2");
    let card_idx = collapsed_lines
        .iter()
        .position(|l| l.contains("◆ Build approved"))
        .expect("card line");
    assert_eq!(card_idx, note2_idx + 2, "正文与卡片之间必须恰好空一行");
    assert!(collapsed_lines[note2_idx + 1].is_empty());

    // 帧 2（同一 PaneCache！）：展开卡片 -> 行数增加、下一条助手起点下移、不重复附言也不露 XML。
    lx.chat.toggle_section(
        "msg-build-1",
        "build_approved",
        crate::app::state::CardSection::Body,
    );
    let lay_expanded = history::layout(area, &lx, &mut cache);
    assert!(
        lay_expanded.messages[1].start > asst_start_collapsed,
        "U11: 同一 PaneCache 展开后，下一条消息起点必须推进"
    );
    let expanded = render_lines_with_cache(&lx, 84, 30, 0, &mut cache).join("\n");
    assert!(
        expanded.contains("Approved after compacting context."),
        "展开态应显示交接指令正文：{expanded}"
    );
    assert!(
        !expanded.contains("Additional user instructions:"),
        "U1: 展开态不得重复已单独展示的附言段：{expanded}"
    );
    assert!(
        !expanded.contains("<build_approved"),
        "绝不裸露内部 XML 标签：{expanded}"
    );

    // 帧 3（同一 PaneCache！）：再次收起 -> 下一条消息起点回退到原位置。
    lx.chat.toggle_section(
        "msg-build-1",
        "build_approved",
        crate::app::state::CardSection::Body,
    );
    let lay_recollapsed = history::layout(area, &lx, &mut cache);
    assert_eq!(
        lay_recollapsed.messages[1].start, asst_start_collapsed,
        "U11: 同一 PaneCache 再次收起后，下一条消息起点必须还原"
    );
}

/// U2 + U3 + U5 + U13 + U16：无附言显示 `Implement the plan.`、上下文执行无伪造版本、
/// `[c]` 复制与置顶均只取可见正文、撤销选中同时高亮上下两块、普通引用 `<build_approved>` 不误判。
#[test]
fn u2_u3_u5_u13_u16_default_note_context_handoff_copy_sticky_rewind_and_plain_quote() {
    let ctx_prompt = build_plan_context_execution_prompt(&[], None, false);
    let msg = build_approved_message("msg-ctx-1", ctx_prompt);
    assert!(msg.is_build_approved());
    assert_eq!(msg.user_visible_text(), "Implement the plan.");

    let mut lx = Lx::new();
    lx.chat.messages.push(msg);
    lx.chat.messages.push(assistant_message(
        "msg-asst-2",
        &"line\n".repeat(20),
        "complete",
    ));

    let area = Rect::new(0, 0, 80, 24);
    let mut cache = PaneCache::default();
    let rendered = render_lines_with_cache(&lx, 80, 24, 0, &mut cache).join("\n");
    assert!(rendered.contains("> Implement the plan."), "{rendered}");
    assert!(rendered.contains("◆ Build approved"), "{rendered}");
    assert!(
        !rendered.contains("· v:"),
        "U3: 无正式版本不得伪造 v: 指纹：{rendered}"
    );
    assert!(
        !rendered.contains("· compacted"),
        "U3: 非压缩不得添加 compacted 标记：{rendered}"
    );

    // U5: 首行右端 `[c]` 复制命中正文块且只返回 `Implement the plan.`（不含 XML）。
    let body = Rect::new(0, 0, 80, 24);
    let (_, btn_col) = history::rows::user_first_line_layout(history::content_rect(body).width);
    let copied = crate::ui::main_content::lx::history_hit::user_copy_at_source(
        body,
        0,
        history::HistorySource::from(&lx),
        btn_col.expect("copy btn"),
        0,
        &mut cache,
    );
    assert_eq!(copied.as_deref(), Some("Implement the plan."));

    // U13: 撤销选中本轮时，上方用户正文块与下方 BuildApproved 卡片共享同一 message ID 并同时着色。
    lx.rewind.selected = Some(crate::app::state::RewindTarget {
        session_id: "sess-ctx".into(),
        user_message_id: "msg-ctx-1".into(),
        expected_revision: 1,
        pane: crate::tiling::PaneId::alloc(),
        input_at_open: String::new(),
        user_text: String::new(),
        kind: RewindTargetKind::Turn,
    });
    let mut grid = Grid::new(area);
    let _ = history::render(&mut grid, area, &lx, 0, &mut cache);
    let target_bg = crate::ui::style::chat_user_target_bg().bg;
    assert_eq!(
        grid.cell(2, 0).style.bg,
        target_bg,
        "U13: 上方正文行应被撤销高亮"
    );
    // 卡片起始行在 row 2（0=正文, 1=空行, 2=◆ Build approved）
    assert_eq!(
        grid.cell(2, 2).style.bg,
        target_bg,
        "U13: 下方卡片行应与上方正文共同被撤销高亮"
    );

    // U16: 普通文本引用 `<build_approved>` 或缺少合法开场语绝不触发 Build 交接判定。
    let plain_quote = build_approved_message(
        "msg-plain-quote",
        "<build_approved>user quoted fake tag</build_approved>".into(),
    );
    assert!(!plain_quote.is_build_approved());
    assert!(plain_quote.build_approved_display().is_none());
}
