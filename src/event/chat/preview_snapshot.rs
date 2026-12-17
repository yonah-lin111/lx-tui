//! Preview 状态上下文摘要：为 `<turn_context><runtime_context>` 生成精简英文 `<previews>` 块。
//!
//! 保留所有 `pending` 轮次 + 最近一轮用户取消终态（`cancelled`，按最大 `id`）；
//! 正常提交（`submitted`）已通过 `<preview-result>` 返回给模型，不再重复注入。

use crate::db::Database;
use crate::db::preview::{PreviewItemRecord, PreviewStatus};

/// `<previews>` 块最多展示条目数。
const MAX_PREVIEW_LINES: usize = 8;
/// `<previews>` 块总字节上限。
const MAX_PREVIEW_BYTES: usize = 512;

/// 生成当前会话的英文 `<previews>` 摘要；无记录或 DB 不可用时返回 `None`。
pub(crate) fn known_preview_lines(database: Option<&Database>, session_id: &str) -> Option<String> {
    let db = database?;
    let records = db.list_preview_items(session_id).ok()?;
    format_preview_records(&records)
}

fn format_preview_records(records: &[PreviewItemRecord]) -> Option<String> {
    if records.is_empty() {
        return None;
    }
    let mut selected: Vec<&PreviewItemRecord> = records
        .iter()
        .filter(|record| record.status == PreviewStatus::Pending)
        .collect();
    if let Some(last_cancelled) = records
        .iter()
        .filter(|record| record.status == PreviewStatus::Cancelled)
        .max_by_key(|record| record.id)
    {
        selected.push(last_cancelled);
    }
    if selected.is_empty() {
        return None;
    }

    let header = "<previews>";
    let footer = "</previews>";
    let mut bytes = header.len() + footer.len() + 2;
    let mut lines = vec![header.to_string()];
    for record in selected.into_iter().take(MAX_PREVIEW_LINES) {
        let line = preview_line(record);
        let extra = line.len() + 1;
        if bytes.saturating_add(extra) > MAX_PREVIEW_BYTES {
            continue;
        }
        bytes = bytes.saturating_add(extra);
        lines.push(line);
    }
    if lines.len() == 1 {
        return None;
    }
    lines.push(footer.to_string());
    Some(lines.join("\n"))
}

fn preview_line(record: &PreviewItemRecord) -> String {
    let note = match record.status {
        PreviewStatus::Pending => "awaiting user submission",
        PreviewStatus::Submitted => "submitted; already returned via <preview-result>",
        PreviewStatus::Cancelled => "cancelled; do not wait for submission",
    };
    format!(
        "- round={} format={} status={} note=\"{}\"",
        record.round_index,
        record.format,
        record.status.as_str(),
        note
    )
}

#[cfg(test)]
mod tests;
