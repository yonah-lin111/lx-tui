//! 文件工具摘要树体：参数、计数与截断事实各自成节点。
//!
//! ```text
//! ■ Read
//!   └─ src/ui/main_content (folder, 12 items)
//!
//! ■ Search
//!   └─ "package.json|Cargo.toml" in /project (3 matches)
//! ```
//!
//! `read` 单体与合并组统一为同一行格式（路径 + 范围/行数、目录条目数或图片标记），
//! 标题保持纯净 `■ Read`（失败/中断/取消由 `header_with_mark` 附带状态）；
//! `search` 的命中数同样内联到主节点括号内；
//! 渲染热路径不做常规 JSON 解析：只有摘要缺字段时才懒回退解析 `arguments_json`。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::state::{ToolCallView, ToolStatus, ToolSummary};
use crate::chat::tools::ReadKind;
use crate::ui::{style, text};

use super::super::Grid;
use super::tree::{self, Node, Preview, Section};
use super::{Kind, MAX_FALLBACK_PARSE_BYTES, Segment, TEXT_SAMPLE_CHARS, single_line};

/// 详情行**折叠态**最多显示的物理行数。
pub(crate) const DETAIL_PREVIEW_ROWS: usize = 2;
/// 命令输出等正文展开态的物理行上限（`edit` 参数与命令输出共用）。
pub(crate) const DETAIL_MAX_ROWS: usize = 24;

/// 第二行的内容类型：决定是否有参数可展示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Detail {
    /// 失败 / 中断：展示「目标 — 错误文案」（若无目标则仅错误文案）。
    Error,
    /// 正常：参数 + 次要计数（可能为空 → 状态词兜底）。
    Params,
}

impl Detail {
    fn of(call: &ToolCallView) -> Self {
        if matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted) {
            Self::Error
        } else {
            Self::Params
        }
    }
}

/// 单字段取值：摘要优先；缺字段且允许回退时才触发一次（共享的）解析。
fn field(
    call: &ToolCallView,
    may_parse: bool,
    cache: &mut Option<ToolSummary>,
    pick: fn(&ToolSummary) -> Option<String>,
) -> Option<String> {
    call.summary
        .as_deref()
        .and_then(pick)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            may_parse
                .then(|| pick(fallback_summary(call, cache)))
                .flatten()
                .filter(|value| !value.is_empty())
        })
}

/// 从 `arguments_json` 兜底抽取补丁目标路径或命令参数（仅在体积限制内解析）。
fn fallback_patch_or_file_path(arguments_json: &str) -> Option<String> {
    if arguments_json.len() > MAX_FALLBACK_PARSE_BYTES {
        return None;
    }
    let value = serde_json::from_str::<serde_json::Value>(arguments_json).ok()?;
    for key in ["path", "file_path"] {
        if let Some(raw) = value.get(key).and_then(serde_json::Value::as_str) {
            let cleaned = single_line(raw, TEXT_SAMPLE_CHARS);
            if !cleaned.is_empty() {
                return Some(cleaned);
            }
        }
    }
    let patch = value.get("patch").and_then(serde_json::Value::as_str)?;
    const MARKERS: [&str; 4] = [
        "*** Update File: ",
        "*** Add File: ",
        "*** Delete File: ",
        "*** Move to: ",
    ];
    patch.lines().find_map(|line| {
        MARKERS
            .iter()
            .find_map(|marker| line.strip_prefix(marker))
            .map(|p| single_line(p, TEXT_SAMPLE_CHARS))
            .filter(|p| !p.is_empty())
    })
}

/// 提取 `exec_command` / `write_stdin` 无 `detail` 时的 `$ cmd` 兜底文本。
pub(super) fn command_fallback_text(arguments_json: &str) -> Option<String> {
    if arguments_json.len() > MAX_FALLBACK_PARSE_BYTES {
        return None;
    }
    let value = serde_json::from_str::<serde_json::Value>(arguments_json).ok()?;
    let raw = value
        .get("cmd")
        .or_else(|| value.get("command"))
        .and_then(serde_json::Value::as_str)?;
    let cleaned = single_line(raw, TEXT_SAMPLE_CHARS);
    if cleaned.is_empty() {
        return None;
    }
    if cleaned.starts_with(text::agent::COMMAND_PROMPT_PREFIX) {
        Some(cleaned)
    } else {
        Some(format!("{}{cleaned}", text::agent::COMMAND_PROMPT_PREFIX))
    }
}

