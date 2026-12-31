//! 几何快照缓存的失效口径测试。

use std::sync::Arc;
use std::time::Duration;

use ratatui::layout::Rect;

use super::*;
use crate::app::state::{
    AssistantStepView, CardTarget, ChatMessageView, ChatPartView, DiffHunkView, DiffLineView,
    FileChangeView, FileDiffDetailView, FileDiffView, Lx, LxChat, ToolCallView, ToolDetailView,
    ToolStatus, ToolSummary,
};
use crate::chat::events::PartKind;
use crate::chat::tools::{DiffLineKind, FileChangeKind};
use crate::ui::main_content::lx::history::paint::BlockPaint;
use crate::ui::main_content::lx::history::snapshot::HistorySnapshot;
use crate::ui::main_content::lx::history::{Grid, HistorySource, layout, render, view};

fn text_part(content: &str) -> ChatPartView {
    ChatPartView {
        kind: PartKind::Text,
        content: content.into(),
        provider_metadata_json: None,
        started_at_ms: None,
        ended_at_ms: None,
        completed_at_ms: None,
    }
}

fn reasoning_part(content: &str) -> ChatPartView {
    ChatPartView {
        kind: PartKind::Reasoning,
        content: content.into(),
        provider_metadata_json: None,
        started_at_ms: None,
        ended_at_ms: None,
        completed_at_ms: None,
    }
}

