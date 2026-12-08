//! 权限切换提示卡片（permission switch notice）渲染、连续合并与点击折叠测试。

use super::*;
use crate::app::state::PermissionSwitchNoticeView;

fn perm_switch(sequence: i64, from: &str, to: &str, prompt: &str) -> PermissionSwitchNoticeView {
    PermissionSwitchNoticeView {
        id: format!("psw-{sequence}"),
        sequence,
        from_mode: from.into(),
        to_mode: to.into(),
        injected_prompt: prompt.into(),
        created_at_ms: 1_761_300_000_000 + sequence * 1_000,
    }
}

fn rows_text(grid: &Grid, area: Rect) -> Vec<String> {
    (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
        })
        .collect()
}

#[test]
fn permission_switch_coalesces_chain_and_toggles_prompt_preview() {
    let mut lx = Lx::new();
    lx.chat.messages = vec![ChatMessageView {
        id: "u1".into(),
        sequence: 0,
        turn_index: 0,
        role: "user".into(),
        status: "complete".into(),
        kind: "chat".into(),
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: "hello".into(),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            },
        }],
        reports: Vec::new(),
        attachments: Vec::new(),
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    }];
    lx.permission_switch.replace(vec![
        perm_switch(
            1,
            "read-only",
            "workspace-write",
            "Step 1\nline 2\nline 3\nline 4\nline 5",
        ),
        perm_switch(
            2,
            "workspace-write",
            "danger-full-access",
            "Step 2\nline 2\nline 3\nline 4\nline 5",
        ),
    ]);

    let area = Rect::new(0, 0, 80, 18);
    let mut pane_cache = cache();
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut pane_cache);
    let text = rows_text(&grid, area).join("\n");
    let time_label = crate::platform::local_time_label(1_761_300_002_000);
    assert!(
        text.contains(&format!("◆ Permission switched · {time_label}")),
        "{text}"
    );
    assert!(!text.contains("Permission switched x"), "{text}");
    assert!(!text.contains("mode: "), "不再重复显示 mode: 行：{text}");
    assert!(text.contains("  ├─ Read Only → Full Access"), "{text}");
    assert!(
        !text.contains("Workspace Write"),
        "连续合并只显示首尾单跳：{text}"
    );
    assert!(text.contains("more line"), "默认折叠保留预览: {text}");

    let header_y = rows_text(&grid, area)
        .iter()
        .position(|line| line.starts_with("◆ Permission switched"))
        .expect("header row") as u16;
    assert_eq!(
        grid.cell(area.x, area.y + header_y).style,
        style::chat_system_event()
    );
    let dot_x = area.x + "◆ Permission switched".chars().count() as u16 + 1;
    assert_eq!(grid.cell(dot_x, area.y + header_y).style, style::muted());
    assert_eq!(
        grid.cell(area.x + 2, area.y + header_y + 1).style,
        style::chat_notice_connector()
    );

    let hit =
        super::super::super::card_target_at(area, &lx, area.x + 6, area.y + 4, &mut pane_cache);
    assert!(
        matches!(
            hit,
            Some(crate::app::state::CardTarget::PermissionSwitch { .. })
        ),
        "点击面应命中权限切换提示: {hit:?}"
    );

    assert!(lx.permission_switch.toggle("psw-1"));
    let mut grid2 = Grid::new(area);
    render(&mut grid2, area, &lx, 0, &mut pane_cache);
    let expanded = rows_text(&grid2, area).join("\n");
    assert!(
        expanded.contains("line 5"),
        "展开后显示完整提示词: {expanded}"
    );
}