/// 提取路径参数（摘要优先，缺省且小体积时回退解析 `arguments_json`）。
fn extract_path(
    call: &ToolCallView,
    kind: Kind,
    cache: &mut Option<ToolSummary>,
) -> Option<String> {
    let may_parse = call
        .summary
        .as_ref()
        .is_none_or(|summary| summary.path.is_none())
        && call.arguments_json.len() <= MAX_FALLBACK_PARSE_BYTES;
    let mut path = field(call, may_parse, cache, |summary| summary.path.clone())
        .map(|path| single_line(&path, TEXT_SAMPLE_CHARS))
        .filter(|path| !path.is_empty());
    if path.is_none() && matches!(kind, Kind::Edit | Kind::Write) {
        path = fallback_patch_or_file_path(&call.arguments_json);
    }
    path
}

/// 生成单行 `<target> — <error>` 节点：超出列宽时智能分配路径/命令与错误的预算。
pub(super) fn target_error_node(
    target: &str,
    error: &str,
    body_width: usize,
    middle_ellipsize_target: bool,
) -> Node {
    let body_width = body_width.max(1);
    let sep = " — ";
    let sep_w = 3usize;
    let target_w = UnicodeWidthStr::width(target);
    let err_w = UnicodeWidthStr::width(error);
    if target_w + sep_w + err_w <= body_width {
        return Node::new(vec![
            Segment::new(target.to_string(), style::chat_tool_param()),
            Segment::new(sep, style::agent_step_detail()),
            Segment::new(error.to_string(), style::md_read_body()),
        ]);
    }
    if body_width <= 6 {
        return Node::text(
            super::super::truncate_with_ellipsis(&format!("{target}{sep}{error}"), body_width),
            style::md_read_body(),
        );
    }
    let avail = body_width.saturating_sub(sep_w);
    let half = avail / 2;
    let (target_budget, err_budget) = if err_w <= half {
        (avail.saturating_sub(err_w), err_w)
    } else if target_w <= half {
        (target_w, avail.saturating_sub(target_w))
    } else {
        (half, avail.saturating_sub(half))
    };
    let clipped_target = if middle_ellipsize_target {
        text::ellipsize_middle(target, target_budget)
    } else {
        super::super::truncate_with_ellipsis(target, target_budget)
    };
    let clipped_err = super::super::truncate_with_ellipsis(error, err_budget);
    Node::new(vec![
        Segment::new(clipped_target, style::chat_tool_param()),
        Segment::new(sep, style::agent_step_detail()),
        Segment::new(clipped_err, style::md_read_body()),
    ])
}

/// 窄宽下保留 `suffix` 并对 `path` 做单行中间省略。
fn suffixed_path_node(path: &str, suffix: Option<String>, available: usize) -> Option<Node> {
    let suffix_width = suffix.as_deref().map_or(0, UnicodeWidthStr::width);
    let path_width = UnicodeWidthStr::width(path);
    let remaining = available.saturating_sub(suffix_width);
    let keep_suffix =
        suffix_width > 0 && remaining > 0 && (path_width <= remaining || remaining >= 2);
    let path_budget = if keep_suffix { remaining } else { available };
    let clipped = text::ellipsize_middle(path, path_budget);
    if clipped.is_empty() {
        return None;
    }
    let mut spans = vec![Segment::new(clipped, style::chat_tool_param())];
    if keep_suffix && let Some(suffix) = suffix {
        spans.push(Segment::new(suffix, style::agent_step_detail()));
    }
    Some(Node::new(spans))
}