fn message(id: &str, role: &str, status: &str, parts: Vec<ChatPartView>) -> ChatMessageView {
    ChatMessageView {
        sequence: 0,
        id: id.into(),
        role: role.into(),
        status: status.into(),
        turn_index: 0,
        kind: "chat".into(),
        shell: None,
        steps: parts
            .into_iter()
            .enumerate()
            .map(|(index, part)| AssistantStepView::Part {
                position: index as i64,
                part,
            })
            .collect(),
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

fn lx_with(messages: Vec<ChatMessageView>) -> Lx {
    let mut lx = Lx::new();
    let mut chat = LxChat::new();
    chat.messages = messages;
    lx.chat = chat;
    lx
}

/// 同一输入代内：解析/绘制多次取快照只算一次指纹、只重建一次。
#[test]
fn signature_memo_reuses_within_epoch() {
    let mut lx = lx_with(vec![message(
        "a1",
        "assistant",
        "complete",
        vec![text_part("回答")],
    )]);
    let mut cache = PaneCache::default();
    cache.set_signature_epoch(1);
    let _ = cache.snapshot(40, &lx);
    assert_eq!(cache.builds(), 1);
    assert_eq!(cache.signature_evaluations(), 1);

    // 事件循环保证同一代内不修改状态；这里模拟「多一次 view」。
    let _ = cache.snapshot(40, &lx);
    assert_eq!(cache.builds(), 1, "同一输入代内不得重复重建");
    assert_eq!(cache.signature_evaluations(), 1, "同一代内指纹只算一次");

    // 下一轮输入代：状态没变也要重新校验指纹，但不应重建。
    cache.set_signature_epoch(2);
    let _ = cache.snapshot(40, &lx);
    assert_eq!(cache.builds(), 1, "状态没变不重建");
    assert_eq!(cache.signature_evaluations(), 2, "每个输入代各算一次指纹");

    // 状态变化 + 新代：必须重建一次。
    lx.chat.messages[0].status = "streaming".into();
    cache.set_signature_epoch(3);
    let _ = cache.snapshot(40, &lx);
    assert_eq!(cache.builds(), 2, "新输入代必须反映新状态");
}

/// 运行中 compact / recap 的 `elapsed_ms` 每秒变化不得使历史快照失效重建。
#[test]
fn running_compact_and_recap_elapsed_does_not_invalidate_history() {
    use crate::app::state::lx::RecapPending;

    let make = |elapsed_ms: i64| {
        let mut lx = lx_with(vec![message(
            "a1",
            "assistant",
            "complete",
            vec![text_part("回答")],
        )]);
        lx.compact.start("compact-op-1".into(), 1_000);
        lx.compact.elapsed_ms = Some(elapsed_ms);
        lx.recap.pending = Some(RecapPending {
            message_id: "a1".into(),
            generation: 1,
            manual: true,
            started_at: std::time::Instant::now(),
            elapsed_ms: u64::try_from(elapsed_ms).unwrap_or(0),
        });
        lx
    };

    let a = make(1_000);
    let b = make(9_000);
    assert_eq!(
        super::block_signature::running_compact_block_signature(&a.compact),
        super::block_signature::running_compact_block_signature(&b.compact),
        "运行中 compact 指纹不得包含秒级计时"
    );

    let mut cache = PaneCache::default();
    let mut lx = make(1_000);
    cache.set_signature_epoch(1);
    let _ = cache.snapshot(40, &lx);
    assert_eq!(cache.builds(), 1);

    lx.compact.elapsed_ms = Some(9_000);
    if let Some(pending) = lx.recap.pending.as_mut() {
        pending.elapsed_ms = 9_000;
    }
    cache.set_signature_epoch(2);
    let _ = cache.snapshot(40, &lx);
    assert_eq!(cache.builds(), 1, "运行中秒级计时变化不得触发历史快照重建");
}

/// draw 之后必须关闭指纹记忆：鼠标事件路径不能复用上一帧几何。
#[test]
fn finish_frame_disables_signature_memo() {
    let mut lx = lx_with(vec![message(
        "a1",
        "assistant",
        "complete",
        vec![text_part("回答")],
    )]);
    let mut render_cache = RenderCache::default();
    let pane = PaneId::alloc();
    render_cache.prepare_frame();
    let _ = render_cache.pane(pane).snapshot(40, &lx);
    assert_eq!(render_cache.pane(pane).builds(), 1);

    render_cache.finish_frame();
    lx.chat.messages[0].status = "streaming".into();
    let _ = render_cache.pane(pane).snapshot(40, &lx);
    assert_eq!(
        render_cache.pane(pane).builds(),
        2,
        "draw 之后的事件路径必须现算指纹"
    );
}

/// 测试默认不开启 epoch：保持「改内容就重建」的既有语义。
#[test]
fn signature_memo_disabled_by_default() {
    let mut lx = lx_with(vec![message(
        "a1",
        "assistant",
        "complete",
        vec![text_part("回答")],
    )]);
    let mut cache = PaneCache::default();
    let _ = cache.snapshot(40, &lx);
    lx.chat.messages[0].status = "streaming".into();
    let _ = cache.snapshot(40, &lx);
    assert_eq!(cache.builds(), 2, "未开启 epoch 时每次状态变化都重建");
}

#[test]
fn same_state_reuses_snapshot() {
    let lx = lx_with(vec![
        message("u1", "user", "complete", vec![text_part("问题")]),
        message("a1", "assistant", "complete", vec![text_part("回答")]),
    ]);
    let mut cache = PaneCache::default();
    let first = cache.snapshot(40, &lx);
    let second = cache.snapshot(40, &lx);
    assert_eq!(cache.builds(), 1, "同一份状态只重建一次");
    assert!(
        std::sync::Arc::ptr_eq(&first, &second),
        "命中时返回同一个 Arc"
    );
}

/// 汇报块展开必须进列表指纹，否则快照不重建、绘制按新状态溢出到下一块。
#[test]
fn report_expansion_rebuilds_only_the_clicked_block() {
    let report = |agent: &str, title: &str| crate::chat::agent::SubagentReportView {
        agent_id: agent.into(),
        nickname: None,
        title: title.into(),
        role: crate::chat::agent::AgentRole::Explorer,
        status: "completed".into(),
        files_changed: 0,
        changed_paths: Vec::new(),
        duration_ms: Some(1_000),
        body: "line one\nline two\nline three\nline four".into(),
        output_truncated: false,
        delivered_at_ms: 1,
    };
    let mut row = message("report-row", "user", "complete", Vec::new());
    row.reports = vec![report("r1", "first"), report("r2", "second")];
    let answer = message("answer", "assistant", "complete", Vec::new());
    let mut lx = lx_with(vec![row, answer]);
    let mut cache = PaneCache::default();
    let before = cache.snapshot(40, &lx).total_rows;
    lx.chat.toggle_detail("report-row", "report:r1");
    let snapshot = cache.snapshot(40, &lx);
    assert!(snapshot.total_rows > before, "展开后必须重建快照并增加行数");
    assert!(cache.builds() >= 2, "列表指纹必须因展开状态变化");
    assert!(lx.chat.detail_is_expanded("report-row", "report:r1"));
    assert!(
        !lx.chat.detail_is_expanded("report-row", "report:r2"),
        "只展开被点中的汇报"
    );
}

/// 回归：点 `… N more lines` 追加批次后必须重新量行。
///
/// 列表指纹只带展开状态、漏了 `report_expand_steps`：追加一批后快照仍返回旧几何，
/// 绘制却按新批次数多写 24 行，后面的块被覆盖，表现为正文重叠。
#[test]
fn report_more_expansion_rebuilds_snapshot_geometry() {
    let body = (0..60)
        .map(|index| format!("line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut row = message("report-row", "user", "complete", Vec::new());
    row.reports.push(crate::chat::agent::SubagentReportView {
        agent_id: "r1".into(),
        nickname: None,
        title: "report".into(),
        role: crate::chat::agent::AgentRole::Explorer,
        status: "completed".into(),
        files_changed: 0,
        changed_paths: Vec::new(),
        duration_ms: Some(1_000),
        body,
        output_truncated: false,
        delivered_at_ms: 1,
    });
    let answer = message("answer", "assistant", "complete", vec![text_part("tail")]);
    let mut lx = lx_with(vec![row, answer]);
    assert!(lx.chat.toggle_detail("report-row", "report:r1"));

    let mut cache = PaneCache::default();
    let before = cache.snapshot(60, &lx);
    let before_total = before.total_rows;
    let before_answer = before.messages[1].start;

    lx.chat.expand_report_more("report-row", "report:r1");
    let after = cache.snapshot(60, &lx);

    assert_eq!(
        after.total_rows,
        before_total + 24,
        "追加一批后总行数必须增加，不能复用旧快照"
    );
    assert_eq!(
        after.messages[1].start,
        before_answer + 24,
        "后续消息必须整体下移，不能被汇报正文覆盖"
    );
}

#[test]
fn appending_text_rebuilds_and_grows_rows() {
    let mut lx = lx_with(vec![message(
        "a1",
        "assistant",
        "streaming",
        vec![text_part("第一行")],
    )]);
    let mut cache = PaneCache::default();
    let before = cache.snapshot(40, &lx);
    let rows_before = before.total_rows;
    let AssistantStepView::Part { part, .. } = &mut lx.chat.messages[0].steps[0] else {
        panic!("assistant 首个步骤应是正文块");
    };
    part.content.push_str("\n第二行\n第三行");
    let after = cache.snapshot(40, &lx);
    assert_eq!(cache.builds(), 2, "正文变化必须重建");
    assert!(after.total_rows > rows_before, "行数随内容增长");
}

#[test]
fn width_change_rebuilds() {
    let lx = lx_with(vec![message(
        "u1",
        "user",
        "complete",
        vec![text_part("一段足够长的用户消息，用于跨宽度折行")],
    )]);
    let mut cache = PaneCache::default();
    let _ = cache.snapshot(60, &lx);
    let _ = cache.snapshot(20, &lx);
    assert_eq!(cache.builds(), 2, "宽度进入指纹");
}

#[test]
fn fold_toggle_rebuilds() {
    let mut lx = lx_with(vec![message(
        "a1",
        "assistant",
        "complete",
        vec![ChatPartView {
            kind: PartKind::Reasoning,
            content: "长思考\n第二行\n第三行".into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        }],
    )]);
    let mut cache = PaneCache::default();
    let collapsed = cache.snapshot(40, &lx).total_rows;
    lx.chat.toggle_reasoning(0, 0);
    let expanded = cache.snapshot(40, &lx);
    assert_eq!(cache.builds(), 2, "折叠状态进入指纹");
    assert!(expanded.total_rows > collapsed, "展开后行数增加");
}

#[test]
fn frame_only_state_does_not_rebuild() {
    let mut lx = lx_with(vec![message(
        "a1",
        "assistant",
        "streaming",
        vec![text_part("回答")],
    )]);
    let mut cache = PaneCache::default();
    let _ = cache.snapshot(40, &lx);
    lx.chat.hover = Some(CardTarget::Thinking {
        message_index: 0,
        step_index: 0,
    });
    lx.chat.follow_bottom = false;
    lx.chat.loading_frame = 42;
    lx.chat.history_scroll = 7;
    let _ = cache.snapshot(40, &lx);
    assert_eq!(cache.builds(), 1, "hover/跟随/加载帧/滚动不进指纹");
}

#[test]
fn tool_output_change_rebuilds() {
    let mut lx = lx_with(vec![message("a1", "assistant", "complete", Vec::new())]);
    let mut call = ToolCallView::new("call-1", "exec_command", 0);
    call.status = ToolStatus::Completed;
    call.summary = Some(Box::new(ToolSummary::default()));
    lx.chat.messages[0]
        .steps
        .push(AssistantStepView::Tool { position: 0, call });
    let mut cache = PaneCache::default();
    let _ = cache.snapshot(40, &lx);
    if let AssistantStepView::Tool { call, .. } = &mut lx.chat.messages[0].steps[0] {
        call.status = ToolStatus::Running;
    }
    let _ = cache.snapshot(40, &lx);
    assert_eq!(cache.builds(), 2, "工具状态进入指纹");
}

#[test]
fn viewport_render_still_matches_layout_total_rows() {
    // 200 行视口 + 100 条消息：视口外的条目被跳过，但返回值必须仍是总行数。
    let messages: Vec<ChatMessageView> = (0..100)
        .map(|index| {
            let role = if index % 2 == 0 { "user" } else { "assistant" };
            message(
                &format!("m{index}"),
                role,
                "complete",
                vec![text_part(&format!("第 {index} 条消息\n第二行"))],
            )
        })
        .collect();
    let lx = lx_with(messages);
    let area = Rect::new(0, 0, 40, 200);
    let mut cache = PaneCache::default();
    let total = layout(area, &lx, &mut cache).total_rows;
    let mut grid = Grid::new(area);
    let drawn = render(&mut grid, area, &lx, total.saturating_sub(50), &mut cache);
    assert_eq!(drawn, total, "视口化渲染仍推进到总行数");
}

#[test]
fn one_frame_geometry_and_draw_share_the_snapshot() {
    // 一帧里布局、命中、绘制都走同一份快照：同宽度下只重建一次。
    let lx = lx_with(vec![
        message("u1", "user", "complete", vec![text_part("问题")]),
        message("a1", "assistant", "complete", vec![text_part("回答")]),
    ]);
    let area = Rect::new(0, 0, 40, 20);
    let mut cache = PaneCache::default();
    let _ = layout(area, &lx, &mut cache);
    let mut grid = Grid::new(area);
    let _ = render(&mut grid, area, &lx, 0, &mut cache);
    let _ = layout(area, &lx, &mut cache);
    assert_eq!(cache.builds(), 1, "同宽度同状态不重复建快照");
}

#[test]
fn running_command_and_user_shell_output_updates_do_not_invalidate_snapshot() {
    use crate::app::state::{
        AssistantStepView, CommandView, ProcessStateView, ToolCallView, ToolDetailView, ToolStatus,
        UserShellView,
    };

    let mut cmd_msg = message("a1", "assistant", "streaming", vec![]);
    cmd_msg.steps.push(AssistantStepView::Tool {
        position: 0,
        call: ToolCallView {
            call_id: "c1".into(),
            name: "exec_command".into(),
            position: 0,
            arguments_json: r#"{"cmd":"sleep 10"}"#.into(),
            status: ToolStatus::Running,
            summary: None,
            error: None,
            result_json: None,
            detail: Some(Box::new(ToolDetailView::Command(CommandView {
                process_session_id: Some(1),
                command: "sleep 10".into(),
                cwd: "/repo".into(),
                tty: false,
                state: ProcessStateView::Running,
                duration_ms: None,
                output_preview: vec!["line 1".into()],
                truncated: false,
                dropped_bytes: 0,
                output_tail: "line 1\n".into(),
                started_at_ms: Some(100),
                ended_at_ms: None,
            }))),
            model_output: None,
        },
    });
    let mut shell_msg = message("s1", "user", "streaming", vec![]);
    shell_msg.shell = Some(UserShellView {
        command: "ping 127.0.0.1".into(),
        cwd: "/repo".into(),
        shell: "/bin/sh".into(),
        state: ProcessStateView::Running,
        exit_code: None,
        duration_ms: None,
        output: "tick 1\n".into(),
        output_start: 0,
        output_end: 7,
        dropped_bytes: 0,
        truncated: false,
        runtime_epoch: None,
        process_id: Some(2),
        revision: 1,
        backgrounded: true,
    });

    let mut lx = lx_with(vec![cmd_msg, shell_msg]);
    let mut cache = PaneCache::default();
    let _ = cache.snapshot(60, &lx);
    assert_eq!(cache.builds(), 1);

    // 运行态只更新后台输出与 revision：历史卡片仅显示静态引导行，不得触发快照重建。
    if let Some(AssistantStepView::Tool { call, .. }) = lx.chat.messages[0].steps.first_mut()
        && let Some(detail) = call.detail.as_deref_mut()
        && let ToolDetailView::Command(view) = detail
    {
        view.output_tail.push_str("line 2\nline 3\n");
        view.dropped_bytes = 128;
        view.truncated = true;
    }
    if let Some(shell) = lx.chat.messages[1].shell.as_mut() {
        shell.output.push_str("tick 2\n");
        shell.dropped_bytes = 64;
        shell.revision += 1;
    }
    let _ = cache.snapshot(60, &lx);
    assert_eq!(
        cache.builds(),
        1,
        "运行态命令/本地 shell 后台吐日志时不得使历史快照失效"
    );

    // 运行中 `!cmd` 切换前后台（Ctrl+B）会影响引导行的 `ctrl+b background` 提示，必须刷新快照。
    if let Some(shell) = lx.chat.messages[1].shell.as_mut() {
        shell.backgrounded = false;
    }
    let _ = cache.snapshot(60, &lx);
    assert_eq!(cache.builds(), 2, "切换 !cmd 前后台态后必须重建快照");

    // 转为终态后必须立即失效重建以展示最终输出。
    if let Some(AssistantStepView::Tool { call, .. }) = lx.chat.messages[0].steps.first_mut()
        && let Some(detail) = call.detail.as_deref_mut()
        && let ToolDetailView::Command(view) = detail
    {
        view.state = ProcessStateView::Exited { code: Some(0) };
        view.ended_at_ms = Some(500);
    }
    let _ = cache.snapshot(60, &lx);
    assert_eq!(cache.builds(), 3, "命令进入终态后必须重建快照");
}

/// 快照里按时间线顺序取每块的绘制数据。
fn paints(snapshot: &HistorySnapshot) -> Vec<Arc<BlockPaint>> {
    snapshot
        .entries
        .iter()
        .flat_map(|entry| entry.blocks.iter())
        .map(|block| Arc::clone(&block.paint))
        .collect()
}

#[test]
fn identical_frames_reuse_the_same_paints() {
    let lx = lx_with(vec![message(
        "u1",
        "user",
        "complete",
        vec![text_part("问题")],
    )]);
    let mut cache = PaneCache::default();
    let first = paints(&cache.snapshot(40, &lx));
    let second = paints(&cache.snapshot(40, &lx));
    assert_eq!(first.len(), 1);
    assert!(
        Arc::ptr_eq(&first[0], &second[0]),
        "同一状态两帧必须复用同一份绘制数据"
    );
}

#[test]
fn only_the_changed_message_is_repainted() {
    let mut lx = lx_with(vec![
        message("u1", "user", "complete", vec![text_part("第一个问题")]),
        message("a1", "assistant", "complete", vec![text_part("第一段回答")]),
        message("u2", "user", "complete", vec![text_part("第二个问题")]),
    ]);
    let mut cache = PaneCache::default();
    let before = paints(&cache.snapshot(40, &lx));
    assert_eq!(before.len(), 3);

    if let AssistantStepView::Part { part, .. } = &mut lx.chat.messages[1].steps[0] {
        part.content.push_str("，追加一句");
    }
    let after = paints(&cache.snapshot(40, &lx));
    assert_eq!(after.len(), 3, "块数不因正文追加而变");
    assert!(Arc::ptr_eq(&before[0], &after[0]), "未变的消息复用旧块");
    assert!(
        !Arc::ptr_eq(&before[1], &after[1]),
        "追加正文的消息必须重排"
    );
    assert!(Arc::ptr_eq(&before[2], &after[2]), "未变的消息复用旧块");
}

#[test]
fn cached_bytes_stay_under_the_limit() {
    let messages: Vec<ChatMessageView> = (0..50)
        .map(|index| {
            message(
                &format!("m{index}"),
                "assistant",
                "complete",
                vec![text_part("一行正文\n两行正文\n三行正文")],
            )
        })
        .collect();
    let lx = lx_with(messages);
    let mut cache = PaneCache::default();
    let _ = cache.snapshot(40, &lx);
    assert!(cache.bytes() > 0, "正文块必须进二级缓存");
    assert!(cache.bytes() <= MAX_CACHED_BYTES);
}

#[test]
fn eviction_keeps_rows_identical_after_rebuild() {
    let messages: Vec<ChatMessageView> = (0..30)
        .map(|index| {
            let role = if index % 2 == 0 { "user" } else { "assistant" };
            message(
                &format!("m{index}"),
                role,
                "complete",
                vec![text_part("一行\n两行\n三行")],
            )
        })
        .collect();
    let mut lx = lx_with(messages);
    let mut cache = PaneCache::default();
    let first_total = cache.snapshot(40, &lx).total_rows;
    let first_blocks = cache.block_count();
    assert!(first_blocks > 0);

    // 推进帧号后，上一帧构建的块都成了「冷块」，强制淘汰全部。
    cache.advance_frame();
    cache.set_limit(1);
    assert_eq!(cache.block_count(), 0, "冷块全部淘汰");
    assert_eq!(cache.bytes(), 0, "字节计数同步归零");

    // 序号只进指纹、不进画面：用它触发重建，行数必须与淘汰前一致。
    lx.chat.messages[29].sequence += 1;
    let rebuilt = cache.snapshot(40, &lx);
    assert_eq!(rebuilt.total_rows, first_total, "淘汰重建后行数不变");
    assert_eq!(cache.block_count(), first_blocks, "块按需全部重建");
}

/// 稳定态（没有新内容、不重建快照）也必须把超限块收回去。
///
/// 回归：`evict` 只在重建快照 / 插入块时被调；冷启动把整段历史插进来时所有块都是
/// 「本帧使用」，当帧谁也不可淘汰，此后静置就再没有回收点，`bytes` 永远停在上限之上。
#[test]
fn steady_state_reclaim_enforces_the_limit() {
    let messages: Vec<ChatMessageView> = (0..40)
        .map(|index| {
            message(
                &format!("m{index}"),
                "user",
                "complete",
                vec![text_part("一行正文\n两行正文\n三行正文")],
            )
        })
        .collect();
    let lx = lx_with(messages);
    let mut cache = PaneCache::default();
    // 上限在建快照**之前**设好：`set_limit` 自带的 evict 面对空缓存是空操作，
    // 下面超限只可能来自「构建后没有回收点」，不会被 set_limit 掩盖。
    let limit = 200;
    cache.set_limit(limit);
    let _ = cache.snapshot(40, &lx);
    let bytes = cache.bytes();
    assert!(
        bytes > limit,
        "冷启动的块本帧不可淘汰，应当超限：{bytes} <= {limit}"
    );

    // 下一帧这些块都成了冷块：稳定态必须自己回收。
    cache.advance_frame();
    cache.reclaim();
    assert!(
        cache.bytes() <= limit,
        "稳定态没有回收点，上限失效：{} > {limit}",
        cache.bytes()
    );
}

/// `render` 必须在 `mark_used` 之后回收：本帧画过的块保留，冷块被清走。
#[test]
fn render_reclaims_after_marking_used_blocks() {
    let messages: Vec<ChatMessageView> = (0..30)
        .map(|index| {
            message(
                &format!("m{index}"),
                "user",
                "complete",
                vec![text_part("一行正文\n两行正文\n三行正文")],
            )
        })
        .collect();
    let lx = lx_with(messages);
    let area = Rect::new(0, 0, 40, 10);
    let mut grid = Grid::new(area);
    let mut cache = PaneCache::default();
    let limit = 1_000;
    cache.set_limit(limit);
    let _ = render(&mut grid, area, &lx, 0, &mut cache);
    assert!(
        cache.bytes() > limit,
        "冷启动那一帧所有块都是本帧插入，不允许被回收：{}",
        cache.bytes()
    );

    // 换帧后只画视口内：冷块回收，可见块（本帧标记过）必须留下。
    cache.advance_frame();
    let _ = render(&mut grid, area, &lx, 0, &mut cache);
    assert!(
        cache.bytes() <= limit,
        "render 没有在绘制之后回收：{} > {limit}",
        cache.bytes()
    );
    assert!(cache.block_count() > 0, "本帧画过的块不许被回收");
}

#[test]
fn visible_blocks_survive_eviction() {
    let messages: Vec<ChatMessageView> = (0..20)
        .map(|index| {
            message(
                &format!("m{index}"),
                "user",
                "complete",
                vec![text_part(&format!("第 {index} 条消息"))],
            )
        })
        .collect();
    let lx = lx_with(messages);
    let area = Rect::new(0, 0, 40, 10);
    let mut cache = PaneCache::default();
    let mut grid = Grid::new(area);
    let total = render(&mut grid, area, &lx, 0, &mut cache);
    let all_blocks = cache.block_count();
    assert!(all_blocks > 1, "历史必须有多个块");

    // 换一帧后只画最后 10 行：只有视口内的块被标记为本帧使用。
    cache.advance_frame();
    let _ = render(&mut grid, area, &lx, total.saturating_sub(10), &mut cache);
    cache.set_limit(1);

    let kept = cache.block_count();
    assert!(kept > 0, "本帧画过的块不许淘汰");
    assert!(kept < all_blocks, "视口外的冷块必须被淘汰");
}

/// 字节预算是**所有窗格共享**的 32MB，不是每窗格 32MB。
#[test]
fn budget_is_shared_across_history_panes() {
    let lx = lx_with(vec![message(
        "m1",
        "assistant",
        "complete",
        vec![text_part("回答")],
    )]);
    let mut render_cache = RenderCache::default();
    let a = PaneId::alloc();
    render_cache.begin_frame();
    let _ = render_cache.pane(a).snapshot(40, &lx);
    let single = render_cache.pane(a).limit;
    assert_eq!(single, MAX_CACHED_BYTES, "单窗格独占整个预算");

    let b = PaneId::alloc();
    render_cache.begin_frame();
    let _ = render_cache.pane(b).snapshot(40, &lx);
    // 快照建立后下一次 begin_frame 才重新平摊。
    render_cache.begin_frame();
    assert_eq!(
        render_cache.pane(a).limit + render_cache.pane(b).limit,
        MAX_CACHED_BYTES,
        "两个窗格必须平摊同一份预算"
    );
    assert_eq!(render_cache.pane(a).limit, MAX_CACHED_BYTES / 2);

    render_cache.retain_panes(&[a]);
    assert_eq!(
        render_cache.pane(a).limit,
        MAX_CACHED_BYTES,
        "窗格关闭后份额收回"
    );
}

/// 终端窗格也会被 `render_panes` 取一次 `pane()`，但没有历史缓存，不能稀释 lx。
#[test]
fn terminal_panes_do_not_dilute_history_budget() {
    let lx = lx_with(vec![message(
        "m1",
        "assistant",
        "complete",
        vec![text_part("回答")],
    )]);
    let mut render_cache = RenderCache::default();
    let terminal_a = PaneId::alloc();
    let terminal_b = PaneId::alloc();
    let lx_pane = PaneId::alloc();
    render_cache.begin_frame();
    let _ = render_cache.pane(terminal_a);
    let _ = render_cache.pane(terminal_b);
    let _ = render_cache.pane(lx_pane).snapshot(40, &lx);
    render_cache.begin_frame();
    assert_eq!(
        render_cache.pane(lx_pane).limit,
        MAX_CACHED_BYTES,
        "无历史缓存的终端窗格不占预算份额"
    );
}

/// 工具卡片的点击面几何随块缓存：内容不变时**不重算**，内容变了才重建。
#[test]
fn tool_card_geometry_is_cached_with_the_block() {
    let command = crate::app::state::ToolCallView {
        call_id: "call-1".into(),
        name: "exec_command".into(),
        position: 0,
        arguments_json: String::new(),
        status: ToolStatus::Completed,
        summary: Some(Box::new(ToolSummary::default())),
        error: None,
        result_json: None,
        detail: Some(Box::new(crate::app::state::ToolDetailView::Command(
            crate::app::state::CommandView {
                process_session_id: None,
                command: "cargo test --lib history".into(),
                cwd: "/repo".into(),
                tty: false,
                duration_ms: None,
                state: crate::app::state::ProcessStateView::Exited { code: Some(0) },
                output_preview: Vec::new(),
                truncated: false,
                dropped_bytes: 0,
                output_tail: (0..12)
                    .map(|line| format!("test result line {line}: ok"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                started_at_ms: None,
                ended_at_ms: None,
            },
        ))),
        model_output: None,
    };
    let mut card = message(
        "assistant-1",
        "assistant",
        "complete",
        vec![text_part("跑一下")],
    );
    card.steps.push(AssistantStepView::Tool {
        position: 1,
        call: command,
    });
    let mut lx = lx_with(vec![card]);
    assert!(lx.chat.toggle_summary_group("assistant-1", "call-1"));
    let mut cache = PaneCache::default();
    let first = cache.snapshot(40, &lx);
    let spans: Vec<_> = first
        .entries
        .iter()
        .flat_map(|entry| entry.blocks.iter())
        .flat_map(|block| block.paint.card_spans().to_vec())
        .collect();
    assert!(!spans.is_empty(), "命令卡片必须登记点击面几何");
    let builds = cache.builds();

    // 同一份状态再取一次：块命中，点击面几何也不重算。
    let second = cache.snapshot(40, &lx);
    assert_eq!(cache.builds(), builds, "状态未变，不允许重建");
    assert_eq!(first.cards, second.cards, "点击面必须完全一致");

    // 展开输出区：块指纹必须失效，rows 与 CardSpan 同步更新。
    assert!(lx.chat.toggle_section(
        "assistant-1",
        "call-1",
        crate::app::state::CardSection::Output
    ));
    let expanded = cache.snapshot(40, &lx);
    assert!(cache.builds() > builds, "折叠状态必须进入块指纹");
    assert!(
        expanded.total_rows > first.total_rows,
        "展开输出后总行数必须增加"
    );
    let expanded_spans: Vec<_> = expanded
        .entries
        .iter()
        .flat_map(|entry| entry.blocks.iter())
        .flat_map(|block| block.paint.card_spans().to_vec())
        .collect();
    assert_ne!(expanded_spans, spans, "展开后点击面几何必须随行数一起更新");
}

/// 文件差异行：同字节长度但显示宽度不同会改变折行行数，必须使签名失效。
#[test]
fn file_diff_signature_tracks_display_width() {
    let diff = |text: &str| FileDiffDetailView {
        files: vec![FileChangeView {
            path: "src/a.rs".into(),
            to: None,
            kind: FileChangeKind::Updated,
            added: Some(1),
            removed: Some(0),
            counts_known: true,
            simplified: false,
            diff: Some(FileDiffView::Complete {
                hunks: vec![DiffHunkView {
                    lines: vec![DiffLineView {
                        kind: DiffLineKind::Added,
                        old_line: None,
                        new_line: Some(1),
                        text: text.into(),
                        no_final_newline: false,
                    }],
                }],
                simplified: false,
            }),
        }],
        files_total: 1,
        added: Some(1),
        removed: Some(0),
        simplified: false,
        omitted_files: 0,
        single: false,
    };
    let mut call = ToolCallView::new("call-1", "edit", 0);
    call.status = ToolStatus::Completed;
    call.summary = Some(Box::new(ToolSummary::default()));
    call.detail = Some(Box::new(ToolDetailView::File(diff("aaaa"))));
    let mut card = message("a1", "assistant", "complete", vec![text_part("改")]);
    card.steps
        .push(AssistantStepView::Tool { position: 1, call });
    let mut lx = lx_with(vec![card]);
    let mut cache = PaneCache::default();
    let _ = cache.snapshot(40, &lx);
    let builds = cache.builds();

    let Some(AssistantStepView::Tool { call, .. }) = lx.chat.messages[0].steps.get_mut(1) else {
        panic!("第二个步骤应是工具");
    };
    let Some(ToolDetailView::File(view)) = call.detail.as_deref_mut() else {
        panic!("文件差异详情");
    };
    let Some(FileDiffView::Complete { hunks, .. }) = &mut view.files[0].diff else {
        panic!("完整差异");
    };
    hunks[0].lines[0].text = "éé".into();
    let _ = cache.snapshot(40, &lx);
    assert!(
        cache.builds() > builds,
        "同字节长度的显示宽度变化必须重建快照"
    );
}

/// 思考块流式生成期间：折叠态（默认）正文与时间戳不进指纹（0 重建）；
/// 点击展开后实时增量流式渲染并原地复用稳定前缀槽位，完成后保持展开。
#[test]
fn streaming_thinking_deltas_do_not_rebuild() {
    let mut lx = lx_with(vec![message(
        "a1",
        "assistant",
        "streaming",
        vec![reasoning_part("")],
    )]);
    let mut cache = PaneCache::default();
    let streaming = cache.snapshot(40, &lx);
    assert_eq!(cache.builds(), 1);

    // 1. 默认折叠态：高频 delta 与 ended_at_ms 不触发快照重建。
    for tick in 0..100i64 {
        let AssistantStepView::Part { part, .. } = &mut lx.chat.messages[0].steps[0] else {
            panic!("首个步骤应是思考块");
        };
        part.content.push_str("思考");
        part.started_at_ms.get_or_insert(0);
        part.ended_at_ms = Some(tick);
        let _ = cache.snapshot(40, &lx);
    }
    assert_eq!(cache.builds(), 1, "折叠态思考流式期间不得重建快照");

    // 2. 流式期间点击展开：立即显示当前已生成的思考正文。
    lx.chat.toggle_reasoning(0, 0);
    let expanded = cache.snapshot(40, &lx);
    assert_eq!(cache.builds(), 2, "展开状态变化重建一次");
    assert!(
        expanded.total_rows > streaming.total_rows,
        "流式展开应立即显示思考正文"
    );

    // 3. 展开态继续流式追加（含换行固化稳定前缀）：行数增长、稳定前缀 Arc 原地复用且只占 1 个块槽位。
    for tick in 100..110i64 {
        let AssistantStepView::Part { part, .. } = &mut lx.chat.messages[0].steps[0] else {
            panic!("首个步骤应是思考块");
        };
        part.content.push_str("\n新增推理一行");
        part.ended_at_ms = Some(tick);
        let _ = cache.snapshot(40, &lx);
    }
    let after_stream = cache.snapshot(40, &lx);
    assert!(
        after_stream.total_rows > expanded.total_rows,
        "展开态继续流式应实时增长行数"
    );
    assert_eq!(cache.block_count(), 1, "同一思考块流式增量只能占 1 个槽位");
    assert_eq!(cache.md_stream_count(), 1, "展开态应持有 1 份增量流状态");
    let prefix_before = match after_stream.entries[0].blocks[0].paint.as_ref() {
        crate::ui::main_content::lx::history::paint::BlockPaint::Thinking { prefix, .. } => {
            std::sync::Arc::clone(prefix)
        }
        other => panic!("expected Thinking block, got {other:?}"),
    };
    assert!(!prefix_before.is_empty(), "多行流式思考应已固化稳定前缀");
    // 末尾无换行追加（仅更新活跃尾部）：稳定前缀 Arc 必须零克隆复用。
    if let AssistantStepView::Part { part, .. } = &mut lx.chat.messages[0].steps[0] {
        part.content.push_str("…补充尾部");
        part.ended_at_ms = Some(111);
    }
    let after_tail = cache.snapshot(40, &lx);
    let prefix_after = match after_tail.entries[0].blocks[0].paint.as_ref() {
        crate::ui::main_content::lx::history::paint::BlockPaint::Thinking { prefix, .. } => {
            std::sync::Arc::clone(prefix)
        }
        other => panic!("expected Thinking block, got {other:?}"),
    };
    assert!(
        std::sync::Arc::ptr_eq(&prefix_before, &prefix_after),
        "活跃尾部增量更新时稳定前缀 Arc 必须跨帧复用"
    );

    // 4. 思考完成：头部切为 Thought · duration，保持展开态且正文行数不变。
    let AssistantStepView::Part { part, .. } = &mut lx.chat.messages[0].steps[0] else {
        panic!("首个步骤应是思考块");
    };
    part.completed_at_ms = Some(200);
    let done = cache.snapshot(40, &lx);
    assert_eq!(
        done.total_rows, after_tail.total_rows,
        "完成后保持展开态，正文行数稳定"
    );
    assert!(lx.chat.reasoning_expanded(0, 0));

    // 5. 收起思考块：立即释放 md_streams 中的增量前缀状态，避免绕过 32MB 预算泄漏。
    lx.chat.toggle_reasoning(0, 0);
    let collapsed_again = cache.snapshot(40, &lx);
    assert_eq!(collapsed_again.total_rows, streaming.total_rows);
    assert_eq!(
        cache.md_stream_count(),
        0,
        "收起思考块后必须同步移除 md_streams 槽位"
    );

    // 6. 极窄窗格 width=2（body_width=0）：即使展开也回落 1 行空思考块，不生成不可见空白行。
    lx.chat.toggle_reasoning(0, 0);
    let narrow = cache.snapshot(2, &lx);
    assert_eq!(
        narrow.total_rows, streaming.total_rows,
        "body_width == 0 时不得按 1 列拆行膨胀"
    );
    assert_eq!(cache.md_stream_count(), 0);
}

/// 流式正文：同一 `(message, step, width)` 只占一个块槽位，不堆历史残影。
#[test]
fn streaming_text_replaces_one_block_slot() {
    let mut lx = lx_with(vec![message(
        "a1",
        "assistant",
        "streaming",
        vec![text_part("")],
    )]);
    let mut cache = PaneCache::default();
    let _ = cache.snapshot(40, &lx);
    for index in 0..100 {
        let AssistantStepView::Part { part, .. } = &mut lx.chat.messages[0].steps[0] else {
            panic!("首个步骤应是正文块");
        };
        part.content.push_str(&format!("第 {index} 行\n"));
        let _ = cache.snapshot(40, &lx);
    }
    assert_eq!(cache.block_count(), 1, "流式块只能占一个槽位");
}

/// 鼠标命中读取已就绪快照：内容已变也不在事件回调里同步重排。
#[test]
fn ready_snapshot_does_not_rebuild() {
    let mut lx = lx_with(vec![message(
        "a1",
        "assistant",
        "streaming",
        vec![text_part("回答")],
    )]);
    let mut cache = PaneCache::default();
    let first = cache.snapshot(40, &lx);
    let AssistantStepView::Part { part, .. } = &mut lx.chat.messages[0].steps[0] else {
        panic!("首个步骤应是正文块");
    };
    part.content.push_str("，继续输出");
    let ready = cache.snapshot_ready_source(40, HistorySource::from(&lx));
    assert_eq!(cache.builds(), 1, "就绪快照不得触发重建");
    assert!(Arc::ptr_eq(&first, &ready), "返回同一份已就绪快照");
}

/// 滚离底部且流式消息整块在视口下方：窗口内的增量合并，不重排几何。
#[test]
fn offscreen_stream_coalesces_within_window() {
    let body = (0..30)
        .map(|index| format!("历史行 {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut lx = lx_with(vec![
        message("m1", "assistant", "complete", vec![text_part(&body)]),
        message("a1", "assistant", "streaming", vec![text_part("回答")]),
    ]);
    lx.chat.follow_bottom = false;
    lx.chat.history_scroll = 0;
    let area = Rect::new(0, 0, 40, 10);
    let mut cache = PaneCache::default();
    let _ = view(area, &lx, &mut cache);
    let builds = cache.builds();
    cache.set_offscreen_coalesce(Duration::from_secs(3_600));

    let AssistantStepView::Part { part, .. } = &mut lx.chat.messages[1].steps[0] else {
        panic!("末条消息应是正文块");
    };
    part.content.push_str("\n屏幕外的流式增量");
    let _ = view(area, &lx, &mut cache);
    assert_eq!(cache.builds(), builds, "屏幕外流式必须按窗口合并");

    // 其他消息变化（非流式尾部）不受合并影响。
    lx.chat.messages[0].sequence += 1;
    let _ = view(area, &lx, &mut cache);
    assert!(cache.builds() > builds, "非流式尾部变化必须立即重建");
}

/// 末条流式消息仍在视口内：不建立屏幕外合并基线，也不多算一次 non-stream 指纹。
#[test]
fn visible_streaming_tail_skips_non_stream_signature() {
    let mut lx = lx_with(vec![
        message("m1", "assistant", "complete", vec![text_part("visible")]),
        message("a1", "assistant", "streaming", vec![text_part("tail")]),
    ]);
    lx.chat.follow_bottom = false;
    lx.chat.history_scroll = 0;
    let area = Rect::new(0, 0, 40, 20);
    let mut cache = PaneCache::default();
    cache.set_offscreen_coalesce(Duration::from_secs(3_600));
    let _ = view(area, &lx, &mut cache);
    assert_eq!(
        cache.snapshot_non_stream, None,
        "末条仍在视口内时不应建立 non-stream 基线"
    );
    let builds = cache.builds();
    let evals = cache.signature_evaluations();

    let AssistantStepView::Part { part, .. } = &mut lx.chat.messages[1].steps[0] else {
        panic!("末条消息应是正文块");
    };
    part.content.push_str("\n可见增量");
    let _ = view(area, &lx, &mut cache);
    assert_eq!(cache.builds(), builds + 1, "可见增量必须重建");
    assert_eq!(
        cache.signature_evaluations(),
        evals + 1,
        "可见增量只需全量指纹，不能先白算 non-stream"
    );
}

/// 贴底构建时没有 non-stream 基线：滚离后首次增量必须先重建一次，再进入合并。
#[test]
fn offscreen_coalescing_builds_baseline_after_scrolling_away() {
    let body = (0..30)
        .map(|index| format!("历史行 {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut lx = lx_with(vec![
        message("m1", "assistant", "complete", vec![text_part(&body)]),
        message("a1", "assistant", "streaming", vec![text_part("回答")]),
    ]);
    let area = Rect::new(0, 0, 40, 10);
    let mut cache = PaneCache::default();
    let _ = view(area, &lx, &mut cache);
    let builds = cache.builds();
    assert_eq!(cache.snapshot_non_stream, None, "贴底构建不建立基线");

    // 滚离底部：下一次尾部增量必须重建并补基线。
    lx.chat.follow_bottom = false;
    lx.chat.history_scroll = 0;
    cache.set_offscreen_coalesce(Duration::from_secs(3_600));
    let AssistantStepView::Part { part, .. } = &mut lx.chat.messages[1].steps[0] else {
        panic!("末条消息应是正文块");
    };
    part.content.push_str("\n屏幕外的第一段增量");
    let _ = view(area, &lx, &mut cache);
    assert_eq!(cache.builds(), builds + 1, "基线缺失时先正常重建一次");
    assert!(cache.snapshot_non_stream.is_some(), "重建后补上基线");

    // 基线建立后：窗口内继续合并。
    let builds = cache.builds();
    let AssistantStepView::Part { part, .. } = &mut lx.chat.messages[1].steps[0] else {
        panic!("末条消息应是正文块");
    };
    part.content.push_str("\n屏幕外的第二段增量");
    let _ = view(area, &lx, &mut cache);
    assert_eq!(cache.builds(), builds, "基线建立后按窗口合并");
}

/// 选区几何（滚轮/拖拽选区每帧调用）必须读取就绪快照。
#[test]
fn selection_geometry_reads_ready_snapshot() {
    let mut lx = lx_with(vec![message(
        "a1",
        "assistant",
        "streaming",
        vec![text_part("回答")],
    )]);
    let area = Rect::new(0, 0, 40, 20);
    let mut cache = PaneCache::default();
    let _ = crate::ui::main_content::lx::content_geom(area, &lx, &mut cache).expect("选区几何");
    let builds = cache.builds();
    let AssistantStepView::Part { part, .. } = &mut lx.chat.messages[0].steps[0] else {
        panic!("首个步骤应是正文块");
    };
    part.content.push_str("\n继续输出，内容变长");
    let _ = crate::ui::main_content::lx::content_geom(area, &lx, &mut cache).expect("选区几何");
    assert_eq!(cache.builds(), builds, "选区几何必须读取就绪快照");
}

/// 合并组头块槽位（`GROUP_HEADER_SLOT_BASE - first_step`）与调用体槽位（`step_index`）严格隔离，
/// 且组内追加同种调用时仅使组头与受影响块重建，Snapshot 行数保持一致。
#[test]
fn tool_group_header_slot_and_append_invalidation_keep_blocks_consistent() {
    use crate::app::state::ToolSummary;
    use crate::ui::main_content::lx::history::paint::BlockSource;

    fn read_tool(pos: i64, path: &str) -> AssistantStepView {
        AssistantStepView::Tool {
            position: pos,
            call: ToolCallView {
                call_id: format!("call-r-{pos}"),
                name: "read".into(),
                position: pos,
                arguments_json: String::new(),
                status: ToolStatus::Completed,
                summary: Some(Box::new(ToolSummary {
                    path: Some(path.into()),
                    ..ToolSummary::default()
                })),
                error: None,
                result_json: None,
                detail: None,
                model_output: None,
            },
        }
    }

    let mut msg = message("m1", "assistant", "streaming", Vec::new());
    msg.steps.push(read_tool(1, "src/a.rs"));
    msg.steps.push(read_tool(2, "src/b.rs"));
    let mut lx = lx_with(vec![msg]);
    assert!(lx.chat.toggle_summary_group("m1", "call-r-1"));
    let mut cache = PaneCache::default();

    let snap2 = cache.snapshot(60, &lx);
    let blocks2 = &snap2.entries[0].blocks;
    assert_eq!(blocks2.len(), 4, "1 个摘要组头 + 1 个组头块 + 2 个调用体块");
    assert!(matches!(
        blocks2[0].source,
        BlockSource::ToolSummaryHeader {
            first_step: 0,
            count: 2,
            expanded: true,
            ..
        }
    ));
    assert!(matches!(
        blocks2[1].source,
        BlockSource::ToolGroupHeader {
            first_step: 0,
            count: 2,
            ..
        }
    ));
    assert!(matches!(
        blocks2[3].source,
        BlockSource::ToolBody {
            step_index: 1,
            group,
            ..
        } if group.is_last()
    ));

    // 追加第 3 个同名 read：组头 count 变为 3，原 step_index=1 的 group.is_last() 变为 false。
    lx.chat.messages[0].steps.push(read_tool(3, "src/c.rs"));
    let snap3 = cache.snapshot(60, &lx);
    let blocks3 = &snap3.entries[0].blocks;
    assert_eq!(blocks3.len(), 5, "1 个摘要组头 + 1 个组头块 + 3 个调用体块");
    assert!(matches!(
        blocks3[0].source,
        BlockSource::ToolSummaryHeader {
            first_step: 0,
            count: 3,
            expanded: true,
            ..
        }
    ));
    assert!(matches!(
        blocks3[1].source,
        BlockSource::ToolGroupHeader {
            first_step: 0,
            count: 3,
            ..
        }
    ));
    assert!(matches!(
        blocks3[3].source,
        BlockSource::ToolBody {
            step_index: 1,
            group,
            ..
        } if !group.is_last()
    ));
    assert!(matches!(
        blocks3[4].source,
        BlockSource::ToolBody {
            step_index: 2,
            group,
            ..
        } if group.is_last()
    ));
}

#[test]
fn attached_tool_hooks_and_tool_hooks_expanded_invalidate_tool_and_summary_caches() {
    use crate::app::state::HookEventView;
    use crate::chat::hooks::{HookHandlerType, HookRunStatus};
    use crate::config::hooks::{HookEventName, HookSource};

    let make_hook = |id: &str, status: HookRunStatus| HookEventView {
        id: id.into(),
        sequence: 1,
        event_name: HookEventName::PreToolUse,
        event_label: "PreToolUse".into(),
        handler_type: HookHandlerType::Command,
        source: HookSource::Repo,
        source_label: "repo".into(),
        status,
        status_message: None,
        summary_text: "checked".into(),
        executed_content: "checked".into(),
        entries: Vec::new(),
        has_injected_context: false,
        visible: true,
        duration_ms: 8,
        created_at_ms: 1_000,
        message_id: Some("m1".into()),
        step_position: Some(1),
        target_summary: None,
        trigger_detail: None,
        tool_call_id: Some("call-1".into()),
    };

    let mut call = ToolCallView::new("call-1", "read", 0);
    call.status = ToolStatus::Completed;
    call.summary = Some(Box::new(ToolSummary {
        path: Some("src/lib.rs".into()),
        ..ToolSummary::default()
    }));
    let mut lx = lx_with(vec![message("m1", "assistant", "complete", Vec::new())]);
    lx.chat.messages[0]
        .steps
        .push(AssistantStepView::Tool { position: 0, call });
    assert!(lx.chat.toggle_summary_group("m1", "call-1"));

    let mut cache = PaneCache::default();
    let snap0 = cache.snapshot(60, &lx);
    let paint0 = Arc::clone(&snap0.entries[0].blocks[1].paint);
    let summary0 = Arc::clone(&snap0.entries[0].blocks[0].paint);

    // 1. 挂载正常 Hook：大折叠摘要头与工具块均立即失效重建
    lx.chat.messages[0].upsert_hook(1, make_hook("hk-1", HookRunStatus::Completed));
    let snap1 = cache.snapshot(60, &lx);
    assert!(!Arc::ptr_eq(&summary0, &snap1.entries[0].blocks[0].paint));
    assert!(!Arc::ptr_eq(&paint0, &snap1.entries[0].blocks[1].paint));
    let builds_after_hook = cache.builds();

    // 2. 切换 tool_hooks_expanded：工具块失效且总行数增加
    assert!(lx.hooks.toggle_tool_hooks("call-1"));
    let snap2 = cache.snapshot(60, &lx);
    assert!(cache.builds() > builds_after_hook);
    assert!(snap2.total_rows > snap1.total_rows);
    assert!(!Arc::ptr_eq(
        &snap1.entries[0].blocks[1].paint,
        &snap2.entries[0].blocks[1].paint
    ));
}
