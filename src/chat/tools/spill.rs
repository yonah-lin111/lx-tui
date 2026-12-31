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
    crate::chat::plan::is_todo_tool_name(tool_name)
        || matches!(
            tool_name,
            "read"
                | "edit"
                | "write"
                | "apply_patch"
                | "ask"
                | "ask_async"
                | "enter_plan"
                | "bind_plan_docs"
                | "request_build"
                | "change_directory"
                | "mcp_search"
        )
}

/// 统一落盘路径提示标记（供 `spill.rs`、`executor.rs` 与 `micro_compact.rs` 共享唯一真相源）。
pub const SPILLED_OUTPUT_MARKER: &str = "Full output saved to: ";

/// 仅落盘原始大输出并返回文件路径（供 `exec_command` / `write_stdin` 在截断前保留完整可回查副本）。
pub fn spill_raw_output(
    session_id: &str,
    call_id: &str,
    raw_content: &str,
) -> Option<std::path::PathBuf> {
    if raw_content.len() <= TOOL_OUTPUT_SPILL_THRESHOLD_BYTES || session_id.trim().is_empty() {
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
                "failed to resolve raw tool output spill path"
            );
            return None;
        }
    };
    if let Some(parent) = path.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        tracing::warn!(
            target: "lx::agent::tool",
            path = %parent.display(),
            error = %err,
            "failed to create raw tool output spill directory"
        );
        return None;
    }
    if let Err(err) = std::fs::write(&path, raw_content) {
        tracing::warn!(
            target: "lx::agent::tool",
            path = %path.display(),
            error = %err,
            "failed to write raw spilled tool output"
        );
        return None;
    }
    Some(path)
}

/// 构造附加在已截断进程输出末尾的英文落盘路径提示（复用 [`SPILLED_OUTPUT_MARKER`]）。
pub fn format_raw_spilled_note(path: &Path, raw_bytes: usize) -> String {
    format!(
        "\n[Full untruncated command output ({raw_bytes} bytes). {SPILLED_OUTPUT_MARKER}{} — use `read` with offset/limit or `search` on that file to inspect omitted lines.]",
        path.display()
    )
}

/// 从落盘预览或进程输出尾部提示中提取落盘文件路径（兼容当前统一标记与旧版进程提示）。
pub fn extract_spilled_path(content: &str) -> Option<&str> {
    let rest = content
        .split_once(SPILLED_OUTPUT_MARKER)
        .or_else(|| content.split_once("saved to: "))?
        .1;
    let end = rest
        .find(" — ")
        .or_else(|| rest.find(']'))
        .or_else(|| rest.find('\n'))
        .unwrap_or(rest.len());
    let path = rest[..end].trim();
    (!path.is_empty()).then_some(path)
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

/// 预览中段关键诊断最大字节数（1.5 KiB）。
const SPILL_DIAGNOSTIC_BYTES: usize = 1536;
/// 预览中段关键诊断最多保留行数。
const SPILL_DIAGNOSTIC_MAX_LINES: usize = 16;

/// 构造确定性英文头尾预览（UTF-8 字符边界安全，优先在换行处截断，并从被省略中段提取关键错误诊断）。
pub fn format_spilled_preview(path: &Path, content: &str) -> String {
    let total_bytes = content.len();
    let total_lines = content.lines().count();
    let head = take_head_utf8(content, SPILL_HEAD_BYTES);
    let tail = take_tail_utf8(content, SPILL_TAIL_BYTES);
    let omitted_bytes = total_bytes.saturating_sub(head.len() + tail.len());
    let middle_start = head.len();
    let middle_end = total_bytes.saturating_sub(tail.len());
    let diagnostics = if middle_end > middle_start {
        extract_middle_diagnostics(&content[middle_start..middle_end])
    } else {
        None
    };
    let middle_section = match diagnostics {
        Some(diag) => format!(
            "... [{omitted_bytes} bytes omitted] ...\n\n\
             --- Key diagnostics from omitted middle ---\n\
             {diag}"
        ),
        None => format!("... [{omitted_bytes} bytes omitted] ..."),
    };
    format!(
        "[Output too large for inline context: {total_bytes} bytes ({total_lines} lines). {SPILLED_OUTPUT_MARKER}{} — use `read` with offset/limit or `search` on that file to inspect specific sections.]\n\n\
         --- Head preview ---\n\
         {head}\n\n\
         {middle_section}\n\n\
         --- Tail preview ---\n\
         {tail}",
        path.display()
    )
}

/// 从被省略的中段输出中提取高信号错误/失败诊断行（分级优先保留错误与失败，去重相邻重复行，受行数与 UTF-8 字节上限约束）。
fn extract_middle_diagnostics(middle: &str) -> Option<String> {
    let mut high_priority: Vec<&str> = Vec::new();
    let mut low_priority: Vec<&str> = Vec::new();
    for line in middle.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if is_high_priority_diagnostic_line(trimmed) {
            if high_priority.last().copied() != Some(trimmed) {
                high_priority.push(trimmed);
            }
        } else if is_low_priority_diagnostic_line(trimmed)
            && low_priority.last().copied() != Some(trimmed)
        {
            low_priority.push(trimmed);
        }
    }
    let mut out = String::new();
    for trimmed in high_priority
        .into_iter()
        .chain(low_priority)
        .take(SPILL_DIAGNOSTIC_MAX_LINES)
    {
        let clipped = if trimmed.len() > 240 {
            format!("{}…", take_head_utf8(trimmed, 237))
        } else {
            trimmed.to_string()
        };
        let needed = clipped.len() + usize::from(!out.is_empty());
        if out.len() + needed > SPILL_DIAGNOSTIC_BYTES {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&clipped);
    }
    if out.is_empty() { None } else { Some(out) }
}

fn is_high_priority_diagnostic_line(line: &str) -> bool {
    line.contains("error[E")
        || line.starts_with("error:")
        || line.contains("FAILED")
        || line.contains("panicked at")
        || line.starts_with("thread '")
        || line.contains("assertion ")
}

fn is_low_priority_diagnostic_line(line: &str) -> bool {
    line.starts_with("test result:")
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