/// `read` 结果体行区间/种类后缀：`:1-10 (10 lines)` / `(folder, 12 items)` / `(image)`。
fn read_body_suffix(summary: Option<&ToolSummary>) -> Option<String> {
    let summary = summary?;
    match summary.read_kind {
        Some(ReadKind::Directory) => Some(match summary.total_lines {
            Some(count) => format!(
                " ({}, {count} item{})",
                text::agent::READ_KIND_DIR,
                if count == 1 { "" } else { "s" }
            ),
            None => format!(" ({})", text::agent::READ_KIND_DIR),
        }),
        Some(ReadKind::Image) => Some(format!(" ({})", text::agent::READ_KIND_IMAGE)),
        Some(ReadKind::File) | None => read_line_suffix(Some(summary)),
    }
}

/// 结果体确认过的行区间与行数：`:1-10 (10 lines)` / `:12 (1 line)`。
///
/// `read_lines` 只在结果体写入（参数侧不会产生），因此它缺失时连区间一起隐藏。
fn read_line_suffix(summary: Option<&ToolSummary>) -> Option<String> {
    let summary = summary?;
    let (start, end) = summary.range?;
    let lines = summary.read_lines?;
    if end < start {
        return None;
    }
    let range = if start == end {
        format!(":{start}")
    } else {
        format!(":{start}-{end}")
    };
    Some(format!(
        "{range} ({lines} line{})",
        if lines == 1 { "" } else { "s" }
    ))
}

/// 组装 `read` 单体与合并组共用的单行节点。
fn read_single_line_node(call: &ToolCallView, width: u16) -> Node {
    let body_width = tree::content_width(width);
    let mut cache: Option<ToolSummary> = None;
    let path = extract_path(call, Kind::Read, &mut cache);

    if Detail::of(call) == Detail::Error {
        let error = call
            .error
            .as_deref()
            .map(|reason| single_line(reason, TEXT_SAMPLE_CHARS))
            .filter(|reason| !reason.is_empty());
        return match (path, error) {
            (Some(path), Some(err)) => target_error_node(&path, &err, body_width, true),
            (None, Some(err)) => Node::text(
                super::super::truncate_with_ellipsis(&err, body_width),
                style::md_read_body(),
            ),
            (Some(path), None) => Node::text(
                text::ellipsize_middle(&path, body_width),
                style::chat_tool_param(),
            ),
            (None, None) => Node::text(
                super::super::truncate_with_ellipsis(
                    text::tool_status_label(call.status),
                    body_width,
                ),
                style::md_read_body(),
            ),
        };
    }

    if call.status == ToolStatus::Cancelled {
        let label = text::tool_status_label(ToolStatus::Cancelled);
        return match path {
            Some(path) => suffixed_path_node(&path, Some(format!(" ({label})")), body_width)
                .unwrap_or_else(|| Node::new(Vec::new())),
            None => Node::text(
                super::super::truncate_with_ellipsis(label, body_width),
                style::agent_step_detail(),
            ),
        };
    }

    if let Some(path) = path {
        let suffix = read_body_suffix(call.summary.as_deref());
        return suffixed_path_node(&path, suffix, body_width)
            .unwrap_or_else(|| Node::new(Vec::new()));
    }

    if matches!(
        call.status,
        ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
    ) {
        let label = text::tool_status_label(call.status);
        Node::text(
            super::super::truncate_with_ellipsis(label, body_width),
            style::agent_step_detail(),
        )
    } else {
        Node::new(Vec::new())
    }
}

