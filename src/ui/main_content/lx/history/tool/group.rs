//! 连续同名工具组：分组键、组头、调用体行数与 headerless 绘制分派。
//!
//! 组头只占一行、不登记点击面；调用体仍复用各工具模块的树体布局，只跳过标题行。
//! 列表合并组在非末尾调用体尾部补一行 `  │` 分隔，快照组合并只有一个调用体，不补。

use ratatui::layout::Rect;

use crate::app::state::{ToolCallView, ToolDetailView, ToolStatus};
use crate::ui::{style, text};

use super::super::paint::GroupSlot;
use super::super::{Grid, StepMark, visible_row};
use super::{Folds, Segment, header_with_tint, put_segments};

/// 合并形态：普通列表合并，或 `update_plan` / `list_agents` 只显示最新快照。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GroupMode {
    List,
    Snapshot,
}

/// MCP 合并键：所有相邻 MCP 调用（含 resources 桥接工具）归同一个 `MCP` 组。
const MCP_GROUP_KEY: &str = "mcp";

/// 分组键：MCP 统一按 `mcp`；普通工具按精确工具名；`write_stdin` 再按显示动词区分。
pub(crate) fn group_key(call: &ToolCallView) -> String {
    if crate::mcp::is_mcp_or_resource_tool(&call.name) {
        MCP_GROUP_KEY.to_string()
    } else if call.name == "write_stdin" {
        format!("write_stdin:{}", display_verb(call))
    } else if call.name == crate::chat::hybrid::HYBRID_TOOL_NAME {
        format!(
            "{}:{}",
            crate::chat::hybrid::HYBRID_TOOL_NAME,
            display_verb(call)
        )
    } else if matches!(call.name.as_str(), "edit" | "apply_patch") {
        "edit".to_string()
    } else {
        call.name.clone()
    }
}

/// 分组形态。`ask` / `wait_agent` 由 `is_groupable` 排除，不会走到这里。
pub(crate) fn group_mode(call: &ToolCallView) -> GroupMode {
    match call.name.as_str() {
        "update_plan" | "list_agents" => GroupMode::Snapshot,
        crate::chat::hybrid::HYBRID_TOOL_NAME
            if super::hybrid::action_of(call).as_deref() == Some("list") =>
        {
            GroupMode::Snapshot
        }
        _ => GroupMode::List,
    }
}

/// `ask` 是阻塞交互；`preview` 独立渲染且携带右侧跳转链接；`wait_agent` 每次等待的目标集合独立；`change_directory` 每次路径切换独立成卡。
pub(crate) fn is_groupable(call: &ToolCallView) -> bool {
    !(matches!(
        call.name.as_str(),
        "ask" | "preview" | "wait_agent" | "change_directory"
    ) || matches!(
        call.detail.as_deref(),
        Some(ToolDetailView::External(_)) | Some(ToolDetailView::Cwd(_))
    ) || (call.name == crate::chat::hybrid::HYBRID_TOOL_NAME
        && super::hybrid::action_of(call).as_deref() == Some("wait")))
}

/// 工具标题动词：各模块的标题动词集中在这里，组头与单卡共用同一来源。
pub(crate) fn display_verb(call: &ToolCallView) -> String {
    // MCP 身份卡按工具名判定：流式早期没有 detail 时也必须显示 `MCP`。
    if crate::mcp::is_mcp_or_resource_tool(&call.name) {
        return text::agent::VERB_MCP.to_string();
    }
    match call.detail.as_deref() {
        Some(ToolDetailView::Command(_)) => text::agent::VERB_EXEC_COMMAND.to_string(),
        Some(ToolDetailView::Interaction(view)) => {
            text::agent::interaction_verb(view.action).to_string()
        }
        Some(ToolDetailView::Plan(_)) => text::agent::VERB_UPDATE_PLAN.to_string(),
        Some(ToolDetailView::Ask(_)) => text::agent::VERB_TOOL_ASK.to_string(),
        Some(ToolDetailView::Search(_)) => text::agent::VERB_TOOL_SEARCH.to_string(),
        Some(ToolDetailView::Subagent(_)) => super::subagent::verb(&call.name).to_string(),
        Some(ToolDetailView::Hybrid(_)) => super::hybrid::verb_for_call(call).to_string(),
        Some(ToolDetailView::External(_)) => text::VERB_EXTERNAL_TOOL.to_string(),
        Some(ToolDetailView::Mcp(_)) => text::agent::VERB_MCP.to_string(),
        Some(ToolDetailView::WebSearch(_)) => text::agent::VERB_TOOL_WEB_SEARCH.to_string(),
        Some(ToolDetailView::Cwd(_)) => text::agent::VERB_CHANGE_DIR.to_string(),
        Some(ToolDetailView::File(_)) if super::file_diff::is_card(call) => {
            super::file_diff::verb_of(call).to_string()
        }
        Some(ToolDetailView::File(_)) | None => super::verb_label(call),
    }
}

