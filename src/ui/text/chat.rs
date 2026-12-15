//! lx 聊天输入框相关的动态提示文案拼接。
//!
//! 只有**需要拼串**的少数几条放这里，纯字面量常量仍在 `ui/text.rs` 的
//! `LX_CHAT_*` 区（那里贴着 1000 行上限，新增拼串逻辑挪进本模块）。

use std::borrow::Cow;

use unicode_width::UnicodeWidthStr;

/// lx 输入框上方聊天栏的兜底 loading 文案（没有可展示的任务或阶段）。
pub const LOADING_LABEL: &str = "Working...";
/// 当前 assistant 仍有**开放**思考块时的阶段文案。
pub const THINKING_LABEL: &str = "Thinking...";
/// 当前 assistant 有已进入调度/执行中的工具时的阶段文案。
pub const RUNNING_TOOLS_LABEL: &str = "Running tools...";
/// 主轮次已 idle、但子 agent 仍在运行时的阶段文案。
pub const WAITING_AGENTS_LABEL: &str = "Waiting for agents...";
/// `/compact` 正在执行时的阶段文案（摘要请求没有流式输出，需要自带进度反馈）。
pub const COMPACTING_LABEL: &str = "Compacting context...";
/// `/report` 正在执行时的阶段文案。
pub const REPORTING_LABEL: &str = "Generating report...";
/// 当前 assistant 正在联网搜索、但查询词还没解析出来时的阶段文案。
pub const SEARCHING_WEB_LABEL: &str = "Searching the web...";
/// 联网搜索阶段文案的前缀（后面接带引号的查询词）。
const SEARCHING_WEB_PREFIX: &str = "Searching the web: ";

/// `/resume` 分组头文案（复用 `/model` 分组头样式）。
pub const LX_HISTORY_SECTION_FAVORITES: &str = "Favorites";
pub const LX_HISTORY_SECTION_RECENT: &str = "Recent";
/// `/resume` 远端会话（AiWeb）底边快捷键提示（无收藏快捷键）。
pub const LX_HISTORY_PANEL_FOOTER_REMOTE: &str =
    "↑↓ select · ↵ open · ^c copy · ⇧↵ edit · esc close";
/// `/resume` 运行中会话 Braille 旋转帧（10 帧，每 100ms 步进，全单宽非 PUA）。
pub const SESSION_RUNNING_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
/// `/resume` 状态槽阻塞标记：待沙箱审批 / 待回答提问（单宽非 PUA）。
pub const SESSION_ATTENTION_APPROVAL: &str = "!";
pub const SESSION_ATTENTION_INPUT: &str = "?";
/// `/resume` 收藏星标字形（单宽非 PUA）。
pub const SESSION_FAVORITE_STAR: &str = "★";
/// Daemon 版本漂移非侵入式提示。
pub const LX_DAEMON_VERSION_DRIFT_TOAST: &str =
    "Connected to previous daemon version; will upgrade when active tasks finish";

/// 后台会话等待沙箱审批时的窗格内提示文案。
pub fn daemon_attention_approval_toast(title: &str) -> String {
    let short = crate::ui::text::truncate_to_width(title.trim(), 32);
    if short.is_empty() {
        "Background session needs approval".to_string()
    } else {
        format!("Session \"{short}\" needs approval")
    }
}

/// 后台会话等待用户输入（`ask`）时的窗格内提示文案。
pub fn daemon_attention_input_toast(title: &str) -> String {
    let short = crate::ui::text::truncate_to_width(title.trim(), 32);
    if short.is_empty() {
        "Background session needs input".to_string()
    } else {
        format!("Session \"{short}\" needs input")
    }
}

/// 联网搜索阶段文案：`Searching the web: "query"`。
///
/// `extra` 是同一次调用里第一条之外的查询条数（批量检索时让用户知道还有几路在跑）。
pub fn searching_web_query_label(query: &str, extra: usize) -> String {
    if extra > 0 {
        format!("{SEARCHING_WEB_PREFIX}\"{query}\" (+{extra} more)")
    } else {
        format!("{SEARCHING_WEB_PREFIX}\"{query}\"")
    }
}