#[test]
fn merged_permission_switch_collapses_when_non_first_item_was_pre_expanded() {
    let mut lx = Lx::new();
    lx.chat.messages = vec![ChatMessageView {
        id: "u1".into(),
        sequence: 0,
        turn_index: 0,
        role: "user".into(),
        status: "complete".into(),
        kind: "chat".into(),
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: "hello".into(),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            },
        }],
        reports: Vec::new(),
        attachments: Vec::new(),
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    }];
    lx.permission_switch.replace(vec![
        perm_switch(
            1,
            "read-only",
            "workspace-write",
            "Step 1\nline 2\nline 3\nline 4\nline 5",
        ),
        perm_switch(
            3,
            "workspace-write",
            "danger-full-access",
            "Step 2\nline 2\nline 3\nline 4\nline 5",
        ),
    ]);
    // 模拟区间中第 2 条记录曾单独展开，中间消息被删除后两项合并为单张 `Permission switched`。
    assert!(lx.permission_switch.toggle("psw-3"));

    let area = Rect::new(0, 0, 80, 20);
    let mut pane_cache = cache();
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut pane_cache);
    let expanded_text = rows_text(&grid, area).join("\n");
    assert!(expanded_text.contains("Permission switched"));
    assert!(!expanded_text.contains("Permission switched x"));
    assert!(expanded_text.contains("line 5"), "{expanded_text}");

    let hit_y = (area.y..area.bottom())
        .find(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, *y).ch)
                .collect::<String>()
                .contains("Step 2")
        })
        .expect("expanded prompt row");
    let hit = super::super::super::card_target_at(area, &lx, area.x + 6, hit_y, &mut pane_cache)
        .expect("hit permission switch card");
    let crate::app::state::CardTarget::PermissionSwitch { switch_id } = hit else {
        panic!("expected PermissionSwitch card target, got {hit:?}");
    };
    assert!(lx.permission_switch.toggle(&switch_id));

    let mut grid_collapsed = Grid::new(area);
    render(&mut grid_collapsed, area, &lx, 0, &mut pane_cache);
    let collapsed_text = rows_text(&grid_collapsed, area).join("\n");
    assert!(
        collapsed_text.contains("more line"),
        "点击合并卡片后必须正常折叠: {collapsed_text}"
    );
    assert!(!collapsed_text.contains("line 5"), "{collapsed_text}");

    // 若同区间有多条 ID 都在 expanded 中，app::update::toggle_permission_switch 也能一次全部收起。
    let mut state = crate::app::state::AppState::demo();
    let pane = state.active_tab().layout.focus();
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx = lx;
        target.lx.permission_switch.toggle("psw-1");
        target.lx.permission_switch.toggle("psw-3");
    }
    assert!(crate::app::update::toggle_permission_switch(
        &mut state, pane, "psw-1"
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(
        target.lx.permission_switch.expanded.is_empty(),
        "合并区间点击折叠应清空同组所有已展开 ID"
    );
}

#[test]
fn streaming_permission_switch_is_deferred_from_timeline_until_idle() {
    use crate::app::state::{RequestKey, RequestState};
    use crate::tiling::PaneId;

    let mut lx = Lx::new();
    lx.chat.messages = vec![
        ChatMessageView {
            id: "u1".into(),
            sequence: 0,
            turn_index: 0,
            role: "user".into(),
            status: "complete".into(),
            kind: "chat".into(),
            shell: None,
            steps: vec![AssistantStepView::Part {
                position: 0,
                part: ChatPartView {
                    kind: PartKind::Text,
                    content: "hello".into(),
                    provider_metadata_json: None,
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: None,
                },
            }],
            reports: Vec::new(),
            attachments: Vec::new(),
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            duration_ms: None,
            turn_output_tokens: None,
            decode_ms: None,
            turn_context: None,
        },
        ChatMessageView {
            id: "a1".into(),
            sequence: 2,
            turn_index: 0,
            role: "assistant".into(),
            status: "streaming".into(),
            kind: "chat".into(),
            shell: None,
            steps: vec![AssistantStepView::Part {
                position: 0,
                part: ChatPartView {
                    kind: PartKind::Text,
                    content: "streaming answer".into(),
                    provider_metadata_json: None,
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: None,
                },
            }],
            reports: Vec::new(),
            attachments: Vec::new(),
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            duration_ms: None,
            turn_output_tokens: None,
            decode_ms: None,
            turn_context: None,
        },
    ];
    lx.chat.request = RequestState::Streaming {
        key: RequestKey {
            pane: PaneId::alloc(),
            session: "sess-1".into(),
            generation: 1,
        },
        assistant_id: "a1".into(),
    };
    // seq=1 发生在流式消息之前（应继续展示）；seq=3 发生在流式消息之后（流中应暂缓不挂底）。
    lx.permission_switch.replace(vec![
        perm_switch(1, "read-only", "workspace-write", "Pre-stream switch"),
        perm_switch(3, "workspace-write", "danger-full-access", "Live switch"),
    ]);

    let area = Rect::new(0, 0, 90, 24);
    let mut pane_cache = cache();
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut pane_cache);
    let during_stream = rows_text(&grid, area).join("\n");
    assert!(
        during_stream.contains("Read Only → Workspace Write"),
        "流前历史权限切换卡片仍应正常展示:\n{during_stream}"
    );
    assert!(
        !during_stream.contains("Workspace Write → Full Access"),
        "流中权限切换不得挂在流式正文底部:\n{during_stream}"
    );

    // 仅切换回 Idle（同一 pane_cache）：缓存指纹必须失效，流中权限切换立刻在列表末尾出现。
    lx.chat.request = RequestState::Idle;
    lx.chat.messages[1].status = "complete".into();
    let mut grid_idle = Grid::new(area);
    render(&mut grid_idle, area, &lx, 0, &mut pane_cache);
    let after_idle = rows_text(&grid_idle, area).join("\n");
    assert!(
        after_idle.contains("Workspace Write → Full Access"),
        "流结束后权限切换卡片应自动归位到消息列表末尾:\n{after_idle}"
    );
}