/// 组头：`■ 动词 · N calls`（快照合并为 `N updates`）+ 聚合状态/计数。
pub(crate) fn group_header(
    calls: &[&ToolCallView],
    total_count: usize,
    mode: GroupMode,
    width: u16,
    loading_frame: usize,
    animating: bool,
) -> Vec<Segment> {
    let Some(first) = calls.first() else {
        return Vec::new();
    };
    let any_running = calls.iter().any(|call| {
        matches!(
            effective_status(call),
            ToolStatus::Running | ToolStatus::InputStreaming | ToolStatus::Pending
        )
    });
    let mark = if any_running {
        StepMark::Alive
    } else {
        StepMark::Done
    };
    let count = match mode {
        GroupMode::List => text::agent::group_calls_label(total_count),
        GroupMode::Snapshot => text::agent::group_updates_label(total_count),
    };
    let mut status = vec![count];
    if let Some(aggregate) = aggregate_status(calls) {
        status.push(aggregate);
    }
    if let Some(metric) = aggregate_metric(calls) {
        status.push(metric);
    }
    let status = Some(status.join(text::LX_CHAT_TOOL_STATUS_SEP));
    header_with_tint(
        None,
        width,
        loading_frame,
        animating,
        &display_verb(first),
        status,
        mark,
    )
}

/// 绘制组头并推进 1 行。
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_group_header(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    calls: &[&ToolCallView],
    total_count: usize,
    mode: GroupMode,
    loading_frame: usize,
    animating: bool,
) {
    if rect.width == 0 {
        return;
    }
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segments = group_header(
            calls,
            total_count,
            mode,
            rect.width,
            loading_frame,
            animating,
        );
        put_segments(grid, rect.x, y, rect.width, &segments);
    }
    *row_index += 1;
}

/// 合并组内单条调用体的内容行数（不含尾部智能分隔行；空详情补 1 行兜底）。
pub(crate) fn body_tree_rows(call: &ToolCallView, width: u16, folds: Folds) -> usize {
    let total = super::rows_with_group(call, width, folds, true);
    if total == 0 {
        return 0;
    }
    total.saturating_sub(1).max(1)
}

/// 调用体总行数（含智能 `│` 分隔行：仅多行/带子块条目且非末调用时追加 1 行中性 `  │`）。
pub(crate) fn body_rows(call: &ToolCallView, width: u16, folds: Folds, group: GroupSlot) -> usize {
    let tree_rows = body_tree_rows(call, width, folds);
    if tree_rows == 0 {
        return 0;
    }
    let separator = usize::from(!group.is_last() && tree_rows > 1);
    tree_rows.saturating_add(separator)
}

/// 调用体内的 agent 链接（按组内排版计算偏移）。
pub(crate) fn body_agent_links(call: &ToolCallView, width: u16) -> Vec<(usize, String)> {
    super::agent_links_with_group(call, width, true)
}