/// 流式请求退避重试中的加载行文案（对齐 Codex：`Reconnecting... k/N`；429 限流提示繁忙）。
pub fn reconnecting_label(attempt: u32, max_attempts: u32, code: &str, delay_ms: u64) -> String {
    let base = if is_rate_limit_code(code) {
        format!("Server is busy, reconnecting {attempt}/{max_attempts}")
    } else {
        format!("Reconnecting... {attempt}/{max_attempts}")
    };
    if delay_ms >= 2_000 {
        let secs = delay_ms.div_ceil(1_000);
        format!("{base} ({secs}s)")
    } else {
        base
    }
}

fn is_rate_limit_code(code: &str) -> bool {
    code.strip_prefix("http ")
        .and_then(|rest| rest.split_whitespace().next())
        == Some("429")
}

/// 计划步骤原文 → 状态栏**单行**文案。
///
/// 计划原文由模型给出，可能含换行、Tab、CR、ESC 或其他控制字符：这里把控制字符与
/// 各类空白一律当作空格，连续空白折叠成一个、去首尾空白。**只净化展示副本**，
/// 不改计划、工具结果或数据库。零宽字符本身不占列；净化后没有任何可见列时回退
/// [`LOADING_LABEL`]，避免整行只剩看不见的动画。
pub fn single_line_label(raw: &str) -> Cow<'_, str> {
    if needs_single_line(raw) {
        let mut clean = String::with_capacity(raw.len());
        for chunk in raw.split(|ch: char| ch.is_control() || ch.is_whitespace()) {
            if chunk.is_empty() {
                continue;
            }
            if !clean.is_empty() {
                clean.push(' ');
            }
            clean.push_str(chunk);
        }
        return if clean.width() > 0 {
            Cow::Owned(clean)
        } else {
            Cow::Borrowed(LOADING_LABEL)
        };
    }
    if raw.width() > 0 {
        Cow::Borrowed(raw)
    } else {
        Cow::Borrowed(LOADING_LABEL)
    }
}

/// 原文是否需要单行净化（否则可直接借用，省掉每帧一次分配）。
fn needs_single_line(raw: &str) -> bool {
    raw.contains("  ")
        || raw.starts_with(' ')
        || raw.ends_with(' ')
        || raw
            .chars()
            .any(|ch| ch.is_control() || (ch.is_whitespace() && ch != ' '))
}
/// loading 文案右侧的括号统计：`(2s · ↓320 tok)`。
///
/// 用户要求：
/// - **只显示 agent 输出**（`↓`），不再显示输入方向的 `↑`；
/// - 耗时**最小单位为秒**，不出现毫秒（`0s` / `2s` / `1m 12s`）。
///
/// 两部分都可缺失：没有耗时也没有输出时返回 None，整段不画。
pub fn stream_stats_label(elapsed_ms: Option<i64>, output: Option<u64>) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(elapsed) = elapsed_ms.filter(|value| *value > 0) {
        parts.push(super::format_duration_seconds(elapsed));
    }
    if let Some(output) = output {
        parts.push(format!(
            "↓{} tok",
            crate::ui::text::token_count_precise(output)
        ));
    }
    (!parts.is_empty()).then(|| format!("({})", parts.join(" · ")))
}

/// 未知命令提示前缀（后面直接跟命令名，整体保持一行短语）。
pub const UNKNOWN_COMMAND_PREFIX: &str = "Unknown command ";
/// 未知命令提示里的可用命令示例（短到能塞进一行）。
pub const UNKNOWN_COMMAND_HINT: &str = " · try /model";
/// 未知命令提示里命令名的最大展示字符数。
pub const UNKNOWN_COMMAND_SAMPLE: usize = 24;

/// 仅图片消息的单行预览占位文本。
pub fn image_message_preview(count: usize) -> &'static str {
    if count <= 1 { "[Image]" } else { "[Images]" }
}