/// `search` 主节点：`"pattern" in path (N matches)` 或 `"pattern" in path — <error>`。
///
/// `search.rs`（带 `SearchDetailView`）与 `file_summary.rs`（流式/无 `detail` 兜底）共用。
pub(super) fn search_primary_node(call: &ToolCallView, view_matches: Option<usize>) -> Node {
    let mut cache: Option<ToolSummary> = None;
    let may_parse = needs_argument_fallback(call, Kind::Search);
    let pattern = field(call, may_parse, &mut cache, |summary| {
        summary.pattern.clone()
    })
    .map(|pattern| single_line(&pattern, TEXT_SAMPLE_CHARS))
    .filter(|pattern| !pattern.is_empty());
    let path = field(call, may_parse, &mut cache, |summary| summary.path.clone())
        .map(|path| single_line(&path, TEXT_SAMPLE_CHARS))
        .filter(|path| !path.is_empty());

    let mut spans = match (pattern, path) {
        (Some(pattern), Some(path)) => vec![
            Segment::new(
                text::agent::pattern_label(&pattern),
                style::chat_tool_param(),
            ),
            Segment::new(
                format!(" {}", text::agent::IN_SCOPE_SEP),
                style::agent_step_detail(),
            ),
            Segment::new(path, style::chat_tool_param()),
        ],
        (Some(pattern), None) => vec![Segment::new(
            text::agent::pattern_label(&pattern),
            style::chat_tool_param(),
        )],
        (None, Some(path)) => vec![Segment::new(path, style::chat_tool_param())],
        (None, None) => Vec::new(),
    };

    if matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted) {
        let error = call
            .error
            .as_deref()
            .map(|err| single_line(err, TEXT_SAMPLE_CHARS))
            .filter(|err| !err.is_empty());
        if spans.is_empty() {
            return match error {
                Some(err) => Node::text(err, style::md_read_body()),
                None => Node::text(text::tool_status_label(call.status), style::md_read_body()),
            };
        }
        if let Some(err) = error {
            spans.push(Segment::new(" — ", style::agent_step_detail()));
            spans.push(Segment::new(err, style::md_read_body()));
        }
        return Node::new(spans);
    }

    if call.status == ToolStatus::Cancelled {
        let label = text::tool_status_label(ToolStatus::Cancelled);
        if spans.is_empty() {
            return Node::text(label, style::agent_step_detail());
        }
        spans.push(Segment::new(
            format!(" ({label})"),
            style::agent_step_detail(),
        ));
        return Node::new(spans);
    }

    let matches_count = call
        .summary
        .as_deref()
        .and_then(|summary| summary.matches)
        .or(view_matches);
    if !spans.is_empty() {
        if let Some(count) = matches_count {
            spans.push(Segment::new(
                format!(" ({})", text::agent::matches_label(count)),
                style::agent_step_detail(),
            ));
        }
        return Node::new(spans);
    }

    if matches!(
        call.status,
        ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
    ) {
        Node::text(
            text::tool_status_label(call.status),
            style::agent_step_detail(),
        )
    } else if let Some(count) = matches_count {
        Node::text(
            text::agent::matches_label(count),
            style::agent_step_detail(),
        )
    } else {
        Node::new(Vec::new())
    }
}

/// 提取 `curr_time` 时间戳：`summary.path` → `result_json.current_time` → `model_output` 剥离前缀。
fn curr_time_value(call: &ToolCallView) -> Option<String> {
    if let Some(ts) = call
        .summary
        .as_deref()
        .and_then(|summary| summary.path.as_deref())
        .map(|s| single_line(s, TEXT_SAMPLE_CHARS))
        .filter(|s| !s.is_empty())
    {
        return Some(ts);
    }
    if let Some(result_json) = call.result_json.as_deref()
        && result_json.len() <= MAX_FALLBACK_PARSE_BYTES
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(result_json)
        && let Some(ts) = value
            .get("current_time")
            .and_then(serde_json::Value::as_str)
            .map(|s| single_line(s, TEXT_SAMPLE_CHARS))
            .filter(|s| !s.is_empty())
    {
        return Some(ts);
    }
    if let Some(output) = call.model_output.as_deref() {
        for raw in output.lines() {
            let trimmed = raw.trim();
            let stripped = trimmed.strip_prefix("current_time:").unwrap_or(trimmed);
            let cleaned = single_line(stripped, TEXT_SAMPLE_CHARS);
            if !cleaned.is_empty() {
                return Some(cleaned);
            }
        }
    }
    None
}

/// 富卡片工具在 `detail` 尚未就绪（如 `InputStreaming`）时屏蔽裸 JSON 参数兜底。
fn suppresses_raw_json_fallback(name: &str) -> bool {
    crate::chat::plan::is_todo_tool_name(name)
        || name == crate::chat::tools::ask::ASK_TOOL
        || name == crate::chat::tools::ask::ASK_ASYNC_TOOL
        || name == crate::chat::tools::WEB_SEARCH_TOOL
        || name == crate::chat::hybrid::HYBRID_TOOL_NAME
        || crate::chat::tools::SUBAGENT_TOOL_NAMES.contains(&name)
        || crate::mcp::is_mcp_or_resource_tool(name)
}

