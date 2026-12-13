//! `preview` 工具卡片渲染（对齐 `subagent.rs` / `hybrid.rs` 交互：不进入大折叠、不展示原始 JSON、点击 `└─` 行跳转右侧 Preview）。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::state::ToolCallView;
use crate::ui::{style, text};

use super::super::super::Grid;
use super::super::visible_row;
use super::{Segment, header, put_segments, single_line};

/// 从 `preview` 工具调用的 `arguments_json` / `result_json` 提取可读元信息（绝不展示原始 JSON）。
struct PreviewCardMeta {
    round_index: Option<u32>,
    title: String,
    question_count: Option<usize>,
}

fn parse_meta(call: &ToolCallView) -> PreviewCardMeta {
    let mut round_index = None;
    let mut question_count = None;
    let mut title = String::new();

    if let Some(res) = call.result_json.as_deref()
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(res)
    {
        round_index = val
            .get("round_index")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u32::try_from(v).ok());
        question_count = val
            .get("question_count")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| usize::try_from(v).ok());
    }

    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&call.arguments_json) {
        if let Some(t) = val.get("title").and_then(serde_json::Value::as_str) {
            title = single_line(t, 80);
        }
        if question_count.is_none()
            && let Some(arr) = val.get("questions").and_then(serde_json::Value::as_array)
        {
            question_count = Some(arr.len());
        }
    }

    PreviewCardMeta {
        round_index,
        title,
        question_count,
    }
}

/// 返回该 `preview` 工具调用的跳转链接行（偏移 `1`，即 `└─ ...` 行）及其 `(round_index, call_id)`。
pub(in crate::ui::main_content::lx::history) fn link_row(
    call: &ToolCallView,
    width: u16,
) -> Option<(usize, Option<u32>, String)> {
    if width == 0 {
        return None;
    }
    let meta = parse_meta(call);
    Some((1, meta.round_index, call.call_id.clone()))
}

fn summary_text(call: &ToolCallView) -> String {
    let meta = parse_meta(call);
    let mut parts = Vec::new();
    if let Some(r) = meta.round_index {
        parts.push(format!("Round {r}"));
    }
    if !meta.title.is_empty() {
        parts.push(meta.title);
    }
    if let Some(n) = meta.question_count {
        let unit = if n == 1 { "question" } else { "questions" };
        parts.push(format!("{n} {unit}"));
    }
    if parts.is_empty() {
        "Preparing preview...".to_string()
    } else {
        parts.join(" · ")
    }
}

/// 固定 2 行：标题行 + `└─ Round N · Title · K questions`。
pub(super) fn rows(width: u16) -> usize {
    if width == 0 { 0 } else { 2 }
}

/// 绘制 `preview` 工具卡片（2 行，不含原始 JSON）。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    loading_frame: usize,
    animating: bool,
) {
    if rect.width == 0 {
        return;
    }
    let verb = header::verb_label(call);

    // 第 1 行：`■ Preview`（通过 `header_with_verb` 统一取色，确保方块 icon 与工具名在成功/失败/中断/取消态下严格同色）
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segs =
            header::header_with_verb(call, rect.width, loading_frame, animating, &verb, None);
        put_segments(grid, rect.x, y, rect.width, &segs);
    }
    *row_index += 1;

    // 第 2 行：`  └─ Round N · Title · K questions`（点击整行跳转右侧 Preview，同 subagent/external 交互）
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let connector = text::agent::TREE_LEAF;
        let room = usize::from(rect.width).saturating_sub(connector.width());
        let raw = summary_text(call);
        let text_part = if raw.width() > room {
            text::truncate_to_width(&raw, room)
        } else {
            raw
        };
        let segs = vec![
            Segment::new(connector, style::chat_notice_connector()),
            Segment::new(text_part, style::md_read_body()),
        ];
        put_segments(grid, rect.x, y, rect.width, &segs);
    }
    *row_index += 1;
}
