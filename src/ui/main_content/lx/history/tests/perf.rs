//! 历史滚动性能回归（`#[ignore]`，只在 release 下手动跑）。
//!
//! 验收口径（`docs/feature/lx-history-perf/design.md` §0）：1000 条消息量级、约 10 万
//! 渲染行、200×50 视口；滚轮/拖滚动条时单帧 `layout + render` 的 P95 ≤ 16ms。
//!
//! ```
//! cargo test --release -- --ignored perf_lx_history
//! ```

use std::time::{Duration, Instant};

use ratatui::layout::Rect;

use super::*;
use crate::app::state::{
    CardSection, CommandView, DiffHunkView, DiffLineView, FileChangeView, FileDiffDetailView,
    FileDiffView, ProcessStateView, ToolCallView, ToolDetailView, ToolStatus, ToolSummary,
};
use crate::chat::tools::{DiffLineKind, FileChangeKind};

/// 每条正文块的行数；乘以消息数用来逼近 10 万渲染行。
const BODY_LINES: usize = 125;
/// 单帧预算（60fps）。
const FRAME_BUDGET: Duration = Duration::from_millis(16);
/// 采样的帧数。
const FRAMES: usize = 120;
/// 每条 assistant 消息里的工具调用数（`read` + `exec_command` 各一次）。
const TOOLS_PER_MESSAGE: usize = 2;

/// 一段带中英文与标点的正文（逼真的折行与 markdown 解析成本）。
fn body(tag: usize) -> String {
    body_lines(tag, BODY_LINES)
}