/// 仅文件消息的单行预览占位文本。
pub fn file_message_preview(count: usize) -> &'static str {
    if count <= 1 { "[File]" } else { "[Files]" }
}

/// 仅文件夹消息的单行预览占位文本。
pub fn folder_message_preview(count: usize) -> &'static str {
    if count <= 1 { "[Folder]" } else { "[Folders]" }
}

/// 图片准备与加载错误的用户可见提示文案。
pub fn image_error_message(err: &crate::platform::ImagePrepareError) -> &'static str {
    match err {
        crate::platform::ImagePrepareError::FileNotFound => "Image file not found",
        crate::platform::ImagePrepareError::NotAnImage => "Unsupported or invalid image format",
        crate::platform::ImagePrepareError::SingleTooLarge => "Image exceeds 20 MiB limit",
        crate::platform::ImagePrepareError::TooManyImages => "Maximum 4 images per message",
        crate::platform::ImagePrepareError::TotalTooLarge => "Total images exceed 40 MiB limit",
        crate::platform::ImagePrepareError::DecodeFailed => "Failed to decode image",
        crate::platform::ImagePrepareError::EncodeFailed => "Failed to encode image",
        crate::platform::ImagePrepareError::DimensionTooLarge => {
            "Image dimensions exceed pixel limit"
        }
        crate::platform::ImagePrepareError::ClipboardUnavailable => "Clipboard unavailable",
        crate::platform::ImagePrepareError::ImageUnsupportedByModel => {
            "Current model does not support image input"
        }
        crate::platform::ImagePrepareError::IoError => "IO error reading image",
    }
}

/// 拼一条「未知命令」提示，**极简**：`Unknown command /foo · try /model`。
///
/// 命令名按字符取样后截断（不做宽字符半写），并去掉首尾空白；过长时附 `…`。
/// 整串控制在 ~40 字符内，输入框上方那一行放得下；再窄由渲染层的 `…` 兜底。
pub fn unknown_command(command: &str) -> String {
    let trimmed = command.trim();
    let mut sample: String = trimmed.chars().take(UNKNOWN_COMMAND_SAMPLE).collect();
    if sample.chars().count() < trimmed.chars().count() {
        sample.push('…');
    }
    format!("{UNKNOWN_COMMAND_PREFIX}{sample}{UNKNOWN_COMMAND_HINT}")
}

/// 会话重命名成功提示：`Renamed to "foo"`（超长标题按字符取样截断）。
pub fn session_renamed(title: &str) -> String {
    let trimmed = title.trim();
    let mut sample: String = trimmed.chars().take(UNKNOWN_COMMAND_SAMPLE).collect();
    if sample.chars().count() < trimmed.chars().count() {
        sample.push('…');
    }
    format!("Renamed to \"{sample}\"")
}