/// 流式期间无 `message_id` 且 `sequence > streaming_seq` 的 `HookGroup` 暂缓挂底；
/// 带有 `message_id` 或早于流式消息的 Hook 正常展示；回到 Idle 后无 `message_id` Hook 自动归位。
#[test]
fn streaming_unattached_hook_group_is_deferred_from_timeline_until_idle() {
    use crate::app::state::{
        AssistantStepView, ChatMessageView, ChatPartView, HookEventView, RequestKey, RequestState,
    };
    use crate::chat::events::PartKind;
    use crate::chat::hooks::{HookHandlerType, HookRunStatus};
    use crate::config::hooks::{HookEventName, HookSource};
    use crate::tiling::PaneId;

    fn hook_view(
        id: &str,
        sequence: i64,
        summary: &str,
        message_id: Option<&str>,
    ) -> HookEventView {
        HookEventView {
            id: id.into(),
            sequence,
            event_name: HookEventName::SessionStart,
            event_label: "SessionStart".into(),
            handler_type: HookHandlerType::Command,
            source: HookSource::ProjectLocal,
            source_label: "project".into(),
            status: HookRunStatus::Completed,
            status_message: None,
            summary_text: summary.into(),
            executed_content: summary.into(),
            entries: Vec::new(),
            has_injected_context: false,
            visible: true,
            duration_ms: 10,
            created_at_ms: sequence * 1000,
            message_id: message_id.map(str::to_string),
            step_position: None,
            target_summary: None,
            trigger_detail: None,
            tool_call_id: None,
        }
    }

    let mut lx = Lx::new();
    lx.chat.messages = vec![ChatMessageView {
        id: "a1".into(),
        sequence: 2,
        kind: "chat".into(),
        role: "assistant".into(),
        status: "streaming".into(),
        turn_index: 0,
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: "Streaming answer".into(),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            },
        }],
        reports: Vec::new(),
        attachments: Vec::new(),
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    }];
    lx.chat.request = RequestState::Streaming {
        key: RequestKey {
            pane: PaneId::alloc(),
            session: "sess-hook".into(),
            generation: 1,
        },
        assistant_id: "a1".into(),
    };
    lx.hooks.events = vec![
        hook_view("hk-pre", 1, "PRE_HOOK_SUMMARY", None),
        hook_view("hk-post-unattached", 3, "POST_UNATTACHED_HOOK", None),
    ];
    lx.hooks.expanded.insert("hk-pre".into());
    lx.hooks.expanded.insert("hk-post-unattached".into());

    let area = Rect::new(0, 0, 90, 24);
    let mut pane_cache = cache();
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut pane_cache);
    let during_stream = rows_text(&grid, area).join("\n");
    assert!(
        during_stream.contains("PRE_HOOK_SUMMARY"),
        "流前 Hook 正常展示:\n{during_stream}"
    );
    assert!(
        !during_stream.contains("POST_UNATTACHED_HOOK"),
        "流中无 message_id 且晚于流式消息的 HookGroup 不得挂底:\n{during_stream}"
    );

    lx.chat.request = RequestState::Idle;
    lx.chat.messages[0].status = "complete".into();
    let mut grid_idle = Grid::new(area);
    render(&mut grid_idle, area, &lx, 0, &mut pane_cache);
    let after_idle = rows_text(&grid_idle, area).join("\n");
    assert!(
        after_idle.contains("POST_UNATTACHED_HOOK"),
        "流结束后无 message_id Hook 应自动归位:\n{after_idle}"
    );
}