fn body_lines(tag: usize, lines: usize) -> String {
    (0..lines)
        .map(|line| {
            format!("第 {tag} 条消息第 {line} 行：mixed 中英文 content，含标点与数字 123。")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 完成态的 `read` 卡片：两行摘要，走 `BlockPaint::Legacy`（每次绘制重新排版）。
fn read_step(position: i64) -> AssistantStepView {
    AssistantStepView::Tool {
        position,
        call: ToolCallView {
            call_id: format!("call-read-{position}"),
            name: "read".into(),
            position,
            arguments_json: String::new(),
            status: ToolStatus::Completed,
            summary: Some(Box::new(ToolSummary {
                path: Some("src/ui/main_content/lx/history/paint.rs".into()),
                range: Some((12, 40)),
                read_lines: Some(29),
                ..ToolSummary::default()
            })),
            error: None,
            result_json: None,
            detail: None,
            model_output: None,
        },
    }
}

/// 完成态的 `exec_command` 卡片：参数区 + 折叠输出预览（同样走 Legacy）。
fn command_step(position: i64) -> AssistantStepView {
    let output_tail: String = (0..12)
        .map(|line| format!("test result line {line}: ok"))
        .collect::<Vec<_>>()
        .join("\n");
    AssistantStepView::Tool {
        position,
        call: ToolCallView {
            call_id: format!("call-command-{position}"),
            name: "exec_command".into(),
            position,
            arguments_json: String::new(),
            status: ToolStatus::Completed,
            summary: Some(Box::new(ToolSummary::default())),
            error: None,
            result_json: None,
            detail: Some(Box::new(ToolDetailView::Command(CommandView {
                process_session_id: None,
                command: "cargo test --lib history".into(),
                cwd: "/repo".into(),
                tty: false,
                duration_ms: None,
                state: ProcessStateView::Exited { code: Some(0) },
                output_preview: Vec::new(),
                truncated: false,
                dropped_bytes: 0,
                output_tail,
                started_at_ms: None,
                ended_at_ms: None,
            }))),
            model_output: None,
        },
    }
}

/// 构造压力会话：用户/助手交替；助手带一段 thinking 与两个工具调用。
///
/// 工具卡片是**唯一没进二级内容缓存**的块（`BlockPaint::Legacy`），
/// 只压满正文与思考量出来的 P95 不能代表真实会话，所以这里必须带上它们。
fn history(messages: usize) -> Lx {
    let mut out = Vec::with_capacity(messages);
    for index in 0..messages {
        let role = if index % 2 == 0 { "user" } else { "assistant" };
        let mut parts = vec![text_part(&body(index))];
        if role == "assistant" {
            parts.push(reasoning_part("先看看现有实现的排版口径"));
        }
        let mut card = message(role, "complete", parts);
        if role == "assistant" {
            for offset in 0..TOOLS_PER_MESSAGE {
                let position = card.next_position();
                card.steps.push(if offset == 0 {
                    read_step(position)
                } else {
                    command_step(position)
                });
            }
        }
        out.push(card);
    }
    lx_with(out)
}

/// 验收夹具：300 条消息 / 4 工具每助手（600 次调用）/ ≥3 万渲染行，
/// 其中一条命令结果约 500KB。用于验证「真实会话规模」而非 1400 条压力上限。
fn realistic_history() -> Lx {
    let mut out = Vec::with_capacity(300);
    for index in 0..300 {
        let role = if index % 2 == 0 { "user" } else { "assistant" };
        let lines = if role == "assistant" { 180 } else { 20 };
        let mut card = message(role, "complete", vec![text_part(&body_lines(index, lines))]);
        if role == "assistant" {
            for offset in 0..4 {
                let position = card.next_position();
                let mut step = if offset % 2 == 0 {
                    read_step(position)
                } else {
                    command_step(position)
                };
                // 第一条助手消息里的命令带 500KB 输出：逼真的大结果指纹/卡片成本。
                if index == 1
                    && offset == 1
                    && let AssistantStepView::Tool { call, .. } = &mut step
                    && let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut()
                {
                    view.output_tail = (0..10_000)
                        .map(|line| {
                            format!("bulk line {line:05}: payload payload payload payload payload")
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                }
                card.steps.push(step);
            }
        }
        out.push(card);
    }
    // 验收要求末条处于流式中：否则 `skip_streaming_tail`/流式重建路径没有被覆盖。
    if let Some(last) = out.last_mut() {
        last.status = "streaming".into();
    }
    lx_with(out)
}

/// 300 条 / 600 工具 / 3 万行的验收夹具：模拟事件循环一帧内
/// `resolve(view) + build_chat(view) + render` 三次取快照，验证
/// 单帧 P95 ≤16ms 且同一输入代只重建一次。
#[test]
#[ignore = "性能回归：cargo test -- --ignored perf_lx_history_realistic"]
fn perf_lx_history_realistic() {
    let mut lx = realistic_history();
    let area = Rect::new(0, 0, 200, 50);
    let mut render_cache = crate::ui::RenderCache::default();
    let pane = crate::tiling::PaneId::alloc();
    let mut grid = Grid::new(area);

    let cold = Instant::now();
    let total = {
        render_cache.prepare_frame();
        let cache = render_cache.pane(pane);
        view(area, &lx, cache).total_rows
    };
    let cold_elapsed = cold.elapsed();
    assert!(total >= 30_000, "验收夹具应 ≥3 万渲染行，实际 {total}");
    let big = lx
        .chat
        .messages
        .iter()
        .flat_map(|message| &message.steps)
        .find_map(|step| {
            let AssistantStepView::Tool { call, .. } = step else {
                return None;
            };
            let Some(ToolDetailView::Command(view)) = call.detail.as_deref() else {
                return None;
            };
            (view.output_tail.len() >= 500_000).then_some(view.output_tail.len())
        })
        .expect("夹具必须包含一条 ≥500KB 的工具结果");
    render_cache.begin_frame();
    let _ = render(&mut grid, area, &lx, 0, render_cache.pane(pane));
    render_cache.finish_frame();
    let builds_after_cold = render_cache.pane(pane).builds();
    let evals_after_cold = render_cache.pane(pane).signature_evaluations();

    let max_top = total.saturating_sub(usize::from(area.height)).max(1);
    let mut scroll_samples = Vec::with_capacity(FRAMES);
    for frame in 0..FRAMES {
        lx.chat.follow_bottom = false;
        lx.chat.history_scroll = (frame * 20) % max_top;
        // 生产顺序：prepare → resolve(view) → build_chat(view) → begin → draw(render) → finish。
        render_cache.prepare_frame();
        let started = Instant::now();
        let first = {
            let cache = render_cache.pane(pane);
            view(area, &lx, cache)
        };
        let _ = {
            let cache = render_cache.pane(pane);
            view(area, &lx, cache)
        };
        render_cache.begin_frame();
        let _ = render(&mut grid, area, &lx, first.scroll, render_cache.pane(pane));
        render_cache.finish_frame();
        scroll_samples.push(started.elapsed());
    }
    assert_eq!(
        render_cache.pane(pane).builds(),
        builds_after_cold,
        "滚动帧不得重建快照（滚动不进入指纹）"
    );
    assert_eq!(
        render_cache.pane(pane).signature_evaluations() - evals_after_cold,
        FRAMES as u64,
        "滚动帧每帧只能算一次全量指纹"
    );
    let evals_after_scroll = render_cache.pane(pane).signature_evaluations();

    // 流式：每帧追加一行；贴底跟随时必须立即重建，但仍只重建一次。
    lx.chat.follow_bottom = true;
    let last = lx.chat.messages.len().saturating_sub(1);
    let mut stream_samples = Vec::with_capacity(FRAMES);
    for _ in 0..FRAMES {
        if let Some(AssistantStepView::Part { part, .. }) =
            lx.chat.messages.get_mut(last).and_then(|message| {
                message
                    .steps
                    .iter_mut()
                    .find(|step| matches!(step, AssistantStepView::Part { .. }))
            })
        {
            part.content.push_str("\n流式追加的一行");
        }
        render_cache.prepare_frame();
        let started = Instant::now();
        let first = {
            let cache = render_cache.pane(pane);
            view(area, &lx, cache)
        };
        let _ = {
            let cache = render_cache.pane(pane);
            view(area, &lx, cache)
        };
        render_cache.begin_frame();
        let _ = render(&mut grid, area, &lx, first.scroll, render_cache.pane(pane));
        render_cache.finish_frame();
        stream_samples.push(started.elapsed());
    }
    assert_eq!(
        render_cache.pane(pane).builds(),
        builds_after_cold + FRAMES as u64,
        "贴底流式每帧必须且只能重建一次"
    );
    assert_eq!(
        render_cache.pane(pane).signature_evaluations() - evals_after_scroll,
        FRAMES as u64,
        "贴底流式每帧也只算一次全量指纹"
    );

    let scroll_p95 = percentile(&mut scroll_samples, 95);
    let stream_p95 = percentile(&mut stream_samples, 95);
    assert_no_long_tasks(&scroll_samples, "realistic scroll");
    assert_no_long_tasks(&stream_samples, "realistic stream");
    let bytes = render_cache.pane(pane).bytes();
    eprintln!(
        "perf_lx_history_realistic: total_rows={total} cold={cold_elapsed:?} \
         big_result={big}B scroll_p95={scroll_p95:?} stream_p95={stream_p95:?} \
         builds={} evals={} cache_bytes={bytes}",
        render_cache.pane(pane).builds(),
        render_cache.pane(pane).signature_evaluations()
    );
    assert!(
        scroll_p95 <= FRAME_BUDGET,
        "300 条验收夹具滚动 P95 超预算：{scroll_p95:?} > {FRAME_BUDGET:?}"
    );
    assert!(
        stream_p95 <= FRAME_BUDGET,
        "300 条验收夹具流式 P95 超预算：{stream_p95:?} > {FRAME_BUDGET:?}"
    );
    assert!(
        bytes <= crate::ui::main_content::lx::history::cache::MAX_CACHED_BYTES,
        "二级缓存超上限：{bytes} 字节"
    );
}

/// 第 `percent` 百分位（采样先排序）。
fn percentile(samples: &mut [Duration], percent: usize) -> Duration {
    samples.sort_unstable();
    let index = samples.len().saturating_sub(1) * percent / 100;
    samples[index]
}

/// 验收决策要求滚动/流式帧没有 >50ms 长任务；P95 会掩盖单帧尖峰。
fn assert_no_long_tasks(samples: &[Duration], label: &str) {
    let max = samples.iter().copied().max().unwrap_or_default();
    assert!(
        max <= Duration::from_millis(50),
        "{label} 出现 >50ms 长任务：{max:?}"
    );
}

/// 热缓存下的连续滚动：帧内只应做「按视口挑块 + 画视口内的行」。
#[test]
#[ignore = "性能回归：cargo test --release -- --ignored perf_lx_history"]
fn perf_lx_history() {
    let mut lx = history(1400);
    let area = Rect::new(0, 0, 200, 50);
    let mut cache = PaneCache::default();
    let mut grid = Grid::new(area);

    let cold = Instant::now();
    let total = layout(area, &lx, &mut cache).total_rows;
    let cold_elapsed = cold.elapsed();
    assert!(total > 90_000, "压力会话应有约 10 万行，实际 {total}");

    // 预热：先画一帧，让视口周边的块进缓存。
    let _ = render(&mut grid, area, &lx, 0, &mut cache);
    let max_top = total.saturating_sub(usize::from(area.height)).max(1);

    let mut scroll_samples = Vec::with_capacity(FRAMES);
    for frame in 0..FRAMES {
        cache.advance_frame();
        let scroll = (frame * 20) % max_top;
        let started = Instant::now();
        let _ = layout(area, &lx, &mut cache);
        let _ = render(&mut grid, area, &lx, scroll, &mut cache);
        scroll_samples.push(started.elapsed());
    }

    // 流式追加：每帧给最后一条消息补一行，只有该块重排。
    let last = lx.chat.messages.len().saturating_sub(1);
    let mut stream_samples = Vec::with_capacity(FRAMES);
    for _ in 0..FRAMES {
        if let Some(AssistantStepView::Part { part, .. }) =
            lx.chat.messages.get_mut(last).and_then(|message| {
                message
                    .steps
                    .iter_mut()
                    .find(|step| matches!(step, AssistantStepView::Part { .. }))
            })
        {
            part.content.push_str("\n流式追加的一行");
        }
        cache.advance_frame();
        let started = Instant::now();
        let _ = layout(area, &lx, &mut cache);
        let _ = render(&mut grid, area, &lx, max_top, &mut cache);
        stream_samples.push(started.elapsed());
    }

    let scroll_p95 = percentile(&mut scroll_samples, 95);
    let stream_p95 = percentile(&mut stream_samples, 95);
    assert_no_long_tasks(&scroll_samples, "perf_lx_history scroll");
    assert_no_long_tasks(&stream_samples, "perf_lx_history stream");
    let bytes = cache.bytes();

    eprintln!(
        "perf_lx_history: total_rows={total} cold={cold_elapsed:?} scroll_p95={scroll_p95:?} \
         stream_p95={stream_p95:?} cache_bytes={bytes}"
    );

    assert!(
        scroll_p95 <= FRAME_BUDGET,
        "热缓存滚动 P95 超预算：{scroll_p95:?} > {FRAME_BUDGET:?}"
    );
    assert!(
        stream_p95 <= FRAME_BUDGET,
        "流式追加 P95 超预算：{stream_p95:?} > {FRAME_BUDGET:?}"
    );
    assert!(
        bytes <= crate::ui::main_content::lx::history::cache::MAX_CACHED_BYTES,
        "二级缓存超上限：{bytes} 字节"
    );
}

/// 展开的大文件差异：2000 行，滚动其内部时的单帧成本。
///
/// 工具卡片仍走 `BlockPaint::Legacy`（行数已缓存、正文每次绘制重建）；命令输出
/// 展开上限 24 行（`DETAIL_MAX_ROWS`），所以最坏场景是展开的差异卡片。这条用例
/// 量的是「工具卡片尚未接入二级内容缓存」还差多少。
#[test]
#[ignore = "性能回归：cargo test --release -- --ignored perf_lx_history"]
fn perf_lx_history_expanded_diff() {
    let hunks: Vec<DiffHunkView> = (0..100)
        .map(|hunk| DiffHunkView {
            lines: (0..20)
                .map(|line| DiffLineView {
                    kind: DiffLineKind::Context,
                    old_line: Some(hunk * 20 + line),
                    new_line: Some(hunk * 20 + line),
                    text: format!("context line {hunk}-{line} with some source code text"),
                    no_final_newline: false,
                })
                .collect(),
        })
        .collect();
    let mut card = message("assistant", "complete", vec![text_part("改一下文件")]);
    let mut call = ToolCallView::new("call-diff", "edit_file", 0);
    call.status = ToolStatus::Completed;
    call.summary = Some(Box::new(ToolSummary::default()));
    call.detail = Some(Box::new(ToolDetailView::File(FileDiffDetailView {
        files: vec![FileChangeView {
            path: "src/big.rs".into(),
            to: None,
            kind: FileChangeKind::Updated,
            added: Some(2000),
            removed: Some(0),
            counts_known: true,
            simplified: false,
            diff: Some(FileDiffView::Complete {
                hunks,
                simplified: false,
            }),
        }],
        files_total: 1,
        added: Some(2000),
        removed: Some(0),
        simplified: false,
        omitted_files: 0,
        single: false,
    })));
    card.steps.push(AssistantStepView::Tool {
        position: card.next_position(),
        call,
    });
    let (id, slot) = (card.id.clone(), "call-diff".to_string());
    let mut lx = lx_with(vec![
        message("user", "complete", vec![text_part("开始")]),
        card,
    ]);
    // 展开文件差异卡（整卡展开，section = Body）。
    lx.chat
        .detail_expanded
        .push((id, slot, CardSection::Body, true));

    let area = Rect::new(0, 0, 200, 50);
    let mut cache = PaneCache::default();
    let mut grid = Grid::new(area);
    let total = layout(area, &lx, &mut cache).total_rows;
    assert!(total > 2000, "展开的差异应占数千行，实际 {total}");

    let mut samples = Vec::with_capacity(FRAMES);
    for frame in 0..FRAMES {
        cache.advance_frame();
        let max_top = total.saturating_sub(usize::from(area.height)).max(1);
        let scroll = (frame * 20) % max_top;
        let started = Instant::now();
        let _ = layout(area, &lx, &mut cache);
        let _ = render(&mut grid, area, &lx, scroll, &mut cache);
        samples.push(started.elapsed());
    }
    let p95 = percentile(&mut samples, 95);
    assert_no_long_tasks(&samples, "expanded diff");
    eprintln!("perf_lx_history_expanded_diff: total_rows={total} p95={p95:?}");
    assert!(
        p95 <= FRAME_BUDGET,
        "展开的大差异滚动 P95 超预算：{p95:?} > {FRAME_BUDGET:?}"
    );
}

/// 长思考 + 长正文流式：思考阶段 0 重建，正文阶段只重排尾部。
///
/// 思考 500 帧（30,000 字符）与正文 300 帧（1,500 行，含围栏代码块/表格）交错
/// 模拟滚轮与滚动条拖拽；思考流式期间快照重建次数必须为 0。
#[test]
#[ignore = "性能回归：cargo test --release -- --ignored perf_lx_long_thinking_and_streaming"]
fn perf_lx_long_thinking_and_streaming() {
    const THINKING_FRAMES: usize = 500;
    const THINKING_CHARS_PER_FRAME: usize = 60;
    const TEXT_FRAMES: usize = 300;
    const TEXT_LINES_PER_FRAME: usize = 5;
    const THINKING_BUDGET: Duration = Duration::from_millis(2);
    const TEXT_BUDGET: Duration = Duration::from_millis(8);

    let mut lx = history(60);
    let mut streaming = message(
        "assistant",
        "streaming",
        vec![reasoning_part(""), text_part("")],
    );
    streaming.id = "streaming-answer".into();
    lx.chat.messages.push(streaming);
    let last = lx.chat.messages.len().saturating_sub(1);

    let area = Rect::new(0, 0, 200, 50);
    let mut cache = PaneCache::default();
    let mut grid = Grid::new(area);
    let _ = layout(area, &lx, &mut cache);
    let builds_before = cache.builds();

    // 思考流式：每帧追加一段，展开状态与时间戳不进入指纹。
    let delta = "思考".repeat(THINKING_CHARS_PER_FRAME / 2);
    let mut thinking_samples = Vec::with_capacity(THINKING_FRAMES);
    for frame in 0..THINKING_FRAMES {
        if let AssistantStepView::Part { part, .. } = &mut lx.chat.messages[last].steps[0] {
            part.content.push_str(&delta);
            part.started_at_ms.get_or_insert(0);
            part.ended_at_ms = Some(frame as i64);
        }
        cache.advance_frame();
        let started = Instant::now();
        let total = layout(area, &lx, &mut cache).total_rows;
        let scroll = (frame * 3) % total.saturating_sub(usize::from(area.height)).max(1);
        let _ = render(&mut grid, area, &lx, scroll, &mut cache);
        thinking_samples.push(started.elapsed());
    }
    assert_eq!(
        cache.builds(),
        builds_before,
        "思考流式期间不得重建快照（0 次）"
    );

    // 思考完成（折叠）：只更新一次头部。
    if let AssistantStepView::Part { part, .. } = &mut lx.chat.messages[last].steps[0] {
        part.completed_at_ms = Some(THINKING_FRAMES as i64);
        part.ended_at_ms = Some(THINKING_FRAMES as i64);
    }

    // 正文流式：1,500 行，含围栏代码块与表格。
    let lines: Vec<String> = (0..TEXT_FRAMES * TEXT_LINES_PER_FRAME)
        .map(|index| match index {
            0 => "# 流式长正文".to_string(),
            40 => "```rust".to_string(),
            41..=740 => format!("    let value_{index} = {index}; // 高亮测试"),
            741 => "```".to_string(),
            760 => "| 名称 | 数值 |".to_string(),
            761 => "| --- | ---: |".to_string(),
            762..=800 => format!("| 行 | {index} |"),
            _ => format!("第 {index} 行：流式追加的正文内容，含中英文与标点。"),
        })
        .collect();
    let before_text_blocks = cache.block_count();
    let mut text_samples = Vec::with_capacity(TEXT_FRAMES);
    for frame in 0..TEXT_FRAMES {
        if let AssistantStepView::Part { part, .. } = &mut lx.chat.messages[last].steps[1] {
            part.content.push_str(
                &lines[frame * TEXT_LINES_PER_FRAME..(frame + 1) * TEXT_LINES_PER_FRAME].join("\n"),
            );
            part.content.push('\n');
        }
        cache.advance_frame();
        let started = Instant::now();
        let total = layout(area, &lx, &mut cache).total_rows;
        let max_top = total.saturating_sub(usize::from(area.height));
        let scroll = (frame * 7) % max_top.max(1);
        let _ = render(&mut grid, area, &lx, scroll, &mut cache);
        text_samples.push(started.elapsed());
    }

    let thinking_p95 = percentile(&mut thinking_samples, 95);
    let text_p95 = percentile(&mut text_samples, 95);
    assert_no_long_tasks(&thinking_samples, "thinking stream");
    assert_no_long_tasks(&text_samples, "text stream");
    let bytes = cache.bytes();
    assert!(
        cache.block_count() <= before_text_blocks,
        "流式正文不得堆积历史块槽位：{} > {before_text_blocks}",
        cache.block_count()
    );
    eprintln!(
        "perf_lx_long_thinking_and_streaming: thinking_p95={thinking_p95:?} \
         text_p95={text_p95:?} cache_bytes={bytes}"
    );
    assert!(
        thinking_p95 <= THINKING_BUDGET,
        "思考流式 P95 超预算：{thinking_p95:?} > {THINKING_BUDGET:?}"
    );
    assert!(
        text_p95 <= TEXT_BUDGET,
        "正文流式 P95 超预算：{text_p95:?} > {TEXT_BUDGET:?}"
    );
    assert!(
        bytes <= crate::ui::main_content::lx::history::cache::MAX_CACHED_BYTES,
        "二级缓存超上限：{bytes} 字节"
    );
}