/// 格式化底部状态行右侧的当前会话累计费用。
///
/// - `micro_usd == 0`：返回 `None`（隐藏，零费用/未计费不产生视觉噪声）；
/// - `0 < micro_usd < 10_000`（即 `$0.00 < cost < $0.01`）：返回 `Some("<$0.01")`；
/// - `micro_usd >= 10_000`：按两位小数格式化为 `"$n.mm"`（如 `"$0.15"`、`"$12.34"`）。
pub fn session_cost_label(micro_usd: u64) -> Option<String> {
    if micro_usd == 0 {
        return None;
    }
    if micro_usd < 10_000 {
        return Some("<$0.01".to_string());
    }
    let usd = micro_usd as f64 / 1_000_000.0;
    Some(format!("${usd:.2}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_command_is_short_enough_for_one_line() {
        let message = unknown_command("/foo");
        assert_eq!(message, "Unknown command /foo · try /model");
        // 极简：一行内放得下（输入框上方那一行会再按实际宽度截断）。
        assert!(message.chars().count() <= 40, "{message}");
    }

    #[test]
    fn long_commands_are_truncated_with_ellipsis() {
        let long = format!("/{}", "x".repeat(UNKNOWN_COMMAND_SAMPLE + 10));
        let message = unknown_command(&long);
        assert!(message.contains('…'), "超长应截断：{message}");
        // 命令名部分不超过取样上限 + 省略号。
        let name = message
            .strip_prefix(UNKNOWN_COMMAND_PREFIX)
            .and_then(|rest| rest.strip_suffix(UNKNOWN_COMMAND_HINT))
            .expect("前缀/尾巴完整");
        assert_eq!(name.chars().count(), UNKNOWN_COMMAND_SAMPLE + 1);
    }

    #[test]
    fn short_commands_are_not_truncated() {
        let message = unknown_command("/model2");
        assert!(!message.contains('…'), "{message}");
    }

    #[test]
    fn surrounding_whitespace_is_trimmed() {
        assert_eq!(
            unknown_command("  /foo  "),
            "Unknown command /foo · try /model"
        );
    }

    #[test]
    fn session_renamed_formats_and_truncates_title() {
        assert_eq!(session_renamed("  fix login  "), "Renamed to \"fix login\"");
        let long = "x".repeat(UNKNOWN_COMMAND_SAMPLE + 5);
        let msg = session_renamed(&long);
        assert!(msg.contains('…'), "{msg}");
    }
}

#[cfg(test)]
mod stats_tests {
    use super::*;

    /// 只显示输出方向；` tok` 只挂一次。
    #[test]
    fn stats_label_shows_time_and_downward_tokens_only() {
        assert_eq!(
            stream_stats_label(Some(2_700), Some(320)).as_deref(),
            Some("(3s · ↓320 tok)")
        );
        assert_eq!(
            stream_stats_label(None, Some(1_200)).as_deref(),
            Some("(↓1.2k tok)")
        );
        assert_eq!(
            stream_stats_label(Some(2_000), None).as_deref(),
            Some("(2s)")
        );
        assert_eq!(stream_stats_label(None, None), None, "全空整段不画");
        assert_eq!(stream_stats_label(Some(0), None), None, "0ms 不算耗时");
    }

    /// 耗时最小单位是秒：永远不会出现 `ms`。
    #[test]
    fn stats_label_never_shows_milliseconds() {
        for (ms, expected) in [
            (120i64, "0s"),
            (999, "1s"),
            (1_400, "1s"),
            (4_200, "4s"),
            (38_400, "38s"),
            (72_000, "1m 12s"),
        ] {
            let label = stream_stats_label(Some(ms), None).expect("有耗时");
            assert_eq!(label, format!("({expected})"), "{ms}ms");
            assert!(!label.contains("ms"), "不得出现毫秒：{label}");
        }
    }
}

#[cfg(test)]
mod web_search_label_tests {
    use super::*;

    #[test]
    fn searching_web_label_shows_the_query_and_extra_count() {
        assert_eq!(SEARCHING_WEB_LABEL, "Searching the web...");
        assert_eq!(
            searching_web_query_label("ratatui 0.29", 0),
            "Searching the web: \"ratatui 0.29\""
        );
        assert_eq!(
            searching_web_query_label("ratatui 0.29", 2),
            "Searching the web: \"ratatui 0.29\" (+2 more)"
        );
    }

    #[test]
    fn resume_status_and_favorite_glyphs_are_single_width_non_pua() {
        let is_pua = |ch: char| matches!(ch as u32, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD);
        for glyph in SESSION_RUNNING_FRAMES.into_iter().chain([
            SESSION_ATTENTION_APPROVAL,
            SESSION_ATTENTION_INPUT,
            SESSION_FAVORITE_STAR,
        ]) {
            assert_eq!(glyph.width(), 1, "glyph {glyph:?} must be single-width");
            assert!(
                glyph.chars().all(|c| !is_pua(c)),
                "glyph {glyph:?} must not use Private Use Area"
            );
        }
    }
}

/// `/usage` 命令与卡片文案（在 `ui::text` 顶层 re-export）。
pub const LX_USAGE_COMMAND_DESC: &str = "Show current session usage & cost";
pub const LX_USAGE_TITLE: &str = "Usage";
pub const LX_USAGE_EMPTY: &str = "No usage data in current session yet";
pub const LX_USAGE_COMMIT_FAILED: &str = "Failed to save usage snapshot";
pub const LX_REWIND_ACTION_DELETE_USAGE: &str = "Delete usage";
pub const LX_USAGE_SCOPE: &str = "Remove this usage card only";
pub const LX_REWIND_ACTION_DELETE_USER_SHELL: &str = "Delete command";
pub const LX_USER_SHELL_SCOPE: &str = "Delete this command record only · files untouched";
pub const LX_USER_SHELL_REWOUND: &str = "Command removed";
pub const LX_USAGE_REWOUND: &str = "Usage card removed.";
pub const LX_REWIND_ACTION_RESTORE_PREVIEW_REPORT: &str = "Rewind preview report";
pub const LX_PREVIEW_REPORT_SCOPE: &str = "Undo this preview submission and reopen it to re-answer";

/// `◆ Usage` 卡片摘要与明细表格文案（放在 `ui::text::chat` 以避免 `ui/text.rs` 超行）。
pub const LX_USAGE_SESSION_LABEL: &str = "Session";
pub const LX_USAGE_CONTEXT_LABEL: &str = "Context";
pub const LX_USAGE_CACHE_LABEL: &str = "Cache";
pub const LX_USAGE_COST_LABEL: &str = "Cost";
pub const LX_USAGE_TOKENS_LABEL: &str = "Tokens";
pub const LX_USAGE_TURNS_UNIT: &str = "turns";
pub const LX_USAGE_TOOLS_UNIT: &str = "tools";
pub const LX_USAGE_FAILED_UNIT: &str = "failed";
pub const LX_USAGE_REQS_UNIT: &str = "reqs";
pub const LX_USAGE_HIT_LABEL: &str = "hit";
pub const LX_USAGE_NA: &str = "n/a";
pub const LX_USAGE_TOTAL_UNIT: &str = "total";
pub const LX_USAGE_IN_UNIT: &str = "in";
pub const LX_USAGE_FRESH_UNIT: &str = "fresh";
pub const LX_USAGE_CACHED_UNIT: &str = "cached";
pub const LX_USAGE_WRITE_UNIT: &str = "write";
pub const LX_USAGE_OUT_UNIT: &str = "out";
pub const LX_USAGE_UNPRICED: &str = "unpriced";
pub const LX_USAGE_PARTIAL_SUFFIX: &str = "(partial)";
pub const LX_USAGE_SECTION_AGENTS: &str = "Agents";
pub const LX_USAGE_SECTION_BY_MODEL: &str = "By Model";
pub const LX_USAGE_SECTION_BY_SCOPE: &str = "By Scope";
pub const LX_USAGE_SECTION_TOP_TOOLS: &str = "Top Tools";
pub const LX_USAGE_COL_AGENT: &str = "Agent";
pub const LX_USAGE_COL_COUNT: &str = "Count";
pub const LX_USAGE_COL_ACTIVITY: &str = "Activity";
pub const LX_USAGE_COL_USAGE: &str = "Usage";
pub const LX_USAGE_COL_MODEL: &str = "Model";
pub const LX_USAGE_COL_REQS: &str = "Reqs";
pub const LX_USAGE_COL_TOKENS: &str = "Tokens";
pub const LX_USAGE_COL_CACHE: &str = "Cache";
pub const LX_USAGE_COL_COST: &str = "Cost";
pub const LX_USAGE_COL_SCOPE: &str = "Scope";
pub const LX_USAGE_COL_TOOL: &str = "Tool";
pub const LX_USAGE_COL_CALLS: &str = "Calls";
pub const LX_USAGE_COL_FAILED: &str = "Failed";
pub const LX_USAGE_COL_DURATION: &str = "Duration";
pub const LX_USAGE_COL_METRIC: &str = "Metric";
pub const LX_USAGE_COL_VALUE: &str = "Value";
pub const LX_USAGE_ROW_SUBAGENTS: &str = "Subagents";
pub const LX_USAGE_ROW_BTW: &str = "BTW";
pub const LX_USAGE_ROW_EXTERNAL: &str = "External";
pub const LX_USAGE_ROW_MAIN_CHAT: &str = "Main chat";
pub const LX_USAGE_ROW_COMPACTION: &str = "Compaction";
pub const LX_USAGE_ROW_RECAP: &str = "Recap";
pub const LX_USAGE_ROW_TITLE: &str = "Title";
pub const LX_USAGE_ROW_STATUS: &str = "Status";
pub const LX_USAGE_NO_DETAILS: &str = "No detailed usage records yet";
pub const LX_USAGE_THREADS_UNIT: &str = "threads";
pub const LX_USAGE_QA_UNIT: &str = "Q&A";
pub const LX_USAGE_RUNS_UNIT: &str = "runs";
pub const LX_USAGE_CALLS_UNIT: &str = "calls";
pub const LX_USAGE_STATUS_RUNNING: &str = "running";
pub const LX_USAGE_STATUS_IDLE: &str = "idle";
pub const LX_USAGE_STATUS_COMPLETED: &str = "completed";
pub const LX_USAGE_STATUS_FAILED: &str = "failed";
pub const LX_USAGE_STATUS_INTERRUPTED: &str = "interrupted";
pub const LX_USAGE_STATUS_CANCELLED: &str = "cancelled";

/// `/model` 面板分组标题：最近使用与全部模型。
pub const LX_MODEL_SECTION_RECENT: &str = "Recent";
pub const LX_MODEL_SECTION_ALL: &str = "All models";

/// 流式期间 `steer_strip` 独立待生效队列的行首标签（与 `Steering` 分开排队）。
pub const LX_PENDING_MODEL_LABEL: &str = "Model";
pub const LX_PENDING_PERMISSION_LABEL: &str = "Permission";
pub const LX_PENDING_USAGE_LABEL: &str = "Usage";
pub const LX_PENDING_USAGE_HINT: &str = "Show after turn";
pub const LX_PENDING_SHELL_LABEL: &str = "Shell";

/// 待生效队列超出单屏上限时的折叠摘要文案：`+N more queued`。
pub fn lx_pending_actions_more(hidden: usize) -> String {
    format!("+{hidden} more queued")
}

/// 流式期间模型切回本轮原模型时的窗格内 Toast 文案。
pub const LX_MODEL_SWITCH_REVERTED: &str = "Reverted to current model";
/// 流式期间权限切回本轮原权限时的窗格内 Toast 文案。
pub const LX_PERMISSION_SWITCH_REVERTED: &str = "Reverted to current permission";
/// 流式期间 `/usage` 入队与重复入队时的窗格内 Toast 文案。
pub const LX_USAGE_QUEUED: &str = "Usage queued for after turn";
pub const LX_USAGE_ALREADY_QUEUED: &str = "Usage already queued";
/// 流式期间 `!cmd` 入队时的窗格内 Toast 文案。
pub const LX_SHELL_QUEUED: &str = "Shell command queued for after turn";

/// 流式期间按 `Esc` 依次撤销待生效动作时的窗格内 Toast 文案。
pub const LX_CANCELLED_MODEL_SWITCH: &str = "Cancelled model switch";
pub const LX_CANCELLED_PERMISSION_SWITCH: &str = "Cancelled permission switch";
pub const LX_CANCELLED_QUEUED_USAGE: &str = "Cancelled queued usage";
pub const LX_CANCELLED_QUEUED_SHELL: &str = "Cancelled queued shell";

/// 流式期间选择新模型后的窗格内 Toast 文案（下一轮生效）。
pub fn lx_model_switch_queued(target: &str) -> String {
    format!("Model queued for next turn: {target}")
}

/// 流式期间选择新权限后的窗格内 Toast 文案（下一轮生效）。
pub fn lx_permission_switch_queued(target: &str) -> String {
    format!("Permission queued for next turn: {target}")
}

#[cfg(test)]
mod activity_tests;
