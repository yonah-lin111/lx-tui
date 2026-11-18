//! 历史工具结果回放上限与显式截断。

/// 单条工具结果**回放**上限（64 KiB）：超过即截断并显式标记 `…[truncated]`。
///
/// 与 G3 工具层的落库上限（1 MiB）不同口径：落库保留较完整结果，回放只有这一个上限，
/// 避免一次请求被单条历史结果撑爆；截断必须显式告知模型，不得静默省略。
pub const MAX_TOOL_RESULT_REPLAY_BYTES: usize = 64 * 1024;

/// 结果被截断时追加的显式标记（与工具层 `…[truncated]` 同一形态）。
pub(crate) const TRUNCATED_MARKER: &str = "\n…[truncated]";

/// 把单条工具结果截断到 [`MAX_TOOL_RESULT_REPLAY_BYTES`] 以内并显式标记。
///
/// 只用于**回放**（历史装配与本轮上下文累计）；不改工具层的落库结果体。
/// 截断点按 UTF-8 字符边界回退，绝不产生非法 UTF-8。
pub fn truncate_result_for_replay(content: &str) -> String {
    if content.len() <= MAX_TOOL_RESULT_REPLAY_BYTES {
        return content.to_string();
    }
    let budget = MAX_TOOL_RESULT_REPLAY_BYTES.saturating_sub(TRUNCATED_MARKER.len());
    let mut end = content.len().min(budget);
    while end > 0 && !content.is_char_boundary(end) {
        end -= 1;
    }
    let mut truncated = content[..end].to_string();
    truncated.push_str(TRUNCATED_MARKER);
    truncated
}