/// 调用体的点击面：把整卡区域整体上移一行，并去掉标题行覆盖。
pub(crate) fn body_card_regions(
    call: &ToolCallView,
    width: u16,
    folds: Folds,
    total_rows: usize,
    last: bool,
) -> Vec<super::CardRegion> {
    super::card_regions_with_group(call, width, folds, total_rows, true, last)
        .into_iter()
        .filter_map(|region| {
            let offset = region.card.offset;
            let rows = region.card.rows;
            if offset == 0 {
                if rows <= super::HEADER_ROWS {
                    return None;
                }
                Some(super::CardRegion {
                    card: super::RowSpan {
                        offset: 0,
                        rows: rows.saturating_sub(super::HEADER_ROWS),
                    },
                    cols: region.cols.skip_rows(super::HEADER_ROWS),
                    ..region
                })
            } else {
                Some(super::CardRegion {
                    card: super::RowSpan {
                        offset: offset.saturating_sub(super::HEADER_ROWS),
                        rows,
                    },
                    ..region
                })
            }
        })
        .collect()
}

/// headerless 绘制分派：只画树体，组内首/末连接符由各模块按 `last` 调整。
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_body_animated(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    group: GroupSlot,
    loading_frame: usize,
    folds: Folds,
    animating: bool,
) {
    if rect.width == 0 {
        return;
    }
    let last = group.is_last();
    let tree_expected = body_tree_rows(call, rect.width, folds);
    let separator = usize::from(!last && tree_expected > 1);
    let before = *row_index;
    match call.detail.as_deref() {
        Some(ToolDetailView::Command(_)) | Some(ToolDetailView::Interaction(_)) => {
            super::command::draw_body(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                folds,
                animating,
                last,
            );
        }
        Some(ToolDetailView::Plan(_)) => {
            super::plan::draw_body(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                animating,
                last,
            );
        }
        Some(ToolDetailView::Ask(_)) => {
            super::ask::draw_body(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                animating,
                last,
            );
        }
        Some(ToolDetailView::Subagent(_)) => {
            super::subagent::draw_body(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                folds.body,
                animating,
                last,
            );
        }
        Some(ToolDetailView::Hybrid(view)) => {
            super::hybrid::draw_body(
                grid,
                rect,
                scroll,
                row_index,
                call,
                view,
                loading_frame,
                folds.body,
                animating,
                last,
            );
        }
        Some(ToolDetailView::Search(view)) => {
            super::search::draw_body(
                grid,
                rect,
                scroll,
                row_index,
                call,
                view,
                loading_frame,
                folds.body,
                animating,
                last,
            );
        }
        Some(ToolDetailView::External(view)) => {
            super::external::draw_body(
                grid,
                rect,
                scroll,
                row_index,
                call,
                view,
                loading_frame,
                folds.body,
                animating,
                last,
            );
        }
        Some(ToolDetailView::Mcp(view)) => {
            super::mcp::draw_body(
                grid,
                rect,
                scroll,
                row_index,
                call,
                view,
                loading_frame,
                folds,
                animating,
                last,
            );
        }
        Some(ToolDetailView::WebSearch(view)) => {
            super::web_search::draw_body(
                grid,
                rect,
                scroll,
                row_index,
                call,
                view,
                loading_frame,
                folds,
                animating,
                last,
            );
        }
        Some(ToolDetailView::Cwd(_)) => {
            super::cwd::draw_body(grid, rect, scroll, row_index, call, folds.body, last);
        }
        Some(ToolDetailView::File(_)) if super::file_diff::is_card(call) => {
            super::file_diff::draw_body(grid, rect, scroll, row_index, call, folds.body, last);
        }
        None if call.name == "update_plan" => {
            super::plan::draw_body(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                animating,
                last,
            );
        }
        None if call.name == crate::chat::tools::ask::ASK_TOOL => {
            super::ask::draw_body(
                grid,
                rect,
                scroll,
                row_index,
                call,
                loading_frame,
                animating,
                last,
            );
        }
        None if call.name == "change_directory" => {
            super::cwd::draw_body(grid, rect, scroll, row_index, call, folds.body, last);
        }
        Some(ToolDetailView::File(_)) | None => {
            super::file_summary::draw_body(grid, rect, scroll, row_index, call, folds.body, last);
        }
    }
    // 空详情（旧记录/无参数）必须补一行兜底，保证组内每个调用可见且行数一致。
    let drawn = (*row_index).saturating_sub(before);
    let connector = if last {
        text::agent::TREE_LEAF
    } else {
        text::agent::TREE_BRANCH
    };
    let connector_style = style::chat_notice_connector();
    let fallback_error = super::tree::group_item_error_style(call).map(|item_style| {
        let label = call
            .error
            .as_deref()
            .map(|err| super::single_line(err, super::TEXT_SAMPLE_CHARS))
            .filter(|err| !err.is_empty())
            .unwrap_or_else(|| text::tool_status_label(effective_status(call)).to_string());
        (label, item_style)
    });
    for _ in drawn..tree_expected {
        if let Some(y) = visible_row(rect, scroll, *row_index) {
            if let Some((label, item_style)) = &fallback_error {
                let segments = [
                    Segment::new(connector, connector_style),
                    Segment::new(label.as_str(), *item_style),
                ];
                put_segments(grid, rect.x, y, rect.width, &segments);
            } else {
                grid.put_clipped(rect.x, y, connector, connector_style, rect.width);
            }
        }
        *row_index += 1;
    }
    if separator > 0 {
        // 极窄宽度下树体整段让位，分隔行仍占位但不画孤立竖线。
        if usize::from(rect.width) > super::TREE_NESTED_COLS
            && let Some(y) = visible_row(rect, scroll, *row_index)
        {
            grid.put_clipped(
                rect.x,
                y,
                text::agent::TREE_BAR,
                connector_style,
                rect.width,
            );
        }
        *row_index += 1;
    }
}