/// 通用兜底工具紧凑单行参数（忽略空字符串和空对象 `{}`）。
fn compact_arguments_fallback(arguments_json: &str, body_width: usize) -> Option<String> {
    let trimmed = arguments_json.trim();
    if trimmed.is_empty() || trimmed == "{}" || arguments_json.len() > MAX_FALLBACK_PARSE_BYTES {
        return None;
    }
    let compact = if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if value.as_object().is_some_and(serde_json::Map::is_empty) {
            return None;
        }
        serde_json::to_string(&value).unwrap_or_else(|_| trimmed.to_string())
    } else {
        trimmed.to_string()
    };
    let line = single_line(&compact, TEXT_SAMPLE_CHARS);
    if line.is_empty() || line == "{}" {
        return None;
    }
    Some(super::super::truncate_with_ellipsis(&line, body_width))
}

/// 摘要是否答不出需要的主参数（只有这时才回退解析 `arguments_json`）。
fn needs_argument_fallback(call: &ToolCallView, kind: Kind) -> bool {
    let Some(summary) = call.summary.as_ref() else {
        return call.arguments_json.len() <= MAX_FALLBACK_PARSE_BYTES;
    };
    match kind {
        Kind::Search => {
            summary.pattern.is_none() && call.arguments_json.len() <= MAX_FALLBACK_PARSE_BYTES
        }
        Kind::Edit => summary.is_empty() && call.arguments_json.len() <= MAX_FALLBACK_PARSE_BYTES,
        Kind::Read | Kind::Write | Kind::Other => {
            summary.path.is_none()
                && summary.is_empty()
                && call.arguments_json.len() <= MAX_FALLBACK_PARSE_BYTES
        }
    }
}

/// 摘要缺字段时的**懒**回退解析（同一帧内最多一次）。
fn fallback_summary<'a>(
    call: &ToolCallView,
    parsed: &'a mut Option<ToolSummary>,
) -> &'a ToolSummary {
    parsed.get_or_insert_with(|| {
        #[cfg(test)]
        FALLBACK_PARSES.with(|count| count.set(count.get() + 1));
        ToolSummary::from_arguments(&call.arguments_json)
    })
}

