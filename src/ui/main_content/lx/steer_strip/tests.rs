//! pending steer 提示区测试：高度/隐藏条件、单行折叠与截断、
//! 以及提示区从历史区底部扣减后的布局不变量。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::*;
use crate::app::state::lx::task::TaskPage;
use crate::app::state::{
    AskState, AssistantStepView, ChatMessageView, ChatPartView, LxChat, RequestKey, RequestState,
};
use crate::db::chat::ModelSnapshot;
use crate::db::chat::attachment::{MessageAttachmentInput, MessageAttachmentKind};
use crate::tiling::PaneId;
use crate::ui::main_content::lx::grid::CONTINUATION;
use crate::ui::main_content::lx::{PaneCache, history_rect, history_wheel_region, layout};

/// 当前窗格的请求键。
fn request_key() -> RequestKey {
    RequestKey {
        pane: PaneId::alloc(),
        session: "session".into(),
        generation: 1,
    }
}

/// 指向 `assistant` 的流中请求状态。
fn streaming_request() -> RequestState {
    RequestState::Streaming {
        key: request_key(),
        assistant_id: "m0".into(),
    }
}

/// 一条普通 assistant 消息（只为让历史区成立）。
fn message() -> ChatMessageView {
    ChatMessageView {
        id: "m0".into(),
        sequence: 0,
        kind: "chat".into(),
        role: "assistant".into(),
        status: "streaming".into(),
        turn_index: 0,
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: crate::chat::events::PartKind::Text,
                content: "answer".into(),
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

/// 一条 pending steer；`attachments` 为附件数量。
fn steer(text: &str, attachments: usize) -> PendingSteer {
    PendingSteer {
        text: text.into(),
        attachments: (0..attachments)
            .map(|index| MessageAttachmentInput {
                kind: MessageAttachmentKind::File,
                label: format!("file-{index}"),
                marker_start: None,
                marker_end: None,
                source_path: None,
                mime: None,
                width: None,
                height: None,
            })
            .collect(),
        model_images: Vec::new(),
        model: ModelSnapshot {
            provider: "provider".into(),
            model: "model".into(),
            variant: None,
        },
    }
}

/// 流中 lx：一条历史消息 + `count` 条 pending。
fn streaming_lx(count: usize) -> Lx {
    let mut lx = Lx::new();
    let mut chat = LxChat::new();
    chat.messages.push(message());
    chat.request = streaming_request();
    chat.status.streaming = true;
    chat.pending_steers = (0..count)
        .map(|index| steer(&format!("steer {index}"), 0))
        .collect();
    lx.chat = chat;
    lx
}

/// 在独立网格上画提示区（整块宽度）。
fn draw_strip(lx: &Lx, width: u16) -> (Grid, Rect) {
    let rect = Rect::new(0, 0, width, height(lx));
    let mut grid = Grid::new(rect);
    draw(&mut grid, rect, lx);
    (grid, rect)
}

/// 指定行的可见文本（丢弃宽字符占位列）。
fn row_text(grid: &Grid, rect: Rect, y: u16) -> String {
    (rect.x..rect.right())
        .map(|x| grid.cell(x, y).ch)
        .filter(|ch| *ch != CONTINUATION)
        .collect()
}

#[test]
fn height_tracks_pending_count_up_to_three() {
    assert_eq!(height(&streaming_lx(0)), 0);
    assert_eq!(height(&streaming_lx(1)), 1);
    assert_eq!(height(&streaming_lx(3)), 3);
    assert_eq!(height(&streaming_lx(5)), 3, "超过 3 条不再增高");
}

#[test]
fn task_and_ask_hide_the_strip() {
    let mut task = streaming_lx(2);
    task.task = Some(TaskPage::default());
    assert_eq!(height(&task), 0);

    let mut ask = streaming_lx(2);
    ask.ask = Some(AskState::new(request_key(), "call".into(), Vec::new()));
    assert_eq!(height(&ask), 0);
}

#[test]
fn draw_renders_label_and_text_aligned_with_loading_without_cancel_button() {
    let lx = streaming_lx(2);
    let (grid, rect) = draw_strip(&lx, 60);
    let first = row_text(&grid, rect, rect.y);
    let second = row_text(&grid, rect, rect.y + 1);
    assert!(
        first.starts_with(&format!(" {}", text::LX_STEER_LABEL)),
        "左缩进 1 列对齐 loading：{first:?}"
    );
    assert!(first.contains("steer 0"), "{first:?}");
    assert!(second.contains("steer 1"), "{second:?}");
    assert!(!first.contains('×'), "移除 × 关闭按钮：{first:?}");
    assert!(!second.contains('×'), "移除 × 关闭按钮：{second:?}");
}

#[test]
fn more_than_three_shows_summary_row() {
    let lx = streaming_lx(5);
    let (grid, rect) = draw_strip(&lx, 60);
    assert_eq!(rect.height, 3);
    assert!(row_text(&grid, rect, rect.y).contains("steer 0"));
    assert!(row_text(&grid, rect, rect.y + 1).contains("steer 1"));
    let last = row_text(&grid, rect, rect.y + 2);
    assert!(last.starts_with(" +3 more pending"), "{last:?}");
    assert!(!last.contains('×'), "{last:?}");
}

#[test]
fn folded_text_collapses_whitespace_and_controls() {
    let mut lx = streaming_lx(1);
    lx.chat.pending_steers[0].text = "a\n\tb\u{7}c   d".into();
    let (grid, rect) = draw_strip(&lx, 60);
    let row = row_text(&grid, rect, rect.y);
    assert!(row.contains("a b c d"), "{row:?}");
    assert!(!row.contains('\n') && !row.contains('\t'), "{row:?}");
}

#[test]
fn attachments_suffix_reports_count() {
    let mut lx = streaming_lx(1);
    lx.chat.pending_steers[0] = steer("hello", 2);
    let (grid, rect) = draw_strip(&lx, 60);
    let row = row_text(&grid, rect, rect.y);
    assert!(row.contains("2 attachments"), "{row:?}");
    assert!(row.contains('·'), "{row:?}");
    assert!(
        row.contains("hello  · 2 attachments"),
        "附件后缀紧跟正文：{row:?}"
    );
}

#[test]
fn narrow_strip_keeps_label_and_hides_text() {
    let lx = streaming_lx(1);
    // 左右各 1 列缩进 + 标签 8 列 + 空档 2 列；12 列放得下标签，但正文没有预算。
    let (grid, rect) = draw_strip(&lx, 12);
    let row = row_text(&grid, rect, rect.y);
    assert!(row.starts_with(" Steering"), "{row:?}");
    assert!(!row.contains("steer"), "宽度不足时正文整体省略：{row:?}");
}

#[test]
fn wide_chars_are_never_half_written() {
    let mut lx = streaming_lx(1);
    lx.chat.pending_steers[0].text = "中文中文中文中文".into();
    let (grid, rect) = draw_strip(&lx, 20);
    let row = row_text(&grid, rect, rect.y);
    assert!(row.contains('…'), "超宽正文以省略号收尾：{row:?}");
    let trimmed = row.trim_end();
    assert!(trimmed.ends_with('…'), "{row:?}");
    // 省略号前一个可见字符必须是完整汉字，而不是宽字符占位列。
    assert!(
        trimmed
            .chars()
            .rev()
            .nth(1)
            .is_some_and(|ch| ch != CONTINUATION),
        "{row:?}"
    );

    // 正文预算只有 1 列（总宽 13 列 = 左右各 1 列缩进 + 标签 8 列 + 空档 2 列 + 正文 1 列）：一个汉字都放不下时只画省略号，绝不半写。
    let mut narrow = streaming_lx(1);
    narrow.chat.pending_steers[0].text = "中".into();
    let (grid, rect) = draw_strip(&narrow, 13);
    let row = row_text(&grid, rect, rect.y);
    assert!(row.contains('…') && !row.contains('中'), "{row:?}");
}

#[test]
fn layout_reserves_pending_rows_above_chat_bar() {
    let area = Rect::new(0, 0, 60, 16);
    let lx = streaming_lx(2);
    let lay = layout(area, &lx);
    let input = lay.input.expect("input");
    let bar = lay.chat_bar.expect("流中聊天栏");
    let pending = lay.pending.expect("pending strip");
    assert_eq!(pending.height, 2);
    assert_eq!(pending.bottom(), bar.y, "提示区贴在聊天栏上沿");
    assert_eq!(bar.bottom(), input.y, "聊天栏仍贴输入框上沿");
    assert_eq!(pending.x, input.x);
    assert_eq!(pending.width, input.width);

    let history = history_rect(area, &lx).expect("history");
    assert_eq!(history.bottom(), pending.y, "历史区扣掉提示区");
    let wheel = history_wheel_region(area, &lx).expect("wheel region");
    assert_eq!(wheel.bottom(), input.y, "滚轮区仍含提示区与聊天栏");
}

#[test]
fn chat_page_renders_the_strip_above_the_chat_bar() {
    let area = Rect::new(0, 0, 60, 16);
    let lx = streaming_lx(1);
    let mut buf = Buffer::empty(area);
    let _ = super::super::render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let screen: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(screen.contains(text::LX_STEER_LABEL), "{screen}");
    assert!(screen.contains("steer 0"), "{screen}");
}

#[test]
fn layout_hides_pending_when_task_or_ask_is_open() {
    let area = Rect::new(0, 0, 60, 16);
    let mut task = streaming_lx(2);
    task.task = Some(TaskPage::default());
    assert!(layout(area, &task).pending.is_none());

    let mut ask = streaming_lx(2);
    ask.ask = Some(AskState::new(request_key(), "call".into(), Vec::new()));
    assert!(layout(area, &ask).pending.is_none());
}

#[test]
fn steered_turn_hides_previous_assistant_stats_and_tints_steered_user_bg() {
    use crate::app::state::{AssistantStepView, ChatPartView};
    use crate::chat::events::PartKind;

    let area = Rect::new(0, 0, 60, 18);
    let mut lx = Lx::new();

    let mut user1 = message();
    user1.id = "u1".into();
    user1.sequence = 0;
    user1.role = "user".into();
    user1.steps = vec![AssistantStepView::Part {
        position: 0,
        part: ChatPartView {
            kind: PartKind::Text,
            content: "first question".into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        },
    }];

    // 被 steer 截断的旧 assistant：即便带有 model_label 与 duration_ms，也不得在底部显示统计行。
    let mut assistant1 = message();
    assistant1.id = "a1".into();
    assistant1.sequence = 1;
    assistant1.role = "assistant".into();
    assistant1.status = "complete".into();
    assistant1.model_label = Some("deepseek-v4.1-flash".into());
    assistant1.duration_ms = Some(3_900);
    assistant1.steps = vec![AssistantStepView::Part {
        position: 0,
        part: ChatPartView {
            kind: PartKind::Text,
            content: "partial answer".into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        },
    }];

    let mut steered_user = message();
    steered_user.id = "u2-steer".into();
    steered_user.sequence = 2;
    steered_user.turn_index = 1;
    steered_user.role = "user".into();
    steered_user.steps = vec![AssistantStepView::Part {
        position: 0,
        part: ChatPartView {
            kind: PartKind::Text,
            content: "steered question".into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        },
    }];

    let mut assistant2 = message();
    assistant2.id = "a2".into();
    assistant2.sequence = 3;
    assistant2.turn_index = 1;
    assistant2.role = "assistant".into();
    assistant2.status = "complete".into();
    assistant2.model_label = Some("deepseek-v4.1-flash".into());
    assistant2.duration_ms = Some(8_100);
    assistant2.steps = vec![AssistantStepView::Part {
        position: 0,
        part: ChatPartView {
            kind: PartKind::Text,
            content: "final answer".into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        },
    }];

    lx.chat.messages = vec![user1, assistant1, steered_user.clone(), assistant2];
    lx.chat.mark_steered_user_message("u2-steer");

    let mut buf = Buffer::empty(area);
    let _ = super::super::render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let screen: String = (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !screen.contains("3.9s"),
        "被 steer 截断的旧 assistant 底部不得出现 3.9s 统计行:\n{screen}"
    );
    assert!(
        screen.contains("8.1s"),
        "最终完成段仍正常显示底部统计行:\n{screen}"
    );

    let first_user_y = (area.y..area.bottom())
        .find(|&y| {
            let line: String = (area.x..area.right())
                .map(|x| buf[(x, y)].symbol())
                .collect();
            line.contains("first question")
        })
        .expect("first user row");
    let steered_user_y = (area.y..area.bottom())
        .find(|&y| {
            let line: String = (area.x..area.right())
                .map(|x| buf[(x, y)].symbol())
                .collect();
            line.contains("steered question")
        })
        .expect("steered user row");
    assert_eq!(
        buf[(area.x + 2, first_user_y)].bg,
        style::chat_user_bg().bg.expect("normal bg"),
        "普通用户消息使用 chat_user_bg"
    );
    assert_eq!(
        buf[(area.x + 2, steered_user_y)].bg,
        style::chat_user_steer_bg().bg.expect("steer bg"),
        "steer 插入的用户消息使用区分底色 chat_user_steer_bg"
    );

    // 置顶行同样同步 steer 底色。
    let sticky_row = super::super::history::StickyRow {
        rect: Rect::new(0, 0, 40, 1),
        message: 2,
    };
    let mut sticky_buf = Buffer::empty(sticky_row.rect);
    super::super::history::render_sticky_prompt_with_steer(
        &mut sticky_buf,
        sticky_row,
        &steered_user,
        true,
    );
    assert_eq!(
        sticky_buf[(2, 0)].bg,
        style::chat_user_steer_bg().bg.expect("steer sticky bg")
    );
}

#[test]
fn pending_model_and_permission_rows_render_above_steers_with_aligned_labels() {
    use crate::app::state::{PendingModelSwitch, PermissionSwitchNoticeView};
    use crate::config::ai::ModelSelection;

    // 3 条 Steering + 1 条 Model + 1 条 Permission：配置行不挤占 Steering 的 MAX_VISIBLE=3 额度。
    let mut lx = streaming_lx(3);
    lx.model_switch.pending = Some(PendingModelSwitch {
        from_selection: Some(ModelSelection {
            provider: "p".into(),
            model: "m".into(),
            variant: Some("low".into()),
        }),
        from_label: Some("Claude Sonnet 4 (low)".into()),
        to_selection: ModelSelection {
            provider: "q".into(),
            model: "n".into(),
            variant: Some("high".into()),
        },
        to_label: "GPT-5 (high)".into(),
    });
    // 流式消息 sequence = 0，插入两条流中权限切换（sequence 1 & 2）验证首尾单跳收敛。
    lx.permission_switch.switches = vec![
        PermissionSwitchNoticeView {
            id: "psw-1".into(),
            sequence: 1,
            from_mode: "read-only".into(),
            to_mode: "workspace-write".into(),
            injected_prompt: String::new(),
            created_at_ms: 1_000,
        },
        PermissionSwitchNoticeView {
            id: "psw-2".into(),
            sequence: 2,
            from_mode: "workspace-write".into(),
            to_mode: "danger-full-access".into(),
            injected_prompt: String::new(),
            created_at_ms: 2_000,
        },
    ];

    assert_eq!(height(&lx), 5, "2 行配置切换 + 3 行 Steering 互不挤占额度");
    let (grid, rect) = draw_strip(&lx, 80);
    let r0 = row_text(&grid, rect, 0);
    let r1 = row_text(&grid, rect, 1);
    let r2 = row_text(&grid, rect, 2);
    let r3 = row_text(&grid, rect, 3);
    let r4 = row_text(&grid, rect, 4);

    // 最宽标签是 Permission(10) + INDENT(1) + LABEL_GAP(2) = 列 13 起排正文。
    assert!(
        r0.starts_with(" Model       Claude Sonnet 4 (low) -> GPT-5 (high)"),
        "r0={r0:?}"
    );
    assert!(
        r1.starts_with(" Permission  Read Only -> Full Access"),
        "连续权限切换按首尾单跳展示: r1={r1:?}"
    );
    assert!(
        r2.starts_with(" Steering    steer 0"),
        "Steering 正文起点与 Permission 对齐: r2={r2:?}"
    );
    assert!(r3.starts_with(" Steering    steer 1"), "r3={r3:?}");
    assert!(r4.starts_with(" Steering    steer 2"), "r4={r4:?}");

    // 窄宽下配置行安全截断带 `…`。
    let (narrow_grid, narrow_rect) = draw_strip(&lx, 24);
    let nr0 = row_text(&narrow_grid, narrow_rect, 0);
    assert!(nr0.contains('…'), "窄宽应以省略号截断: {nr0:?}");

    // 任务/提问面板打开时整块隐藏（含配置行）。
    lx.task = Some(TaskPage::default());
    assert_eq!(height(&lx), 0);
    lx.task = None;
    lx.ask = Some(AskState::new(request_key(), "call".into(), Vec::new()));
    assert_eq!(height(&lx), 0);
}

#[test]
fn permission_row_hides_once_stream_becomes_idle_and_ignores_pre_stream_switches() {
    use crate::app::state::PermissionSwitchNoticeView;

    let mut lx = streaming_lx(0);
    lx.chat.messages[0].sequence = 5;
    lx.permission_switch.switches = vec![
        // 早于流式消息的历史切换不进 steer_strip。
        PermissionSwitchNoticeView {
            id: "psw-old".into(),
            sequence: 2,
            from_mode: "read-only".into(),
            to_mode: "workspace-write".into(),
            injected_prompt: String::new(),
            created_at_ms: 1_000,
        },
        // 流中产生的切换进入 steer_strip。
        PermissionSwitchNoticeView {
            id: "psw-live".into(),
            sequence: 6,
            from_mode: "workspace-write".into(),
            to_mode: "danger-full-access".into(),
            injected_prompt: String::new(),
            created_at_ms: 2_000,
        },
    ];
    assert_eq!(height(&lx), 1);
    let (grid, rect) = draw_strip(&lx, 60);
    let r0 = row_text(&grid, rect, 0);
    assert!(
        r0.starts_with(" Permission  Workspace Write -> Full Access"),
        "只展示流中切换，不带入历史切换: {r0:?}"
    );

    // 回到 Idle 后 Permission 行消失（交给历史时间线正式渲染）。
    lx.chat.request = RequestState::Idle;
    assert_eq!(height(&lx), 0);
}