/// 严格返回工具调用自身的结算状态：已完成的工具禁止随事后子代理或后台进程状态回写变色。
pub(crate) fn effective_status(call: &ToolCallView) -> ToolStatus {
    call.status
}

fn aggregate_status(calls: &[&ToolCallView]) -> Option<String> {
    let mut failed = 0usize;
    let mut interrupted = 0usize;
    let mut running = 0usize;
    for call in calls {
        match effective_status(call) {
            ToolStatus::Failed => failed += 1,
            ToolStatus::Interrupted => interrupted += 1,
            ToolStatus::Running | ToolStatus::InputStreaming | ToolStatus::Pending => running += 1,
            _ => {}
        }
    }
    let mut parts = Vec::new();
    if failed > 0 {
        parts.push(text::agent::group_failed_label(failed));
    }
    if interrupted > 0 {
        parts.push(text::agent::group_interrupted_label(interrupted));
    }
    if running > 0 {
        parts.push(text::agent::group_running_label(running));
    }
    (!parts.is_empty()).then(|| parts.join(text::LX_CHAT_TOOL_STATUS_SEP))
}

fn aggregate_metric(calls: &[&ToolCallView]) -> Option<String> {
    if calls
        .iter()
        .all(|call| matches!(call.name.as_str(), "edit" | "apply_patch" | "write"))
    {
        return edit_write_metric(calls);
    }
    if calls.iter().all(|call| call.name == "search") {
        return search_metric(calls);
    }
    if calls.iter().all(|call| call.name == "update_plan") {
        return calls
            .iter()
            .rev()
            .find_map(|call| super::plan::status_of(call));
    }
    None
}

fn edit_write_metric(calls: &[&ToolCallView]) -> Option<String> {
    let mut added = 0usize;
    let mut removed = 0usize;
    let mut has_known_counts = false;
    let mut unknown = false;
    for call in calls {
        let Some(summary) = call.summary.as_deref() else {
            unknown = true;
            continue;
        };
        if !summary.counts_known {
            unknown = true;
        }
        if summary.added.is_some() || summary.removed.is_some() {
            has_known_counts = true;
        }
        added = added.saturating_add(summary.added.unwrap_or(0));
        removed = removed.saturating_add(summary.removed.unwrap_or(0));
    }
    if !has_known_counts {
        return unknown.then(|| text::agent::FILE_DIFF_COUNTS_UNKNOWN.to_string());
    }
    let mut metric = format!(
        "{} {}",
        text::agent::added_label(added),
        text::agent::removed_label(removed)
    );
    if unknown {
        metric.push(' ');
        metric.push_str(text::agent::FILE_DIFF_COUNTS_UNKNOWN);
    }
    Some(metric)
}