#[cfg(test)]
thread_local! {
    static FALLBACK_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn fallback_parse_count() -> usize {
    FALLBACK_PARSES.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(super) fn reset_fallback_parse_count() {
    FALLBACK_PARSES.with(|count| count.set(0));
}

/// 取消态：`cancelled`（dim）。
fn cancelled_node(call: &ToolCallView) -> Option<Node> {
    (call.status == ToolStatus::Cancelled).then(|| {
        Node::text(
            text::tool_status_label(ToolStatus::Cancelled),
            style::agent_step_detail(),
        )
    })
}

/// 兜底状态词（`receiving input` / `pending` / `running`）。
fn fallback_node(call: &ToolCallView) -> Option<Node> {
    match call.status {
        ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running => Some(Node::text(
            text::tool_status_label(call.status),
            style::agent_step_detail(),
        )),
        ToolStatus::Cancelled
        | ToolStatus::Completed
        | ToolStatus::Failed
        | ToolStatus::Interrupted => None,
    }
}

/// 错误文案节点（无目标时纯错误文本，含目标时 `target — error`）。
fn detail_error_node(call: &ToolCallView, width: u16) -> Node {
    let body_width = tree::content_width(width);
    let kind = Kind::of(&call.name);
    let error = call
        .error
        .as_deref()
        .map(|reason| single_line(reason, TEXT_SAMPLE_CHARS))
        .filter(|reason| !reason.is_empty());

    if matches!(call.name.as_str(), "exec_command" | "write_stdin") {
        let cmd = command_fallback_text(&call.arguments_json);
        return match (cmd, error) {
            (Some(cmd), Some(err)) => target_error_node(&cmd, &err, body_width, false),
            (None, Some(err)) => Node::text(
                super::super::truncate_with_ellipsis(&err, body_width),
                style::md_read_body(),
            ),
            (Some(cmd), None) => Node::text(
                super::super::truncate_with_ellipsis(&cmd, body_width),
                style::chat_tool_param(),
            ),
            (None, None) => Node::new(Vec::new()),
        };
    }

    if kind == Kind::Search {
        return search_primary_node(call, None);
    }

    let mut cache: Option<ToolSummary> = None;
    let path = if call.name == "curr_time" {
        None
    } else {
        extract_path(call, kind, &mut cache)
    };
    match (path, error) {
        (Some(path), Some(err)) => target_error_node(&path, &err, body_width, true),
        (None, Some(err)) => Node::text(
            super::super::truncate_with_ellipsis(&err, body_width),
            style::md_read_body(),
        ),
        (Some(path), None) => Node::text(
            text::ellipsize_middle(&path, body_width),
            style::chat_tool_param(),
        ),
        (None, None) => Node::text(
            super::super::truncate_with_ellipsis(text::tool_status_label(call.status), body_width),
            style::md_read_body(),
        ),
    }
}

/// 标题右侧状态：Phase 7.2 起文件/搜索/时间卡片标题保持纯净，不附加次要后缀。
pub(super) fn title_status(_call: &ToolCallView) -> Option<String> {
    None
}

/// `edit` / `write` 的主参数：`path (+12 -4)` 一个节点，计数紧跟路径。
fn change_param_nodes(call: &ToolCallView, cache: &mut Option<ToolSummary>) -> Vec<Node> {
    let path = field(
        call,
        needs_argument_fallback(call, Kind::of(&call.name)),
        cache,
        |summary| summary.path.clone(),
    )
    .map(|path| single_line(&path, TEXT_SAMPLE_CHARS))
    .filter(|path| !path.is_empty());
    let summary = call.summary.as_deref();
    let mut spans: Vec<Segment> = Vec::new();
    if let Some(path) = path {
        spans.push(Segment::new(path, style::chat_tool_param()));
    }
    if let Some(summary) = summary {
        if !summary.counts_known {
            if !spans.is_empty() {
                spans.push(Segment::new(" ", style::md_read_body()));
            }
            spans.push(Segment::new(
                format!("({})", text::agent::FILE_DIFF_COUNTS_UNKNOWN),
                style::agent_step_detail(),
            ));
        } else if let (Some(added), Some(removed)) = (summary.added, summary.removed) {
            if !spans.is_empty() {
                spans.push(Segment::new(" (", style::md_read_body()));
            } else {
                spans.push(Segment::new("(", style::md_read_body()));
            }
            spans.push(Segment::new(
                text::agent::added_label(added),
                style::agent_added(),
            ));
            spans.push(Segment::new(" ", style::md_read_body()));
            spans.push(Segment::new(
                text::agent::removed_label(removed),
                style::agent_removed(),
            ));
            spans.push(Segment::new(")", style::md_read_body()));
        }
    }
    if spans.is_empty() {
        Vec::new()
    } else {
        vec![Node::new(spans)]
    }
}

/// 通用 `Kind::Other` 参数节点（`curr_time` / 进程兜底 / 其他工具）。
fn other_param_nodes(
    call: &ToolCallView,
    width: u16,
    cache: &mut Option<ToolSummary>,
) -> Vec<Node> {
    let body_width = tree::content_width(width);
    if call.name == "curr_time" {
        if let Some(ts) = curr_time_value(call) {
            let suffix = (call.status == ToolStatus::Cancelled).then(|| {
                Segment::new(
                    format!(" ({})", text::tool_status_label(ToolStatus::Cancelled)),
                    style::agent_step_detail(),
                )
            });
            let mut spans = vec![Segment::new(ts, style::chat_tool_param())];
            spans.extend(suffix);
            return vec![Node::new(spans)];
        }
        if matches!(
            call.status,
            ToolStatus::InputStreaming
                | ToolStatus::Pending
                | ToolStatus::Running
                | ToolStatus::Cancelled
        ) {
            return vec![Node::text(
                text::tool_status_label(call.status),
                style::agent_step_detail(),
            )];
        }
        return vec![Node::text(
            text::tool_status_label(ToolStatus::Completed),
            style::agent_step_detail(),
        )];
    }

    if matches!(call.name.as_str(), "exec_command" | "write_stdin") {
        if let Some(cmd) = command_fallback_text(&call.arguments_json) {
            let mut spans = vec![Segment::new(cmd, style::chat_tool_param())];
            if call.status == ToolStatus::Cancelled {
                spans.push(Segment::new(
                    format!(" ({})", text::tool_status_label(ToolStatus::Cancelled)),
                    style::agent_step_detail(),
                ));
            }
            return vec![Node::new(spans)];
        }
        return fallback_node(call)
            .or_else(|| cancelled_node(call))
            .into_iter()
            .collect();
    }

    // 富卡片工具（plan / ask / web_search / subagent / hybrid）在尚未生成 `detail` 的流式阶段
    // 绝不把半截或原始参数 JSON 裸露给用户，统一回退到状态占位。
    if suppresses_raw_json_fallback(&call.name) {
        return fallback_node(call)
            .or_else(|| cancelled_node(call))
            .into_iter()
            .collect();
    }

    let path = field(
        call,
        needs_argument_fallback(call, Kind::Other),
        cache,
        |summary| summary.path.clone(),
    )
    .map(|path| single_line(&path, TEXT_SAMPLE_CHARS))
    .filter(|path| !path.is_empty());

    let mut nodes = if let Some(path) = path {
        vec![Node::text(path, style::chat_tool_param())]
    } else if let Some(args) = compact_arguments_fallback(&call.arguments_json, body_width) {
        vec![Node::text(args, style::chat_tool_param())]
    } else {
        Vec::new()
    };
    if nodes.is_empty()
        && let Some(node) = fallback_node(call)
    {
        nodes.push(node);
    }
    nodes
}

/// 参数节点（会被折叠的长字段）。
fn param_nodes(call: &ToolCallView, width: u16, cache: &mut Option<ToolSummary>) -> Vec<Node> {
    let kind = Kind::of(&call.name);
    let mut nodes = match kind {
        Kind::Read => vec![read_single_line_node(call, width)],
        Kind::Search => vec![search_primary_node(call, None)],
        Kind::Edit | Kind::Write => change_param_nodes(call, cache),
        Kind::Other => other_param_nodes(call, width, cache),
    };
    if nodes.is_empty()
        && let Some(node) = fallback_node(call)
    {
        nodes.push(node);
    }
    nodes
}

/// 执行阶段的**事实节点**：始终可见，不随预览折叠隐藏。
fn fact_nodes(call: &ToolCallView) -> Vec<Node> {
    let mut nodes = Vec::new();
    let kind = Kind::of(&call.name);
    let summary = call.summary.as_deref();
    match kind {
        Kind::Read | Kind::Search => {}
        Kind::Edit | Kind::Write => {
            if let Some(summary) = summary {
                if summary.partial {
                    nodes.push(Node::text(
                        text::agent::TOOL_PARTIAL,
                        style::agent_step_detail(),
                    ));
                }
                if summary.simplified {
                    nodes.push(Node::text(
                        text::agent::FILE_DIFF_SIMPLIFIED,
                        style::agent_step_detail(),
                    ));
                }
                if summary.truncated {
                    nodes.push(Node::text(
                        text::agent::FILE_DIFF_TRUNCATED,
                        style::agent_warn(),
                    ));
                }
                if summary.omitted_files > 0 {
                    nodes.push(Node::text(
                        text::agent::file_diff_omitted_files(summary.omitted_files),
                        style::agent_warn(),
                    ));
                }
            }
            if let Some(node) = cancelled_node(call) {
                nodes.push(node);
            }
        }
        Kind::Other => {
            if !matches!(
                call.name.as_str(),
                "curr_time" | "exec_command" | "write_stdin"
            ) && let Some(node) = cancelled_node(call)
            {
                nodes.push(node);
            }
        }
    }
    nodes
}

/// 详情排版：长参数折叠 2 行，事实节点始终可见（展开显示全部已保存摘要）。
fn detail_layout(call: &ToolCallView, width: u16, expanded: bool) -> tree::Layout {
    detail_layout_with_group(call, width, expanded, false, false)
}

fn detail_layout_with_group(
    call: &ToolCallView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
) -> tree::Layout {
    if width == 0 {
        return tree::layout(&[], 0);
    }
    let build = |sections: &[Section]| {
        if in_group {
            tree::layout_in_group_final(sections, width, 1, last)
        } else {
            tree::layout(sections, width)
        }
    };
    let mut cache: Option<ToolSummary> = None;
    if Kind::of(&call.name) == Kind::Read {
        return build(&[Section::fixed(vec![read_single_line_node(call, width)])]);
    }
    let mut sections = Vec::new();
    if Detail::of(call) == Detail::Error {
        sections.push(Section::fixed(vec![detail_error_node(call, width)]));
    } else {
        let params = param_nodes(call, width, &mut cache);
        if !params.is_empty() {
            let preview = (!expanded).then(|| Preview::head(DETAIL_PREVIEW_ROWS));
            sections.push(Section::new(params, preview));
        }
        let facts = fact_nodes(call);
        if !facts.is_empty() {
            sections.push(Section::fixed(facts));
        }
    }
    if sections.is_empty() {
        // 完成态没有摘要：仍保留一行收口连接符（行数恒 ≥ 1）。
        sections.push(Section::fixed(vec![Node::new(Vec::new())]));
    }
    build(&sections)
}

/// 详情行的物理行（含连接符与省略提示行）；`rows` 与 `draw` 共用。
pub(super) fn detail(call: &ToolCallView, width: u16, expanded: bool) -> Vec<Vec<Segment>> {
    detail_layout(call, width, expanded).segments()
}

/// 标题行的文字列区间（与通用工具标题同文案）。
pub(super) fn header_cols(call: &ToolCallView, width: u16) -> Option<(u16, u16)> {
    let segments = super::header(call, width, 0, true);
    super::super::text_cols::segment_cols(&segments)
}

/// 详情逐行文字列区间（不含标题行）。
pub(super) fn body_cols(
    call: &ToolCallView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
) -> Vec<Option<(u16, u16)>> {
    let mut layout = detail_layout_with_group(call, width, expanded, in_group, last);
    if in_group && Kind::of(&call.name) != Kind::Read {
        // 状态尾巴与 draw_body 同源：先追加再取列。
        super::tree::decorate_group_call(&mut layout.rows, call, None, width);
    }
    layout
        .rows
        .iter()
        .map(super::tree::Row::text_cols)
        .collect()
}

/// 详情行的物理行数（含省略提示行）。
pub(super) fn detail_rows_with_group(
    call: &ToolCallView,
    width: u16,
    expanded: bool,
    in_group: bool,
) -> usize {
    detail_layout_with_group(call, width, expanded, in_group, false)
        .rows
        .len()
}

/// 详情**内容**行数（不含省略提示行）；供「能否展开」判定。
pub(super) fn detail_content_rows_with_group(
    call: &ToolCallView,
    width: u16,
    expanded: bool,
    in_group: bool,
) -> usize {
    let layout = detail_layout_with_group(call, width, expanded, in_group, false);
    if expanded {
        layout.total
    } else {
        layout.total.saturating_sub(layout.hidden)
    }
}

/// 合并组内调用体：只画详情树，不画标题行。
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    expanded: bool,
    last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let mut layout = detail_layout_with_group(call, rect.width, expanded, true, last);
    let is_read = Kind::of(&call.name) == Kind::Read;
    if is_read {
        if let Some(item_style) = tree::group_item_error_style(call) {
            tree::tint_first_node(&mut layout.rows, item_style);
        }
    } else {
        tree::decorate_group_call(&mut layout.rows, call, None, rect.width);
    }
    tree::apply_group_connector(&mut layout.rows, last);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}
