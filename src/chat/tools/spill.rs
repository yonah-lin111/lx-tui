//! 第 1 层上下文治理：超大工具输出落盘 + 头尾预览。
//!
//! 单次工具输出超过 [`TOOL_OUTPUT_SPILL_THRESHOLD_BYTES`]（20 KiB）时，将全文写入会话隔离的
//! `~/.lx-t(-dev)/tool-outputs/<session_id>/<call_id>.txt`，模型仅接收头 2 KiB + 尾 2 KiB 预览与路径，
//! 需要细节时可用 `read`（offset/limit）或 `search` 精准回查。

use std::path::Path;

/// 触发落盘的字节阈值（20 KiB）。
pub const TOOL_OUTPUT_SPILL_THRESHOLD_BYTES: usize = 20 * 1024;
/// 预览头部最大字节数（2 KiB）。
const SPILL_HEAD_BYTES: usize = 2 * 1024;
/// 预览尾部最大字节数（2 KiB）。
const SPILL_TAIL_BYTES: usize = 2 * 1024;

/// 豁免落盘的工具名单：已有显式分页（`read`）或属于写/交互/控制/元数据检索工具。
pub fn is_spill_exempt(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "read"
            | "edit"
            | "write"
            | "apply_patch"
            | "update_plan"
            | "ask"
            | "ask_async"
            | "enter_plan"
            | "request_build"
            | "change_directory"
            | "mcp_search"
    )
}

/// 仅落盘原始大输出并返回文件路径（供 `exec_command` 等内部经 `rtk` 预截断的工具保留完整可回查副本）。
pub fn spill_raw_output(
    session_id: &str,
    call_id: &str,
    raw_content: &str,
) -> Option<std::path::PathBuf> {
    if raw_content.len() <= TOOL_OUTPUT_SPILL_THRESHOLD_BYTES || session_id.trim().is_empty() {
        return None;
    }
    let path = crate::platform::tool_output_file_path(session_id, call_id).ok()?;
    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return None;
    }
    std::fs::write(&path, raw_content).ok()?;
    Some(path)
}

/// 若 `content` 超过 20 KiB 且工具不豁免，将全文落盘并返回英文头尾预览文本；
/// 否则返回 `None`（调用方保留原内容）。磁盘写入失败时优雅降级返回 `None`。
pub fn spill_if_oversized(
    session_id: &str,
    call_id: &str,
    tool_name: &str,
    content: &str,
) -> Option<String> {
    if is_spill_exempt(tool_name)
        || content.len() <= TOOL_OUTPUT_SPILL_THRESHOLD_BYTES
        || session_id.trim().is_empty()
    {
        return None;
    }
    let path = match crate::platform::tool_output_file_path(session_id, call_id) {
        Ok(p) => p,
        Err(err) => {
            tracing::warn!(
                target: "lx::agent::tool",
                session = %session_id,
                call_id = %call_id,
                error = %err,
                "failed to resolve tool output spill path; falling back to inline truncation"
            );
            return None;
        }
    };
    spill_to_path(&path, content)
}

pub(crate) fn spill_to_path(path: &Path, content: &str) -> Option<String> {
    if let Some(parent) = path.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        tracing::warn!(
            target: "lx::agent::tool",
            path = %parent.display(),
            error = %err,
            "failed to create tool output spill directory"
        );
        return None;
    }
    if let Err(err) = std::fs::write(path, content) {
        tracing::warn!(
            target: "lx::agent::tool",
            path = %path.display(),
            error = %err,
            "failed to write spilled tool output"
        );
        return None;
    }
    Some(format_spilled_preview(path, content))
}

/// 构造确定性英文头尾预览（UTF-8 字符边界安全，优先在换行处截断）。
pub(crate) fn format_spilled_preview(path: &Path, content: &str) -> String {
    let total_bytes = content.len();
    let total_lines = content.lines().count();
    let head = take_head_utf8(content, SPILL_HEAD_BYTES);
    let tail = take_tail_utf8(content, SPILL_TAIL_BYTES);
    let omitted_bytes = total_bytes.saturating_sub(head.len() + tail.len());
    format!(
        "[Output too large for inline context: {total_bytes} bytes ({total_lines} lines). Full output saved to: {} — use `read` with offset/limit or `search` on that file to inspect specific sections.]\n\n\
         --- Head preview ---\n\
         {head}\n\n\
         ... [{omitted_bytes} bytes omitted] ...\n\n\
         --- Tail preview ---\n\
         {tail}",
        path.display()
    )
}

fn take_head_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let slice = &text[..end];
    if let Some(nl) = slice.rfind('\n')
        && nl >= max_bytes / 2
    {
        return &slice[..nl];
    }
    slice
}

fn take_tail_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut start = text.len().saturating_sub(max_bytes);
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    let slice = &text[start..];
    if let Some(nl) = slice.find('\n')
        && nl + 1 < slice.len()
        && slice.len() - (nl + 1) >= max_bytes / 2
    {
        return &slice[nl + 1..];
    }
    slice
}

#[cfg(test)]
mod tests;