fn search_metric(calls: &[&ToolCallView]) -> Option<String> {
    let mut total = 0usize;
    for call in calls {
        let summary = call.summary.as_deref();
        let detail_search = match call.detail.as_deref() {
            Some(ToolDetailView::Search(view)) => Some(view),
            _ => None,
        };
        let matches = summary.and_then(|s| s.matches).or_else(|| {
            detail_search.and_then(|v| (!v.matches.is_empty()).then_some(v.matches.len()))
        })?;
        total = total.saturating_add(matches);
    }
    Some(text::agent::matches_label(total))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call_named(name: &str) -> ToolCallView {
        ToolCallView {
            call_id: "c".into(),
            name: name.into(),
            position: 0,
            arguments_json: "{}".into(),
            status: ToolStatus::Completed,
            summary: None,
            error: None,
            result_json: None,
            detail: None,
            model_output: None,
        }
    }

    #[test]
    fn mcp_and_resource_bridge_tools_share_one_group_key() {
        let mcp = call_named("mcp__github__create_issue");
        let resource = call_named("list_resources");
        assert_eq!(group_key(&mcp), group_key(&resource));
        assert_eq!(group_key(&mcp), MCP_GROUP_KEY);
        assert_eq!(display_verb(&mcp), text::agent::VERB_MCP);
        assert_eq!(
            display_verb(&resource),
            text::agent::VERB_MCP,
            "流式早期没有 detail 时也必须显示 MCP"
        );
    }

    #[test]
    fn wait_agent_is_never_groupable() {
        assert!(!is_groupable(&call_named("wait_agent")));
        assert!(!is_groupable(&call_named("ask")));
        assert!(is_groupable(&call_named("spawn_agent")));
        assert!(is_groupable(&call_named("read")));
    }

    #[test]
    fn group_header_never_tints_red_or_yellow_on_failures() {
        for status in [ToolStatus::Failed, ToolStatus::Interrupted] {
            let mut failing = call_named("read");
            failing.status = status;
            let ok = call_named("read");
            let segs = group_header(&[&ok, &failing], 2, GroupMode::List, 80, 0, false);
            assert_eq!(segs[0].style, style::chat_step_mark_done());
            assert_eq!(segs[1].style, style::chat_tool_verb());
            assert_eq!(segs[2].style, style::agent_step_detail());
        }
    }

    #[test]
    fn group_header_uses_alive_mark_only_when_any_call_is_running() {
        let mut failed = call_named("read");
        failed.status = ToolStatus::Failed;
        let mut running = call_named("read");
        running.status = ToolStatus::Running;
        let segs = group_header(&[&failed, &running], 2, GroupMode::List, 80, 0, false);
        assert_eq!(segs[0].style, style::chat_step_mark_alive());
        assert_eq!(segs[1].style, style::chat_tool_verb_running());
    }

    #[test]
    fn apply_patch_matches_edit_group_key_verb_and_metric() {
        let mut edit = call_named("edit");
        edit.summary = Some(Box::new(crate::app::state::ToolSummary {
            added: Some(2),
            removed: Some(1),
            ..Default::default()
        }));
        let mut patch = call_named("apply_patch");
        patch.summary = Some(Box::new(crate::app::state::ToolSummary {
            added: Some(3),
            removed: Some(2),
            ..Default::default()
        }));
        assert_eq!(group_key(&patch), group_key(&edit));
        assert_eq!(display_verb(&patch), text::agent::VERB_TOOL_EDIT);
        assert_eq!(aggregate_metric(&[&edit, &patch]).as_deref(), Some("+5 -3"));
    }

    #[test]
    fn header_with_mark_unifies_lead_verb_and_status_styles() {
        let completed = call_named("read");
        for (mark, expected, expected_label) in [
            (StepMark::Failed, style::agent_fail(), "failed"),
            (StepMark::Interrupted, style::agent_warn(), "interrupted"),
            (StepMark::Cancelled, style::muted(), "cancelled"),
        ] {
            let segs = super::super::header_with_mark(&completed, 80, 0, false, "Read", None, mark);
            assert_eq!(segs.len(), 3, "{segs:?}");
            assert_eq!(segs[0].style, expected);
            assert_eq!(segs[1].style, expected);
            assert_eq!(segs[2].style, expected);
            assert!(segs[2].text.contains(expected_label), "{segs:?}");
        }
        let running = super::super::header_with_mark(
            &completed,
            80,
            0,
            false,
            "Read",
            Some("running".into()),
            StepMark::Running,
        );
        assert_eq!(running[0].style, style::chat_step_mark_alive());
        assert_eq!(running[1].style, style::chat_tool_verb_running());
        assert_eq!(running[2].style, style::chat_step_label_alive());

        let done = super::super::header_with_mark(
            &completed,
            80,
            0,
            false,
            "Plan",
            Some("1/3 completed".into()),
            StepMark::Done,
        );
        assert_eq!(done[0].style, style::chat_step_mark_done());
        assert_eq!(done[1].style, style::chat_tool_verb());
        assert_eq!(done[2].style, style::agent_step_detail());
    }

    #[test]
    fn effective_status_freezes_completed_tools_despite_post_hoc_child_or_process_state() {
        let mut spawn = call_named("spawn_agent");
        spawn.status = ToolStatus::Completed;
        spawn.detail = Some(Box::new(ToolDetailView::Subagent(
            crate::app::state::SubagentDetailView {
                role: Some(crate::chat::agent::AgentRole::Monitor),
                nickname: Some("Euler".into()),
                title: Some("sleep".into()),
                task: None,
                agent_id: Some("sub-1".into()),
                agent_path: None,
                agent_status: Some("cancelled".into()),
                live_activity: None,
                model_label: None,
                fork_context: false,
                targets: Vec::new(),
                all: false,
                mode: crate::chat::agent::WaitMode::All,
                timeout_ms: None,
                timed_out: false,
                agents: Vec::new(),
                report: None,
                closed_status: None,
            },
        )));
        assert_eq!(effective_status(&spawn), ToolStatus::Completed);

        let mut cmd = call_named("exec_command");
        cmd.status = ToolStatus::Completed;
        cmd.detail = Some(Box::new(ToolDetailView::Command(
            crate::app::state::CommandView {
                process_session_id: Some(1),
                command: "sleep 30".into(),
                cwd: "/w".into(),
                tty: false,
                state: crate::app::state::ProcessStateView::Failed,
                duration_ms: None,
                output_preview: Vec::new(),
                truncated: false,
                dropped_bytes: 0,
                output_tail: "err".into(),
                started_at_ms: None,
                ended_at_ms: None,
            },
        )));
        assert_eq!(effective_status(&cmd), ToolStatus::Completed);
    }

    #[test]
    fn smart_separator_omits_blank_bar_for_single_row_and_keeps_it_for_multi_row() {
        let non_last = GroupSlot { index: 0, count: 2 };
        let last = GroupSlot { index: 1, count: 2 };
        let single = call_named("read");
        assert_eq!(body_tree_rows(&single, 80, Folds::default()), 1);
        assert_eq!(body_rows(&single, 80, Folds::default(), non_last), 1);
        assert_eq!(body_rows(&single, 80, Folds::default(), last), 1);

        let mut multi = call_named("exec_command");
        multi.detail = Some(Box::new(ToolDetailView::Command(
            crate::app::state::CommandView {
                process_session_id: Some(1),
                command: "cargo test".into(),
                cwd: "/w".into(),
                tty: false,
                state: crate::app::state::ProcessStateView::Exited { code: Some(0) },
                duration_ms: Some(100),
                output_preview: Vec::new(),
                truncated: false,
                dropped_bytes: 0,
                output_tail: "ok\n".into(),
                started_at_ms: None,
                ended_at_ms: None,
            },
        )));
        let tree_rows = body_tree_rows(&multi, 80, Folds::default());
        assert!(tree_rows >= 2, "multi-row command tree: {tree_rows}");
        assert_eq!(
            body_rows(&multi, 80, Folds::default(), non_last),
            tree_rows + 1
        );
        assert_eq!(body_rows(&multi, 80, Folds::default(), last), tree_rows);
    }
}
